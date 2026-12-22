"""#336 offline diagnostic. Python 3.10+. No qualification verdict."""
import hashlib
import json
import math
from pathlib import Path
import subprocess
import sys

CELLS = ("cpu-one", "cpu-split", "hybrid-one", "hybrid-split")  # matrix-1 cells, unchanged
SCHEDULES = {"one": "37", "split": "13 12 12", "aligned": "12 12 13"}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(4 << 20), b""):
            h.update(block)
    return h.hexdigest()


def placement_of(counts, cell):
    """[device MUL_MAT, host-weight MUL_MAT_ID, other MUL_MAT_ID] per phase.
    Generation experts must read host weights. CPU cells use no device. In
    hybrid prefill op_offload may run experts on a device copy of the host
    weights (batch >= 32); that is recorded, not rejected."""
    require(min(counts) >= 0, "buffers")
    prefill, generation = counts[:3], counts[3:]
    hybrid = cell.startswith("hybrid")
    for device, host, other in (prefill, generation):
        require(device > 0 if hybrid else device == 0, "device placement")
        require(host + other > 0 and (hybrid or other == 0), "expert placement unknown")
    require(generation[1] > 0 and generation[2] == 0, "expert placement unknown")
    return dict(prefill=prefill, generation=generation)


def parse(data, cell):
    lines = [line.split() for line in data.splitlines()]
    prompt, schedule, *rows, buffers, end = lines
    require(prompt[0] == "prompt" and len(prompt) == 38, "prompt size")
    ids = list(map(int, prompt[1:]))
    require(min(ids) >= 0, "invalid prompt")
    require(schedule == ["schedule", *SCHEDULES[cell.split("-")[1]].split()], "wrong schedule")
    require(buffers[0] == "buffers" and len(buffers) == 7, "buffers")
    placement = placement_of(list(map(int, buffers[1:])), cell)
    require(1 <= len(rows) <= 96 and (end == ["end","eog"] or
            (end == ["end","length"] and len(rows) == 96)), "incomplete trace")
    steps = []
    for i, r in enumerate(rows):
        require(len(r) == 19 and r[:2] == ["step",str(i)], "bad row")
        top = [(int(r[j]), float(r[j+1]), float(r[j+2])) for j in range(4,19,3)]
        best = int(r[2]), float(r[3])
        require(best[0] >= 0 and math.isfinite(best[1]), "raw winner")
        require(len({x[0] for x in top}) == 5 and all(
            t >= 0 and math.isfinite(x) and math.isfinite(y) and x <= best[1]
            for t,x,y in top), "invalid scores")
        require(top == sorted(top, key=lambda x: (-x[2],x[0])), "rank order")
        steps.append(dict(raw_best=best, adjusted_top5=top, token=top[0][0],
                          margin=top[0][2]-top[1][2]))
    return dict(prompt=ids, steps=steps, finish=end[1], placement=placement)


def contrast(a, b):
    require(a["prompt"] == b["prompt"], "prompt IDs differ")
    first_score = None
    for i,(x,y) in enumerate(zip(a["steps"],b["steps"])):
        if x != y and first_score is None:
            first_score = i
        if x["token"] != y["token"]:
            return dict(first_score=first_score, first_token=i, left=x, right=y)
    require(len(a["steps"]) == len(b["steps"]) and a["finish"] == b["finish"],
            "inconsistent termination")
    return dict(first_score=first_score, first_token=None)


def summary(runs):
    repeat = {c:contrast(*runs[c]) for c in CELLS}
    stable = all(x["first_score"] is None for x in repeat.values())
    result = dict(repeats=repeat, repeatable_observed_scores=stable)
    if stable:
        result["pairs"] = {a+" vs "+b:contrast(runs[a][0],runs[b][0])
                           for a,b in ((CELLS[i],CELLS[j]) for i,j in
                                       [(0,1),(2,3),(0,2),(1,3)])}
    return result


def shards(first):
    manifest = Path(__file__).resolve().parents[2]/"packaging/qwen4-dev/qwen4.manifest.json"
    spec = json.loads(manifest.read_bytes())
    second, = spec["shards"]
    require(first.name == second["file"].replace("00002-of-", "00001-of-"), "first shard name")
    return {first: spec["sha256"], first.with_name(second["file"]): second["sha256"]}


def run(exe, first, out):
    out.mkdir(exist_ok=False)
    expected = shards(first)
    files = [exe, *sorted(exe.parent.glob("*.dll")), *expected]
    before = {str(p):digest(p) for p in files}
    require(all(before[str(p)] == h for p,h in expected.items()), "model digest mismatch")
    (out/"inputs.json").write_text(json.dumps(before,indent=2))
    runs = {c:[] for c in CELLS}
    for i,cell in enumerate(CELLS + CELLS[::-1]):
        print(i,cell,flush=True)
        base = out/f"{i}-{cell}"
        with base.with_suffix(".txt").open("xb") as stdout, base.with_suffix(".log").open("xb") as stderr:
            subprocess.run([str(exe),str(first),*cell.split("-")],check=True,
                           stdout=stdout,stderr=stderr,timeout=1800,cwd=exe.parent)
        runs[cell].append(parse(base.with_suffix(".txt").read_text(),cell))
    require(before == {str(p):digest(p) for p in files}, "input changed")
    (out/"summary.json").write_text(json.dumps(summary(runs),indent=2))
    manifest = "".join(f"{digest(p)}  {p.name}\n" for p in sorted(out.iterdir()))
    (out/"SHA256SUMS").write_text(manifest)


if __name__ == "__main__":
    run(*(Path(x).resolve() for x in sys.argv[1:]))
