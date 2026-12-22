"""Routed-row counts per expert per microbatch, from captured ffn_moe_topk-<layer>.

Each prompt chunk is one microbatch (n_ubatch 512 > 37). For every layer and
(position, slot) the expert's row count in that microbatch decides the CPU
MUL_MAT_ID kernel: tiled when >= 8 rows (ggml_tiled_min_batch) unless
GGML_CPU_TILED_MM=0, else per-row vec_dot. Pass tiled=False for tiled-off runs.
"""
import collections, json, re, sys
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parent))
import capcmp

TILED_MIN_ROWS = 8


def routes(run):
    """{layer: {position: [expert ids]}} and {layer: {chunk: Counter(expert: rows)}}."""
    groups, last = capcmp.index(run)
    ids, counts = {}, {}
    for name, rows in groups.items():
        m = re.fullmatch(r"ffn_moe_topk-(\d+)", name)
        if not m:
            continue
        layer = int(m.group(1))
        per_pos = {k: capcmp.values(t, raw) for k, (t, _, raw, _) in capcmp.node(run, rows, last).items()}
        if not all(isinstance(k, int) for k in per_pos):
            continue  # the last layer is computed for the final position only: no token axis
        ids[layer] = per_pos
        counts[layer] = {int(r["chunk"]): collections.Counter(
            e for p in range(int(r["pos0"]), int(r["pos0"]) + int(r["ntok"])) for e in per_pos[p])
            for r in rows}
    return ids, counts


def kernels(run, tiled=True):
    """{layer: {position: [kernel per slot]}} with chunk of each position from the manifest."""
    ids, counts = routes(run)
    chunk_of = {}
    for r in capcmp.manifest(run):
        for p in range(int(r["pos0"]), int(r["pos0"]) + int(r["ntok"])):
            chunk_of[p] = int(r["chunk"])
    return {l: {p: ["tiled" if tiled and counts[l][chunk_of[p]][e] >= TILED_MIN_ROWS else "vec"
                    for e in es] for p, es in per.items()} for l, per in ids.items()}


if __name__ == "__main__":
    ids, counts = routes(sys.argv[1])
    json.dump({l: {c: dict(sorted(cnt.items())) for c, cnt in ch.items()} for l, ch in counts.items()},
              sys.stdout, indent=0)
