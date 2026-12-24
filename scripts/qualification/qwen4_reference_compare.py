#!/usr/bin/env python3
"""Greedy GG-CORE vs standalone llama.cpp output comparison for Qwen4 (#289).

Reads the greedy prompt and outputs from a `qwen4_functional.py` receipt,
renders the same prompt with the `qwen4-nothink` template (the strings
`chat_template.rs` pins in its tests), runs the pinned reference
`llama-completion` greedily with the same context, GPU layers and CPU
experts, and records whether the texts match. DEV-RUN evidence only.
"""
import argparse
import json
import re
import subprocess
import sys
import time
from pathlib import Path

LEAD = "<|im_start|>system\nReasoning effort is set to off.<|im_end|>\n"
PERF = re.compile(r"common_perf_print:\s+(load time|prompt eval time|eval time)\s+=\s+([\d.]+) ms"
                  r"(?:\s+/\s+(\d+) (?:tokens|runs))?")


def qwen4_nothink(prompt):
    return (LEAD + "<|im_start|>user\n" + prompt + "<|im_end|>\n"
            + "<|im_start|>assistant\n<think></think>")


def reference_args(a, prompt, max_tokens):
    # GG-CORE always applies a 1.1 repetition penalty over the last 64 tokens
    # (InferenceParams::to_config); the reference must match it.
    return [str(a.llama_completion), "-m", str(a.model), "-p", prompt, "-n", str(max_tokens),
            "-c", str(a.n_ctx), "-ngl", "99", "--cpu-moe", "--temp", "0", "-s", "42",
            "--repeat-penalty", "1.1", "--repeat-last-n", "64",
            "-no-cnv", "--no-display-prompt", "--fit", "off"]


def perf(stderr):
    found = {}
    for m in PERF.finditer(stderr):
        found[m[1].replace(" ", "_") + "_ms"] = float(m[2])
        if m[3]:
            found[m[1].replace(" ", "_") + "_tokens"] = int(m[3])
    return found


def common_prefix(a, b):
    n = 0
    for x, y in zip(a, b):
        if x != y:
            break
        n += 1
    return n


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--llama-completion", required=True, type=Path)
    p.add_argument("--model", required=True, type=Path, help="first split file")
    p.add_argument("--receipt", required=True, type=Path, help="qwen4_functional.py receipt")
    p.add_argument("--n-ctx", type=int, default=8192)
    p.add_argument("--out", required=True, type=Path)
    a = p.parse_args(argv)
    greedy = json.loads(a.receipt.read_text(encoding="utf-8"))["greedy"]
    start = time.monotonic()
    proc = subprocess.run(reference_args(a, qwen4_nothink(greedy["prompt"]), greedy["max_tokens"]),
                          capture_output=True, timeout=3600, check=False)
    ours = greedy["outputs"][0].strip()
    # Windows text-mode stdout turns "\n" into "\r\n"; compare the text, not the line endings.
    theirs = proc.stdout.decode("utf-8", "replace").replace("\r\n", "\n").strip()
    result = {"schema": "gg-core-qwen4-reference-compare-v1", "classification": "DEV-RUN",
              "reference_exit": proc.returncode, "reference_wall_seconds": round(time.monotonic() - start, 1),
              "reference_perf": perf(proc.stderr.decode("utf-8", "replace")),
              "gg_core_output": ours, "reference_output": theirs, "exact_match": ours == theirs,
              "common_prefix_chars": common_prefix(ours, theirs)}
    a.out.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({k: result[k] for k in ("reference_exit", "exact_match", "common_prefix_chars")}))
    return 0 if proc.returncode == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
