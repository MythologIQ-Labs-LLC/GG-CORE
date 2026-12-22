"""Synthetic controls for capcmp.py, plus a decoder check of the probe's native selftest.

    python -B -m unittest test_capture
    PROBE336_SELFTEST=<dir written by "probe336 selftest DIR"> python -B -m unittest test_capture
"""
import os
from pathlib import Path
import struct
import tempfile
import unittest

import capcmp

HEADER = ("chunk\tpos0\tntok\tseq\tname\top\ttype\tne0\tne1\tne2\tne3"
          "\tnb0\tnb1\tnb2\tnb3\tnbytes\thost\tfile\n")
FMT = {"f32": "f", "f16": "e", "i32": "i"}


def write_run(root, entries):
    """entries: (chunk, pos0, ntok, name, type, ne, nb, values in memory order)."""
    root.mkdir()
    lines = [HEADER]
    for seq, (chunk, pos0, ntok, name, typ, ne, nb, vals) in enumerate(entries):
        data = struct.pack(f"<{len(vals)}{FMT[typ]}", *vals)
        file = f"c{chunk}_{seq}.bin"
        (root / file).write_bytes(data)
        lines.append("\t".join(map(str, [chunk, pos0, ntok, seq, name, "OP", typ, *ne, *nb,
                                          len(data), 1, file])) + "\n")
    (root / "manifest.tsv").write_text("".join(lines), newline="")


def dense(ne, size=4):
    return [size, size * ne[0], size * ne[0] * ne[1], size * ne[0] * ne[1] * ne[2]]


def rows(n_tok, first, feats=3):
    """[feats, n_tok] f32 with value = 100*position + feature."""
    return [100.0 * (first + t) + f for t in range(n_tok) for f in range(feats)]


class Controls(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())

    def run_pair(self, left, right):
        write_run(self.tmp / "a", left)
        write_run(self.tmp / "b", right)
        return capcmp.compare(self.tmp / "a", self.tmp / "b")

    def test_chunked_equal_values_align_by_position(self):
        one = [(0, 0, 5, "x-0", "f32", [3, 5, 1, 1], dense([3, 5, 1, 1]), rows(5, 0))]
        split = [(0, 0, 3, "x-0", "f32", [3, 3, 1, 1], dense([3, 3, 1, 1]), rows(3, 0)),
                 (1, 3, 2, "x-0", "f32", [3, 2, 1, 1], dense([3, 2, 1, 1]), rows(2, 3))]
        rep = self.run_pair(one, split)
        self.assertEqual([r["position"] for r in rep], [0, 1, 2, 3, 4])
        self.assertTrue(all(r["equal"] for r in rep))

    def test_first_unequal_element_and_metrics(self):
        base = rows(4, 0)
        bad = list(base)
        bad[2 * 3 + 1] += 0.5  # position 2, feature 1
        rep = self.run_pair(
            [(0, 0, 4, "y-1", "f32", [3, 4, 1, 1], dense([3, 4, 1, 1]), base)],
            [(0, 0, 4, "y-1", "f32", [3, 4, 1, 1], dense([3, 4, 1, 1]), bad)])
        diff = [r for r in rep if not r["equal"]]
        self.assertEqual([(r["position"], r["first_unequal"]) for r in diff], [(2, 1)])
        self.assertAlmostEqual(diff[0]["max_abs"], 0.5)
        self.assertAlmostEqual(diff[0]["rms"], (0.25 / 3) ** 0.5)

    def test_strided_view_token_axis_zero(self):
        # memory holds [feats=3, tok=4] densely; the view is ne=[4, 3] (token axis 0)
        mem = rows(4, 0)
        view = (0, 0, 4, "v-0", "f32", [4, 3, 1, 1], [12, 4, 48, 48], mem)
        rep = self.run_pair([view], [view])
        got = capcmp.load(self.tmp / "a")[0][("v-0", 2)][2]
        self.assertEqual(got, [200.0, 201.0, 202.0])
        self.assertTrue(all(r["equal"] for r in rep))

    def test_token_axis_two_f16_i32_and_repeated_names(self):
        ne = [2, 2, 3, 1]
        f16 = (0, 0, 3, "w-0", "f16", ne, dense(ne, 2), [float(i) for i in range(12)])
        ids = (0, 0, 3, "ids-0", "i32", [2, 3, 1, 1], dense([2, 3, 1, 1]), [5, 1, 4, 0, 3, 2])
        again = (0, 0, 3, "ids-0", "i32", [2, 3, 1, 1], dense([2, 3, 1, 1]), [5, 1, 4, 0, 3, 9])
        rep = self.run_pair([f16, ids, again], [f16, ids, ids[:3] + ("ids-0",) + ids[4:]])
        found = capcmp.load(self.tmp / "a")[0]
        self.assertEqual(found[("w-0", 1)][2], [4.0, 5.0, 6.0, 7.0])
        self.assertEqual(found[("ids-0#1", 2)][2], [3, 9])
        self.assertEqual([(r["name"], r["position"]) for r in rep if not r["equal"]], [("ids-0#1", 2)])

    def test_tensor_without_token_axis_is_keyed_by_chunk(self):
        state = [1.0, 2.0, 3.0, 4.0]
        one = [(0, 0, 5, "s-0", "f32", [4, 1, 1, 1], dense([4, 1, 1, 1]), state)]
        split = [(0, 0, 3, "s-0", "f32", [4, 1, 1, 1], dense([4, 1, 1, 1]), [0.0] * 4),
                 (1, 3, 2, "s-0", "f32", [4, 1, 1, 1], dense([4, 1, 1, 1]), state)]
        rep = self.run_pair(one, split)
        self.assertEqual([(r["position"], r["equal"]) for r in rep], [("final-chunk", True)])


class Routing(unittest.TestCase):
    def test_counts_and_kernel_threshold_per_microbatch(self):
        import routing
        tmp = Path(tempfile.mkdtemp()) / "r"
        # chunk 0: 9 tokens, slot0 always expert 3 (9 rows -> tiled), slot1 = token index
        c0 = [v for t in range(9) for v in (3, 100 + t)]
        # chunk 1: 2 tokens on expert 3 (2 rows -> vec)
        c1 = [3, 200, 3, 201]
        write_run(tmp, [(0, 0, 9, "ffn_moe_topk-0", "i32", [2, 9, 1, 1], dense([2, 9, 1, 1]), c0),
                        (1, 9, 2, "ffn_moe_topk-0", "i32", [2, 2, 1, 1], dense([2, 2, 1, 1]), c1)])
        _, counts = routing.routes(tmp)
        self.assertEqual((counts[0][0][3], counts[0][1][3], counts[0][0][104]), (9, 2, 1))
        k = routing.kernels(tmp)
        self.assertEqual((k[0][0], k[0][10]), (["tiled", "vec"], ["vec", "vec"]))
        self.assertEqual(routing.kernels(tmp, tiled=False)[0][0], ["vec", "vec"])


def check_selftest(run):
    """Values the native selftest must have produced (selftest.h)."""
    x = [[float((f * 7 + t * 3) % 5) + 0.5 * t + 0.01 * f for f in range(4)] for t in range(3)]
    found, _ = capcmp.load(run)
    f32 = lambda v: struct.unpack("<f", struct.pack("<f", v))[0]
    for t in range(3):
        y = [f32(f32(v) * 2.0) for v in x[t]]
        assert found[("y", t)][2] == y, ("y", t)
        assert found[("yt", t)][2] == y, ("yt", t)
        assert found[("z", t)][2] == [struct.unpack("<e", struct.pack("<e", v))[0] for v in y]
        assert found[("w", t)][2] == y, ("w", t)
        order = sorted(range(4), key=lambda f: -f32(x[t][f]))
        assert found[("ids", t)][2] == order, ("ids", t, found[("ids", t)][2])
    return True


@unittest.skipUnless(os.environ.get("PROBE336_SELFTEST"), "native selftest output not given")
class NativeSelftest(unittest.TestCase):
    def test_decoded_values(self):
        self.assertTrue(check_selftest(os.environ["PROBE336_SELFTEST"]))


if __name__ == "__main__":
    unittest.main()
