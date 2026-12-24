"""Measure one adaptive tier natively and write its receipt (#50, #137 DEV-RUN).

Boots the daemon with the tier preloaded and no adaptive policy, records cold load,
the daemon's runtime/environment digests, a fixed exact-answer quality set, greedy
fingerprints and latency. The receipt's SHA-256 becomes the evidence record's
receipt digest; quality and p95 come from these measurements only."""
import json
import os
import random
import statistics
from pathlib import Path

from adaptive_native_lib import Daemon, daemon_env, infer, sha256_file
from d6_sampling import gpu_layers

QUESTIONS = [
    ("What is 7 plus 5? Answer with the number only.", "12"),
    ("What is 9 times 8? Answer with the number only.", "72"),
    ("What is 100 minus 37? Answer with the number only.", "63"),
    ("What is 144 divided by 12? Answer with the number only.", "12"),
    ("What is 15 times 15? Answer with the number only.", "225"),
    ("What is 1000 minus 1? Answer with the number only.", "999"),
    ("What is the capital of France? One word.", "paris"),
    ("What is the capital of Japan? One word.", "tokyo"),
    ("What is the capital of Italy? One word.", "rome"),
    ("What is the capital of Canada? One word.", "ottawa"),
    ("What is the capital of Australia? One word.", "canberra"),
    ("What is the capital of Germany? One word.", "berlin"),
    ("How many days are in a week? Answer with the number only.", "7"),
    ("How many legs does a spider have? Answer with the number only.", "8"),
    ("How many minutes are in an hour? Answer with the number only.", "60"),
    ("What colour do you get by mixing blue and yellow? One word.", "green"),
    ("What is the chemical symbol for gold? Answer with the symbol only.", "au"),
    ("What is the chemical symbol for sodium? Answer with the symbol only.", "na"),
    ("Which planet is known as the Red Planet? One word.", "mars"),
    ("What is the largest planet in the Solar System? One word.", "jupiter"),
    ("What is the freezing point of water in Celsius? Answer with the number only.", "0"),
    ("How many sides does a hexagon have? Answer with the number only.", "6"),
    ("What is the square root of 81? Answer with the number only.", "9"),
    ("What is 2 to the power of 10? Answer with the number only.", "1024"),
]


def arithmetic40():
    """40 seeded items (seed 50): 20 two-digit products, 20 three-number sums.
    Declared before measuring; chosen because the 24 easy items did not
    separate the tiers (both 22/24 on 2026-12-21)."""
    rng, items = random.Random(50), []
    for _ in range(20):
        a, b = rng.randint(12, 99), rng.randint(12, 99)
        items.append((f"What is {a} times {b}? Answer with the number only.", str(a * b)))
    for _ in range(20):
        a, b, c = rng.randint(100, 999), rng.randint(100, 999), rng.randint(100, 999)
        items.append((f"What is {a} plus {b} plus {c}? Answer with the number only.", str(a + b + c)))
    return items


DATASETS = {"facts24": QUESTIONS, "arithmetic40": arithmetic40()}
QUESTIONS = DATASETS[os.environ.get("GG_ADAPTIVE_DATASET", "facts24")]
FINGERPRINT = "Count from one to twenty in words, separated by commas."


def dataset_bytes():
    return json.dumps(QUESTIONS, indent=1).encode("utf-8")


def score(output, answer):
    words = output.lower().replace(".", " ").replace(",", " ").split()
    return answer in words


def measure(exe, run_dir, out_dir, tier, total_bytes):
    d = Daemon(run_dir, exe, daemon_env(f"m-{tier['id']}", total_bytes, gpu_layers()), f"measure-{tier['id']}")
    d.start(tier["path"], tier["id"], out_dir)
    load_ms = d.wait_loaded(tier["id"])
    if load_ms is None:
        return {"error": "tier did not load", "stop": d.stop()}
    trace = d.json("models", "select", "--task", "text_generation") or {}
    results = []
    for _ in range(2):
        for prompt, answer in QUESTIONS:
            r = infer(d, tier["id"], tier["template"], prompt, 16)
            results.append({"prompt": prompt, "ok": r["ok"], "ms": r["ms"], "correct": bool(r["ok"] and score(r["output"], answer)),
                            "output": r["output"], "error": r["error"],
                            "tokens": r["tokens"], "daemon_cpu_ms": r["daemon_cpu_ms"]})
    prints = [infer(d, tier["id"], tier["template"], FINGERPRINT, 48) for _ in range(3)]
    stop = d.stop()
    return summarise(tier, load_ms, trace, results, prints, stop, out_dir, d.started * 1000 + load_ms)


def private_after(samples, loaded_at_ms):
    """Private bytes at the first sample taken once the tier had loaded, however long the load took."""
    return next((s["private_bytes"] for s in samples if s["t_ms"] >= loaded_at_ms), None)


def summarise(tier, load_ms, trace, results, prints, stop, out_dir, loaded_at_ms):
    latencies = sorted(r["ms"] for r in results if r["ok"])
    first = results[: len(QUESTIONS)]
    samples = [json.loads(l) for l in (Path(out_dir) / f"memory-measure-{tier['id']}.jsonl").read_text().splitlines() if l.strip()]
    private = [s["private_bytes"] for s in samples]
    receipt = {
        "classification": "DEV-RUN adaptive tier measurement", "tier": tier,
        "model_sha256": tier["sha256"], "cold_load_ms": load_ms, "n_gpu_layers": gpu_layers(),
        "runtime_sha256": trace.get("runtime_sha256"), "environment_sha256": trace.get("environment_sha256"),
        "quality_correct": sum(r["correct"] for r in first), "quality_total": len(first),
        "quality_bps": round(10000 * sum(r["correct"] for r in first) / len(first)),
        "repeat_identical": [r["output"] for r in first] == [r["output"] for r in results[len(QUESTIONS):]],
        "requests_failed": sum(not r["ok"] for r in results),
        "p95_inference_ms": latencies[int(0.95 * (len(latencies) - 1))] if latencies else None,
        "median_inference_ms": statistics.median(latencies) if latencies else None,
        "fingerprint": prints[0]["output"], "fingerprint_stable": len({p["output"] for p in prints}) == 1,
        "private_bytes_peak": max(private) if private else None,
        "private_bytes_after_load": private_after(samples, loaded_at_ms),
        "job_limit_bytes": samples[-1]["job_limit_bytes"] if samples else None,
        "job_peak_bytes": samples[-1]["job_peak_bytes"] if samples else None,
        "stop": stop, "results": results,
    }
    path = Path(out_dir) / f"receipt-{tier['id']}.json"
    path.write_text(json.dumps(receipt, indent=1), encoding="utf-8")
    receipt["receipt_sha256"] = sha256_file(path)
    return receipt
