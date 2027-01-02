"""Helpers for the native adaptive low->high->low DEV-RUN (#50, #137).

Drives a real `gg-core-cli serve` through the same CLI an operator uses. Nothing here
is simulated: every decision is made by the daemon's own adaptive controller."""
import hashlib
import json
import os
import secrets
import subprocess
import sys
import threading
import time
from pathlib import Path

import d6_sampling

HERE = Path(__file__).resolve().parent
# Ctrl+Break, not Ctrl+C: a parent started without a console (Git Bash, CI) can pass on
# "ignore Ctrl+C", and then the daemon never sees the event. The daemon handles both.
CTRL_C = ("import ctypes,sys;k=ctypes.windll.kernel32;k.FreeConsole();"
          "ok=k.AttachConsole(int(sys.argv[1]));k.SetConsoleCtrlHandler(None,True);"
          "sys.exit(0 if ok and k.GenerateConsoleCtrlEvent(1,0) else 1)")


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def write_pinned(path, value):
    """Write JSON once and return the SHA-256 of exactly those bytes."""
    data = json.dumps(value, indent=1).encode("utf-8")
    Path(path).write_bytes(data)
    return hashlib.sha256(data).hexdigest()


class Daemon:
    """One `serve` process in its own console (graceful Ctrl+Break stop) plus a sampler."""

    def __init__(self, run_dir, exe, env, tag):
        self.run, self.exe, self.tag = Path(run_dir), str(exe), tag
        inherited = {k: v for k, v in os.environ.items() if not k.startswith(("GG_CORE_", "CORE_AUTH"))}
        self.env = dict(inherited, **env)
        self.proc = self.sampler = None
        self.cpu_clock = d6_sampling.process_cpu_ms

    def cpu_ms(self):
        return self.cpu_clock(self.proc.pid) if self.proc else None

    def start(self, model_path, model_id, out_dir):
        self.started = time.time()
        args = [self.exe, "serve"]
        if model_path is not None and model_id is not None:
            args += ["--model", model_path, "--model-id", model_id]
        elif model_path is not None or model_id is not None:
            raise ValueError("empty daemon requires both model arguments absent")
        with open(Path(out_dir) / f"daemon-{self.tag}.log", "wb") as log:
            self.proc = subprocess.Popen(args, cwd=self.run, env=self.env, stdout=log,
                                         stderr=subprocess.STDOUT, creationflags=subprocess.CREATE_NEW_CONSOLE)
        with open(Path(out_dir) / f"memory-{self.tag}.jsonl", "wb") as samples:
            self.sampler = subprocess.Popen(
                ["powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File",
                 str(HERE / "job_memory_sampler.ps1"), "-ProcessId", str(self.proc.pid)], stdout=samples)
        return self.proc.pid

    def cli(self, *args, timeout=300):
        t = time.monotonic()
        p = subprocess.run([self.exe, *args], cwd=self.run, env=self.env, capture_output=True, timeout=timeout)
        return {"exit": p.returncode, "ms": round((time.monotonic() - t) * 1000),
                "out": p.stdout.decode("utf-8", "replace"), "err": p.stderr.decode("utf-8", "replace")}

    def json(self, *args):
        r = self.cli(*args, "--json")
        return json.loads(r["out"]) if r["exit"] == 0 else None

    def wait_loaded(self, model_id, limit_s=300):
        end = time.monotonic() + limit_s
        while time.monotonic() < end:
            if self.proc.poll() is not None:
                return None
            listed = self.json("models", "list") or {}
            if model_id in json.dumps(listed):
                return round((time.time() - self.started) * 1000)
            time.sleep(0.25)
        return None

    def stop(self):
        t = time.monotonic()
        if self.proc.poll() is None:
            try:
                subprocess.run([sys.executable, "-c", CTRL_C, str(self.proc.pid)], timeout=10)
            except (OSError, subprocess.SubprocessError):
                pass  # Wait for exit, then force cleanup if graceful stop failed.
        try:
            code = self.proc.wait(timeout=120)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait(timeout=30)
            code = "killed"
        sampler_code = None
        if self.sampler is not None:
            try:
                sampler_code = self.sampler.wait(timeout=30)
            except subprocess.TimeoutExpired:
                self.sampler.kill()
                self.sampler.wait(timeout=10)
                sampler_code = "killed"
        return {"exit": code, "sampler_exit": sampler_code, "seconds": round(time.monotonic() - t, 2)}


def daemon_env(pipe_tag, total_bytes, gpu_layers=0):
    return {"CORE_AUTH_TOKEN": secrets.token_hex(32),
            "GG_CORE_SOCKET_PATH": rf"\\.\pipe\gg50-{pipe_tag}-{secrets.token_hex(6)}",
            "GG_CORE_MAX_TOTAL_MEMORY": str(total_bytes), "GG_CORE_MAX_CONCURRENT": "1",
            "GG_CORE_N_GPU_LAYERS": str(gpu_layers)}


def infer(d, model_id, template, prompt, max_tokens):
    """One unary request. `daemon_cpu_ms` is the daemon's CPU time across the request; it
    belongs to this request alone only when no other request overlaps it."""
    cpu = d.cpu_ms()
    r = d.cli("infer", "--model", model_id, "--chat-template", template, "--prompt", prompt,
              "--max-tokens", str(max_tokens), "--temperature", "0", "--json")
    body = json.loads(r["out"]) if r["exit"] == 0 else None
    return {"ok": body is not None, "ms": r["ms"], "output": body["output"] if body else None,
            "tokens": d6_sampling.token_counts(body), "daemon_cpu_ms": d6_sampling.cpu_delta(cpu, d.cpu_ms()),
            "error": None if body else (r["err"].strip()[-300:] or r["out"][-300:])}


class StatusPoller(threading.Thread):
    """Poll `models adaptive-status` and keep every distinct state change."""

    def __init__(self, d, interval=0.2):
        super().__init__(daemon=True)
        self.d, self.interval, self.events, self.halt = d, interval, [], threading.Event()

    def run(self):
        last = None
        while not self.halt.is_set():
            s = self.d.json("models", "adaptive-status")
            key = json.dumps(s, sort_keys=True) if s is not None else None
            if key != last:
                self.events.append({"t_ms": int(time.time() * 1000), "status": s})
                last = key
            time.sleep(self.interval)

    def latest(self):
        return self.events[-1]["status"] if self.events else None

    def wait_for(self, predicate, limit_s):
        end = time.monotonic() + limit_s
        while time.monotonic() < end:
            s = self.latest()
            if s and predicate(s):
                return s
            time.sleep(0.1)
        return None
