import hashlib
import json
import tempfile
import unittest
import zipfile
from pathlib import Path

import verify_qwen4_zip as gate
import qwen4_stage

PACKAGE = Path(__file__).resolve().parents[2] / "packaging/qwen4-dev"


def sha(data):
    return hashlib.sha256(data).hexdigest()


class ZipTests(unittest.TestCase):
    def check(self, mode, checkout=None, source=None, stale=False):
        files = dict.fromkeys(gate.FILES, b"fixture")
        if mode == "packaged-scripts":
            for name in ("LICENSE", "NOTICE"):
                files[name] = (PACKAGE.parents[1] / name).read_bytes()
            for script in (PACKAGE / "scripts").glob("*"):
                files["scripts/" + script.name] = script.read_bytes()
            files[gate.MODEL] = (PACKAGE / "qwen4.manifest.json").read_bytes()
            files["README.md"] = (PACKAGE / "README.md").read_bytes()
        steps = dict.fromkeys(gate.STEPS, "PASS")
        if mode == "skipped":
            del steps["cancel"]
        receipt = dict(schema="gg-core-qwen4-functional-dev-v2", classification="DEV-RUN",
                       n_ctx=16384 if mode == "context" else 8192, steps=steps, verdict="PASS")
        receipt["gpu_reclamation"] = dict(verdict="PASS", failures=[], unload_source="daemon")
        receipt.update(shutdowns=[dict(exit=0, forced_kill=False) for _ in range(2)],
                       unload_exit=0, listed_after_unload=[],
                       daemon_gpu_mib=dict(loaded=3146, after_unload=250),
                       gpu_held_after_unload_mib=1859, memory={"before_serve": {"gpu_used_mib": 600}})
        receipt.update(stream=dict(exit=0, bytes=12),
                       daemon_env={"GG_CORE_MAX_CONCURRENT": "1"},
                       status=dict(resources=dict(admission_slots_used=0, admission_slots_limit=1)))
        receipt["greedy"] = dict(outputs=["same", "same"])
        receipt["multi_turn"] = dict(output="Teal.", completion_tokens=2, finish_reason="stop")
        long = dict(prompt_tokens=4916, completion_tokens=64, context_tokens_used=4980,
                    text_capped=False, finish_reason="length")
        if isinstance(mode, dict):
            long.update(mode)
            mode = "long"
        receipt["long_prompt"] = long
        if mode == "different":
            receipt["greedy"]["outputs"][1] = "other"
        if mode == "blank":
            receipt["greedy"]["outputs"] = [" ", " "]
        if mode == "single":
            receipt["greedy"]["outputs"].pop()
        if mode == "lost-history":
            receipt["multi_turn"]["output"] = "Blue."
        if mode == "missing-turn":
            del receipt["multi_turn"]
        if mode == "cancelled-turn":
            receipt["multi_turn"]["finish_reason"] = "cancelled"
        if mode == "zero-turn":
            receipt["multi_turn"]["completion_tokens"] = 0
        if mode == "absent-stream":
            del receipt["stream"]
        if mode == "empty-stream":
            receipt["stream"]["bytes"] = 0
        if mode == "failed-stream":
            receipt["stream"]["exit"] = 1
        if mode == "missing-resources":
            del receipt["status"]["resources"]
        if mode == "busy":
            receipt["status"]["resources"]["admission_slots_used"] = 1
        if mode == "wrong-limit":
            receipt["status"]["resources"]["admission_slots_limit"] = 2
        if mode == "boolean-used":
            receipt["status"]["resources"]["admission_slots_used"] = False
        for key in ("after_cancel", "after_refusal", "after_restart"):
            receipt[key] = dict(completion_tokens=3, finish_reason="stop")
        if mode == "over-budget":
            receipt["after_cancel"]["completion_tokens"] = 17
        if mode == "valid":
            receipt["after_restart"].update(completion_tokens=16, finish_reason="length")
        if mode == "missing-recovery":
            del receipt["after_cancel"]
        if mode == "empty-recovery":
            receipt["after_restart"]["completion_tokens"] = 0
        if mode == "boolean-count":
            receipt["after_refusal"]["completion_tokens"] = True
        if mode == "aborted-recovery":
            receipt["after_cancel"]["finish_reason"] = "cancelled"
        if mode == "runner-error":
            receipt["runner_error"] = "ValueError"
        if mode == "shutdown-error":
            receipt["shutdown_error"] = "TimeoutExpired"
        if mode == "forced":
            receipt["shutdowns"][0]["forced_kill"] = True
        if mode == "missing-stop":
            receipt["shutdowns"].pop()
        if mode == "exit":
            receipt["shutdowns"][1]["exit"] = False
        if mode == "registered":
            receipt["listed_after_unload"] = ["qwen4"]
        if mode == "held":
            receipt["daemon_gpu_mib"]["after_unload"] = 513
        if mode == "blind":
            receipt["daemon_gpu_mib"]["loaded"] = 0
        if mode.startswith("fallback"):
            receipt["daemon_gpu_mib"]["after_unload"] = None
            receipt["gpu_reclamation"]["unload_source"] = "device"
            receipt["gpu_held_after_unload_mib"] = 512 if mode == "fallback" else 513
        receipt["stage_rechecked"] = True
        receipt["stage_sha256"] = {k: sha(v) for k, v in files.items() if k.endswith((".exe", ".dll"))}
        if mode == "packaged-scripts":
            with tempfile.TemporaryDirectory() as tmp:
                binary = Path(tmp) / "gg-core-cli.exe"
                for name in qwen4_stage.NAMES:
                    (binary.parent / name).write_bytes(files["bin/" + name])
                self.assertTrue(qwen4_stage.capture(receipt, binary, "before"))
                self.assertTrue(qwen4_stage.capture(receipt, binary, "after"))
            receipt["gpu_reclamation"] = qwen4_stage.reclamation(receipt)
        if mode == "legacy":
            del receipt["stage_sha256"]
        if mode == "changed":
            receipt["stage_error"] = "stage-changed-during-run"
        if mode == "unchecked":
            receipt["stage_rechecked"] = False
        if mode == "gpu":
            receipt["gpu_reclamation"]["failures"] = ["unclean-or-missing-shutdown"]
        if mode in ("cli", "dll"):
            files["bin/" + ("gg-core-cli.exe" if mode == "cli" else "cublas64_12.dll")] = b"different"
        files[gate.RECEIPT] = json.dumps(receipt).encode()
        run = dict(steps=steps, verdict="PASS", receipt_sha256=sha(files[gate.RECEIPT]))
        if mode == "receipt":
            run["receipt_sha256"] = "0" * 64
        prov = dict(schema="gg-core-dev-package-provenance-v1", functional_run=run,
                    source=dict(build_commit="a" * 40))
        if source is not None:
            prov["source"] = source
        if stale:
            files["scripts/GgCoreChat.ps1"] = b"# obsolete operator script"
        files["PROVENANCE.json"] = json.dumps(prov).encode("utf-8-sig")
        lines = [sha(data) + "  " + name.replace("/", "\\") for name, data in files.items()]
        if mode == "duplicate":
            lines.append(lines[0])
        if mode == "incomplete":
            lines.pop()
        files["SHA256SUMS"] = "\r\n".join(lines).encode()
        if mode == "tamper":
            files["bin/gg-core-cli.exe"] = b"changed"
        if mode in ("LICENSE", "NOTICE"):
            del files[mode]
        if mode == "missing":
            del files["scripts/gg.ps1"]
        if mode == "extra":
            files["bin/other.dll"] = b"extra"
        if mode == "alias":
            files["bin\\gg-core-cli.exe"] = b"duplicate"
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "test.zip"
            build = prov["source"]["build_commit"][:7]
            folder = f"gg-core-qwen4-dev-{build}"
            with zipfile.ZipFile(path, "w") as archive:
                for name, data in files.items():
                    archive.writestr(folder + "/" + name, data)
            if mode.startswith("extract") or checkout is not None:
                destination = Path(tmp) / "fresh package [Qwen4]"
                with zipfile.ZipFile(path) as archive:
                    archive.extractall(destination)
                root = destination / folder
                if mode == "extract-extra":
                    (root / "bin/unknown.dll").write_bytes(b"unexpected")
                if mode == "extract-modified":
                    (root / "scripts/gg.ps1").write_bytes(b"modified")
                if mode == "extract-checksum":
                    (root / "SHA256SUMS").write_bytes(b"replacement")
                if mode == "extract-missing":
                    (root / gate.MODEL).unlink()
                if mode == "extract-link":
                    original = root / "README.md"
                    target = Path(tmp) / "other"
                    original.rename(target)
                    try:
                        original.symlink_to(target)
                    except OSError:
                        self.skipTest("symlinks unavailable")
                return gate.verify(path, sha(path.read_bytes()), unpacked=root, checkout=checkout)
            gate.verify(path, "0" * 64 if mode == "pin" else sha(path.read_bytes()))

    def test_fresh_directory(self):
        self.check("extract")
        for case in ("extra", "modified", "checksum", "missing"):
            with self.subTest(case=case), self.assertRaises(ValueError):
                self.check("extract-" + case)

    def test_redirected_file(self):
        with self.assertRaises(ValueError):
            self.check("extract-link")

    def test_complete(self):
        self.check("valid")
        self.check("fallback")

    def test_packaged_scripts_and_stage_receipt(self):
        self.check("packaged-scripts")

    def test_windows_inventory_matches_zip(self):
        script = PACKAGE / "scripts/Test-Package.ps1"
        body = script.read_text().split("$required = @(", 1)[1].split(")", 1)[0]
        self.assertCountEqual([line.strip().strip("'") for line in body.splitlines() if line.strip()], gate.FILES)

    def test_recovery_requires_completed_followup(self):
        for mode in ("missing-recovery", "empty-recovery", "boolean-count",
                     "aborted-recovery", "shutdown-error", "runner-error"):
            with self.subTest(mode=mode), self.assertRaises(ValueError):
                self.check(mode)

    def test_long_prompt(self):
        self.check(dict(prompt_tokens=8128, context_tokens_used=8192))
        for change in (dict(prompt_tokens=4915, context_tokens_used=4979),
                       dict(prompt_tokens=8129, context_tokens_used=8193),
                       dict(context_tokens_used=4979), dict(text_capped=True),
                       dict(completion_tokens=65, context_tokens_used=4981),
                       dict(completion_tokens=True, context_tokens_used=4917),
                       dict(finish_reason="cancelled")):
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.check(change)

    def test_conversation_evidence(self):
        for mode in ("different", "blank", "single", "lost-history", "missing-turn",
                     "cancelled-turn", "zero-turn"):
            with self.subTest(mode=mode), self.assertRaises(ValueError):
                self.check(mode)

    def test_stream_and_idle_recovery(self):
        for mode in ("absent-stream", "empty-stream", "failed-stream", "missing-resources",
                     "busy", "wrong-limit", "boolean-used", "over-budget"):
            with self.subTest(mode=mode), self.assertRaises(ValueError):
                self.check(mode)

    def test_contradictory_evidence(self):
        for mode in "forced missing-stop exit registered held blind fallback-held".split():
            with self.subTest(mode=mode), self.assertRaises(ValueError):
                self.check(mode)

    def test_reject(self):
        for mode in "legacy changed unchecked gpu cli dll pin duplicate incomplete tamper missing LICENSE NOTICE extra alias receipt skipped context".split():
            with self.subTest(mode=mode), self.assertRaises(ValueError):
                self.check(mode)
