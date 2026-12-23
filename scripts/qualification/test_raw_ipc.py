"""Wire-shape and failure controls for the raw IPC client (no daemon needed)."""
import io
import json
import struct
import unittest
from unittest.mock import patch

import raw_ipc


class Duplex(io.BytesIO):
    """Records what the client writes; serves queued reply frames."""
    def __init__(self, replies):
        super().__init__(b"".join(replies))
        self.sent = b""

    def write(self, data):
        self.sent += data
        return len(data)


def frame(message):
    body = json.dumps(message).encode()
    return struct.pack("<I", len(body)) + body


ENV = {"GG_CORE_SOCKET_PATH": "unused", "CORE_AUTH_TOKEN": "t" * 64}


class Exchange(unittest.TestCase):
    def test_request_is_length_prefixed_json(self):
        stream = Duplex([frame({"type": "x"})])
        self.assertEqual(raw_ipc.exchange(stream, {"type": "ping"}), {"type": "x"})
        self.assertEqual(stream.sent, frame({"type": "ping"}))

    def test_closed_oversized_and_non_object_replies_fail(self):
        cases = {"raw-ipc-closed": struct.pack("<I", 9) + b"{}",
                 "raw-ipc-reply-too-large": struct.pack("<I", raw_ipc.MAX_REPLY + 1),
                 "raw-ipc-reply-shape": frame([1])}
        for code, raw in cases.items():
            with self.assertRaisesRegex(raw_ipc.RawIpcError, code):
                raw_ipc.exchange(Duplex([raw]), {"type": "ping"})


class Session(unittest.TestCase):
    def run_session(self, replies, **kw):
        stream = Duplex(replies)
        with patch.object(raw_ipc, "_connect", return_value=stream):
            return raw_ipc.session(ENV, [{"type": "a"}, {"type": "b"}], **kw), stream

    def test_handshake_first_then_messages_in_order(self):
        out, stream = self.run_session([frame({"type": "handshake_ack"}), frame({"n": 1}),
                                        frame({"n": 2})])
        self.assertEqual(out, [{"n": 1}, {"n": 2}])
        first = json.loads(stream.sent[4:4 + struct.unpack("<I", stream.sent[:4])[0]])
        self.assertEqual(first, {"type": "handshake", "token": "t" * 64})

    def test_unauthenticated_session_sends_no_token(self):
        out, stream = self.run_session([frame({"n": 1}), frame({"n": 2})], authenticate=False)
        self.assertEqual(out, [{"n": 1}, {"n": 2}])
        self.assertNotIn(b"handshake", stream.sent)
        self.assertNotIn(b"t" * 64, stream.sent)

    def test_refused_handshake_and_transport_errors_are_coded(self):
        with self.assertRaisesRegex(raw_ipc.RawIpcError, "raw-ipc-handshake-refused"):
            self.run_session([frame({"type": "error", "code": 401})])
        with patch.object(raw_ipc, "_connect", side_effect=OSError("secret path")):
            with self.assertRaisesRegex(raw_ipc.RawIpcError, "^raw-ipc-transport$"):
                raw_ipc.session(ENV, [{"type": "a"}])

    def test_hung_daemon_is_a_timeout_not_a_hang(self):
        import threading
        gate = threading.Event()
        self.addCleanup(gate.set)
        def hang(_path):
            gate.wait()
            raise OSError("released")
        with patch.object(raw_ipc, "_connect", side_effect=hang):
            with self.assertRaisesRegex(raw_ipc.RawIpcError, "raw-ipc-timeout"):
                raw_ipc.session(ENV, [{"type": "a"}], timeout=0.2)


if __name__ == "__main__":
    unittest.main()
