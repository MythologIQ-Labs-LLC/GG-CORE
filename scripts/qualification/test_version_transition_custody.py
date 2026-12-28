"""Synthetic metadata/copy replay only; no installed binaries are executed."""
import contextlib
import io
import json
from pathlib import Path
import shutil
import tempfile
import unittest

import version_transition_custody as v


class TransitionCustodyTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.bundle = self.root / "bundle"
        self.bundle.mkdir()
        launcher = b"synthetic launcher bytes, not a program"
        sentinel = {name: ("test:" + name).encode() for name in v.SENTINELS}
        self.plan = {"schema": v.SCHEMA, "launcher_sha256": v.digest(launcher),
                     "sentinels": {name: v.digest(data) for name, data in sentinel.items()}}
        for role, version, commit in (("old", "0.9.0-rc.1", "a" * 40), ("new", "1.0.0-dev.1", "b" * 40)):
            package = self.root / role
            package.mkdir()
            identity = {"version": version, "commit": commit, "target": "windows-x86_64",
                        "features": ["gguf"], "label": "dev", "authenticode": "not-checked"}
            payload = {v.CLI: ("fake:" + role).encode(), v.HEADER: b"header", "tools/rollback.ps1": b"not code"}
            entries = []
            sums = []
            for name, data in payload.items():
                p = package / name
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_bytes(data)
                sha = v.digest(data)
                entries.append({"path": name, "sha256": sha, "size": len(data)})
                sums.append(f"{sha}  {name}")
            manifest = {"schema": "gg-core-offline-package/v1", "name": "GG-CORE", **identity,
                        "source_date_epoch": 1, "files": entries}
            (package / v.MANIFEST).write_text(json.dumps(manifest), encoding="utf-8")
            manifest_pin = v.digest((package / v.MANIFEST).read_bytes())
            sums.append(f"{manifest_pin}  {v.MANIFEST}")
            (package / v.SUMS).write_bytes(("\n".join(sums) + "\n").encode())
            self.plan[role] = {**identity, "manifest_sha256": manifest_pin, "cli_sha256": v.digest(payload[v.CLI])}
        for stage, action, active, previous, target in v.STAGES:
            snapshot = self.bundle / stage
            install = snapshot / "install"
            install.mkdir(parents=True)
            for role in (("old",) if previous is None else ("old", "new")):
                dest = install / self.plan[role]["version"]
                shutil.copytree(self.root / role, dest)
                if role == "old" and stage == "corrupt_target_refused":
                    (dest / v.HEADER).write_bytes(b"header corruption")
            (install / "current.txt").write_bytes((self.plan[active]["version"] + "\n").encode())
            if previous:
                (install / "previous.txt").write_bytes((self.plan[previous]["version"] + "\n").encode())
            (install / "bin").mkdir()
            (install / v.LAUNCHER).write_bytes(launcher)
            for name, data in sentinel.items():
                path = snapshot / "data" / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)
            self.write_json(snapshot / "launcher.json", {
                "name": "GG-CORE", **{k: self.plan[active][k] for k in ("version", "commit", "target", "features")},
                "protocol_version": "V1"
            })
            refused = stage == "corrupt_target_refused"
            self.write_json(snapshot / "command.json", {
                "action": action, "target": self.plan[target]["version"], "result": "REFUSED" if refused else "COMPLETED",
                "launcher_exit_code": 0, "diagnostic": ("target " + self.plan["old"]["version"] + " failed verification (digest mismatch: " + v.HEADER +
                               "); current stays " + self.plan["new"]["version"]) if refused else ""
            })
        self.plan_file = self.root / "plan.json"
        self.write_json(self.plan_file, self.plan)

    def write_json(self, path, obj):
        path.write_bytes(json.dumps(obj).encode())

    def modify_json(self, path, key, value):
        doc = json.loads(path.read_text())
        doc[key] = value
        self.write_json(path, doc)

    def phase(self, name, file):
        return self.bundle / name / file

    def package(self, stage, role, name):
        return self.phase(stage, "install/" + self.plan[role]["version"] + "/" + name)

    def call(self, *extra, plan_pin=None, bundle_pin=None):
        args = ["verify", "--bundle", str(self.bundle), "--plan", str(self.plan_file),
                "--plan-sha256", plan_pin or v.digest(self.plan_file.read_bytes()),
                "--bundle-sha256", bundle_pin or v.inventory_sha(v.inventory(self.bundle)), *extra]
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            code = v.main(args)
        return code, json.loads(out.getvalue())

    def assert_rejected(self, reason=None):
        code, result = self.call()
        self.assertEqual(code, 1)
        self.assertFalse(result["release_authorized"])
        self.assertFalse(result["custody_consistent"])
        if reason:
            self.assertIn(reason, result["reason"])

    def test_complete_bundle_is_still_hold(self):
        code, report = self.call()
        self.assertEqual(code, 0)
        self.assertEqual(report["status"], "HOLD")
        self.assertTrue(report["custody_consistent"])
        self.assertFalse(report["evidence_attested"])
        self.assertFalse(report["release_authorized"])
        self.assertEqual(report["application_state_migration"], "NOT_RUN")
        self.assertEqual([x["stage"] for x in report["observations"]], [x[0] for x in v.STAGES])

    def test_index(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            self.assertEqual(v.main(["index", "--bundle", str(self.bundle)]), 0)
        report = json.loads(out.getvalue())
        self.assertEqual(report["bundle_sha256"], v.inventory_sha(v.inventory(self.bundle)))
        self.assertEqual(report["status"], "HOLD")

    def test_bundle_pin(self):
        code, report = self.call(bundle_pin="0" * 64)
        self.assertEqual(code, 1)
        self.assertIn("bundle digest mismatch", report["reason"])

    def test_plan_pin(self):
        code, report = self.call(plan_pin="0" * 64)
        self.assertEqual(code, 1)
        self.assertIn("plan digest mismatch", report["reason"])

    def test_same_version_rejected(self):
        self.plan["new"]["version"] = self.plan["old"]["version"]
        self.write_json(self.plan_file, self.plan)
        self.assert_rejected("same-version")

    def test_stale_source(self):
        self.modify_json(self.phase("rolled_forward", "launcher.json"), "commit", "c" * 40)
        self.assert_rejected("launcher identity mismatch")

    def test_bad_launcher_protocol(self):
        self.modify_json(self.phase("rolled_forward", "launcher.json"), "protocol_version", 1)
        self.assert_rejected("wrong launcher protocol")

    def test_wrong_pointer_after_refusal(self):
        self.phase("corrupt_target_refused", "install/current.txt").write_bytes((self.plan["old"]["version"] + "\n").encode())
        self.assert_rejected("wrong pointer bytes")

    def test_wrong_previous(self):
        self.phase("rolled_back", "install/previous.txt").unlink()
        self.assert_rejected("missing captured file")

    def test_launcher_pin(self):
        self.phase("rolled_forward", "install/" + v.LAUNCHER).write_bytes(b"tampered")
        self.assert_rejected("launcher pin mismatch")

    def test_missing_phase(self):
        shutil.rmtree(self.bundle / "target_restored")
        self.assert_rejected("missing captured file")

    def test_sentinel_drift(self):
        self.phase("rolled_back", "data/state/qualification-sentinel").write_bytes(b"changed")
        self.assert_rejected("changed sentinel")

    def test_refusal_must_be_discriminating(self):
        self.modify_json(self.phase("corrupt_target_refused", "command.json"), "diagnostic", "unrelated exception")
        self.assert_rejected("missing refusal diagnostic")

    def test_refusal_names_correct_payload_and_versions(self):
        self.modify_json(self.phase("corrupt_target_refused", "command.json"), "diagnostic",
                         "target 0.0.0 failed verification (digest mismatch: gg_core.h); current stays 0.0.1")
        self.assert_rejected("missing refusal diagnostic")

    def test_corrupt_header_must_be_distinct(self):
        self.package("corrupt_target_refused", "old", v.HEADER).write_bytes(b"header")
        self.assert_rejected("unexpected package damage")

    def test_corruption_other_file_rejected(self):
        self.package("corrupt_target_refused", "old", v.CLI).write_bytes(b"damage")
        self.assert_rejected("unexpected package damage")

    def test_restoration_required(self):
        self.package("target_restored", "old", v.HEADER).write_bytes(b"not restored")
        self.assert_rejected("unexpected package damage")

    def test_package_manifest_pin(self):
        manifest = self.package("rolled_forward", "new", v.MANIFEST)
        manifest.write_bytes(manifest.read_bytes() + b" ")
        self.assert_rejected("manifest pin mismatch")

    def test_checksum_index_drift(self):
        sums = self.package("rolled_forward", "new", v.SUMS)
        sums.write_bytes(sums.read_bytes() + b"\n")
        self.assert_rejected("package snapshot drift")

    def test_unlisted_payload(self):
        self.package("rolled_back", "old", "extra.txt").write_bytes(b"extra")
        self.assert_rejected("inventory mismatch")

    def test_unknown_phase_file(self):
        self.phase("unrecognized", "x").parent.mkdir()
        self.phase("unrecognized", "x").write_bytes(b"x")
        self.assert_rejected("unexpected captured files")

    def test_duplicate_json_key(self):
        receipt = self.phase("rolled_forward", "command.json")
        receipt.write_bytes(receipt.read_bytes().replace(b'"action":', b'"action":"install","action":'))
        self.assert_rejected("duplicate JSON key")

    def test_symlink_rejected(self):
        path = self.phase("rolled_back", "install/extra")
        path.symlink_to(self.root / "old", target_is_directory=True)
        with self.assertRaises(v.CustodyError):
            v.inventory(self.bundle)

    def test_case_collision_rejected(self):
        path = self.phase("rolled_back", "install/Current.txt")
        path.write_bytes(b"extra")
        if path.samefile(self.phase("rolled_back", "install/current.txt")):
            self.skipTest("case-insensitive fixture filesystem")
        with self.assertRaises(v.CustodyError):
            v.inventory(self.bundle)


if __name__ == "__main__":
    unittest.main()
