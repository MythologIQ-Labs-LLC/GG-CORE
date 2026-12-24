"""#184 R3 policy comparison over separately timed stop CPU observations. DIAGNOSTIC only.

Usage: python -I stop_cpu_equivalence.py CELLS.json

CELLS.json maps a cell name to its ordered ABBA blocks. Each block is four entries in run
order A, B, B, A: ``{"label": "A"|"B", "observer": <stop_cpu_observer.py JSON>,
"hostLoadPct": <external host load percent or null>}``. Observer must include sendBeforeQpc and sendAfterQpc bracketing the write,
plus counterSamplesTicks (raw cumulative CPU readings from a separate process-counter
calibration). Legacy observations without those fields remain REVIEW. Rules:
- at least 5 complete ABBA blocks; every observation valid; no interpolation;
- external host load <= 10 % for every observation, and <= 5 percentage points between the
  two observations of a pair;
- the counter quantum is measured (the observers' ``counterQuantumTicks`` agree);
- equivalence: |median of paired A - B CPU| <= min(quantum, 15.625 ms).
Anything invalid, unmeasured or incomplete is REVIEW; invalid blocks are kept and counted.
A pass is diagnostic evidence only; it never qualifies D2 or proves OpenMP equivalence.
"""
import json
import statistics
import sys

MIN_BLOCKS = 5
MAX_LOAD_PCT = 10.0
MAX_PAIR_DELTA_PCT = 5.0
QUANTUM_CAP_TICKS = 156250  # 15.625 ms in 100 ns ticks


def natural(n):
    return type(n) is int and 0 <= n < 2**63


def aligned(obs):
    if not isinstance(obs, dict) or obs.get("valid") is not True:
        return False
    f = obs.get("qpcFrequency")
    if not natural(f) or f < 1000 or not natural(obs.get("cpuTicks")):
        return False
    if obs.get("classification") != "DIAGNOSTIC_FIXED_WINDOW" or obs.get("windowMs") != 300:
        return False
    a, b = obs.get("begin"), obs.get("end")
    for r in (a, b):
        if not isinstance(r, dict) or not all(natural(r.get(k)) for k in
                ("targetQpc", "beforeQpc", "afterQpc", "cpuTicks")):
            return False
        if r.get("targetAlive") is not True:
            return False
        if abs(r["beforeQpc"] - r["targetQpc"]) * 1000 > 2 * f:
            return False
        if not 0 <= (r["afterQpc"] - r["beforeQpc"]) * 1000 <= 2 * f:
            return False
    lo, hi = obs.get("sendBeforeQpc"), obs.get("sendAfterQpc")
    if not natural(lo) or not natural(hi) or lo < a["targetQpc"] or not 0 <= (hi - lo) * 1000 <= 2 * f:
        return False
    if max(abs(t - a["targetQpc"]) for t in (lo, hi)) * 1000 > 2 * f:
        return False
    return (b["targetQpc"] - a["targetQpc"] == round(f * 300 / 1000)
            and b["cpuTicks"] - a["cpuTicks"] == obs["cpuTicks"])


def block_problems(block):
    """Reasons a block cannot contribute; empty when it is complete and valid."""
    if [e.get("label") for e in block] != ["A", "B", "B", "A"]:
        return ["not an A,B,B,A block"]
    problems = []
    for i, entry in enumerate(block):
        obs = entry.get("observer") or {}
        if not aligned(obs):
            problems.append(f"observation {i} invalid")
        load = entry.get("hostLoadPct")
        if type(load) not in (int, float) or not 0 <= load <= MAX_LOAD_PCT:
            problems.append(f"observation {i} host load {load} outside 0-{MAX_LOAD_PCT}%")
    for x, y in ((0, 1), (2, 3)):
        a, b = block[x].get("hostLoadPct"), block[y].get("hostLoadPct")
        if isinstance(a, (int, float)) and isinstance(b, (int, float)) and abs(a - b) > MAX_PAIR_DELTA_PCT:
            problems.append(f"pair {x}-{y} host load differs by {abs(a - b):.1f} points")
    return problems


def quantum(blocks):
    seen = set()
    for block in blocks:
        for entry in block:
            obs = entry.get("observer")
            if not isinstance(obs, dict):
                return None
            raw = obs.get("counterSamplesTicks")
            if not isinstance(raw, list) or not all(natural(x) for x in raw):
                return None
            steps = [y - x for x, y in zip(raw, raw[1:]) if x != y]
            value = obs.get("counterQuantumTicks")
            if not natural(value) or len(steps) < 3 or min(steps) <= 0 or min(steps) != value:
                return None
            seen.add(value)
    if len(seen) != 1:
        return None
    value = seen.pop()
    return value if type(value) is int and value > 0 else None


def compare_cell(blocks):
    """Verdict for one cell: EQUIVALENT_DIAGNOSTIC, DIFFERENT_DIAGNOSTIC or REVIEW."""
    problems = {i: block_problems(b) for i, b in enumerate(blocks)}
    good = [b for i, b in enumerate(blocks) if not problems[i]]
    q = quantum(blocks)
    diffs = [b[x]["observer"]["cpuTicks"] - b[y]["observer"]["cpuTicks"]
             for b in good for x, y in ((0, 1), (3, 2))]
    out = {"blocks": len(blocks), "completeBlocks": len(good),
           "invalidBlocks": {i: p for i, p in problems.items() if p},
           "counterQuantumTicks": q, "pairedDiffTicks": diffs}
    reasons = []
    if any(problems.values()):
        reasons.append("invalid blocks retained")
    if len(good) < MIN_BLOCKS:
        reasons.append(f"{len(good)} complete blocks, {MIN_BLOCKS} required")
    if q is None:
        reasons.append("counter resolution unmeasured or inconsistent")
    if reasons:
        return dict(out, verdict="REVIEW", reasons=reasons)
    threshold = min(q, QUANTUM_CAP_TICKS)
    median = statistics.median(diffs)
    verdict = "EQUIVALENT_DIAGNOSTIC" if abs(median) <= threshold else "DIFFERENT_DIAGNOSTIC"
    return dict(out, verdict=verdict, reasons=[], medianPairedDiffTicks=median,
                thresholdTicks=threshold)


def load_cells(path):
    """CELLS.json as UTF-8; one leading byte-order mark (Windows PowerShell 5.1
    ``Set-Content -Encoding UTF8``) is tolerated, any other encoding is refused."""
    with open(path, encoding="utf-8-sig") as handle:
        return json.loads(handle.read())


def main():
    cells = load_cells(sys.argv[1])
    print(json.dumps({cell: compare_cell(blocks) for cell, blocks in cells.items()}, indent=1))


if __name__ == "__main__":
    main()
