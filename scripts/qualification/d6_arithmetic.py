"""Read-only arithmetic40 supplement to d6_recheck. Never changes the original rubric."""
import argparse
from hashlib import sha256
import json
import math
from pathlib import Path
import re
import statistics

from adaptive_native_measure import arithmetic40, score
from adaptive_native_report import parse


def require(condition):
    if not condition:
        raise ValueError("inconsistent arithmetic evidence")


def rescore(rows):
    questions = arithmetic40()
    require(len(rows) == 80)
    latency, original, exact, outputs = [], [], [], []
    for row, (prompt, answer) in zip(rows, questions * 2):
        text, ms = row["output"], row["ms"]
        require(row["ok"] is True and row["prompt"] == prompt and isinstance(text, str))
        require(type(ms) in (int, float) and math.isfinite(ms) and ms >= 0)
        correct = score(text, answer)
        require(row["correct"] is correct)
        original.append(correct)
        exact.append(text.strip() == answer)
        outputs.append(text)
        latency.append(ms)
    latency.sort()
    return dict(original=[sum(original[:40]), sum(original[40:])],
                exact=[sum(exact[:40]), sum(exact[40:])],
                repeat_identical=outputs[:40] == outputs[40:],
                median_ms=statistics.median(latency), legacy_p95_ms=latency[75],
                nearest_rank_ms={f"p{p}": latency[math.ceil(p * len(rows) / 100)-1] for p in (50, 95, 99)})


def tier_report(out, data, name, tier):
    raw = (out / f"receipt-{name}.json").read_bytes()
    digest = sha256(raw).hexdigest()
    receipt = parse(raw.decode("utf-8-sig"))
    result = rescore(receipt.pop("results"))
    expected = data["measurements"][name]
    require(dict(receipt, receipt_sha256=digest) == expected)
    require(receipt["tier"] == tier and tier["id"] == name)
    require(receipt["model_sha256"] == tier["sha256"] and re.fullmatch("[0-9a-f]{64}", tier["sha256"]))
    correct = result["original"][0]
    require(receipt["quality_total"] == 40 and receipt["quality_correct"] == correct)
    require(receipt["quality_bps"] == correct * 250 and receipt["requests_failed"] == 0)
    require(receipt["repeat_identical"] is result["repeat_identical"])
    require(receipt["median_inference_ms"] == result["median_ms"])
    require(receipt["p95_inference_ms"] == result["legacy_p95_ms"])
    require(receipt["stop"]["exit"] == 0)
    return dict(result, receipt_sha256=digest)


def review(out):
    raw = (out / "adaptive-native.json").read_bytes()
    data = parse(raw.decode("utf-8-sig"))
    require(data["dataset"] == "arithmetic40")
    low, high = data["tiers"]
    require(low["sha256"] != high["sha256"])
    a = tier_report(out, data, "low", low)
    b = tier_report(out, data, "high", high)
    gain = all(y > x for x, y in zip(a["exact"], b["exact"]))
    return dict(classification="DEV-RUN", adaptive_sha256=sha256(raw).hexdigest(),
                low=a, high=b, exact_gain_both_passes=gain)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    try:
        result = review(parser.parse_args().directory)
    except (OSError, ValueError, TypeError, KeyError, AttributeError, ArithmeticError, RecursionError):
        print('{"classification":"DEV-RUN","screen":"INVALID"}')
        return 2
    print(json.dumps(result, sort_keys=True))
    return 0 if result["exact_gain_both_passes"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
