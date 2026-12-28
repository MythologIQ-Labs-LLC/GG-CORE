"""Model-free process-boundary controls; native Windows smoke is conditional."""
import io
import json
import os
from pathlib import Path
import queue
import struct
import sys
import tempfile
import threading
import time
import unittest
from unittest import mock

import paired_collect as collector
import paired_custody as c
import pipe_broker as b
from test_paired_collect import inputs, Peer

ROOT = Path(__file__).resolve().parent
PIPE = r"\\.\pipe\gg-core-321-test"


class Echo:
    """Fake blocking byte handle, deliberately partial writes and reads."""
    def __init__(self, mode):
        self.mode = mode
        self.pending = bytearray()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        return False

    def flush(self):
        pass

    def write(self, data):
        if self.mode == "write-stall":
            time.sleep(10)
        if self.mode == "write-error":
            raise OSError("never report raw error")
        if self.mode == "zero-write":
            return 0
        count = min(len(data), 3)
        self.pending.extend(data[:count])
        return count

    def read(self, count):
        if self.mode == "read-stall":
            time.sleep(10)
        if self.mode == "read-error":
            raise OSError("never report raw error")
        if self.mode == "trickle":
            time.sleep(0.04)
        count = min(count, len(self.pending), 2)
        result = bytes(self.pending[:count])
        del self.pending[:count]
        return result


class SyntheticV1(Echo):
    """Exact predeclared fake daemon; no GG-CORE runtime or model."""
    def __init__(self, mode):
        super().__init__(mode)
        self.data = inputs()
        self.incoming = bytearray()
        self.index = 0
        self.auth = False

    def write(self, data):
        count = min(len(data), 31)  # real parent->child protocol, partial daemon writes
        self.incoming.extend(data[:count])
        while len(self.incoming) >= 4:
            size = struct.unpack("<I", self.incoming[:4])[0]
            if len(self.incoming) < 4 + size:
                break
            msg = json.loads(self.incoming[4:4+size])
            del self.incoming[:4+size]
            self.handle(msg)
        return count

    def send(self, msg):
        payload = c.canonical(msg)
        self.pending.extend(struct.pack("<I", len(payload)) + payload)

    def handle(self, msg):
        if not self.auth:
            assert msg == {"type": "handshake", "token": Peer.token, "protocol_version": "V1"}
            self.auth = True
            self.send({"type": "handshake_ack", "session_id": "synthetic", "protocol_version": "V1"})
        elif msg["type"] == "models_request":
            self.send({"type": "models_response", "models": [
                {"model_id": "test-model", "handle_id": 71, "state": "ready", "format": "gguf"}]})
        else:
            cell = self.data[4]["schedule"][self.index]
            case = next(x for x in self.data[0]["cases"] if x["case_sha256"] == cell["case_sha256"])
            rid = int(cell["tag"][:16], 16)
            assert msg["type"] == "inference_request" and msg["request_id"] == rid
            assert msg["prompt"] == case["arms"][cell["arm"]][0]["content"]
            assert msg["parameters"]["stream"] is True
            self.index += 1
            self.send({"type": "stream_chunk", "request_id": rid, "token": 0,
                       "is_final": False, "text": str(case["expected"])})
            self.send({"type": "stream_chunk", "request_id": rid, "token": 0,
                       "is_final": True, "text": "", "finish_reason": "stop",
                       "prompt_tokens": cell["expected_prompt_tokens"], "completion_tokens": 2})


def worker_main(mode):
    if "CORE_AUTH_TOKEN" in os.environ:
        return 1
    if mode == "bad-reply":
        b._write_all(sys.stdout.buffer, b._HEADER.pack(b"K", 1))
        return 0

    def opener():
        if mode == "open-stall":
            time.sleep(10)
        if mode == "open-error":
            raise OSError("never report raw error")
        return SyntheticV1(mode) if mode == "v1" else Echo(mode)

    return b.serve(opener, sys.stdin.buffer, sys.stdout.buffer)


def argv(mode):
    code = ("import sys;sys.path.insert(0," + repr(str(ROOT)) + ");"
            "from test_pipe_broker import worker_main;sys.exit(worker_main(sys.argv[1]))")
    return [sys.executable, "-I", "-S", "-u", "-c", code, mode]


class BrokerTests(unittest.TestCase):
    def start(self, mode="echo"):
        stream = b.BrokerStream(argv(mode), 4)
        self.addCleanup(stream.close)
        return stream

    def assert_poisoned(self, stream):
        self.assertTrue(stream.closed)
        self.assertIsNotNone(stream._proc.poll(), "child not reaped")
        self.assertFalse(stream._thread.is_alive(), "relay still alive")
        with self.assertRaises(OSError):
            stream.sendall(b"retry")

    def test_endpoint_validation(self):
        for endpoint in (PIPE, r"\\.\PIPE\GG-CORE_321.test"):
            self.assertTrue(b.local_pipe(endpoint))
        for endpoint in (r"\\remote\pipe\gg", r"\\?\pipe\gg", r"\\.\pipe\..\gg",
                         r"\\.\pipe\gg:stream", r"\\.\pipe\gg\nested", PIPE[:-len("gg-core-321-test")],
                         "C:/gg", "/tmp/socket", r"\\.\pipe\gg" + "\x00", "tcp://host"):
            with self.subTest(endpoint=endpoint):
                self.assertFalse(b.local_pipe(endpoint))
        with mock.patch.object(collector.os, "name", "nt"):
            self.assertEqual(collector.transport_name(PIPE), "WINDOWS_NAMED_PIPE_BROKER")
            with self.assertRaisesRegex(ValueError, "local Windows"):
                collector.transport_name(r"\\remote\pipe\gg")

    def test_dispatches_local_pipe_only(self):
        with mock.patch.object(collector.os, "name", "nt"), mock.patch.object(
                b.BrokerStream, "connect", return_value=object()) as connect:
            collector.Wire(PIPE, 1)
            connect.assert_called_once_with(PIPE, 1)

    def test_real_subprocess_partial_io_and_environment(self):
        with mock.patch.dict(os.environ, {"CORE_AUTH_TOKEN": "must-not-inherit"}):
            stream = self.start()
        stream.sendall(b"hello world")
        result = bytearray()
        while len(result) < 11:
            result.extend(stream.recv(11 - len(result)))
        self.assertEqual(bytes(result), b"hello world")
        stream.close()
        self.assert_poisoned(stream)

    def test_open_timeout_reaps_without_reconnect(self):
        created = []
        original = b.subprocess.Popen
        def track(*args, **kwargs):
            proc = original(*args, **kwargs)
            created.append(proc)
            return proc
        with mock.patch.object(b.subprocess, "Popen", side_effect=track):
            start = time.monotonic()
            with self.assertRaises(TimeoutError):
                b.BrokerStream(argv("open-stall"), 0.15)
            self.assertLess(time.monotonic() - start, 3)
        self.assertEqual(len(created), 1)
        self.assertIsNotNone(created[0].poll())

    def test_relay_io_timeout_reaps_and_poison(self):
        for mode, command in (("read-stall", lambda s: s.recv(1)),
                              ("write-stall", lambda s: s.sendall(b"abc"))):
            with self.subTest(mode=mode):
                stream = self.start(mode)
                stream.settimeout(0.12)
                start = time.monotonic()
                with self.assertRaises(TimeoutError):
                    command(stream)
                self.assertLess(time.monotonic() - start, 3)
                self.assert_poisoned(stream)

    def test_open_and_malformed_ready_fail_closed(self):
        for mode in ("open-error", "bad-reply"):
            with self.subTest(mode=mode):
                with self.assertRaises(OSError):
                    b.BrokerStream(argv(mode), 4)

    def test_relay_read_write_errors_poison(self):
        for mode in ("read-error", "write-error", "zero-write"):
            with self.subTest(mode=mode):
                stream = self.start(mode)
                with self.assertRaisesRegex(OSError, "broker interrupted"):
                    stream.recv(1) if mode == "read-error" else stream.sendall(b"x")
                self.assert_poisoned(stream)

    def test_eof_poison(self):
        stream = self.start()
        self.assertEqual(stream.recv(1), b"")
        self.assert_poisoned(stream)

    def test_absolute_frame_deadline_not_per_chunk(self):
        stream = self.start("trickle")
        # Send a valid wire message to the fake echo stream. Intermittent
        # bytes arrive but the collector's original frame deadline must win.
        with mock.patch.object(collector.Wire, "connect", return_value=stream):
            with collector.Wire("/synthetic", 1) if os.name != "nt" else collector.Wire(PIPE, 1) as wire:
                wire.send({"type": "ping", "contents": "time"}, time.monotonic() + 1)
                with self.assertRaises(TimeoutError):
                    wire.receive(time.monotonic() + 0.12)
        self.assert_poisoned(stream)

    def test_ready_late_io_cannot_bypass_frame_deadline(self):
        class Late:
            def settimeout(self, _):
                pass
            def recv(self, _):
                time.sleep(0.04)
                return b"x"
            def sendall(self, _):
                time.sleep(0.04)
            def close(self):
                pass
        name = PIPE if os.name == "nt" else "/synthetic"
        with mock.patch.object(collector.Wire, "connect", return_value=Late()):
            with collector.Wire(name, 1) as wire:
                with self.assertRaises(TimeoutError):
                    wire.read_exact(1, time.monotonic() + 0.01)
                with self.assertRaises(TimeoutError):
                    wire.send({"type": "ping"}, time.monotonic() + 0.01)

    def test_bounds_before_relay(self):
        stream = self.start()
        for size in (0, -1, b.MAX_TRANSFER + 1):
            with self.assertRaises(ValueError):
                stream.recv(size)
        with self.assertRaises(ValueError):
            stream.sendall(b"")
        stream.sendall(b"ok")
        self.assertEqual(stream.recv(2), b"ok")

    def test_serve_rejects_unknown_opcode_and_size(self):
        for packet in (b._HEADER.pack(b"X", 1), b._HEADER.pack(b"W", 0),
                       b._HEADER.pack(b"R", b.MAX_TRANSFER + 1)):
            out = io.BytesIO()
            self.assertEqual(b.serve(lambda: Echo("echo"), io.BytesIO(packet), out), 1)
            self.assertEqual(out.getvalue(), b._HEADER.pack(b"K", 0))

    def test_full_synthetic_collection_through_process_relay(self):
        stream = self.start("v1")
        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(
                collector, "transport_name", return_value="WINDOWS_NAMED_PIPE_BROKER"), mock.patch.object(
                collector.Wire, "connect", return_value=stream):
            out = Path(tmp) / "results"
            self.assertTrue(collector.collect(*inputs(), PIPE, out, Peer.token))
            artifacts = {p.name: p.read_bytes() for p in out.iterdir()}
            self.assertNotIn(Peer.token.encode(), b"".join(artifacts.values()))
            report = json.loads(artifacts["report.json"])
            collection = json.loads(artifacts["collection.json"])
            result = json.loads(artifacts["result.json"])
            self.assertEqual(collection["transport"], "WINDOWS_NAMED_PIPE_BROKER")
            self.assertEqual(report["transport"], "WINDOWS_NAMED_PIPE_BROKER")
            self.assertEqual(report["status"], "HOLD")
            self.assertFalse(report["release_authorized"])
            self.assertEqual(report["native_ttft"], "NOT_OBSERVED")
            self.assertEqual(result["observed_cells"], 8)
        self.assert_poisoned(stream)


@unittest.skipUnless(os.name == "nt", "native Windows named-pipe smoke not run here")
class WindowsSmoke(unittest.TestCase):
    def test_local_named_pipe_one_round_trip(self):
        # Test-owned named-pipe server process, not GG-CORE. A readiness
        # watchdog and process termination bound the test itself.
        import uuid
        name = r"\\.\pipe\gg-core-321-" + uuid.uuid4().hex
        code = """
import ctypes as C, sys
from ctypes import wintypes as W
k=C.WinDLL("kernel32",use_last_error=True)
create=k.CreateNamedPipeW
create.argtypes=[W.LPCWSTR,W.DWORD,W.DWORD,W.DWORD,W.DWORD,W.DWORD,W.DWORD,C.c_void_p]
create.restype=W.HANDLE
h=create(sys.argv[1],0x00080003,0x8,1,4096,4096,1000,None)
if h in (None,C.c_void_p(-1).value): sys.exit(1)
connect=k.ConnectNamedPipe
connect.argtypes=[W.HANDLE,C.c_void_p]
connect.restype=W.BOOL
read=k.ReadFile
read.argtypes=[W.HANDLE,C.c_void_p,W.DWORD,C.POINTER(W.DWORD),C.c_void_p]
read.restype=W.BOOL
write=k.WriteFile
write.argtypes=read.argtypes
write.restype=W.BOOL
close=k.CloseHandle
close.argtypes=[W.HANDLE]
close.restype=W.BOOL
sys.stdout.buffer.write(b"R");sys.stdout.buffer.flush()
try:
    if not connect(h,None) and C.get_last_error()!=535: sys.exit(2)
    received=bytearray();n=W.DWORD()
    while len(received)<5:
        buf=C.create_string_buffer(5-len(received))
        if not read(h,buf,len(buf),C.byref(n),None) or not n.value: sys.exit(3)
        received.extend(buf.raw[:n.value])
    if received!=b"hello": sys.exit(3)
    offset=0
    while offset<5:
        buf=C.create_string_buffer(bytes(received[offset:]))
        if not write(h,buf,5-offset,C.byref(n),None) or not n.value: sys.exit(4)
        offset+=n.value
    # Flush server output before closing, or the reader may lose it.
    flush=k.FlushFileBuffers
    flush.argtypes=[W.HANDLE];flush.restype=W.BOOL
    if not flush(h): sys.exit(5)
finally:
    close(h)
"""
        proc = b.subprocess.Popen([sys.executable, "-I", "-S", "-u", "-c", code, name],
                                  stdout=b.subprocess.PIPE, stderr=b.subprocess.DEVNULL, bufsize=0)
        ready = queue.Queue()
        waiter = threading.Thread(target=lambda: ready.put(proc.stdout.read(1)), daemon=True)
        waiter.start()
        stream = None
        try:
            self.assertEqual(ready.get(timeout=5), b"R")
            stream = b.BrokerStream.connect(name, 3)
            stream.sendall(b"hello")
            response = bytearray()
            while len(response) < 5:
                part = stream.recv(5 - len(response))
                self.assertTrue(part)
                response.extend(part)
            self.assertEqual(bytes(response), b"hello")
            self.assertEqual(proc.wait(timeout=3), 0)
        finally:
            if stream is not None:
                stream.close()
            if proc.poll() is None:
                proc.kill()
            proc.wait(timeout=3)
            waiter.join(timeout=3)
            proc.stdout.close()


if __name__ == "__main__":
    unittest.main()
