"""Offline #289 ZIP preflight. Supply a trusted SHA256 independently of the ZIP.

Run: python verify_qwen4_zip.py PACKAGE.zip EXPECTED_SHA256 [--unpacked FRESH_ROOT] [--checkout BUILD_TREE]
Does not extract or execute files. Keep the Windows Authenticode and native gates.
"""
import argparse
import hashlib
import json
import re
import stat
import subprocess
import zipfile
from pathlib import Path

RECEIPT = "evidence-functional-8k.json"
MODEL = "bin/models/qwen4/Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf.manifest.json"
DOCUMENTS = {"LICENSE", "NOTICE"}
FILES = DOCUMENTS | {MODEL, RECEIPT, "PROVENANCE.json", "README.md", "bin/gg-core-cli.exe",
         "bin/cudart64_12.dll", "bin/cublas64_12.dll", "bin/cublasLt64_12.dll",
         "scripts/GgCoreChat.ps1", "scripts/GgCoreDev.psm1", "scripts/Install-Qwen4Model.ps1",
         "scripts/Start-GgCore.ps1", "scripts/Test-Package.ps1", "scripts/gg.ps1"}
STEPS = "serve generate reasoning repeat multi_turn long_prompt stream cancel refused_recovery status unload restart".split()


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def digest(stream, limit):
    h = hashlib.sha256()
    for chunk in iter(lambda: stream.read(1024 * 1024), b""):
        limit -= len(chunk)
        require(limit >= 0, "size limit")
        h.update(chunk)
    return h.hexdigest()


def unique(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, "duplicate JSON key")
        result[key] = value
    return result


def check_conversation(receipt):
    """Check v2 context coverage, greedy repeat and favourite-colour recall."""
    # The capped journey needs >=16K tokens, so only uncapped prompts qualify at 8K.
    long = receipt.get("long_prompt")
    require(isinstance(long, dict) and long.get("text_capped") is False, "missing uncapped 8K run")
    prompt, count, used = (long.get(k) for k in ("prompt_tokens", "completion_tokens", "context_tokens_used"))
    require(all(type(n) is int for n in (prompt, count, used))
            and prompt * 5 >= 8192 * 3 and 0 < count <= 64 and prompt + count == used <= 8192
            and long.get("finish_reason") in ("stop", "length"), "invalid 8K prompt coverage")
    greedy = receipt.get("greedy")
    outputs = greedy.get("outputs") if isinstance(greedy, dict) else None
    require(isinstance(outputs, list) and len(outputs) == 2 and isinstance(outputs[0], str)
            and outputs[0].strip() and outputs[0] == outputs[1], "unconfirmed greedy repeat")
    turn = receipt.get("multi_turn")
    require(isinstance(turn, dict) and isinstance(turn.get("output"), str)
            and "teal" in turn["output"].lower() and type(turn.get("completion_tokens")) is int
            and 0 < turn["completion_tokens"] <= 64 and turn.get("finish_reason") in ("stop", "length"),
            "unconfirmed multi-turn recovery of favourite colour")


def check_stream_and_idle(receipt):
    """Mirror the signed journey's stream and post-recovery status observations."""
    stream = receipt.get("stream")
    require(isinstance(stream, dict) and type(stream.get("exit")) is int and stream["exit"] == 0
            and type(stream.get("bytes")) is int and stream["bytes"] > 0,
            "missing or unsuccessful stream")
    status = receipt.get("status")
    resources = status.get("resources") if isinstance(status, dict) else None
    require(isinstance(resources, dict), "missing daemon resource counters")
    used = resources.get("admission_slots_used")
    limit = resources.get("admission_slots_limit")
    env = receipt.get("daemon_env")
    require(type(used) is int and used == 0 and type(limit) is int and limit > 0
            and isinstance(env, dict) and str(limit) == env.get("GG_CORE_MAX_CONCURRENT"),
            "admission slots busy or inconsistent after recovery")


def check_recovery(receipt):
    require("shutdown_error" not in receipt and "runner_error" not in receipt,
            "development run recorded an error")
    # These are the next ordinary requests, not the cancelled or refused request.
    for key in ("after_cancel", "after_refusal", "after_restart"):
        reply = receipt.get(key)
        require(isinstance(reply, dict) and type(reply.get("completion_tokens")) is int
                and 0 < reply["completion_tokens"] <= 16 and reply.get("finish_reason") in ("stop", "length"),
                f"missing or incomplete recovery inference: {key}")
    stops = receipt.get("shutdowns")
    require(isinstance(stops, list) and len(stops) == 2 and all(
        isinstance(s, dict) and s.get("forced_kill") is False
        and type(s.get("exit")) is int and s["exit"] == 0 for s in stops),
        "two clean shutdowns required")
    require(type(receipt.get("unload_exit")) is int and receipt["unload_exit"] == 0
            and receipt.get("listed_after_unload") == [], "unload not confirmed")
    gpu = receipt.get("daemon_gpu_mib")
    require(isinstance(gpu, dict) and {"loaded", "after_unload"} <= gpu.keys(),
            "missing GPU observations")
    loaded, held = gpu["loaded"], gpu["after_unload"]
    require(all(x is None or (type(x) is int and x >= 0) for x in (loaded, held)),
            "invalid daemon memory")
    if held is not None:
        require(loaded is not None and loaded > 512, "blind daemon counter")
        source = "daemon"
    else:
        source = "device"
        memory = receipt.get("memory", {})
        before = memory.get("before_serve", {}).get("gpu_used_mib")
        require(type(before) is int and before >= 0, "missing device baseline")
        held = receipt.get("gpu_held_after_unload_mib")
        require(type(held) is int and held >= -before, "missing device delta")
    require(held <= 512 and receipt["gpu_reclamation"].get("unload_source") == source,
            "inconsistent GPU reclamation")


def check_unpacked(root, hashes):
    """Check a fresh extraction before adding logs, user files or model shards."""
    directories = ("", "bin", "bin/models", "bin/models/qwen4", "scripts")
    for name in directories:
        directory = root / name
        info = directory.lstat()
        require(stat.S_ISDIR(info.st_mode) and not getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT,
                f"unsafe extraction directory: {name}")
        prefix = name + "/" if name else ""
        expected = {p[len(prefix):].split("/", 1)[0] for p in hashes if p.startswith(prefix)}
        actual = {entry.name for entry in directory.iterdir()}
        require(expected == actual, f"unexpected or missing files under {name or 'package root'}")
    for name, expected in hashes.items():
        path = root / name
        info = path.lstat()
        require(stat.S_ISREG(info.st_mode) and not getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT,
                f"unsafe extracted file: {name}")
        with path.open("rb") as stream:
            require(digest(stream, 1 << 30) == expected, f"extracted file differs: {name}")


def check_checkout(root, source, hashes):
    """Compare with the exact clean worktree used to package (including line endings)."""
    def git(*args):
        return subprocess.check_output(["git", "-C", str(root), *args], text=True).strip()

    require(git("rev-parse", "--show-prefix") == "", "expected checkout root")
    head = git("rev-parse", "HEAD")
    require(head == source["package_commit"], "wrong packaging revision")
    require(not git("status", "--porcelain"), "dirty packaging checkout")
    require(not git("diff", "--name-only", source["build_commit"], head, "--", "core-runtime"),
            "runtime differs from build revision")
    with (root / "core-runtime/Cargo.lock").open("rb") as stream:
        require(digest(stream, 4 << 20) == source["cargo_lock_sha256"], "lockfile differs")
    package = root / "packaging/qwen4-dev"
    for name in sorted(FILES):
        if name in DOCUMENTS or name in (MODEL, "README.md") or name.startswith("scripts/"):
            relative = "qwen4.manifest.json" if name == MODEL else name
            local = (root if name in DOCUMENTS else package) / relative
            with local.open("rb") as stream:
                require(digest(stream, 4 << 20) == hashes[name], f"checkout differs: {name}")
    require(git("rev-parse", "HEAD") == head and not git("status", "--porcelain"),
            "packaging checkout changed")


def verify(path, expected, unpacked=None, checkout=None):
    with open(path, "rb") as source:
        require(digest(source, 2 << 30) == expected.lower(), "archive hash mismatch")
        with zipfile.ZipFile(source) as archive:
            entries = {}
            for item in archive.infolist():
                name = item.orig_filename.replace("\\", "/")
                kind = stat.S_IFMT(item.external_attr >> 16)
                require(kind in (0, stat.S_IFREG, stat.S_IFDIR), "special entry")
                require(name not in entries, "duplicate entry")
                entries[name] = item
            roots = {name.split("/")[0] for name in entries}
            require(len(roots) == 1, "archive root")
            root = roots.pop()
            require(re.fullmatch(r"gg-core-qwen4-dev-[0-9a-f]{7}", root), "root name")
            prefix = root + "/"
            files = {prefix + name for name in FILES | {"SHA256SUMS"}}
            dirs = {prefix + d for d in ("", "bin/", "bin/models/", "bin/models/qwen4/", "scripts/")}
            require(files <= entries.keys() <= files | dirs, "unexpected or missing entry")
            for name, item in entries.items():
                if name in dirs:
                    require(item.file_size == 0, "directory payload")
                else:
                    require(item.file_size > 0 and stat.S_IFMT(item.external_attr >> 16) != stat.S_IFDIR,
                            "empty or invalid file")

            def read(name):
                item = entries[prefix + name]
                require(item.file_size <= 4 << 20, "oversized metadata")
                return archive.read(item).decode("utf-8-sig")

            hashes = {}
            for line in read("SHA256SUMS").splitlines():
                checksum, sep, name = line.partition("  ")
                name = name.replace("\\", "/")
                require(sep and name in FILES and name not in hashes, "invalid checksum inventory")
                with archive.open(entries[prefix + name]) as stream:
                    hashes[name] = digest(stream, 1 << 30)
                require(hashes[name] == checksum, "payload hash mismatch")
            require(hashes.keys() == FILES, "incomplete checksum inventory")
            prov = json.loads(read("PROVENANCE.json"), object_pairs_hook=unique)
            receipt = json.loads(read(RECEIPT), object_pairs_hook=unique)
            stage = {name: value for name, value in hashes.items() if name.endswith((".exe", ".dll"))}
            require(receipt.get("stage_rechecked") is True and "stage_error" not in receipt
                    and receipt.get("stage_sha256") == stage,
                    "missing or mismatched stage evidence: rerun the signed 8K development journey")
            require(receipt.get("gpu_reclamation", {}).get("verdict") == "PASS"
                    and receipt["gpu_reclamation"].get("failures") == [], "GPU reclamation unconfirmed")
            check_recovery(receipt)
            check_stream_and_idle(receipt)
            check_conversation(receipt)
            build = prov["source"]["build_commit"]
            require(re.fullmatch("[0-9a-f]{40}", build) and root.endswith(build[:7]), "build identity")
            require(prov["schema"] == "gg-core-dev-package-provenance-v1", "provenance schema")
            run = prov["functional_run"]
            require(run["receipt_sha256"] == hashes[RECEIPT], "receipt digest")
            require(receipt["schema"] == "gg-core-qwen4-functional-dev-v2"
                    and receipt["classification"] == "DEV-RUN" and receipt["n_ctx"] == 8192,
                    "wrong development receipt")
            require(run["verdict"] == receipt["verdict"] == "PASS"
                    and run["steps"] == receipt["steps"] == dict.fromkeys(STEPS, "PASS"),
                    "incomplete functional acceptance")
            if checkout is not None:
                check_checkout(Path(checkout), prov["source"], hashes)
            if unpacked is not None:
                with archive.open(entries[prefix + "SHA256SUMS"]) as stream:
                    hashes["SHA256SUMS"] = digest(stream, 4 << 20)
                check_unpacked(Path(unpacked), hashes)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive")
    parser.add_argument("sha256")
    parser.add_argument("--unpacked", type=Path, help="fresh package root before model installation")
    parser.add_argument("--checkout", type=Path, help="exact clean packaging worktree, with build history")
    args = parser.parse_args()
    try:
        verify(args.archive, args.sha256, args.unpacked, args.checkout)
    except (subprocess.CalledProcessError, AttributeError, ValueError, OSError, KeyError, TypeError, RuntimeError, zipfile.BadZipFile) as exc:
        parser.error("package rejected: " + str(exc))
    if args.checkout is not None:
        print("Package revision, runtime sources, lockfile and operator files match checkout.")
    if args.unpacked is not None:
        print("Fresh extraction matches the pinned archive.")
    print("ZIP inventory, hashes and 8K development receipt consistent. Verify Authenticode separately.")
