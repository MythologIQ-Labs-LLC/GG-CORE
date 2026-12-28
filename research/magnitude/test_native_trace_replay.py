"""Model-free tests for strict imported route traces."""
import copy
import json
from pathlib import Path
import tempfile
import unittest

import native_trace_replay as n


def fixture():
    extents = [{"layer": l, "expert": e, "storage_bytes": 4, "host_bytes": 4, "device_bytes": 4}
               for l in (2, 5) for e in range(3)]
    routes = [{"position": t, "layer": l, "experts": [t % 3]}
              for t in range(12) for l in (2, 5)]
    return {"schema": n.SCHEMA, "origin_claim": "synthetic_fixture",
            "schedule": "single_sequence_token_major_decode", "source_commit": "a"*40,
            "binary_sha256": "b"*64, "model_sha256": "c"*64, "fixture_sha256": "d"*64,
            "layout_sha256": n.layout_digest(extents), "extents": extents, "routes": routes}


def raw(doc):
    return json.dumps(doc, separators=(",", ":")).encode()


class TestTrace(unittest.TestCase):
    def evaluate(self, doc, gpu=8, host=16, stage=4, calibration=2):
        data = raw(doc)
        return n.evaluate(data, n.digest(data), gpu, host, stage, calibration)

    def test_import_and_replay_exact_route_parity(self):
        doc = fixture()
        result = self.evaluate(doc)
        self.assertEqual(result["classification"], "ROUTE_TRACE_LOGICAL_REPLAY_ONLY")
        self.assertEqual(result["native_provenance"], "NOT_VERIFIED")
        self.assertEqual(result["raw_layers_in_ordinal_order"], [2, 5])
        self.assertEqual(len(result["policies"]), 7)
        self.assertEqual({x["choices"] for x in result["policies"].values()}, {20})
        self.assertEqual(len({x["route_sha256"] for x in result["policies"].values()}), 1)
        self.assertEqual(result, self.evaluate(doc))
        for row in result["policies"].values():
            self.assertLessEqual(row["gpu_peak_bytes"], 8)
            self.assertLessEqual(row["host_peak_bytes"], 16)

    def test_native_origin_is_claim_not_attestation(self):
        doc = fixture()
        doc["origin_claim"] = "native_observation"
        self.assertEqual(self.evaluate(doc)["native_provenance"], "NOT_VERIFIED")

    def test_changed_trace_pin_refused(self):
        data = raw(fixture())
        with self.assertRaisesRegex(ValueError, "trace-pin-mismatch"):
            n.parse_trace(data, "0"*64)

    def test_duplicate_json_fields_refused(self):
        data = raw(fixture())[:-1] + b',"schema":"ggcore-expert-route-v1"}'
        with self.assertRaisesRegex(ValueError, "duplicate-key"):
            n.parse_trace(data, n.digest(data))

    def test_unknown_fields_refused_at_all_levels(self):
        for place in ("root", "extent", "route"):
            doc = fixture()
            target = doc if place == "root" else doc["extents" if place == "extent" else "routes"][0]
            target["unapproved_content"] = "not allowed"
            with self.subTest(place=place), self.assertRaisesRegex(ValueError, "unexpected-fields"):
                self.evaluate(doc)

    def test_unequal_tier_bytes_refused_even_with_matching_layout_pin(self):
        doc = fixture()
        doc["extents"][0]["device_bytes"] += 1
        doc["layout_sha256"] = n.layout_digest(doc["extents"])
        with self.assertRaisesRegex(ValueError, "unequal-tier-bytes-unsupported"):
            self.evaluate(doc)

    def test_layout_pin_refused(self):
        doc = fixture()
        doc["layout_sha256"] = "f"*64
        with self.assertRaisesRegex(ValueError, "layout-pin-mismatch"):
            self.evaluate(doc)

    def test_missing_reordered_duplicate_rows_refused(self):
        for kind in ("missing", "reordered", "duplicate", "whole_position_missing"):
            doc = fixture()
            if kind == "missing":
                doc["routes"].pop()
            elif kind == "reordered":
                doc["routes"][0], doc["routes"][1] = doc["routes"][1], doc["routes"][0]
            elif kind == "duplicate":
                doc["routes"][1] = copy.deepcopy(doc["routes"][0])
            else:
                del doc["routes"][4:6]
            with self.subTest(kind=kind), self.assertRaises(ValueError):
                self.evaluate(doc)

    def test_unknown_duplicate_and_variable_width_choices_refused(self):
        for choices in ([99], [0, 0], [True], [0, 1]):
            doc = fixture()
            doc["routes"][2]["experts"] = choices
            with self.subTest(choices=choices), self.assertRaises(ValueError):
                self.evaluate(doc)

    def test_unsupported_schedules_refused(self):
        for schedule in ("layer_major_prefill", "multi_sequence_decode", ""):
            doc = fixture()
            doc["schedule"] = schedule
            with self.subTest(schedule=schedule), self.assertRaisesRegex(ValueError, "unsupported-schedule"):
                self.evaluate(doc)

    def test_invalid_budgets_calibration_refused(self):
        for gpu, host, stage, cal in ((0,16,4,2),(8,16,9,2),(True,16,4,2),(8,16,4,12),(8,16,4,0)):
            with self.subTest(gpu=gpu, host=host, stage=stage, cal=cal), self.assertRaises(ValueError):
                self.evaluate(fixture(), gpu, host, stage, cal)

    def test_cli_refuses_overwrite_invalid_trace_and_preserves_input(self):
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            trace, out = root / "trace.json", root / "result.json"
            data = raw(fixture())
            trace.write_bytes(data)
            args = ["--trace", str(trace), "--trace-sha256", n.digest(data),
                    "--gpu-bytes", "8", "--host-bytes", "16", "--stage-bytes", "4",
                    "--calibration-positions", "2", "--out"]
            self.assertEqual(n.main(args + [str(trace)]), 1)
            self.assertEqual(trace.read_bytes(), data)
            self.assertEqual(n.main(args + [str(out)]), 0)
            before = out.read_bytes()
            self.assertEqual(n.main(args + [str(out)]), 1)
            self.assertEqual(out.read_bytes(), before)
            trace.write_bytes(b"{}")
            self.assertEqual(n.main(args + [str(root / "invalid.json")]), 1)
            self.assertFalse((root / "invalid.json").exists())


if __name__ == "__main__":
    unittest.main()
