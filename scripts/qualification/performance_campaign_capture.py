"""Windows-only, explicitly invoked partial client/host capture for M3.4/M3.5.

No model acquisition, daemon launch, cancellation, policy change or qualification.
The operator supplies an authorized, already-running daemon and prior warm-up evidence.
"""
import argparse
import ctypes
from hashlib import sha256
import json
import math
import struct
import os
import secrets
from pathlib import Path
import subprocess
import sys

import host_load_sampler as sampler
from installed_runtime_pin import verify_runtime, digest as file_digest
from performance_campaign import binding, digest, pinned, plan_check, same, strict
from performance_campaign_metrics import fields, integer, require
from performance_capture_core import capture_waves, settings_check

# Reuse the secured packaged IPC transport instead of creating a protocol bypass.
sys.path.insert(0,str(Path(__file__).resolve().parents[1]))
from bench_packaged_ipc_helpers import IpcClient, MAX_FRAME_BYTES  # noqa: E402

SCHEMA="gg-core-m34-m35-capture-v2"


def strict_wire(raw):
    def unique(pairs):
        obj={}
        for key,value in pairs:
            require(key not in obj,"duplicate wire key")
            obj[key]=value
        return obj
    def floating(value):
        n=float(value)
        require(math.isfinite(n),"nonfinite wire value")
        return n
    def invalid(_):
        raise ValueError("nonfinite wire value")
    obj=json.loads(raw,object_pairs_hook=unique,parse_float=floating,parse_constant=invalid)
    require(isinstance(obj,dict) and isinstance(obj.get("type"),str),"invalid wire frame")
    return obj


class StrictIpcClient(IpcClient):
    def receive(self,deadline):
        length=struct.unpack("<I",self.read_exact(4,deadline))[0]
        require(0<length<=MAX_FRAME_BYTES,"invalid wire frame size")
        return strict_wire(self.read_exact(length,deadline))


def verify_file(path, expected):
    require(digest(expected) and path.is_file() and not path.is_symlink(), "invalid file pin")
    require(file_digest(path)==expected,"file SHA-256 mismatch")


def verify_model_manifest(raw, root, case):
    """Separate approved staged file inventory; never assert the daemon loaded it."""
    doc=strict(raw)
    fields(doc,"schema files","model inventory fields")
    require(doc["schema"]=="gg-core-m34-m35-model-files-v1" and isinstance(doc["files"],list)
            and 1<=len(doc["files"])<=1024,"model inventory")
    roles,seen={},set()
    for entry in doc["files"]:
        fields(entry,"path role sha256","model entry")
        rel=entry["path"]
        require(isinstance(rel,str) and rel and "\\" not in rel and ":" not in rel
                and all(x not in {"",".",".."} for x in rel.split("/"))
                and entry["role"] in {"model","tokenizer","license","notice"},"model path/role")
        path=(root/rel).resolve(strict=True)
        require(path.is_relative_to(root.resolve()) and path not in seen
                and not (root/rel).is_symlink(),"model custody")
        seen.add(path)
        verify_file(path,entry["sha256"])
        roles.setdefault(entry["role"],[]).append(entry["sha256"])
    require(bool(roles.get("model")) and roles.get("tokenizer")==[case["tokenizer_sha256"]]
            and roles.get("license")==[case["license_sha256"]],"model/tokenizer/license custody")


class WindowsHost:
    def __init__(self,pid,binary):
        self.pid,self.binary=pid,binary
        self.k32=sampler._kernel32()
        self.handle=self.k32.OpenProcess(sampler.PROCESS_QUERY_LIMITED_INFORMATION,False,pid)
        require(bool(self.handle),"daemon process unavailable")
        try:
            self.verify()
        except Exception:
            self.close()
            raise

    def verify(self):
        from ctypes import wintypes
        k=self.k32
        image=ctypes.create_unicode_buffer(32768)
        size=wintypes.DWORD(len(image))
        k.QueryFullProcessImageNameW.argtypes=[wintypes.HANDLE,wintypes.DWORD,wintypes.LPWSTR,ctypes.POINTER(wintypes.DWORD)]
        k.QueryFullProcessImageNameW.restype=wintypes.BOOL
        k.CloseHandle.argtypes=[wintypes.HANDLE]
        k.CloseHandle.restype=wintypes.BOOL
        code=wintypes.DWORD()
        require(k.GetExitCodeProcess(self.handle,ctypes.byref(code)) and code.value==sampler.STILL_ACTIVE
                and k.QueryFullProcessImageNameW(self.handle,0,image,ctypes.byref(size))
                and Path(image.value).samefile(self.binary),"running daemon image mismatch or exited")

    def qpc(self):
        value=ctypes.c_int64()
        require(self.k32.QueryPerformanceCounter(ctypes.byref(value)) and value.value>=0,"QPC unavailable")
        return value.value

    def snap(self):
        self.verify()
        return sampler.snapshot(self.k32,[("daemon",self.pid,self.handle),
            ("harness",os.getpid(),self.k32.GetCurrentProcess())])

    def close(self):
        if self.handle:
            self.k32.CloseHandle(self.handle)
            self.handle=None


def version_check(binary,plan,case):
    result=subprocess.run([str(binary),"version","--json"],cwd=str(binary.parent),
                          capture_output=True,timeout=15,check=False)
    require(result.returncode==0 and len(result.stdout)<=65536,"version probe failed")
    obj=strict(result.stdout)
    require(isinstance(obj,dict) and obj.get("name")=="GG-CORE" and obj.get("commit")==plan["source_commit"]
            and obj.get("version")==plan["version"] and obj.get("protocol_version")=="V1"
            and isinstance(obj.get("features"),list) and
            ("gguf" if case["model"].startswith("G") else "onnx") in obj["features"],"installed version mismatch")
    return {"commit":obj["commit"],"version":obj["version"],"protocol_version":obj["protocol_version"]}


def write_fresh(path,obj):
    with path.open("x",encoding="utf-8") as f:
        json.dump(obj,f,sort_keys=True,allow_nan=False)
        f.write("\n")
        f.flush()
        os.fsync(f.fileno())


def prepare(a):
    plan=strict(pinned(a.plan,a.plan_sha256))
    cases,cells=plan_check(plan)
    require(a.cell in cells,"unknown plan cell")
    cell=cells[a.cell]
    case=cases[cell["case"]]
    require(cell["mode"]=="warm","collector does not perform model reload")
    require(plan["classification"]!="SYNTHETIC","synthetic plan cannot launch native capture")
    build=plan["builds"][cell["arm"]]
    require(not a.binary.is_symlink(),"binary symlink refused")
    a.binary=a.binary.resolve(strict=True)
    verify_file(a.binary,build["exe_sha256"])
    verify_file(a.archive,build["archive_sha256"])
    runtime=verify_runtime(a.binary,a.runtime_manifest,build["runtime_manifest_sha256"],plan["source_commit"])
    verify_file(a.host_manifest,plan["host"]["manifest_sha256"])
    verify_file(a.security_profile,plan["security_profile_sha256"])
    model=pinned(a.model_manifest,case["model_manifest_sha256"])
    verify_model_manifest(model,a.model_root,case)
    settings=strict(pinned(a.settings,case["settings_sha256"]))
    settings_check(settings,case)
    verify_file(a.runtime_settings,settings["runtime_settings_sha256"])
    text=pinned(a.input,case["input_sha256"],1024*1024).decode("utf-8")
    require(bool(text.strip()),"empty synthetic input")
    warm=strict(pinned(a.warmup,a.warmup_sha256))
    fields(warm,"schema plan_sha256 binding daemon_pid warmup","warmup receipt fields")
    require(warm["schema"]=="gg-core-m34-m35-warmup-v1" and warm["plan_sha256"]==a.plan_sha256
            and same(warm["binding"],binding(plan,case,cell)) and warm["daemon_pid"]==a.daemon_pid,
            "warmup binding mismatch")
    w=warm["warmup"]
    fields(w,"id outcome quiescent start_qpc end_qpc qpc_frequency","warmup fields")
    require(w["id"]==cell["warmup_id"] and w["outcome"]=="cancelled" and w["quiescent"] is True
            and integer(w["start_qpc"]) and integer(w["end_qpc"]) and w["start_qpc"]<w["end_qpc"]
            and integer(w["qpc_frequency"],1),"warmup not recorded complete")
    return plan,cell,case,settings,text,runtime,w


def main(argv=None):
    parser=argparse.ArgumentParser(description=__doc__)
    for key in ("plan","binary","archive","runtime-manifest","host-manifest","security-profile",
                "model-manifest","model-root","settings","runtime-settings","input","warmup","output-dir"):
        parser.add_argument("--"+key,type=Path,required=True)
    for key in ("plan-sha256","cell","warmup-sha256","socket"):
        parser.add_argument("--"+key,required=True)
    parser.add_argument("--daemon-pid",type=int,required=True)
    a=parser.parse_args(argv)
    host=None
    try:
        require(os.name=="nt","Windows collector only; no native run on this host")
        require(integer(a.daemon_pid,1,2**32-1),"invalid daemon PID")
        require(a.socket.startswith("\\\\.\\pipe\\") and len(a.socket)>9,"local named pipe required")
        token=os.environ.get("CORE_AUTH_TOKEN")
        require(isinstance(token,str) and len(token.encode("utf-8"))>=16,"private auth token required")
        require(not a.output_dir.exists() and not a.output_dir.is_symlink(),"fresh evidence directory required")
        plan,cell,case,settings,text,runtime,warm=prepare(a)
        version=version_check(a.binary,plan,case)
        host=WindowsHost(a.daemon_pid,a.binary)
        initial=host.snap()
        require(initial.get("qpcFrequency")==warm["qpc_frequency"] and
                integer(initial.get("qpc")) and initial["qpc"]>=warm["end_qpc"],"warmup clock mismatch")
        a.output_dir.mkdir(exist_ok=False)
        raw_binding=binding(plan,case,cell)
        nonce=secrets.token_hex(16)
        producer=dict(schema=SCHEMA,plan_sha256=a.plan_sha256,binding=raw_binding,capture_nonce=nonce,
                      daemon_pid=a.daemon_pid,warmup=warm,warmup_sha256=a.warmup_sha256,
                      runtime=runtime,version=version,waves=[],abort="interrupted",post_custody=False)
        hostdoc=dict(schema="gg-core-m34-m35-host-capture-v1",plan_sha256=a.plan_sha256,
                     binding=raw_binding,daemon_pid=a.daemon_pid,waves=[])
        prefix="cell-"+sha256(cell["invocation_id"].encode()).hexdigest()[:24]
        try:
            # Preserve completed waves even if an interrupted process cannot finalize JSON.
            with (a.output_dir/(prefix+".producer.partial.jsonl")).open("x",encoding="utf-8") as pj, \
                 (a.output_dir/(prefix+".host.partial.jsonl")).open("x",encoding="utf-8") as hj:
                def journal(pwave,hwave):
                    for stream,record in ((pj,pwave),(hj,hwave)):
                        stream.write(json.dumps(record,sort_keys=True,allow_nan=False)+"\n")
                        stream.flush()
                        os.fsync(stream.fileno())
                producer["waves"],hostdoc["waves"],producer["abort"]=capture_waves(
                cell,case,settings,text,token,lambda timeout:StrictIpcClient(a.socket,timeout),host.snap,host.qpc,journal,nonce)
            host.verify()
            verify_file(a.binary,plan["builds"][cell["arm"]]["exe_sha256"])
            verify_model_manifest(pinned(a.model_manifest,case["model_manifest_sha256"]),a.model_root,case)
            producer["post_custody"]=same(runtime,verify_runtime(a.binary,a.runtime_manifest,
                   plan["builds"][cell["arm"]]["runtime_manifest_sha256"],plan["source_commit"]))
        finally:
            write_fresh(a.output_dir/(prefix+".producer.json"),producer)
            write_fresh(a.output_dir/(prefix+".host.json"),hostdoc)
        print("CAPTURE_ONLY: no native timing, quality, actual loaded-model identity or acceptance attested")
        return 0 if producer["abort"] is None and producer["post_custody"] else 2
    except (ValueError,OSError,TypeError,KeyError,UnicodeError,subprocess.SubprocessError,OverflowError):
        print("CAPTURE REFUSED OR INCOMPLETE (inspect approved evidence directory)",file=sys.stderr)
        return 1
    finally:
        if host is not None:
            host.close()


if __name__=="__main__":
    raise SystemExit(main())
