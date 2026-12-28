"""Authenticated client wave capture; no native metrics or quality inferred."""
from concurrent.futures import ThreadPoolExecutor
from hashlib import sha256
import math
import threading
import time

from performance_campaign_metrics import fields, integer, label, require

ERROR_CODES = {"admission_rejected", "execution_failed", "model_not_loaded", "input_invalid",
               "shutting_down", "cancelled", "deadline_exceeded", "unsupported_task"}
MAX_FRAMES = 131072


def settings_check(settings, case):
    fields(settings, "schema model_id timeout_ms stream temperature_milli top_p_ppm top_k runtime_settings_sha256",
           "wire settings fields")
    require(settings["schema"] == "gg-core-m34-m35-wire-settings-v1" and label(settings["model_id"]),
            "wire settings identity")
    require(integer(settings["timeout_ms"],1,1800000) and type(settings["stream"]) is bool
            and integer(settings["temperature_milli"],0,2000)
            and integer(settings["top_p_ppm"],1,1000000) and integer(settings["top_k"],1,100000),
            "wire settings")
    require(isinstance(settings["runtime_settings_sha256"],str) and
            len(settings["runtime_settings_sha256"])==64 and
            all(c in "0123456789abcdef" for c in settings["runtime_settings_sha256"]),
            "runtime settings pin")
    require(settings["stream"] == case["model"].startswith("G") and
            (not case["greedy"] or settings["temperature_milli"]==0),"case/task settings")


def request(case, settings, text, wire_id):
    if case["model"].startswith("G"):
        return dict(type="inference_request", request_id=wire_id,
                    model_id=settings["model_id"], prompt=text,
                    parameters=dict(max_tokens=case["max_output_tokens"],
                                    timeout_ms=settings["timeout_ms"], stream=True,
                                    temperature=settings["temperature_milli"]/1000,
                                    top_p=settings["top_p_ppm"]/1000000,
                                    top_k=settings["top_k"]))
    return dict(type="typed_inference_request", request_id=wire_id, model_id=settings["model_id"],
                task="embedding" if case["model"]=="E" else "text_classification",
                input={"text":text}, timeout_ms=settings["timeout_ms"])


def authenticate(client, token, case, deadline):
    client.send({"type":"handshake","token":token,"protocol_version":"V1"})
    ack=client.receive(deadline)
    require(isinstance(ack,dict) and ack.get("type")=="handshake_ack" and
            ack.get("protocol_version")=="V1" and isinstance(ack.get("session_id"),str)
            and bool(ack["session_id"]),"authenticated V1 handshake failed")
    if not case["model"].startswith("G"):
        require(isinstance(ack.get("features"),list) and "typed_inference_v1" in ack["features"],
                "typed inference unavailable")


def wire_failure(response):
    code=response.get("error_code")
    if not isinstance(code,str) or code not in ERROR_CODES:
        code="daemon-error"
    outcome={"cancelled":"cancelled","deadline_exceeded":"deadline"}.get(code,"refused")
    return outcome,code


def finite(value):
    return type(value) in (float,int) and math.isfinite(value)


def typed_shape(result, model):
    if not isinstance(result,dict):
        return False
    if model=="E":
        vec=result.get("vector")
        return (result.get("kind")=="embedding" and isinstance(vec,list)
                and integer(result.get("dimensions"),1,65536) and len(vec)==result["dimensions"]
                and all(finite(v) for v in vec))
    labels=result.get("all_labels")
    return (result.get("kind")=="classification" and isinstance(result.get("label"),str)
            and bool(result["label"]) and finite(result.get("confidence"))
            and 0<=result["confidence"]<=1 and isinstance(labels,list) and bool(labels)
            and all(isinstance(x,dict) and isinstance(x.get("label"),str)
                    and finite(x.get("confidence")) and 0<=x["confidence"]<=1 for x in labels))


def sample(client, case, settings, text, wire_id, slot, rid, qpc, deadline):
    start=qpc()
    row=dict(slot=slot,id=rid,wire_id=wire_id,start_qpc=start,end_qpc=None,first_text_qpc=None,
             outcome="failed",failure_code="protocol",accepted_tokens=None,completion_tokens=None,
             finish_reason=None,visible_chars=0)
    try:
        client.send(request(case,settings,text,wire_id))
        generation=case["model"].startswith("G")
        for _ in range(MAX_FRAMES):
            reply=client.receive(deadline)
            require(isinstance(reply,dict) and type(reply.get("request_id")) is int
                    and reply["request_id"]==wire_id,"request identity")
            require(reply.get("type")==("stream_chunk" if generation else "typed_inference_response"),
                    "unexpected reply")
            if generation:
                # Preserve the secure stream boundary: fail closed on exposed raw IDs.
                require(type(reply.get("token")) is int and reply["token"]==0,"raw token ID exposed")
                require(type(reply.get("is_final")) is bool,"terminal flag")
                part=reply.get("text")
                require(part is None or isinstance(part,str),"stream text shape")
                if reply.get("error") is not None:
                    require(reply["is_final"],"nonterminal error")
                    row["outcome"],row["failure_code"]=wire_failure(reply)
                    break
                if part:
                    if row["first_text_qpc"] is None:
                        row["first_text_qpc"]=qpc()
                    row["visible_chars"]+=len(part)
                if not reply["is_final"]:
                    continue
                require(row["visible_chars"]>0,"empty sanitized stream")
                for key,dest,limit in (("prompt_tokens","accepted_tokens",case["context"]),
                                       ("completion_tokens","completion_tokens",case["max_output_tokens"])):
                    v=reply.get(key)
                    require(v is None or integer(v,1,limit),"terminal token count")
                    row[dest]=v
                finish=reply.get("finish_reason")
                require(finish is None or (isinstance(finish,str) and finish in {"stop","length"}),
                        "terminal finish reason")
                row["finish_reason"]=finish
            else:
                if reply.get("error") is not None:
                    require(reply.get("result") is None,"ambiguous typed error")
                    row["outcome"],row["failure_code"]=wire_failure(reply)
                    break
                require(typed_shape(reply.get("result"),case["model"]),"typed output shape")
            row.update(outcome="ok",failure_code=None)
            break
    except TimeoutError:
        row.update(outcome="deadline",failure_code="client-timeout")
    except (OSError,EOFError):
        row.update(outcome="failed",failure_code="transport")
    except Exception:
        row.update(outcome="failed",failure_code="protocol")
    finally:
        row["end_qpc"]=qpc()
    return row


def capture_waves(cell,case,settings,text,token,client_factory,snapshot,qpc,on_wave=None):
    """One attempt; authenticated before measured wave. No retries or hidden rows."""
    settings_check(settings,case)
    rows, hosts, abort=[],[],None
    timeout=settings["timeout_ms"]/1000+5
    for wave in range(1,cell["waves"]+1):
        ready=threading.Barrier(cell["concurrency"]+1)
        start=threading.Barrier(cell["concurrency"]+1)
        def worker(slot):
            try:
                with client_factory(timeout) as client:
                    authenticate(client,token,case,time.monotonic()+timeout)
                    ready.wait(timeout=timeout)
                    start.wait(timeout=timeout)
                    rid="req-"+sha256(f'{cell["invocation_id"]}:{wave}:{slot}'.encode()).hexdigest()
                    wire_id=(wave-1)*cell["concurrency"]+slot
                    return sample(client,case,settings,text,wire_id,slot,rid,qpc,time.monotonic()+timeout)
            except Exception:
                # No exception body: it may contain a request, path, or credential.
                ready.abort()
                start.abort()
                return None
        with ThreadPoolExecutor(max_workers=cell["concurrency"]) as pool:
            jobs=[pool.submit(worker,s) for s in range(1,cell["concurrency"]+1)]
            before=after=None
            try:
                ready.wait(timeout=timeout)
                before=snapshot()
                start.wait(timeout=timeout)
                observed=[f.result(timeout=timeout+5) for f in jobs]
                after=snapshot()
            except Exception:
                ready.abort()
                start.abort()
                observed=[f.result() for f in jobs]
                abort="incomplete-wave"
        rows.append({"wave":wave,"requests":[r for r in observed if r is not None]})
        hosts.append({"wave":wave,"before":before,"after":after})
        if on_wave is not None:
            on_wave(rows[-1],hosts[-1])
        if abort or len(observed)!=cell["concurrency"] or any(r is None or r["outcome"]!="ok" for r in observed):
            return rows,hosts,abort or "request-or-admission-failed"
    return rows,hosts,None
