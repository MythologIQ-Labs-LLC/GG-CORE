"""#184 R3 policy comparison over separately timed stop CPU observations. DIAGNOSTIC only.

Usage: python -I stop_cpu_equivalence.py CELLS.json

CELLS.json maps a cell name to its ordered ABBA blocks. Each block is four entries in run
order A, B, B, A: ``{"label": "A"|"B", "observer": <stop_cpu_observer.py JSON>,
"hostLoadPct": <external host load percent or null>}``. Rules (R3, never relaxed here):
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


def block_problems(block):
    """Reasons a block cannot contribute; empty when it is complete and valid."""
    if [e.get("label") for e in block] != ["A", "B", "B", "A"]:
        return ["not an A,B,B,A block"]
    problems = []
    for i, entry in enumerate(block):
        obs = entry.get("observer") or {}
        if obs.get("valid") is not True or type(obs.get("cpuTicks")) is not int:
            problems.append(f"observation {i} invalid")
        load = entry.get("hostLoadPct")
        if not isinstance(load, (int, float)) or not 0 <= load <= MAX_LOAD_PCT:
            problems.append(f"observation {i} host load {load} outside 0-{MAX_LOAD_PCT}%")
    for x, y in ((0, 1), (2, 3)):
        a, b = block[x].get("hostLoadPct"), block[y].get("hostLoadPct")
        if isinstance(a, (int, float)) and isinstance(b, (int, float)) and abs(a - b) > MAX_PAIR_DELTA_PCT:
            problems.append(f"pair {x}-{y} host load differs by {abs(a - b):.1f} points")
    return problems


def quantum(blocks):
    seen = {(e.get("observer") or {}).get("counterQuantumTicks") for b in blocks for e in b}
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


def main():
    cells = json.loads(open(sys.argv[1], encoding="utf-8").read())
    print(json.dumps({cell: compare_cell(blocks) for cell, blocks in cells.items()}, indent=1))


if __name__ == "__main__":
    main()
