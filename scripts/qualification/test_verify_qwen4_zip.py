import hashlib
import json
import tempfile
import unittest
import zipfile
from pathlib import Path

import verify_qwen4_zip as gate


def sha(data):
    return hashlib.sha256(data).hexdigest()


class ZipTests(unittest.TestCase):
    def check(self, mode):
        files = dict.fromkeys(gate.FILES, b"fixture")
        steps = dict.fromkeys(gate.STEPS, "PASS")
        if mode == "skipped":
            del steps["cancel"]
        receipt = dict(schema="gg-core-qwen4-functional-dev-v2", classification="DEV-RUN",
                       n_ctx=16384 if mode == "context" else 8192, steps=steps, verdict="PASS")
        receipt["gpu_reclamation"] = dict(verdict="PASS", failures=[])
        receipt["stage_rechecked"] = True
        receipt["stage_sha256"] = {k: sha(v) for k, v in files.items() if k.endswith((".exe", ".dll"))}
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
        files["PROVENANCE.json"] = json.dumps(prov).encode("utf-8-sig")
        lines = [sha(data) + "  " + name.replace("/", "\\") for name, data in files.items()]
        if mode == "duplicate":
            lines.append(lines[0])
        if mode == "incomplete":
            lines.pop()
        files["SHA256SUMS"] = "\r\n".join(lines).encode()
        if mode == "tamper":
            files["bin/gg-core-cli.exe"] = b"changed"
        if mode == "missing":
            del files["scripts/gg.ps1"]
        if mode == "extra":
            files["bin/other.dll"] = b"extra"
        if mode == "alias":
            files["bin\\gg-core-cli.exe"] = b"duplicate"
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "test.zip"
            with zipfile.ZipFile(path, "w") as archive:
                for name, data in files.items():
                    archive.writestr("gg-core-qwen4-dev-aaaaaaa/" + name, data)
            gate.verify(path, "0" * 64 if mode == "pin" else sha(path.read_bytes()))

    def test_complete(self):
        self.check("valid")

    def test_reject(self):
        for mode in "legacy changed unchecked gpu cli dll pin duplicate incomplete tamper missing extra alias receipt skipped context".split():
            with self.subTest(mode=mode), self.assertRaises(ValueError):
                self.check(mode)
