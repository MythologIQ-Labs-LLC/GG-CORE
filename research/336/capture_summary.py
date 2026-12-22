"""Compare two capture runs and print per-node divergence in graph order.

    python -B capture_summary.py LEFT RIGHT OUT.json
"""
import json, sys
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parent))
import capcmp


def summary(left, right, out):
    rep = capcmp.compare(left, right)
    Path(out).write_text(json.dumps(rep, indent=0))
    bad = [r for r in rep if not r["equal"]]
    print(f"{left} vs {right}: {len(rep)} slices, {len(bad)} unequal")
    return rep


def per_node(rep):
    names = list(dict.fromkeys(r["name"] for r in rep))
    for n in names:
        rows = [r for r in rep if r["name"] == n]
        diff = [r for r in rows if not r["equal"]]
        pos = [r["position"] for r in diff]
        worst = max((r["max_abs"] for r in diff if "max_abs" in r), default=0)
        yield n, len(rows), pos, worst


if __name__ == "__main__":
    for n, total, pos, worst in per_node(summary(*sys.argv[1:4])):
        print(f"{n:30s} slices={total:3d} unequal={len(pos):3d} positions={pos[:12]} max_abs={worst:.3g}")
