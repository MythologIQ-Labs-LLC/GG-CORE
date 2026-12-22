"""#336 capture comparison. Python 3.10+, standard library only.

Decodes probe captures (manifest.tsv plus raw .bin files) and compares two runs
position by position. A tensor's token axis is the highest axis whose extent
equals the chunk's token count. A tensor without one is keyed "final-chunk"
(last chunk) or "chunk<k>" (earlier chunks) and compared whole, never guessed.
Comparison streams one node name at a time and compares raw bytes first, so
large all-layer captures need memory for one node only.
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


def geometry(row):
    fmt = FORMATS[row["type"]]
    ne = [int(row[f"ne{i}"]) for i in range(4)]
    nb = [int(row[f"nb{i}"]) for i in range(4)]
    return fmt, struct.calcsize(fmt), ne, nb


def dense_bytes(row, data):
    """Logical tensor bytes in ggml order (ne0 fastest), honouring strides."""
    fmt, size, ne, nb = geometry(row)
    if nb == [size, size * ne[0], size * ne[0] * ne[1], size * ne[0] * ne[1] * ne[2]]:
        return data[:size * math.prod(ne)]
    out = bytearray()
    for i3 in range(ne[3]):
        for i2 in range(ne[2]):
            for i1 in range(ne[1]):
                base = i1 * nb[1] + i2 * nb[2] + i3 * nb[3]
                for i0 in range(ne[0]):
                    out += data[base + i0 * nb[0]:base + i0 * nb[0] + size]
    return bytes(out)


def token_axis(ne, ntok):
    axes = [i for i in range(4) if ne[i] == ntok]
    return axes[-1] if axes else None


def slices(row, data, final_chunk):
    """Yield (key, shape, raw bytes): key is the absolute position for tensors
    with a token axis, else "final-chunk" or "chunk<k>" for the whole tensor."""
    _, size, ne, _ = geometry(row)
    raw = dense_bytes(row, data)
    ntok, pos0 = int(row["ntok"]), int(row["pos0"])
    axis = token_axis(ne, ntok)
    if axis is None:
        yield ("final-chunk" if final_chunk else f"chunk{row['chunk']}"), ne, raw
        return
    inner = math.prod(ne[:axis]) * size
    outer = math.prod(ne[axis + 1:])
    rest = [n for i, n in enumerate(ne) if i != axis]
    for p in range(ntok):
        yield pos0 + p, rest, b"".join(raw[(o * ntok + p) * inner:(o * ntok + p + 1) * inner]
                                       for o in range(outer))


def index(run):
    """Ordered {disambiguated name: [manifest rows]} plus the last chunk number."""
    rows = [r for r in manifest(run) if r["file"] != "-" and r["type"] in FORMATS]
    groups, seen = {}, {}
    for r in rows:
        k = seen[(r["chunk"], r["name"])] = seen.get((r["chunk"], r["name"]), -1) + 1
        groups.setdefault(r["name"] if k == 0 else f"{r['name']}#{k}", []).append(r)
    return groups, max((int(r["chunk"]) for r in rows), default=-1)


def node(run, rows, last):
    """{key: (type, shape, raw bytes, sha256)} for one node across chunks."""
    out = {}
    for r in rows:
        data = (Path(run) / r["file"]).read_bytes()
        assert len(data) == int(r["nbytes"]), r["file"]
        for key, shape, raw in slices(r, data, int(r["chunk"]) == last):
            out[key] = (r["type"], shape, raw, hashlib.sha256(raw).hexdigest())
    return out


def values(typ, raw):
    fmt = FORMATS[typ]
    return list(struct.unpack(f"<{len(raw) // struct.calcsize(fmt)}{fmt}", raw))


def load(run):
    """{(name, key): (type, shape, values, digest)} plus node order (small runs only)."""
    groups, last = index(run)
    found = {}
    for name, rows in groups.items():
        for key, (t, s, raw, d) in node(run, rows, last).items():
            found[(name, key)] = (t, s, values(t, raw), d)
    return found, list(groups)


def diff(a, b):
    (ta, sa, ra, da), (tb, sb, rb, db) = a, b
    if (ta, sa) != (tb, sb):
        return dict(equal=False, reason="type or shape", left=[ta, sa], right=[tb, sb])
    if ra == rb:
        return dict(equal=True, digest=[da, db], type=ta, shape=sa, first_unequal=None,
                    max_abs=0.0, rms=0.0, values=None)
    va, vb = values(ta, ra), values(tb, rb)
    first = next(i for i, (x, y) in enumerate(zip(va, vb)) if x != y or (x != x) != (y != y))
    d = [abs(x - y) for x, y in zip(va, vb)]
    return dict(equal=False, digest=[da, db], type=ta, shape=sa, first_unequal=first,
                max_abs=max(d), rms=math.sqrt(sum(x * x for x in d) / len(d)),
                values=[va[first], vb[first]])


def order_key(p):
    return (isinstance(p, str), p if isinstance(p, int) else 0, str(p))


def compare(left, right):
    ga, la = index(left)
    gb, lb = index(right)
    report = []
    for name, rows in ga.items():
        if name not in gb:
            continue
        a, b = node(left, rows, la), node(right, gb[name], lb)
        for key in sorted(set(a) & set(b), key=order_key):
            report.append(dict(name=name, position=key, **diff(a[key], b[key])))
    return report


if __name__ == "__main__":
    json.dump(compare(sys.argv[1], sys.argv[2]), sys.stdout, indent=1)
