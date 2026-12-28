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



class CrossConnection(unittest.TestCase):
    work = {"type": "typed_inference_request", "request_id": 601,
            "task": "embedding", "model_id": "embed",
            "input": {"texts": ["a", "b"]}, "timeout_ms": 60000}
    duplicate = dict(work, input={"text": ""})
    owner_recovery = dict(work, request_id=603, input={"text": "a"})
    foreign_recovery = dict(work, request_id=604, task="text_classification",
                            model_id="classifier", input={"text": "a"})

    @staticmethod
    def handshake(s):
        return {"type": "handshake_ack", "session_id": s,
                "protocol_version": "V1", "features": ["typed_inference_v1"]}

    @staticmethod
    def ack(rid, value=False):
        return {"type": "cancel_response", "request_id": rid, "cancelled": value}

    @staticmethod
    def terminal(rid):
        return {"type": "typed_inference_response", "request_id": rid,
                "result": {"kind": "embedding_batch"}}

    def invoke(self, **kwargs):
        return raw_ipc.cancel_isolation(ENV, self.work, 602, self.duplicate,
                                        self.owner_recovery, self.foreign_recovery, **kwargs)

    def streams(self, *, early=False, foreign_ack=None, alias=False):
        terminal = self.terminal(601)
        witness = ({"type": "typed_inference_response", "request_id": 601,
                    "error_code": "input_invalid", "error": "text cannot be empty"} if early
                   else {"type": "error", "code": 409, "message": "Duplicate active request ID"})
        owner_replies = ([terminal, self.ack(602), witness] if early else
                         [self.ack(602), witness, terminal])
        return (Duplex([frame(x) for x in [self.handshake("A"), *owner_replies,
                                         self.terminal(603)]]),
                Duplex([frame(x) for x in [self.handshake("A" if alias else "B"),
                                          foreign_ack if foreign_ack is not None else self.ack(601),
                                          self.terminal(604)]]))

    def test_two_ordered_real_frame_transcripts(self):
        for early in (False, True):
            owner, foreign = self.streams(early=early)
            log = []
            send, receive = raw_ipc.send, raw_ipc.receive
            def sent(stream, msg):
                send(stream, msg)
                log.append(("sent", "owner" if stream is owner else "foreign", msg))
            def received(stream):
                msg = receive(stream)
                log.append(("received", "owner" if stream is owner else "foreign", msg))
                return msg
            with self.subTest(early=early), patch.object(raw_ipc, "_connect", side_effect=[owner,foreign]) as connect,                     patch.object(raw_ipc, "send", side_effect=sent),                     patch.object(raw_ipc, "receive", side_effect=received):
                out = self.invoke()
                self.assertEqual(connect.call_count,2)
            self.assertTrue(out["distinct_sessions"])
            self.assertEqual(out["early_terminal"],early)
            self.assertEqual(len(out["owner_replies"]),2)
            order = [
                ("sent","owner",self.work),
                ("sent","owner",{"type":"cancel_request","request_id":602}),
                ("received","owner",self.ack(602)),
                ("sent","foreign",{"type":"cancel_request","request_id":601}),
                ("received","foreign",self.ack(601)),
                ("sent","owner",self.duplicate),
                ("sent","owner",self.owner_recovery),
                ("sent","foreign",self.foreign_recovery),
            ]
            self.assertEqual(sorted(log.index(event) for event in order),
                             [log.index(event) for event in order])
            self.assertTrue(owner.closed and foreign.closed)

    def test_refuse_session_alias_before_work(self):
        owner, foreign = self.streams(alias=True)
        with patch.object(raw_ipc,"_connect",side_effect=[owner,foreign]):
            with self.assertRaisesRegex(raw_ipc.RawIpcError,"isolation-session-alias"):
                self.invoke()
        self.assertNotIn(frame(self.work),owner.sent)
        self.assertNotIn(b"cancel_request",foreign.sent)

    def test_bad_foreign_ack_blocks_duplicate_and_recovery(self):
        for bad in (self.ack(601,True),self.ack(602),self.ack(True)):
            owner,foreign=self.streams(foreign_ack=bad)
            with self.subTest(bad=bad),patch.object(raw_ipc,"_connect",side_effect=[owner,foreign]):
                with self.assertRaisesRegex(raw_ipc.RawIpcError,"cancel-noop"):
                    self.invoke()
            self.assertNotIn(frame(self.duplicate),owner.sent)
            self.assertNotIn(frame(self.owner_recovery),owner.sent)
            self.assertNotIn(frame(self.foreign_recovery),foreign.sent)

    def test_timeout_never_submits_duplicate_after_late_ack(self):
        owner, _ = self.streams()
        waiting, release, closed = threading.Event(), threading.Event(), threading.Event()
        self.addCleanup(release.set)
        a = frame(self.handshake("B"))
        class Delay(Duplex):
            def read(self,size):
                if self.tell() >= len(a):
                    waiting.set()
                    release.wait(2)
                return super().read(size)
            def close(self):
                closed.set()
                super().close()
        foreign=Delay([a,frame(self.ack(601)),frame(self.terminal(604))])
        with patch.object(raw_ipc,"_connect",side_effect=[owner,foreign]):
            with self.assertRaisesRegex(raw_ipc.RawIpcError,"raw-ipc-timeout"):
                self.invoke(timeout=0.1)
            self.assertTrue(waiting.is_set())
            release.set()
            self.assertTrue(closed.wait(2))
        self.assertNotIn(frame(self.duplicate),owner.sent)
        self.assertNotIn(frame(self.owner_recovery),owner.sent)

    def test_only_invalid_duplicate_and_distinct_ids_accepted(self):
        for duplicate, fence in ((self.work,602),(self.duplicate,601),
                                  (dict(self.duplicate,model_id="other"),602)):
            with self.subTest(duplicate=duplicate, fence=fence),patch.object(raw_ipc,"_connect") as connect:
                with self.assertRaisesRegex(raw_ipc.RawIpcError,"invalid-probe"):
                    raw_ipc.cancel_isolation(ENV,self.work,fence,duplicate,
                                             self.owner_recovery,self.foreign_recovery)
                connect.assert_not_called()


if __name__ == "__main__":
    unittest.main()
