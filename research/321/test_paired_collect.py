"""Model-free tests using an actual AF_UNIX framed V1 test peer."""
import json
import os
from pathlib import Path
import socket
import struct
import tempfile
import threading
import time
import unittest
from unittest import mock

import paired_collect as collector
import paired_custody as c
import panel


def endpoint_for_test(path):
    return r"\\.\pipe\gg-core-321-test" if os.name == "nt" else str(path)


def inputs(cases=2, reps=1, timeout_ms=1500):
    p = panel.build(cases, 20)
    s = {"schema": "gg-core-321-collector-settings-v1", "model_id": "test-model",
         "handle_id": 71, "timeout_ms": timeout_ms, "rendering": "single-user-content",
         "sampling": "greedy", "cache_condition": "planned-only-not-observed"}
    digest = lambda obj: c.hash_bytes(c.canonical(obj))
    profile = {k: c.hash_bytes(k.encode()) for k in c.PROFILE if k.endswith("_sha256")}
    profile.update(schema="gg-core-321-profile-v1", classification="SYNTHETIC", source_commit="a"*40,
                   context_limit=4096, output_limit=8, admission_slots=1, reps=reps,
                   settings_sha256=digest(s),
                   accepted_counts={case["case_sha256"]: {"full": 400, "selected": 80} for case in p["cases"]})
    plan = c.create_plan(p, digest(p), profile, digest(profile))
    return p, digest(p), profile, digest(profile), plan, digest(plan), s, digest(s)


def receive(conn):
    def exact(n):
        data = b""
        while len(data) < n:
            part = conn.recv(n - len(data))
            if not part:
                raise EOFError
            data += part
        return data
    return json.loads(exact(struct.unpack("<I", exact(4))[0]))


def send(conn, obj=None, raw=None):
    if raw is None:
        raw = c.canonical(obj)
    frame = struct.pack("<I", len(raw)) + raw
    # Fragments split the length prefix and body; the client must read exactly.
    conn.sendall(frame[:2])
    conn.sendall(frame[2:7])
    conn.sendall(frame[7:])


class Peer:
    token = "synthetic-private-credential-never-in-evidence"

    def __init__(self, endpoint, data, fault=None):
        # Real connected local stream sockets without needing bind/listen rights.
        self.client, self.socket = socket.socketpair()
        self.socket.settimeout(3)
        self.data, self.fault = data, fault
        self.requests, self.errors = [], []
        self.thread = threading.Thread(target=self.run, daemon=True)

    def __enter__(self):
        self.patch = mock.patch.object(collector.Wire, "connect", return_value=self.client)
        self.patch.start()
        self.thread.start()
        return self

    def __exit__(self, *_):
        self.thread.join(4)
        self.patch.stop()
        self.client.close()
        self.socket.close()
        if self.thread.is_alive():
            raise AssertionError("peer did not stop")
        if self.errors:
            raise self.errors[0]

    def run(self):
        roster = {"type": "models_response", "models": [
            {"model_id": "test-model", "handle_id": 71, "state": "ready",
             "format": "gguf", "avg_latency_ms": 0.5}]}
        plan = self.data[4]
        cases = {case["case_sha256"]: case for case in self.data[0]["cases"]}
        try:
            with self.socket as conn:
                conn.settimeout(3)
                auth = receive(conn)
                assert auth == {"type": "handshake", "protocol_version": "V1", "token": self.token}
                send(conn, {"type": "handshake_ack", "session_id": "test", "protocol_version":
                            "V2" if self.fault == "auth" else "V1"})
                if self.fault == "auth":
                    return
                index = 0
                while True:
                    msg = receive(conn)
                    if msg["type"] == "models_request":
                        if self.fault == "roster" and index:
                            roster["models"][0]["handle_id"] = 72
                        send(conn, roster)
                        continue
                    cell = plan["schedule"][index]
                    case = cases[cell["case_sha256"]]
                    assert msg["type"] == "inference_request"
                    assert msg["model_id"] == "test-model"
                    assert msg["prompt"] == case["arms"][cell["arm"]][0]["content"]
                    assert msg["parameters"] == {"stream": True, "max_tokens": 8, "temperature": 0,
                                                 "top_p": 1, "top_k": 1, "timeout_ms": self.data[6]["timeout_ms"]}
                    rid = msg["request_id"]
                    assert rid == int(cell["tag"][:16], 16)
                    self.requests.append(rid)
                    index += 1
                    chunk = {"type": "stream_chunk", "request_id": rid, "token": 0,
                             "is_final": False, "text": str(case["expected"]), "error": None}
                    if self.fault == "wrong-id":
                        chunk["request_id"] += 1
                    if self.fault == "incorrect":
                        chunk["text"] = str(11 if case["expected"] != 11 else 12)
                    if self.fault == "non-numeric-answer":
                        chunk["text"] = "synthetic private-looking response"
                    if self.fault == "out-of-domain-answer":
                        chunk["text"] = "867530901234"
                    if self.fault == "raw-token":
                        chunk["token"] = 14
                    if self.fault == "echo":
                        chunk["text"] = self.token
                    if self.fault == "frame":
                        conn.sendall(struct.pack("<I", collector.MAX_FRAME + 1))
                        return
                    if self.fault == "duplicate":
                        send(conn, raw=b'{"type":"stream_chunk","type":"stream_chunk"}')
                        return
                    if self.fault == "nonfinite":
                        send(conn, raw=b'{"type":"stream_chunk","extra":1e9999}')
                        return
                    if self.fault == "text-cap":
                        chunk["text"] = "🧪" * (collector.MAX_TEXT // 4 + 1)
                    if self.fault == "deadline":
                        time.sleep(0.2)
                        return
                    send(conn, chunk)
                    if self.fault in ("wrong-id", "raw-token", "echo", "disconnect", "text-cap"):
                        return
                    final = dict(chunk, is_final=True, text="", finish_reason="stop",
                                 prompt_tokens=cell["expected_prompt_tokens"], completion_tokens=2)
                    if self.fault == "length-answer":
                        final["finish_reason"] = "length"
                    if self.fault == "missing":
                        final.pop("prompt_tokens")
                    if self.fault == "count":
                        final["prompt_tokens"] += 1
                    if self.fault == "cancel":
                        final.update(error="cancelled", finish_reason="cancelled")
                    send(conn, final)
                    if self.fault in ("missing", "count", "cancel"):
                        return
        except EOFError:
            return
        except BaseException as error:
            self.errors.append(error)


@unittest.skipUnless(hasattr(socket, "AF_UNIX"), "requires Unix sockets")
class CollectTests(unittest.TestCase):
    def run_case(self, fault=None):
        data = inputs(timeout_ms=60 if fault == "deadline" else 1500)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            endpoint, out = root / "peer.sock", root / "evidence"
            with Peer(endpoint, data, fault) as peer:
                complete = collector.collect(*data, endpoint_for_test(endpoint), out, Peer.token)
            files = {p.name: p.read_bytes() for p in out.iterdir()}
            self.assertNotIn(Peer.token.encode(), b"".join(files.values()))
            bundle = json.loads(files["captures.json"])
            report = json.loads(files["report.json"])
            result = json.loads(files["result.json"])
            self.assertEqual(result["captures_sha256"], c.hash_bytes(files["captures.json"]))
            self.assertEqual(report["status"], "HOLD")
            self.assertFalse(report["release_authorized"])
            self.assertEqual(report["native_ttft"], "NOT_OBSERVED")
            self.assertEqual(report["external_comparator"], "NOT_RUN")
            self.assertEqual(report["cache_conditions"], "PLANNED_LABELS_ONLY_NOT_OBSERVED")
            self.assertEqual(json.loads(files["collection.json"])["cache_state"], "NOT_OBSERVED")
            for cap in bundle["captures"]:
                self.assertEqual(cap["cache_evidence_sha256"],
                                 c.hash_bytes(files[cap["tag"] + ".observation.json"]))
                self.assertIsNone(cap["prefill_after_ns"])
                self.assertIsNone(cap["peak_working_set_bytes"])
                self.assertFalse(cap["phase_serial_attested"])
            return complete, bundle["captures"], report, peer.requests

    @unittest.skipIf(os.name == "nt", "Unix socket pathname only")
    def test_path_connection_when_available(self):
        with tempfile.TemporaryDirectory() as tmp:
            endpoint = str(Path(tmp) / "peer.sock")
            try:
                listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            except PermissionError:
                self.skipTest("executor denies addressable AF_UNIX socket creation")
            with listener:
                listener.bind(endpoint)
                listener.listen(1)
                with collector.Wire(endpoint, 1) as wire:
                    with listener.accept()[0] as server:
                        wire.send({"type": "ping"}, time.monotonic() + 1)
                        self.assertEqual(receive(server), {"type": "ping"})

    def test_complete_real_transport(self):
        complete, captures, report, ids = self.run_case()
        self.assertTrue(complete)
        self.assertEqual(len(captures), 8)
        self.assertEqual(len(ids), len(set(ids)))
        self.assertTrue(report["metadata_complete"])
        self.assertTrue(all(cap["first_byte_ns"] is not None for cap in captures))

    def test_auth_fail_no_inference(self):
        complete, captures, _, ids = self.run_case("auth")
        self.assertFalse(complete)
        self.assertEqual(captures, [])
        self.assertEqual(ids, [])

    def test_failed_frames_stop_without_retry(self):
        for fault in ("wrong-id", "raw-token", "echo", "frame", "duplicate", "nonfinite", "text-cap", "missing",
                      "deadline", "disconnect", "cancel", "roster"):
            with self.subTest(fault=fault):
                complete, captures, report, ids = self.run_case(fault)
                self.assertFalse(complete)
                self.assertEqual(len(ids), 1)
                self.assertEqual(len(captures), 1)
                self.assertEqual(captures[0]["exit_code"], 1)
                self.assertEqual(len(report["missing_tags"]), 7)

    def test_token_mismatch_stops_and_is_not_scored(self):
        complete, captures, report, ids = self.run_case("count")
        self.assertFalse(complete)
        self.assertEqual(len(ids), 1)
        self.assertIn("accepted-context-mismatch-or-truncation",
                      report["capture_flags"][captures[0]["tag"]])

    def test_preflight_and_exclusive_output(self):
        data = list(inputs())
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            out = root / "out"
            data[4]["schedule"][0]["tag"] = "b"*32
            with self.assertRaises(ValueError):
                collector.collect(*data, str(root/"nonexistent"), out, Peer.token)
            self.assertFalse(out.exists())
            data = list(inputs())
            data[2]["accepted_counts"][data[0]["cases"][0]["case_sha256"]]["full"] = 4096
            data[3] = c.hash_bytes(c.canonical(data[2]))
            data[4] = c.create_plan(*data[:4])
            data[5] = c.hash_bytes(c.canonical(data[4]))
            with self.assertRaisesRegex(ValueError, "context-overflow"):
                collector.collect(*data, str(root/"nonexistent"), out, Peer.token)
            self.assertFalse(out.exists())
            out.mkdir()
            with self.assertRaises(FileExistsError):
                collector.collect(*inputs(), endpoint_for_test(root/"nonexistent"), out, Peer.token)

    def test_campaign_cell_cap(self):
        data = inputs(cases=129)
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "out"
            with self.assertRaisesRegex(ValueError, "cell limit"):
                collector.collect(*data, "/nonexistent", out, Peer.token)
            self.assertFalse(out.exists())

    def test_settings_pin_and_local_only(self):
        data = list(inputs())
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)/"out"
            data[7] = "b"*64
            with self.assertRaisesRegex(ValueError, "settings"):
                collector.collect(*data, "/nonexistent", out, Peer.token)
            with self.assertRaisesRegex(ValueError, "local (Unix|Windows)"):
                collector.collect(*inputs(), "tcp://external", out, Peer.token)
            self.assertFalse(out.exists())


if __name__ == "__main__":
    unittest.main()
