#!/usr/bin/env python3
"""Qwen4 first functional milestone through the packaged CLI (#289). DEV-RUN only.

One resident split-GGUF model, one request at a time, a configured context
(default 8K): serve + authenticated load, a meaningful chat generation, a
long prompt that fills most of the context, stream cancellation and recovery,
GPU/host memory samples, unload and memory return. Not qualification
evidence: it does not replace the native gate or output-parity checks.
"""
import argparse
import json
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import journey_cli as cli
from journey_cli import JourneyError
from standalone_journey import client_env

PROMPT = ("Explain in three short paragraphs why a local inference runtime should "
          "refuse to load a model whose files it cannot verify.")
FILLER = ("Section {n}: The archive lists shipments, dates, and the names of the "
          "clerks who signed for them; nothing in this section is unusual. ")


def gpu_used_mib():
    out = subprocess.run(["nvidia-smi", "--query-gpu=memory.used", "--format=csv,noheader,nounits"],
                         capture_output=True, text=True, timeout=30, check=False)
    return int(out.stdout.split()[0]) if out.returncode == 0 and out.stdout.strip() else None


def working_set_mib(pid):
    out = subprocess.run(["powershell", "-NoProfile", "-Command",
                          f"(Get-Process -Id {pid}).WorkingSet64"],
                         capture_output=True, text=True, timeout=30, check=False)
    return int(out.stdout.strip()) // (1 << 20) if out.returncode == 0 and out.stdout.strip() else None


def infer_json(binary, env, model, prompt, max_tokens, timeout=1800):
    args = ["infer", "--model", model, "--prompt", prompt, "--max-tokens", str(max_tokens),
            "--chat-template", "chatml", "--json", "--timeout-ms", str(timeout * 1000)]
    start = time.monotonic()
    result = cli.invoke(binary, env, args, timeout=timeout + 60)
    seconds = round(time.monotonic() - start, 2)
    if result.returncode != 0:
        raise JourneyError("infer-exit-%d:%s" % (result.returncode, result.stderr[-400:].decode(errors="replace")))
    reply = json.loads(result.stdout)
    reply["seconds"] = seconds
    return reply


class Run:
    def __init__(self, binary, model_path, model_id, daemon_env, env, log):
        self.binary, self.path, self.id = binary, model_path, model_id
        self.daemon_env, self.env, self.log = daemon_env, env, log
        self.daemon, self.r = None, {"memory": {}}

    def sample(self, label):
        pid = self.daemon.pid if self.daemon and self.daemon.poll() is None else None
        self.r["memory"][label] = {"gpu_used_mib": gpu_used_mib(),
                                   "daemon_working_set_mib": working_set_mib(pid) if pid else None}

    def serve(self):
        args = [str(self.binary), "serve", "--model", self.path, "--model-id", self.id]
        log = open(self.log, "ab")
        start = time.monotonic()
        self.daemon = subprocess.Popen(args, cwd=str(self.binary.parent),
                                       env=dict(self.env, **self.daemon_env), stdout=log, stderr=log)
        cli.wait_ready(self.binary, self.env, self.daemon, [self.id], 1800)
        self.r["load_seconds"] = round(time.monotonic() - start, 1)

    def generate(self):
        reply = infer_json(self.binary, self.env, self.id, PROMPT, 512)
        if not reply.get("output", "").strip() or not reply.get("completion_tokens"):
            raise JourneyError("empty-generation")
        self.r["generation"] = reply

    def long_prompt(self, n_ctx):
        filler = "".join(FILLER.format(n=n) for n in range(1, 400))
        words = filler.split()
        # About 1.4 tokens per word for this text; aim for ~75% of the context.
        text = " ".join(words[: int(n_ctx * 0.75 / 1.4)])
        prompt = text + "\n\nIn one sentence, what does the archive contain?"
        reply = infer_json(self.binary, self.env, self.id, prompt, 64)
        self.r["long_prompt"] = {k: reply.get(k) for k in
                                 ("prompt_tokens", "completion_tokens", "finish_reason", "seconds", "output")}

    def cancel(self):
        cli.abort_stream(self.binary, self.env, self.id, first_output_timeout=600)
        reply = infer_json(self.binary, self.env, self.id, "Say 'ready'.", 16)
        self.r["after_cancel"] = {k: reply.get(k) for k in ("completion_tokens", "finish_reason")}

    def unload(self):
        out = cli.invoke(self.binary, self.env, ["models", "unload", self.id], timeout=600)
        self.r["unload_exit"] = out.returncode
        time.sleep(5)
        self.r["listed_after_unload"] = sorted(cli.list_models(self.binary, self.env))

    def status(self):
        out = cli.invoke(self.binary, self.env, ["status", "--json"], timeout=30)
        self.r["status"] = json.loads(out.stdout) if out.returncode == 0 else {"exit": out.returncode}

    def stop(self):
        if self.daemon and self.daemon.poll() is None:
            self.daemon.terminate()
            try:
                self.daemon.wait(timeout=60)
            except subprocess.TimeoutExpired:
                self.daemon.kill()


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--binary", required=True, type=Path)
    p.add_argument("--model", required=True, help="first split file, relative to the binary dir")
    p.add_argument("--n-ctx", type=int, default=8192)
    # Weights of both split files (~37.3 GB) plus working memory; the default
    # cap (50% of RAM) is below the logical model size on a 64 GB host.
    p.add_argument("--max-total-memory", type=int, default=48 << 30)
    p.add_argument("--receipt", required=True, type=Path)
    p.add_argument("--daemon-log", required=True, type=Path)
    a = p.parse_args(argv)
    daemon_env = {"GG_CORE_N_CTX": str(a.n_ctx), "GG_CORE_MAX_CONTEXT": str(a.n_ctx),
                  "GG_CORE_MAX_CONTEXT_TOKENS": str(a.n_ctx), "GG_CORE_N_GPU_LAYERS": "99",
                  "GG_CORE_MOE_EXPERTS": "cpu", "GG_CORE_MAX_CONCURRENT": "1",
                  "GG_CORE_N_THREADS": "0", "GG_CORE_MAX_TOTAL_MEMORY": str(a.max_total_memory)}
    receipt = {"schema": "gg-core-qwen4-functional-dev-v1", "classification": "DEV-RUN",
               "n_ctx": a.n_ctx, "daemon_env": daemon_env, "steps": {}}
    with tempfile.TemporaryDirectory(prefix="ggqwen4-") as temp:
        run = Run(a.binary.resolve(), a.model, "qwen4", daemon_env, client_env(temp), a.daemon_log)
        run.r["memory"]["before_serve"] = {"gpu_used_mib": gpu_used_mib()}
        steps = [("serve", run.serve), ("generate", run.generate),
                 ("long_prompt", lambda: run.long_prompt(a.n_ctx)), ("cancel", run.cancel),
                 ("status", run.status), ("unload", run.unload)]
        try:
            for name, fn in steps:
                try:
                    fn()
                    receipt["steps"][name] = "PASS"
                except (JourneyError, ValueError, KeyError, OSError, subprocess.SubprocessError) as exc:
                    receipt["steps"][name] = "FAIL:" + str(exc)[:600]
                    break
                finally:
                    run.sample("after_" + name)
        finally:
            run.stop()
            time.sleep(5)
            run.r["memory"]["after_stop"] = {"gpu_used_mib": gpu_used_mib()}
    receipt.update(run.r)
    receipt["verdict"] = "PASS" if len(receipt["steps"]) == len(steps) and all(
        v == "PASS" for v in receipt["steps"].values()) else "FAIL"
    a.receipt.write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"verdict": receipt["verdict"], "steps": receipt["steps"]}, indent=2))
    return 0 if receipt["verdict"] == "PASS" else 1


if __name__ == "__main__":
    sys.exit(main())
