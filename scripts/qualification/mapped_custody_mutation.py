#!/usr/bin/env python3
"""Manual mapped-loader qualification; run in a disposable detached worktree.

Runs real crate tests, then two controlled source mutations, restoring the
original bytes in finally. No CI dispatch or shared mutant target cache.
"""

import os
from pathlib import Path
import subprocess
import sys
import tempfile

PREFIX = "models::loader::tests::"
SEAM = b"let file = super::integrity::open_nofollow_io(path.as_path())?;"
BYPASS = b"""let file = {
            let mut opts = std::fs::OpenOptions::new();
            opts.read(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.custom_flags(libc::O_NOFOLLOW);
            }
            opts.open(path.as_path())?
        };"""
ERASE_KIND = b"""let file = super::integrity::open_nofollow_io(path.as_path())
            .map_err(|error| LoadError::Io(std::io::Error::other(error.to_string())))?;"""
DIRECTORY = "mapped_directory_is_refused_by_custody"
FIFO = "mapped_fifo::public_mapping_refuses_fifo_without_blocking"
MISSING = "mapped_missing_file_preserves_io_kind"
REMOVED = "mapped_file_removed_after_validation_preserves_io_kind"


def git(*args, cwd=None):
    return subprocess.run(
        ["git", *args], cwd=cwd, capture_output=True, text=True, check=False
    )


def require(condition, detail):
    if not condition:
        raise RuntimeError(detail)


def replace_once(source, replacement):
    require(source.count(SEAM) == 1, "expected exactly one typed custody seam")
    return source.replace(SEAM, replacement, 1)


def check_result(name, code, output, failure_markers=(), forbidden=()):
    exact = PREFIX + name
    expected = "FAILED" if failure_markers else "ok"
    require(code == (101 if failure_markers else 0), f"{exact}: exit {code}")
    require(f"test {exact} ... {expected}" in output, f"{exact}: no exact result")
    require("running 1 test" in output, f"{exact}: expected one executed test")
    for marker in failure_markers:
        require(marker in output, f"{exact}: missing failure marker {marker!r}")
    for marker in forbidden:
        require(marker not in output, f"{exact}: unexpected marker {marker!r}")


def run_test(runtime, env, name, failure_markers=(), forbidden=()):
    exact = PREFIX + name
    result = subprocess.run(
        ["cargo", "test", "--locked", "--lib", exact, "--", "--exact", "--nocapture"],
        cwd=runtime, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        text=True, errors="replace", check=False,
    )
    print(result.stdout, flush=True)
    check_result(name, result.returncode, result.stdout, failure_markers, forbidden)


def qualify(root):
    runtime = root / "core-runtime"
    source = runtime / "src/models/loader.rs"
    original = source.read_bytes()
    # Normalize replacement bytes to the checkout's newline convention.
    newline = b"\r\n" if b"\r\n" in original else b"\n"
    bypass = replace_once(original, BYPASS.replace(b"\n", newline))
    erase_kind = replace_once(original, ERASE_KIND.replace(b"\n", newline))
    tests = ["mapped_regular_file_roundtrip", DIRECTORY, MISSING, REMOVED]
    if os.name == "posix":
        tests.append(FIFO)
    with tempfile.TemporaryDirectory(prefix="mapped-custody-target-") as target:
        env = dict(os.environ, CARGO_TARGET_DIR=target, CARGO_INCREMENTAL="0", CARGO_TERM_COLOR="never")
        env.pop("GG_CORE_TEST_MAPPED_FIFO_CHILD", None)
        try:
            for name in tests:
                run_test(runtime, env, name)
            source.write_bytes(bypass)
            run_test(runtime, env, DIRECTORY, ("directory custody diagnostic missing:",))
            if os.name == "posix":
                run_test(runtime, env, FIFO, ("MAPPED_OPEN_REACHED", "mapping FIFO blocked or child failed:"), ("MAPPED_NONREGULAR_REFUSED",))
            source.write_bytes(erase_kind)
            for name in (MISSING, REMOVED):
                run_test(runtime, env, name, ("left: Other", "right: NotFound"))
        finally:
            source.write_bytes(original)
        require(source.read_bytes() == original, "source restoration failed")
        for name in tests:
            run_test(runtime, env, name)


def main():
    result = git("rev-parse", "--show-toplevel")
    require(result.returncode == 0, "run from a GG-CORE worktree")
    root = Path(result.stdout.strip())
    require(git("symbolic-ref", "--quiet", "HEAD", cwd=root).returncode == 1,
            "refusing to mutate an attached branch; use a disposable detached worktree")
    status = git("status", "--porcelain", "--untracked-files=all", cwd=root)
    require(status.returncode == 0 and not status.stdout, "worktree must be clean")
    require(os.name in ("posix", "nt"), "unsupported qualification platform")
    qualify(root)
    status = git("status", "--porcelain", "--untracked-files=all", cwd=root)
    require(status.returncode == 0 and not status.stdout, "worktree changed during qualification")
    print("PASS: baseline, controlled mutants, restored tests; worktree clean")


if __name__ == "__main__":
    try:
        main()
    except (OSError, RuntimeError) as error:
        print(f"FAIL: {error}", file=sys.stderr)
        sys.exit(1)
