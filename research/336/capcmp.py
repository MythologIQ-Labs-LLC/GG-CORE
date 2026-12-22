"""#336 capture comparison. Python 3.10+, standard library only.

Decodes probe captures (manifest.tsv plus raw .bin files) and compares two runs
position by position. A tensor's token axis is the highest axis whose extent
equals the chunk's token count. A final-chunk tensor without such an axis that
holds exactly one row (output rows only, e.g. after get_rows) is taken as the
final position. Anything else is reported as unaligned, never guessed.
"""
import csv
import hashlib
import json
import math
from pathlib import Path
import struct
import sys

FORMATS = {"f32": "f", "f16": "e", "i32": "i"}


def manifest(run):
    with (Path(run) / "manifest.tsv").open(newline="") as f:
        return list(csv.DictReader(f, delimiter="\t"))


def elements(row, data):
    """Return (logical shape, values) in ggml order: ne0 fastest. Honours strides."""
    fmt = FORMATS[row["type"]]
    ne = [int(row[f"ne{i}"]) for i in range(4)]
    nb = [int(row[f"nb{i}"]) for i in range(4)]
    size = struct.calcsize(fmt)
    dense = [size, size * ne[0], size * ne[0] * ne[1], size * ne[0] * ne[1] * ne[2]]
    if nb == dense:
        return ne, list(struct.unpack_from(f"<{math.prod(ne)}{fmt}", data, 0))
    out = []
    for i3 in range(ne[3]):
        for i2 in range(ne[2]):
            for i1 in range(ne[1]):
                base = i1 * nb[1] + i2 * nb[2] + i3 * nb[3]
                out.extend(struct.unpack_from("<" + fmt, data, base + i0 * nb[0])[0] for i0 in range(ne[0]))
    return ne, out


def token_axis(ne, ntok):
    axes = [i for i in range(4) if ne[i] == ntok]
    return axes[-1] if axes else None


def slices(row, data, final_chunk):
    """Yield (key, shape, values). key is the absolute position for tensors with a
    token axis, or "final-chunk" for a whole tensor of the last chunk without one
    (output rows after get_rows, or per-chunk state). Other chunks' tensors
    without a token axis are reported as "chunk<k>"."""
    ne, vals = elements(row, data)
    ntok, pos0 = int(row["ntok"]), int(row["pos0"])
    axis = token_axis(ne, ntok)
    if axis is None:
        yield ("final-chunk" if final_chunk else f"chunk{row['chunk']}"), ne, vals
        return
    stride = math.prod(ne[:axis])
    rest = [n for i, n in enumerate(ne) if i != axis]
    outer = math.prod(ne[axis + 1:])
    for p in range(ntok):
        picked = []
        for o in range(outer):
            base = (o * ntok + p) * stride
            picked.extend(vals[base:base + stride])
        yield pos0 + p, rest, picked


def load(run):
    """{(name, position): (type, shape, values, digest)} plus the node order."""
    rows = [r for r in manifest(run) if r["file"] != "-" and r["type"] in FORMATS]
    last = max(int(r["chunk"]) for r in rows) if rows else -1
    found, order, seen = {}, [], {}
    for r in rows:
        data = (Path(run) / r["file"]).read_bytes()
        assert len(data) == int(r["nbytes"]), r["file"]
        k = seen[(r["chunk"], r["name"])] = seen.get((r["chunk"], r["name"]), -1) + 1
        name = r["name"] if k == 0 else f"{r['name']}#{k}"  # repeated graph names
        if name not in order:
            order.append(name)
        for pos, shape, vals in slices(r, data, int(r["chunk"]) == last):
            raw = struct.pack(f"<{len(vals)}{FORMATS[r['type']]}", *vals)
            found[(name, pos)] = (r["type"], shape, vals, hashlib.sha256(raw).hexdigest())
    return found, order


def diff(a, b):
    (ta, sa, va, da), (tb, sb, vb, db) = a, b
    if (ta, sa) != (tb, sb):
        return dict(equal=False, reason="type or shape", left=[ta, sa], right=[tb, sb])
    first = next((i for i, (x, y) in enumerate(zip(va, vb)) if x != y or (x != x) != (y != y)), None)
    d = [abs(x - y) for x, y in zip(va, vb)]
    return dict(equal=first is None, digest=[da, db], type=ta, shape=sa, first_unequal=first,
                max_abs=max(d) if d else 0.0, rms=math.sqrt(sum(x * x for x in d) / len(d)) if d else 0.0,
                values=None if first is None else [va[first], vb[first]])


def compare(left, right):
    a, order = load(left)
    b, _ = load(right)
    report = []
    for name in order:
        for pos in sorted((p for n, p in a if n == name), key=lambda p: (isinstance(p, str), p if isinstance(p, int) else 0, str(p))):
            if (name, pos) in b:
                report.append(dict(name=name, position=pos, **diff(a[(name, pos)], b[(name, pos)])))
    return report


if __name__ == "__main__":
    rep = compare(sys.argv[1], sys.argv[2])
    json.dump(rep, sys.stdout, indent=1)
