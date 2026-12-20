"""Run the isolated #335 CPU comparison from a clean Git checkout."""
import argparse
import json
import os
from pathlib import Path
import subprocess

from glimmer_verify import verify

ROOT = Path(__file__).resolve().parents[2]
CORE = ROOT / "core-runtime"


def run(model, out):
    model = model.resolve(strict=True)
    if not model.is_file():
        raise ValueError("expected a local GGUF file")
    out = out.resolve()
    if out == ROOT or ROOT in out.parents:
        raise ValueError("choose an evidence directory outside the checkout")

    def git(*args):
        return subprocess.check_output(["git", *args], cwd=ROOT, text=True).strip()

    if git("status", "--porcelain"):
        raise ValueError("use a clean, isolated checkout")
    head = git("rev-parse", "HEAD")
    out.mkdir(exist_ok=False)
    (out / "source.txt").write_text(head + "\n", encoding="ascii")
    for mode in ("full", "reduced"):
        env = dict(os.environ, GG_CORE_GLIMMER_SWA=mode, GG_CORE_GLIMMER_MODEL=str(model),
                   CARGO_TARGET_DIR=str(out / mode), CARGO_NET_OFFLINE="true", CARGO_TERM_COLOR="never")
        for stage in ("policy", "native"):
            log = out / f"{mode}-{stage}.log"
            cmd = ["cargo", "test", "--locked", "--offline", "--no-default-features",
                   "--features", "gguf", "--lib", "glimmer_swa_" + stage, "--"]
            if stage == "native":
                cmd.append("--ignored")
            cmd.extend(["--test-threads=1", "--nocapture"])
            with log.open("xb") as stream:
                subprocess.run(cmd, cwd=CORE, env=env, stdout=stream, stderr=subprocess.STDOUT,
                               check=True)
            with log.open(encoding="utf-8-sig") as stream:
                if stage == "native":
                    verify(stream, mode == "reduced")
                else:
                    summaries = [line for line in stream if line.startswith("test result: ")]
                    if len(summaries) != 1 or not summaries[0].startswith(
                            "test result: ok. 1 passed; 0 failed; 0 ignored;"):
                        raise ValueError("policy test did not pass exactly once")
    if git("rev-parse", "HEAD") != head or git("status", "--porcelain"):
        raise ValueError("source changed during comparison")
    with (out / "result.json").open("x", encoding="utf-8") as result:
        json.dump(dict(source=head, classification="DEV-CPU", builds=["full", "reduced"],
                       matched_ids_per_build=112), result, indent=2)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model", type=Path)
    parser.add_argument("evidence", type=Path)
    args = parser.parse_args()
    try:
        run(args.model, args.evidence)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.error(str(error))
    print("Both CPU comparisons passed. Review native logs before GPU work.")
