"""#336 capture runner: verify inputs, run probe cells one fresh process each, no retry.

    python -B capture_runner.py --exe PROBE.exe [--env NAME=VALUE ...] OUT LABEL,ARGS... ...

The executable is required (no default path). --env applies only to the child
processes started here; the caller's environment is not changed. Inputs (probe,
its DLLs and both model shards) are hashed before and after; shard digests must
match the qwen4 dev manifest.
"""
import argparse, json, os, subprocess, sys, time
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parent))
import compare

FIRST = Path(r"C:\ggcore-models\qwen4\Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf")


def digests(exe):
    files = [exe, *sorted(exe.parent.glob("*.dll")), *compare.shards(FIRST)]
    return {p.name: compare.digest(p) for p in files}


def main(exe, env, out, cells):
    out.mkdir()
    expected = {p.name: h for p, h in compare.shards(FIRST).items()}
    before = digests(exe)
    compare.require(all(before[k] == v for k, v in expected.items()), "model digest mismatch")
    child = {**os.environ, **env}
    log = []
    for label, *args in cells:
        t = time.monotonic(); print(label, flush=True)
        with (out / f"{label}.txt").open("xb") as so, (out / f"{label}.log").open("xb") as se:
            rc = subprocess.run([str(exe), str(FIRST), *args], stdout=so, stderr=se,
                                cwd=exe.parent, env=child, timeout=3600).returncode
        log.append(dict(label=label, args=args, exit=rc, seconds=round(time.monotonic() - t, 1)))
        if rc != 0: break
    after = digests(exe)
    (out / "runs.json").write_text(json.dumps(dict(exe=str(exe), process_env=env, before=before,
        after=after, unchanged=before == after, runs=log), indent=1))
    print("done", all(r["exit"] == 0 for r in log) and before == after, flush=True)


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--exe", required=True, type=Path)
    ap.add_argument("--env", action="append", default=[])
    ap.add_argument("out", type=Path)
    ap.add_argument("cells", nargs="+")
    a = ap.parse_args()
    main(a.exe.resolve(), dict(e.split("=", 1) for e in a.env), a.out, [c.split(",") for c in a.cells])
