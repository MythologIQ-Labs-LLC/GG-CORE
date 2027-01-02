"""Model-free stage custody and installed probe regressions."""
import contextlib
import hashlib
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import onnx_fixture_pin as pin
import typed_onnx_packaged_acceptance as a
from typed_onnx_readiness import typed_models_ready
import test_typed_onnx_packaged_acceptance as previous


class Custody(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.binary,self.spec,self.spec_path = previous.TestOutputAndInputCustody().fixture(self.root)
        self.entry = self.spec["embedding"]
        self.manifest = self.root / self.entry["manifest"]
        self.dedicated = self.manifest.with_name("model.onnx.manifest.json")
        self.out = self.root / "receipt.json"
        self.args = ["--stage", str(self.root), "--spec", str(self.spec_path), "--receipt", str(self.out)]

    def pin_manifest(self, path, task="embedding"):
        self.spec[task]["manifest"] = path.relative_to(self.root).as_posix()
        self.spec[task]["manifest_sha256"] = a.sha256_file(path)

    def test_dedicated_manifest_precedence_not_pinned_decoy(self):
        a.verify_spec(self.spec,self.root)
        self.dedicated.write_bytes(self.manifest.read_bytes())
        with self.assertRaisesRegex(a.AcceptanceError,"onnx-manifest-not-runtime-sibling"):
            a.verify_spec(self.spec,self.root)
        self.pin_manifest(self.dedicated)
        a.verify_spec(self.spec,self.root)

    def test_alternate_manifest_name_not_runtime_sibling(self):
        decoy=self.manifest.with_name("approved.json")
        decoy.write_bytes(self.manifest.read_bytes())
        self.pin_manifest(decoy)
        with self.assertRaisesRegex(a.AcceptanceError,"onnx-manifest-not-runtime-sibling"):
            a.verify_spec(self.spec,self.root)

    def test_invalid_dedicated_never_falls_back(self):
        self.dedicated.mkdir()
        with self.assertRaisesRegex(a.AcceptanceError,"onnx-runtime-manifest-invalid"):
            a.verify_spec(self.spec,self.root)
        self.dedicated.rmdir()
        try:
            self.dedicated.symlink_to(self.manifest)
        except OSError:
            self.skipTest("symlinks unavailable")
        with self.assertRaisesRegex(a.AcceptanceError,"onnx-runtime-manifest-invalid"):
            a.verify_spec(self.spec,self.root)
        self.manifest.unlink()
        with self.assertRaises(ValueError):
            pin.actual_manifest(self.root / self.entry["model"])

    def test_manifest_identity_and_capability_not_just_digest(self):
        original=json.loads(self.manifest.read_text())
        for change in ({"architecture":"gguf"},{"model_id":"different"},{"license":"other"},
                       {"sha256":"0"*64},{"size_bytes":True},{"size_bytes":2},{"name":""},{"version":""},
                       {"capabilities":["text_classification"]},{"capabilities":["embedding","embedding"]},
                       {"shards":["extra"]},{"labels":["a"]}):
            self.manifest.write_text(json.dumps(dict(original,**change)))
            self.pin_manifest(self.manifest)
            with self.subTest(change=change), self.assertRaisesRegex(a.AcceptanceError,"onnx-runtime-manifest-"):
                a.verify_spec(self.spec,self.root)
        self.manifest.write_text(json.dumps(original)[:-1]+',"architecture":"onnx"}')
        self.pin_manifest(self.manifest)
        with self.assertRaisesRegex(a.AcceptanceError,"onnx-runtime-manifest-invalid"):
            a.verify_spec(self.spec,self.root)

    def test_classifier_label_index_order(self):
        path=self.root/self.spec["classification"]["manifest"]
        doc=json.loads(path.read_text())
        doc["labels"]=["POSITIVE","NEGATIVE"]
        path.write_text(json.dumps(doc))
        self.pin_manifest(path,"classification")
        with self.assertRaisesRegex(a.AcceptanceError,"onnx-runtime-manifest-label-order"):
            a.verify_spec(self.spec,self.root)

    def test_portable_path_and_link_alias(self):
        for rel in ("embedding//model.onnx","embedding/./model.onnx","embedding/../embedding/model.onnx",
                    "embedding\\model.onnx","C:model.onnx"):
            with self.assertRaisesRegex(a.AcceptanceError,"invalid-relative-file"):
                a.checked_file(self.root,rel,self.entry["model_sha256"])
        alias=self.root/"alias"
        try:
            alias.symlink_to(self.manifest.parent,target_is_directory=True)
        except OSError:
            self.skipTest("symlinks unavailable")
        with self.assertRaisesRegex(a.AcceptanceError,"file-outside-stage"):
            a.checked_file(self.root,"alias/model.onnx",self.entry["model_sha256"])

    def call_main(self,*extra, effect=None):
        with contextlib.redirect_stdout(io.StringIO()),patch.object(a,"run_checks",side_effect=effect,
                         return_value={"synthetic":"pass"}) as run:
            status=a.main(self.args+list(extra))
        return status,json.loads(self.out.read_text()),run.call_count

    def test_post_run_pin_reverification_for_every_input(self):
        files=(self.binary,self.spec_path,self.manifest,self.root/self.entry["model"],
               self.root/self.entry["tokenizer"],self.root/self.spec["classification"]["model"],
               self.root/self.spec["classification"]["manifest"],self.root/self.spec["classification"]["tokenizer"])
        for path in files:
            before=path.read_bytes()
            def mutate(*args):
                path.write_bytes(before+b"changed")
                return {"synthetic":"pass"}
            with self.subTest(path=path.name):
                status,receipt,count=self.call_main(effect=mutate)
                self.assertEqual(count,1)
                self.assertEqual(status,1)
                self.assertEqual(receipt["error_code"],"post-run-input-custody")
                self.assertEqual(receipt["checks"],{"synthetic":"pass"})
                self.assertNotIn("post_run_custody",receipt)
            path.write_bytes(before)
            self.out.unlink()

    def test_post_run_shadow_is_detected(self):
        def shadow(*args):
            self.dedicated.write_bytes(self.manifest.read_bytes())
            return {"synthetic":"pass"}
        status,receipt,_=self.call_main(effect=shadow)
        self.assertEqual(status,1)
        self.assertEqual(receipt["error_code"],"post-run-input-custody")

    def test_unmodified_retains_explicit_unproven_scope(self):
        status,receipt,count=self.call_main()
        self.assertEqual((status,count),(0,1))
        self.assertEqual(receipt["post_run_custody"],"PASS")
        self.assertEqual(receipt["fixture_profile"],"custom-staged")
        self.assertIn("approved_baseline_fixtures",receipt["not_proven"])
        self.assertIn("direct_daemon_contract",receipt["not_proven"])
        self.assertIn("typed_active_cancel",receipt["not_proven"])
        self.assertIn("active_cross_connection_cancel_isolation",receipt["not_proven"])

    def test_require_approved_never_launches_custom_fixture(self):
        status,receipt,count=self.call_main("--require-approved-fixtures")
        self.assertEqual((status,count),(1,0))
        self.assertEqual(receipt["error_code"],"approved-onnx-fixture-profile-required")

    def test_approved_profile_requires_both_exact_metadata_and_blob(self):
        catalog={}
        for role in ("embedding","classification"):
            m=self.spec[role]
            tok=(self.root/m["tokenizer"]).read_bytes()
            catalog[role]={k:m[k] for k in ("revision","license","model_sha256","tokenizer_sha256")}
            catalog[role].update(model_size=(self.root/m["model"]).stat().st_size,tokenizer_size=len(tok),
                                 tokenizer_blob=hashlib.sha1(("blob "+str(len(tok))+"\0").encode()+tok).hexdigest())
        with patch.object(pin,"APPROVED_FIXTURES",catalog):
            self.assertEqual(pin.fixture_profile(self.spec,self.root),"historical-approved-baseline")
            catalog["embedding"]["tokenizer_blob"]="0"*40
            with self.assertRaisesRegex(ValueError,"approved-onnx-tokenizer-blob"):
                pin.fixture_profile(self.spec,self.root)
            catalog["embedding"]["tokenizer_size"]+=1
            with self.assertRaisesRegex(ValueError,"approved-onnx-fixture-size"):
                pin.fixture_profile(self.spec,self.root)
            catalog["classification"]["revision"]="other"
            self.assertEqual(pin.fixture_profile(self.spec,self.root),"custom-staged")

    def test_spec_size_bound_before_launch(self):
        self.spec_path.write_bytes(b"x"*(a.MAX_SPEC+1))
        status,receipt,count=self.call_main()
        self.assertEqual((status,count),(1,0))
        self.assertEqual(receipt["error_code"],"spec-too-large")

    def test_receipt_stop_race_remains_unproven(self):
        def result(*args):
            return {"stress":{"daemon_contract":{"active_cancel":"NOT_OBSERVED","deadline":"OBSERVED",
                                                "not_proven":["native_worker_quiescence"]}}}
        status,receipt,_=self.call_main("--stress",effect=result)
        self.assertEqual(status,0)
        self.assertIn("typed_active_cancel",receipt["not_proven"])
        self.assertIn("active_cross_connection_cancel_isolation",receipt["not_proven"])
        self.assertNotIn("typed_deadline",receipt["not_proven"])
        self.assertIn("native_worker_quiescence",receipt["not_proven"])


    def test_receipt_cross_connection_race_explicit_and_deduplicated(self):
        key="active_cross_connection_cancel_isolation"
        for verdict in ("OBSERVED","NOT_OBSERVED"):
            def result(*args):
                return {"stress":{"daemon_contract":{"active_cancel":"OBSERVED","deadline":"OBSERVED",
                                                     key:verdict,"not_proven":[key] if verdict!="OBSERVED" else []}}}
            status,receipt,_=self.call_main("--stress",effect=result)
            self.assertEqual(status,0)
            self.assertEqual(receipt["not_proven"].count(key),1 if verdict!="OBSERVED" else 0)
            self.out.unlink()


class Readiness(unittest.TestCase):
    def test_exact_ids_and_exclusive_capabilities(self):
        expected={"e":"embedding","c":"text_classification"}
        good=[dict(model_id=k,state="ready",handle_id=i+1,capabilities=[v])
              for i,(k,v) in enumerate(expected.items())]
        def ready(models):
            return typed_models_ready(json.dumps({"models":models}),expected)
        self.assertTrue(ready(good))
        for change in ({"model_id":"stale"},{"capabilities":["text_classification"]},
                       {"capabilities":["embedding","text_classification"]},{"state":"loading"}):
            self.assertFalse(ready([dict(good[0],**change),good[1]]))
        self.assertFalse(ready(good+[dict(good[0],model_id="extra",handle_id=3)]))
        for change in ({"model_id":"c"},{"capabilities":["embedding","embedding"]},{"model_id":None}):
            with self.assertRaises(ValueError):
                ready([dict(good[0],**change),good[1]])

    def test_version_requires_name_protocol_commit_feature(self):
        good={"name":"GG-CORE","version":"1.0.0","protocol_version":"V1","commit":"a"*40,"features":["onnx"]}
        with patch.object(a,"invoke",return_value=subprocess.CompletedProcess([],0,json.dumps(good).encode())):
            a.verify_version(None,{},"a"*40)
        for change in ({"name":"other"},{"version":None},{"protocol_version":"V2"},{"commit":"b"*40},{"features":["no-onnx"]}):
            with patch.object(a,"invoke",return_value=subprocess.CompletedProcess([],0,json.dumps(dict(good,**change)).encode())):
                with self.assertRaises(a.AcceptanceError):
                    a.verify_version(None,{},"a"*40)

if __name__ == "__main__":
    unittest.main()
