"""#336 capture runner: verify model digests, run probe cells one process each, no retry."""
import json, subprocess, sys, time
from pathlib import Path
sys.path.insert(0, r"C:\dev\mythologiq\gg-core-336\research\336")
import compare

EXE = Path(r"D:\ggcore-gpu-dev\probe336-7a58dfae\bin\bin\probe336.exe")
FIRST = Path(r"C:\ggcore-models\qwen4\Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf")

def digests():
    return {p.name: compare.digest(p) for p in [EXE, *compare.shards(FIRST)]}

def main(out, cells):
    out = Path(out); out.mkdir()
    expected = {p.name: h for p, h in compare.shards(FIRST).items()}
    before = digests()
    assert all(before[k] == v for k, v in expected.items()), "model digest mismatch"
    log = []
    for label, *args in cells:
        t = time.monotonic(); print(label, flush=True)
        with (out / f"{label}.txt").open("xb") as so, (out / f"{label}.log").open("xb") as se:
            rc = subprocess.run([str(EXE), str(FIRST), *args], stdout=so, stderr=se, cwd=EXE.parent, timeout=3600).returncode
        log.append(dict(label=label, args=args, exit=rc, seconds=round(time.monotonic() - t, 1)))
        if rc != 0: break
    after = digests()
    (out / "runs.json").write_text(json.dumps(dict(before=before, after=after, unchanged=before == after, runs=log), indent=1))
    print("done", all(r["exit"] == 0 for r in log) and before == after, flush=True)

if __name__ == "__main__":
    main(sys.argv[1], [c.split(",") for c in sys.argv[2:]])
