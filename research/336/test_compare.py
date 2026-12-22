import unittest
from compare import CELLS, SCHEDULES, parse, summary, shards
from pathlib import Path


def fixture(c, flip=False):
    top = [2,1,3,4,5] if flip else [1,2,3,4,5]
    scores = " ".join(f"{t} {9-i} {9-i}" for i,t in enumerate(top))
    schedule = SCHEDULES[c.split("-")[1]]
    return (f"prompt{' 8'*37}\nschedule {schedule}\nstep 0 {top[0]} 9 {scores}\n"
            f"buffers {int(c.startswith('hybrid'))} 7 0 {int(c.startswith('hybrid'))} 7 0\nend eog\n")


class Controls(unittest.TestCase):
    def test_matrix(self):
        r = {c:[parse(fixture(c,c=="hybrid-split"),c) for _ in range(2)] for c in CELLS}
        self.assertEqual([None,0,None,0],[p["first_token"] for p in summary(r)["pairs"].values()])
        r["cpu-one"][1] = parse(fixture("cpu-one",True),"cpu-one")
        self.assertNotIn("pairs",summary(r))

    def test_invalid(self):
        c = "hybrid-one"
        for old,new in [("buffers 1","buffers 0"),("7 0\n","0 7\n"),("1 7 0 1","1 0 0 1"),
                        ("0 1 7 0","0 0 7 0 1 7 0"),("step 0","step 1"),
                        ("9 9","9 nan"),("schedule 37","schedule 13 12 12"),
                        ("end eog","end length"),("prompt 8","prompt")]:
            with self.subTest(old=old), self.assertRaises(ValueError):
                parse(fixture(c).replace(old,new),c)

    def test_aligned_schedule(self):
        # aligned is accepted only with its own schedule line; matrix cells are unchanged
        self.assertEqual(CELLS, ("cpu-one", "cpu-split", "hybrid-one", "hybrid-split"))
        self.assertEqual(parse(fixture("cpu-aligned"), "cpu-aligned")["steps"][0]["token"], 1)
        for wrong in ("13 12 12", "37"):
            with self.subTest(wrong=wrong), self.assertRaises(ValueError):
                parse(fixture("cpu-aligned").replace("12 12 13", wrong), "cpu-aligned")
        with self.assertRaises(ValueError):
            parse(fixture("cpu-split").replace("13 12 12", "12 12 13"), "cpu-split")

    def test_prefill_offload(self):
        # hybrid prefill experts may run on a device copy; generation may not
        hybrid = fixture("hybrid-one").replace("buffers 1 7 0", "buffers 1 0 7")
        self.assertEqual(parse(hybrid,"hybrid-one")["placement"]["prefill"],[1,0,7])
        cpu = fixture("cpu-one").replace("buffers 0 7 0", "buffers 0 0 7")
        with self.assertRaises(ValueError):
            parse(cpu,"cpu-one")

    def test_mixed_prompt(self):
        r = {c:[parse(fixture(c),c) for _ in range(2)] for c in CELLS}
        for x in r["cpu-one"]:
            x["prompt"][0]=9
        with self.assertRaises(ValueError):
            summary(r)

    def test_shards(self):
        self.assertEqual(len(shards(Path("Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf"))),2)
        with self.assertRaises(ValueError):
            shards(Path("q-00002-of-00003.gguf"))
