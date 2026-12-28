"""Fixtures for the offline packaging tests (stdlib only, no network).

Fake release directories stand in for a built GG-CORE: on Linux the fake
``gg-core-cli`` is a POSIX shell script that answers ``version --json``
(and the offline journal archive command); on Windows the fake
``gg-core-cli.exe`` is opaque bytes that is never executed, so the
PowerShell tests pass ``-VersionJson`` and ``-NoExecCheck``.
"""

import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
from pathlib import Path, PureWindowsPath

HERE = Path(__file__).resolve().parent
BASH = shutil.which("bash")
POWERSHELL = shutil.which("powershell") or shutil.which("pwsh")
IS_LINUX = sys.platform.startswith("linux")
IS_WINDOWS = os.name == "nt"
MANIFEST = "gg-core-package.json"
SUMS = "SHA256SUMS"
SCHEMA = "gg-core-offline-package/v1"
COMMIT = "0123456789abcdef0123456789abcdef01234567"
MANIFEST_KEYS = {
    "schema", "name", "version", "commit", "target", "features", "label",
    "authenticode", "source_date_epoch", "files",
}


def host_target():
    machine = platform.machine().lower()
    arch = {"amd64": "x86_64", "arm64": "aarch64"}.get(machine, machine)
    if IS_WINDOWS:
        return f"windows-{arch}"
    return f"{'macos' if sys.platform == 'darwin' else 'linux'}-{arch}"


def gnu_tar_available():
    try:
        out = subprocess.run(["tar", "--version"], capture_output=True, text=True)
    except OSError:
        return False
    return "GNU tar" in out.stdout


def version_doc(version, features=("gguf",), commit=COMMIT):
    """Single-line JSON in the exact layout `gg-core-cli version --json` prints."""
    feats = ",".join(f'"{f}"' for f in features)
    return (
        f'{{"name":"GG-CORE","version":"{version}","commit":"{commit}",'
        f'"build_date":"2026-12-03","rust_version":"1.97.0","features":[{feats}],'
        f'"protocol_version":"V1","target":"{host_target()}"}}'
    )


FAKE_CLI = """#!/bin/sh
if [ "$1" = version ] && [ "$2" = --json ]; then
  printf '%s\\n' '{doc}'
  exit 0
fi
if [ "$1" = models ] && [ "$2" = switch-journal-archive ] && [ "$3" = --confirm ]; then
  echo "archived: none (no switch journal)"
  exit 0
fi
echo "fake gg-core-cli: $*" >&2
exit 2
"""


def make_release(root, version, features=("gguf",), commit=COMMIT):
    """A fake release dir plus a version JSON file; returns (dir, json)."""
    rel = Path(root) / f"release-{version}-{'-'.join(features) or 'none'}"
    rel.mkdir(parents=True)
    doc = version_doc(version, features, commit)
    if IS_WINDOWS:
        (rel / "gg-core-cli.exe").write_bytes(b"MZ fake gg-core-cli " + version.encode())
    else:
        cli = rel / "gg-core-cli"
        cli.write_text(FAKE_CLI.replace("{doc}", doc), encoding="utf-8", newline="\n")
        cli.chmod(0o755)
    (rel / "gg_core.h").write_text("/* fake header */\n", encoding="utf-8", newline="\n")
    vjson = rel.parent / f"version-{rel.name}.json"
    vjson.write_text(doc + "\n", encoding="utf-8", newline="\n")
    return rel, vjson


def package_dir(out, version):
    return Path(out) / f"gg-core-v{version}-{host_target()}-offline"


def run(cmd, *, env=None):
    return subprocess.run([str(c) for c in cmd], capture_output=True, text=True, env=env)


def powershell_child_env(executable, parent):
    """Legacy Windows PowerShell must rebuild its own PSModulePath.

    In particular, PS7 -> Python -> Windows PowerShell can otherwise inherit
    Core-only modules that shadow the Windows PowerShell built-in cmdlets.
    Remove only this variable in the child; do not mutate the parent or switch
    the tested shell. A modern pwsh subprocess keeps the normal environment.
    """
    if PureWindowsPath(str(executable)).name.casefold() in {"powershell", "powershell.exe"}:
        return {key: value for key, value in parent.items() if key.casefold() != "psmodulepath"}
    return None


def powershell_preflight():
    command = ("$ErrorActionPreference='Stop'; "
               "Get-Command Get-FileHash -CommandType Cmdlet -ErrorAction Stop | Out-Null; "
               "Write-Output ('PowerShell ' + $PSVersionTable.PSVersion.ToString())")
    return run([POWERSHELL, "-NoProfile", "-NonInteractive", "-Command", command],
               env=powershell_child_env(POWERSHELL, os.environ))


def run_bash(script, *args):
    return run([BASH, HERE / script, *args])


def run_ps(script, *args):
    return run([POWERSHELL, "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", HERE / script, *args],
               env=powershell_child_env(POWERSHELL, os.environ))


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def rewrite_sums(pkg):
    """Recompute SHA256SUMS so only the manifest/sums cross-check can fail."""
    pkg = Path(pkg)
    files = sorted(
        p.relative_to(pkg).as_posix() for p in pkg.rglob("*") if p.is_file() and p.name != SUMS
    )
    lines = "".join(f"{sha256(pkg / f)}  {f}\n" for f in files)
    (pkg / SUMS).write_text(lines, encoding="utf-8", newline="\n")


def assert_manifest_contract(test, pkg, version, label="dev"):
    """Schema, ordering and digest checks shared by bash and PowerShell."""
    pkg = Path(pkg)
    raw = (pkg / MANIFEST).read_bytes()
    test.assertNotIn(b"\r", raw)
    doc = json.loads(raw)
    test.assertEqual(set(doc), MANIFEST_KEYS)
    test.assertEqual((doc["schema"], doc["name"], doc["version"]), (SCHEMA, "GG-CORE", version))
    test.assertEqual((doc["commit"], doc["target"], doc["label"]), (COMMIT, host_target(), label))
    paths = [f["path"] for f in doc["files"]]
    test.assertEqual(paths, sorted(paths))
    if "gguf" in doc["features"]:
        test.assertIn("NOTICE", paths)
        notice = (pkg / "NOTICE").read_bytes()
        test.assertEqual(notice, (HERE.parents[1] / "NOTICE").read_bytes())
        lock = (HERE.parents[1] / "core-runtime" / "Cargo.lock").read_bytes()
        pin = b"8057364c9055b371cd81a5a37d4b3c1cf5e7df7b"
        test.assertIn(b"llama-cpp-rs?rev=" + pin + b"#" + pin, lock)
        test.assertIn(pin, notice)
        test.assertIn(b"1579b02545274244eb159d204218d8dfab37baf0", notice)
    test.assertNotIn(MANIFEST, paths)
    test.assertNotIn(SUMS, paths)
    for entry in doc["files"]:
        test.assertEqual(entry["sha256"], sha256(pkg / entry["path"]), entry["path"])
        test.assertEqual(entry["size"], (pkg / entry["path"]).stat().st_size, entry["path"])
    sums = (pkg / SUMS).read_text(encoding="utf-8").splitlines()
    listed = [line[66:] for line in sums]
    test.assertEqual(listed, sorted(paths + [MANIFEST]))
    on_disk = sorted(p.relative_to(pkg).as_posix() for p in pkg.rglob("*") if p.is_file())
    test.assertEqual(on_disk, sorted(listed + [SUMS]))
    return doc
