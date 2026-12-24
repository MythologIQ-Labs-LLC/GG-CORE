"""Model-free negative controls for the native Windows CUDA execution receipt."""
import json
import sys
import tempfile
from pathlib import Path
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gguf_cuda_native_gate as gate


def owners_for(names):
    return gate.GPU_MARKER_OWNERS if names == gate.GPU_TESTS else gate.OOM_MARKER_OWNERS


def synthetic(names, markers, owners=None):
    owners = owners_for(names) if owners is None else owners
    lines = [f"running {len(names)} tests"]
    for name in names:
        lines.append(f"test {name} ... ")
        lines.extend(f"{marker}{'8' if marker.endswith('=') else ''}"
                     for marker in markers if owners[marker] == name)
        lines.append("ok")
    lines.append(f"test result: ok. {len(names)} passed; 0 failed; "
                 "0 ignored; 0 measured; 0 filtered out;")
    return "\n".join(lines) + "\n"


def checked(log, code, names, markers):
    return gate.executed_tests_pass(log, code, names, markers, owners_for(names))


class NativeReceiptNegativeControls(unittest.TestCase):
    def test_real_test_count_names_and_evidence_required(self):
        log = synthetic(gate.GPU_TESTS, gate.GPU_MARKERS)
        self.assertTrue(checked(log, 0, gate.GPU_TESTS, gate.GPU_MARKERS))
        self.assertFalse(checked(log, 101, gate.GPU_TESTS, gate.GPU_MARKERS))
        self.assertFalse(checked(log.replace("6 passed", "5 passed"), 0,
                                                   gate.GPU_TESTS, gate.GPU_MARKERS))
        self.assertFalse(checked(log.replace(
            "q3_gpu_stream_cancellation_stops_and_model_stays_usable ... ",
            "q3_gpu_stream_cancellation_stops_and_model_stays_usable ... ignored"
        ), 0, gate.GPU_TESTS, gate.GPU_MARKERS))
        self.assertFalse(checked(log.replace(
            "GPUQUAL cancel.stop_observed=true", "GPUQUAL cancel.stop_observed=false"
        ), 0, gate.GPU_TESTS, gate.GPU_MARKERS))

    def test_oom_requires_real_refusal_and_both_executed_tests(self):
        log = synthetic(gate.OOM_TESTS, gate.OOM_MARKERS)
        self.assertTrue(checked(log, 0, gate.OOM_TESTS, gate.OOM_MARKERS))
        self.assertFalse(checked(log.replace(
            "GPUQUAL oom.refusal=PASS", "GPUQUAL oom.refusal=FAIL"
        ), 0, gate.OOM_TESTS, gate.OOM_MARKERS))
        self.assertFalse(checked(log.replace("2 passed", "1 passed"), 0,
                                                   gate.OOM_TESTS, gate.OOM_MARKERS))

    def test_hardware_identity_and_capacity_must_match(self):
        uuid = "GPU-12345678-abcd-9876-def0-123456789abc"
        valid = f"{uuid}, NVIDIA RTX 5070 Ti, 16303, 590.01"
        self.assertEqual(gate.pinned_gpu_information(valid, uuid, 16303)["memory_mib"], 16303)
        for line, expected in (
            (valid, 16304),
            (valid + "\n" + valid, 16303),
            (valid.replace(uuid, "GPU-87654321-abcd-9876-def0-123456789abc"), 16303),
            (valid.replace("16303", "32768"), 32768),
            (valid.replace("16303", "unknown"), 16303),
            (valid.replace("590.01", ""), 16303),
        ):
            with self.subTest(line=line, expected=expected):
                with self.assertRaises(RuntimeError):
                    gate.pinned_gpu_information(line, uuid, expected)

    def test_fixture_cannot_supply_native_or_oom_markers(self):
        for names, markers in ((gate.GPU_TESTS, gate.GPU_MARKERS),
                               (gate.OOM_TESTS, gate.OOM_MARKERS)):
            with self.subTest(names=names):
                log = synthetic(names, markers, dict.fromkeys(markers, gate.FIXTURE_TEST))
                self.assertFalse(checked(log, 0, names, markers))

    def test_markers_without_executed_cases_do_not_pass(self):
        self.assertFalse(checked(
            "\n".join(gate.GPU_MARKERS), 0, gate.GPU_TESTS, gate.GPU_MARKERS
        ))



class ExactNativeBinaryProvenance(unittest.TestCase):
    @staticmethod
    def artifact(path, name="gguf_cuda_qualification_test", kind=None):
        return json.dumps({
            "reason": "compiler-artifact",
            "target": {"name": name, "kind": ["test"] if kind is None else kind},
            "executable": str(path),
        })

    def test_single_compiled_executable_is_selected_not_globbed(self):
        with tempfile.TemporaryDirectory() as root:
            target = Path(root)
            deps = target / "debug" / "deps"
            deps.mkdir(parents=True)
            executed = deps / "gguf_cuda_qualification_test-123.exe"
            executed.write_bytes(b"fixture-executable")
            # A different preexisting binary may exist, but it was not the
            # current Cargo compiler artifact and cannot enter the receipt.
            (deps / "gguf_cuda_qualification_test-stale.exe").write_bytes(b"stale")
            messages = "\n".join((
                "Compiling test (offline)",
                self.artifact(deps / "unrelated.exe", name="other"),
                self.artifact(executed),
                json.dumps({"reason": "build-finished", "success": True}),
            ))
            self.assertEqual(
                gate.exact_test_binary(messages, target, "gguf_cuda_qualification_test"),
                executed.resolve(),
            )

    def test_missing_duplicate_or_wrong_kind_is_never_qualified(self):
        with tempfile.TemporaryDirectory() as root:
            target = Path(root)
            deps = target / "debug" / "deps"
            deps.mkdir(parents=True)
            executable = deps / "gguf_cuda_qualification_test-123.exe"
            executable.write_bytes(b"fixture")
            event = self.artifact(executable)
            for output in (
                "",
                event + "\n" + event,
                self.artifact(executable, kind=["bin"]),
                self.artifact(executable, name="different"),
            ):
                with self.subTest(output=output), self.assertRaises(RuntimeError):
                    gate.exact_test_binary(output, target, "gguf_cuda_qualification_test")

    def test_unsafe_outside_missing_or_nonexe_artifact_is_refused(self):
        with tempfile.TemporaryDirectory() as root:
            target = Path(root)
            deps = target / "debug" / "deps"
            deps.mkdir(parents=True)
            outside = target / "outside.exe"
            outside.write_bytes(b"outside")
            nonexe = deps / "test.dll"
            nonexe.write_bytes(b"not executable")
            for path in (outside, deps / "missing.exe", nonexe):
                with self.subTest(path=str(path)), self.assertRaises(RuntimeError):
                    gate.exact_test_binary(
                        self.artifact(path), target, "gguf_cuda_qualification_test"
                    )



if __name__ == "__main__":
    unittest.main()
