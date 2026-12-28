"""Wire-shape and failure controls for the raw IPC client (no daemon needed)."""
import io
import json
import struct
import threading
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
        out, stream = self.run_session([frame({"type": "handshake_ack", "session_id": "session", "protocol_version": "V1"}),
                                        frame({"type": "reply", "n": 1}), frame({"type": "reply", "n": 2})])
        self.assertEqual(out, [{"type": "reply", "n": 1}, {"type": "reply", "n": 2}])
        first = json.loads(stream.sent[4:4 + struct.unpack("<I", stream.sent[:4])[0]])
        self.assertEqual(first, {"type": "handshake", "token": "t" * 64, "protocol_version": "V1"})

    def test_unauthenticated_session_sends_no_token(self):
        out, stream = self.run_session([frame({"type": "reply", "n": 1}), frame({"type": "reply", "n": 2})], authenticate=False)
        self.assertEqual(out, [{"type": "reply", "n": 1}, {"type": "reply", "n": 2}])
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


class StrictTransport(unittest.TestCase):
    def test_ambiguous_and_nonfinite_json(self):
        for payload in (b'{"type":"x","type":"y"}',b'{"type":"x","n":NaN}',
                        b'{"type":"x","n":1e999}',b'{"type":"x","nested":{"a":1,"a":2}}',
                        b'{"type":"x","n":"\xff"}'):
            raw=struct.pack("<I",len(payload))+payload
            with self.subTest(payload=payload),self.assertRaisesRegex(raw_ipc.RawIpcError,"raw-ipc-reply-json"):
                raw_ipc.receive(Duplex([raw]))
        for raw in (struct.pack("<I",0),frame({}),frame({"type":""})):
            with self.assertRaisesRegex(raw_ipc.RawIpcError,"raw-ipc-reply-shape"):
                raw_ipc.receive(Duplex([raw]))

    def test_full_frame_written_despite_short_writes(self):
        class Short(Duplex):
            def write(self,data):
                return super().write(data[:3])
        stream=Short([])
        raw_ipc.send(stream,{"type":"ping","text":"test"})
        self.assertEqual(stream.sent,frame({"type":"ping","text":"test"}))
        class Zero(Duplex):
            def write(self,data):
                return 0
        with self.assertRaisesRegex(raw_ipc.RawIpcError,"raw-ipc-short-write"):
            raw_ipc.send(Zero([]),{"type":"ping"})
        with self.assertRaisesRegex(raw_ipc.RawIpcError,"raw-ipc-request-shape"):
            raw_ipc.send(Duplex([]),{"type":"ping","number":float("nan")})

    def test_exact_v1_typed_negotiation(self):
        good={"type":"handshake_ack","session_id":"s","protocol_version":"V1","features":["typed_inference_v1"]}
        raw_ipc.require_handshake(good,True)
        for change in ({"protocol_version":"V2"},{"session_id":""},{"session_id":True}):
            with self.assertRaisesRegex(raw_ipc.RawIpcError,"raw-ipc-handshake-refused"):
                raw_ipc.require_handshake(dict(good,**change),True)
        for features in (None,"typed_inference_v1",["not_typed_inference_v1"],["typed_inference_v1",True],
                         ["typed_inference_v1","typed_inference_v1"]):
            with self.assertRaisesRegex(raw_ipc.RawIpcError,"raw-ipc-typed-feature-absent"):
                raw_ipc.require_handshake(dict(good,features=features),True)

    def test_pipeline_sends_both_frames_before_reading(self):
        handshake={"type":"handshake_ack","session_id":"s","protocol_version":"V1","features":["typed_inference_v1"]}
        h=frame({"type":"handshake","token":ENV["CORE_AUTH_TOKEN"],"protocol_version":"V1"})
        a,b=frame({"type":"a"}),frame({"type":"b"})
        class Ordered(Duplex):
            def read(self,size):
                if self.tell() >= len(frame(handshake)):
                    if self.sent != h+a+b:
                        raise AssertionError("not pipelined")
                return super().read(size)
        stream=Ordered([frame(handshake),frame({"type":"second"}),frame({"type":"first"})])
        with patch.object(raw_ipc,"_connect",return_value=stream):
            replies=raw_ipc.session(ENV,[{"type":"a"},{"type":"b"}],require_typed=True,pipelined=True)
        self.assertEqual(replies,[{"type":"second"},{"type":"first"}])

    def test_bounded_session_and_local_endpoint(self):
        for kwargs in ({"timeout":0},{"timeout":901},{"timeout":float("nan")},
                       {"authenticate":False,"require_typed":True},{"pipelined":True}):
            with self.assertRaisesRegex(raw_ipc.RawIpcError,"raw-ipc-invalid-session"):
                raw_ipc.session(ENV,[{"type":"a"}],**kwargs)
        with self.assertRaisesRegex(raw_ipc.RawIpcError,"raw-ipc-local-endpoint-required"):
            raw_ipc._connect("relative.sock")

    def test_timeout_prevents_next_message_after_delayed_response(self):
        waiting,release,closed=threading.Event(),threading.Event(),threading.Event()
        self.addCleanup(release.set)
        class Delayed(Duplex):
            def read(self,size):
                waiting.set()
                release.wait(2)
                return super().read(size)
            def close(self):
                closed.set()
                super().close()
        stream=Delayed([frame({"type":"reply"})])
        with patch.object(raw_ipc,"_connect",return_value=stream):
            with self.assertRaisesRegex(raw_ipc.RawIpcError,"raw-ipc-timeout"):
                raw_ipc.session(ENV,[{"type":"a"},{"type":"b"}],authenticate=False,timeout=0.1)
            self.assertTrue(waiting.is_set())
            release.set()
            self.assertTrue(closed.wait(2))
        self.assertEqual(stream.sent,frame({"type":"a"}))


if __name__ == "__main__":
    unittest.main()
