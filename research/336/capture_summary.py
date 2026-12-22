"""Summarise capcmp reports: repeat equality and the earliest divergence across schedules."""
import json, sys
sys.path.insert(0, r"C:\dev\mythologiq\gg-core-336\research\336")
import capcmp

def summary(left, right, out):
    rep = capcmp.compare(left, right)
    json.dump(rep, open(out, "w"), indent=0)
    bad = [r for r in rep if not r["equal"]]
    print(f"{left} vs {right}: {len(rep)} slices, {len(bad)} unequal")
    return rep, bad

if __name__ == "__main__":
    mode, prefix = sys.argv[1], sys.argv[2]
    for a, b in ((f"{prefix}-one-a", f"{prefix}-one-b"), (f"{prefix}-split-a", f"{prefix}-split-b")):
        summary(a, b, f"{a}_vs_b.json")
    rep, bad = summary(f"{prefix}-one-a", f"{prefix}-split-a", f"{prefix}-one_vs_split.json")
    names = []
    for r in rep:
        if r["name"] not in names: names.append(r["name"])
    for n in names:
        rows = [r for r in rep if r["name"] == n]
        diff = [r for r in rows if not r["equal"]]
        pos = [r["position"] for r in diff]
        worst = max((r["max_abs"] for r in diff), default=0)
        print(f"{n:28s} slices={len(rows):3d} unequal={len(diff):3d} first_pos={pos[0] if pos else '-'} max_abs={worst:.3g}")
        if mode == "first" and diff: break
