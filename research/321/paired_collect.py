"""Research-only V1 client collector for the #321 synthetic paired panel.

No model loading, network sockets, retries, native phase/memory claims or cache
state assertions. Supports local Unix-domain sockets and local Windows named pipes.
"""
import argparse
import json
import math
import os
from pathlib import Path
import socket
import struct
import sys
import time

import paired_custody as c
import pipe_broker
import collection_receipts as receipts

MAX_FRAME = 16 * 1024**2
MAX_TEXT = 8192  # UTF-8 bytes of retained synthetic output per cell
MAX_CELLS = 512
MAX_FRAMES = 65536
SPEC_FIELDS = {"schema", "model_id", "handle_id", "timeout_ms", "rendering",
               "sampling", "cache_condition"}


class ProtocolError(Exception):
    pass


def unique_pairs(pairs):
    out = {}
    for key, value in pairs:
        if key in out:
            raise ProtocolError("duplicate key")
        out[key] = value
    return out


def finite_float(value):
    number = float(value)
    if not math.isfinite(number):
        raise ProtocolError("nonfinite number")
    return number


def reject_constant(_):
    raise ProtocolError("nonfinite number")


def remaining(deadline):
    seconds = deadline - time.monotonic()
    if seconds <= 0:
        raise TimeoutError("deadline")
    return seconds


def transport_name(endpoint):
    if os.name == "nt":
        if not pipe_broker.local_pipe(endpoint):
            raise ValueError("local Windows pipe required")
        return "WINDOWS_NAMED_PIPE_BROKER"
    if not isinstance(endpoint, str) or not Path(endpoint).is_absolute():
        raise ValueError("absolute local Unix socket required")
    return "AF_UNIX"


class Wire:
    def __init__(self, endpoint, timeout):
        transport_name(endpoint)
        self.sock = self.connect(endpoint, timeout)

    @staticmethod
    def connect(endpoint, timeout):
        if transport_name(endpoint) == "WINDOWS_NAMED_PIPE_BROKER":
            return pipe_broker.BrokerStream.connect(endpoint, timeout)
        sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        sock.settimeout(timeout)
        try:
            sock.connect(endpoint)
        except BaseException:
            sock.close()
            raise
        return sock

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.sock.close()

    def read_exact(self, size, deadline):
        result = bytearray()
        while len(result) < size:
            self.sock.settimeout(remaining(deadline))
            data = self.sock.recv(size - len(result))
            if not data:
                raise EOFError("closed")
            result.extend(data)
        remaining(deadline)
        return bytes(result)

    def send(self, message, deadline):
        raw = c.canonical(message)
        if not 0 < len(raw) <= MAX_FRAME:
            raise ProtocolError("outbound frame size")
        self.sock.settimeout(remaining(deadline))
        self.sock.sendall(struct.pack("<I", len(raw)) + raw)
        remaining(deadline)

    def receive(self, deadline):
        size = struct.unpack("<I", self.read_exact(4, deadline))[0]
        if not 0 < size <= MAX_FRAME:
            raise ProtocolError("inbound frame size")
        raw = self.read_exact(size, deadline)
        try:
            message = json.loads(raw.decode("utf-8"), object_pairs_hook=unique_pairs,
                                 parse_float=finite_float, parse_constant=reject_constant)
        except (ValueError, UnicodeError, RecursionError):
            raise ProtocolError("invalid JSON") from None
        if not isinstance(message, dict) or not isinstance(message.get("type"), str):
            raise ProtocolError("invalid response")
        remaining(deadline)
        return message


def request(wire, message, timeout):
    deadline = time.monotonic() + timeout
    wire.send(message, deadline)
    return wire.receive(deadline)


def model_roster(wire, spec, timeout):
    reply = request(wire, {"type": "models_request"}, timeout)
    rows = reply.get("models")
    if reply.get("type") != "models_response" or not isinstance(rows, list) or len(rows) != 1:
        raise ProtocolError("single-model custody")
    row = rows[0]
    if (not isinstance(row, dict) or row.get("model_id") != spec["model_id"]
            or type(row.get("handle_id")) is not int or row["handle_id"] != spec["handle_id"]
            or row.get("state") != "ready" or row.get("format") != "gguf"):
        raise ProtocolError("model custody changed")
    return {"model_id": row["model_id"], "handle_id": row["handle_id"],
            "state": row["state"], "format": row["format"]}


def validate(panel, ps, profile, fs, plan, plan_sha, spec, spec_sha):
    c.require(canonical_match(plan, c.create_plan(panel, ps, profile, fs)),
              "plan differs from pinned inputs")
    c.require(c.digest(plan_sha) and spec_sha == profile["settings_sha256"],
              "settings or plan pin mismatch")
    c.require(isinstance(spec, dict) and set(spec) == SPEC_FIELDS
              and spec["schema"] == "gg-core-321-collector-settings-v1"
              and isinstance(spec["model_id"], str) and 0 < len(spec["model_id"]) <= 256
              and c.integer(spec["handle_id"], 1, 2**64-1)
              and c.integer(spec["timeout_ms"], 1, 900000)
              and spec["rendering"] == "single-user-content"
              and spec["sampling"] == "greedy"
              and spec["cache_condition"] == "planned-only-not-observed",
              "invalid collector settings")
    c.require(not plan["blocked"], "context-overflow cohort blocked")
    c.require(len(plan["schedule"]) <= MAX_CELLS, "collector cell limit")
    # The 128-bit plan tag is narrowed to a wire u64 only after checking uniqueness.
    ids = [int(cell["tag"][:16], 16) for cell in plan["schedule"]]
    c.require(all(ids) and len(ids) == len(set(ids)), "wire request ID collision")
    return ids


def canonical_match(a, b):
    return c.canonical(a) == c.canonical(b)


def write_new(path, value):
    raw = c.canonical(value)
    with path.open("xb") as f:
        f.write(raw)
        f.flush()
        os.fsync(f.fileno())
    return c.hash_bytes(raw)


def stream_cell(wire, cell, rid, prompt, spec, limit, token):
    timeout = spec["timeout_ms"] / 1000
    start = time.monotonic_ns()
    first = None
    text = ""
    text_bytes = 0
    frames = 0
    terminal = []
    truncated = False
    failure = None
    stop = False
    usage = None
    try:
        deadline = time.monotonic() + timeout
        wire.send({"type": "inference_request", "request_id": rid,
                   "model_id": spec["model_id"], "prompt": prompt,
                   "parameters": {"stream": True, "max_tokens": limit,
                                  "temperature": 0, "top_p": 1, "top_k": 1,
                                  "timeout_ms": spec["timeout_ms"]}}, deadline)
        while True:
            reply = wire.receive(deadline)
            frames += 1
            if (frames > MAX_FRAMES or reply.get("type") != "stream_chunk"
                    or type(reply.get("request_id")) is not int or reply["request_id"] != rid
                    or type(reply.get("is_final")) is not bool
                    or type(reply.get("token")) is not int or reply["token"] != 0):
                raise ProtocolError("unexpected stream frame")
            part = reply.get("text")
            if part is not None and not isinstance(part, str):
                raise ProtocolError("invalid text")
            if part:
                # Reject lone surrogates before persisting text.
                part_size = len(part.encode("utf-8"))
                if first is None:
                    first = time.monotonic_ns()
                if text_bytes + part_size > MAX_TEXT:
                    truncated = True
                    raise ProtocolError("retention cap")
                text += part
                text_bytes += part_size
                if token in text:
                    text = ""
                    raise ProtocolError("credential echo")
            if reply.get("error") is not None:
                reason = reply.get("finish_reason")
                failure = reason if reason in ("cancelled", "deadline") else "process-error"
                stop = True
                break
            if reply["is_final"]:
                usage = {key: reply.get(key) for key in
                         ("prompt_tokens", "completion_tokens", "finish_reason")}
                if (not c.integer(usage["prompt_tokens"], 1)
                        or not c.integer(usage["completion_tokens"], 1, limit)
                        or usage["finish_reason"] not in ("stop", "length")
                        or first is None or not text):
                    usage = None
                    raise ProtocolError("missing clean terminal usage")
                terminal = ["gg-core-stream:" + cell["tag"] + ":" + c.canonical(usage).decode()]
                if usage["prompt_tokens"] != cell["expected_prompt_tokens"]:
                    stop = True  # No subsequent work against a mismatched accepted context.
                break
    except TimeoutError:
        failure, stop = "deadline", True
    except (OSError, EOFError):
        failure, stop = "interrupted", True
    except (ProtocolError, UnicodeError, ValueError, TypeError, RecursionError):
        failure, stop = "process-error", True
    end = max(time.monotonic_ns(), start + 1)
    cap = {"tag": cell["tag"], "message_sha256": cell["message_sha256"],
           "cache": cell["cache"], "start_ns": start, "first_byte_ns": first, "end_ns": end,
           "exit_code": 1 if failure else 0, "terminal_lines": terminal,
           "stdout_text": text, "stdout_sha256": c.hash_bytes(text.encode("utf-8")),
           "truncated": truncated, "prefill_before_ns": None, "prefill_after_ns": None,
           "phase_serial_attested": False, "phase_evidence_sha256": None,
           "peak_working_set_bytes": None, "peak_sample_sha256": None, "failure_code": failure}
    return cap, stop, {"frames": frames, "usage": usage, "request_id": rid}


def collect(panel, ps, profile, fs, plan, plan_sha, spec, spec_sha, endpoint, out, token):
    ids = validate(panel, ps, profile, fs, plan, plan_sha, spec, spec_sha)
    c.require(isinstance(token, str) and bool(token), "CORE_AUTH_TOKEN required")
    c.require(token not in spec["model_id"], "credential must not be a model identifier")
    transport = transport_name(endpoint)
    # Create an exclusive directory under an operator-owned parent. On
    # Windows the directory uses inherited ACLs; mode is not an ACL proof.
    out.mkdir(mode=0o700, parents=False, exist_ok=False)
    written = {}

    def record(name, value):
        sha = write_new(out / name, value)
        written[name] = sha
        return sha

    record("collection.json", receipts.manifest(plan_sha, fs, spec_sha, transport))
    bundle = {"schema": "gg-core-321-captures-v1", "plan_sha256": plan_sha, "captures": []}
    cases = {case["case_sha256"]: case for case in panel["cases"]}
    timeout = spec["timeout_ms"] / 1000
    outcome = "complete"
    try:
        with Wire(endpoint, timeout) as wire:
            ack = request(wire, {"type": "handshake", "token": token, "protocol_version": "V1"}, timeout)
            if (ack.get("type") != "handshake_ack" or ack.get("protocol_version") != "V1"
                    or not isinstance(ack.get("session_id"), str) or not ack["session_id"]):
                raise ProtocolError("authentication not accepted")
            for cell, rid in zip(plan["schedule"], ids):
                roster = model_roster(wire, spec, timeout)
                messages = cases[cell["case_sha256"]]["arms"][cell["arm"]]
                c.require(c.hash_bytes(c.canonical(messages)) == cell["message_sha256"],
                          "message pin mismatch")
                prompt = messages[0]["content"]
                # This records only the intended per-cell label and observed roster.
                # It never attests native cold/warm cache state.
                receipt = {"tag": cell["tag"], "request_id": rid, "cache_label": cell["cache"],
                           "cache_state": "NOT_OBSERVED", "model": roster,
                           "prompt_sha256": c.hash_bytes(prompt.encode("utf-8"))}
                cache_sha = record(cell["tag"] + ".observation.json", receipt)
                cap, stop, exchange = stream_cell(wire, cell, rid, prompt, spec, profile["output_limit"], token)
                cap.update(profile_sha256=fs, cache_evidence_sha256=cache_sha)
                exchange["post_roster"] = "NOT_CHECKED"
                if not stop:
                    try:
                        if model_roster(wire, spec, timeout) != roster:
                            raise ProtocolError("model custody changed")
                        exchange["post_roster"] = "MATCHED"
                    except (ProtocolError, TimeoutError, OSError, EOFError):
                        cap.update(exit_code=1, failure_code="process-error", terminal_lines=[])
                        stop = True
                        exchange["post_roster"] = "UNVERIFIED"
                record(cell["tag"] + ".capture.json", cap)
                record(cell["tag"] + ".exchange.json", exchange)
                bundle["captures"].append(cap)
                if stop:
                    outcome = "stopped"
                    break
    except (ProtocolError, TimeoutError, OSError, EOFError):
        outcome = "stopped"
    bundle_sha = record("captures.json", bundle)
    checked = receipts.report_for(panel, ps, profile, fs, plan, plan_sha, bundle, transport)
    record("report.json", checked)
    record("result.json", receipts.result(outcome, bundle_sha, len(bundle["captures"]), len(ids)))
    # Last file only: an incomplete file triplet or changed bytes leaves no seal.
    expected_names = receipts.ROOT | {cap["tag"]+"."+part+".json" for cap in bundle["captures"]
                                      for part in ("observation", "capture", "exchange")}
    c.require(set(written) == expected_names, "incomplete per-cell evidence")
    write_new(out / receipts.INDEX, receipts.seal(out, written))
    return outcome == "complete"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("panel", "profile", "plan", "settings"):
        parser.add_argument("--" + name, type=Path, required=True)
        parser.add_argument("--" + name + "-sha256", required=True)
    parser.add_argument("--endpoint", required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--execute", action="store_true", required=True,
                        help="explicitly authorize synthetic inference on the owned daemon")
    args = parser.parse_args(argv)
    try:
        values = []
        for name in ("panel", "profile", "plan", "settings"):
            pin = getattr(args, name + "_sha256")
            values.extend((c.exact_json(c.pinned(getattr(args, name), pin)), pin))
        complete = collect(*values, args.endpoint, args.out, os.environ.get("CORE_AUTH_TOKEN"))
        # Even a complete campaign needs cache/native/external evidence.
        print("Collection complete; qualification HOLD" if complete else "Collection stopped; qualification HOLD")
        print("Receipt index SHA-256:", c.hash_bytes(receipts.read_file(args.out, receipts.INDEX, receipts.MAX_CELL_FILE*2)))
        return 0 if complete else 2
    except (ValueError, OSError, TypeError, KeyError, RecursionError, OverflowError):
        print("Invalid collector inputs or custody failure", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
