"""Synthetic raw producer contract controls, never native acceptance evidence."""
import copy
import socket
import threading
from contextlib import ExitStack
import unittest
from unittest.mock import patch
import typed_onnx_daemon_contract as d
import journey_cli as cli
import raw_ipc

E = [1, 0] + [0]*382
VECTORS = [E, [0.8, 0.6] + [0]*382, [0, 1] + [0]*382]
def result(rid, value):
    return {"type":"typed_inference_response", "request_id":rid, "result":value}
def refused(rid, code, error):
    return {"type":"typed_inference_response", "request_id":rid, "error_code":code, "error":error}
def protocol(code, message):
    return {"type":"error", "code":code, "message":message}
def row(v):
    return {"dimensions":384, "vector":v}
def single(v):
    return dict(row(v), kind="embedding")
def batch(vectors):
    return {"kind":"embedding_batch", "items":[row(v) for v in vectors]}
def label(value):
    return {"kind":"classification", "label":value, "confidence":0.9,
            "all_labels":[{"label":k,"confidence":0.9 if k == value else 0.1} for k in d.LABELS]}
def ack(rid, value):
    return {"type":"cancel_response","request_id":rid,"cancelled":value}

def isolation_report(active=True, early=False):
    original = result(601, batch([VECTORS[i % 3] for i in range(32)]))
    witness = protocol(409, "Duplicate active request ID") if active else refused(
        601, "input_invalid", "text cannot be empty")
    return {"distinct_sessions": True, "early_terminal": early, "fence": ack(602, False),
            "foreign_ack": ack(601, False), "owner_replies": [original, witness],
            "owner_recovery": result(603, single(E)),
            "foreign_recovery": result(604, label("POSITIVE"))}


class Contract(unittest.TestCase):
    def fixture(self, observed=True, corrupt=None):
        def session(env, messages, **kwargs):
            if kwargs.get("authenticate") is False:
                self.assertEqual(len(messages),1)
                self.assertIn(messages[0]["request_id"], (401,402,403))
                return [protocol(401,"Not authenticated")]
            self.assertTrue(kwargs["require_typed"])
            rid = messages[0]["request_id"]
            if rid == 101:
                typed, malformed = d.negatives("e","c",messages[10]["model_id"])
                self.assertNotIn(messages[10]["model_id"], ("e","c"))
                self.assertEqual(messages[:14], [x[1] for x in typed])
                self.assertEqual(messages[14:20], [x[1] for x in malformed])
                self.assertEqual([x["request_id"] for x in messages[20:]],list(range(301,307)))
                self.assertEqual(len(messages[2]["input"]["text"].encode()),65538)
                replies = [refused(req["request_id"], code, phrase) for _,req,code,phrase in typed]
                replies += [protocol(400,"Serialization error")] * 6
                replies += [result(301+i,single(v)) for i,v in enumerate(VECTORS)]
                replies += [result(304,batch(VECTORS)),result(305,label("POSITIVE")),result(306,label("NEGATIVE"))]
                if corrupt == "order":
                    replies[23] = result(304,batch(VECTORS[::-1]))
                if corrupt == "refusal":
                    replies[1] = refused(102,"input_invalid","generic")
                if corrupt == "decoder":
                    replies[14] = protocol(500,"Serialization error")
                return replies
            if rid == 501:
                self.assertTrue(kwargs["pipelined"])
                self.assertEqual(len(messages[0]["input"]["texts"]),32)
                self.assertEqual(messages[1],{"type":"cancel_request","request_id":501})
                return [ack(501, True),refused(501,"cancelled","Request cancelled") if observed else result(501,batch([E]*32))]
            if rid == 502:
                self.assertEqual(messages[0]["timeout_ms"],1)
                return [refused(502,"deadline_exceeded","Deadline exceeded") if observed else result(502,batch([E]*32))]
            if rid == 503:
                self.assertEqual([x["request_id"] for x in messages],[503,504,505])
                return [ack(503,False),result(504,single(VECTORS[2] if corrupt=="recovery" else E)),result(505,label("POSITIVE"))]
            self.fail("unexpected message")
        return session

    def test_full_roster_and_observed_stops(self):
        with patch.object(raw_ipc,"session",side_effect=self.fixture()) as p, \
                patch.object(raw_ipc,"cancel_isolation",return_value=isolation_report()) as isolation:
            out=d.exercise({},"e","c")
        self.assertEqual(p.call_count,7)
        isolation.assert_called_once()
        self.assertEqual(out["active_cross_connection_cancel_isolation"],"OBSERVED")
        self.assertNotIn("active_cross_connection_cancel_isolation",out["not_proven"])
        self.assertEqual(len(out["typed_refusals"]),14)
        self.assertEqual(len(out["decoder_refusals"]),6)
        self.assertEqual(out["anonymous_refusals"],3)
        self.assertEqual(out["active_cancel"],"OBSERVED")
        self.assertEqual(out["deadline"],"OBSERVED")
        self.assertTrue(out["post_stop_recovery"])
        self.assertIn("native_worker_quiescence",out["not_proven"])
        self.assertNotIn("vector",str(out))
        self.assertNotIn(d.INJECTION,str(out))

    def test_completion_race_is_not_stop_evidence(self):
        with patch.object(raw_ipc,"session",side_effect=self.fixture(False)) as p, \
                patch.object(raw_ipc,"cancel_isolation",return_value=isolation_report(False,True)):
            out=d.exercise({},"e","c")
        self.assertEqual(p.call_count,7)
        self.assertEqual(out["active_cancel"],"NOT_OBSERVED")
        self.assertEqual(out["deadline"],"NOT_OBSERVED")
        self.assertEqual(out["active_cross_connection_cancel_isolation"],"NOT_OBSERVED")
        self.assertIn("active_cross_connection_cancel_isolation",out["not_proven"])
        self.assertEqual(d.cancel_verdict([result(501,batch([E])),ack(501,False)],501,1),"NOT_OBSERVED")

    def test_cross_connection_specific_active_witness_and_race(self):
        for active, early in ((True,False),(False,False),(False,True)):
            report=isolation_report(active,early)
            with self.subTest(active=active,early=early), \
                    patch.object(raw_ipc,"cancel_isolation",return_value=report) as mock:
                self.assertEqual(d.cross_connection_cancel({},"e","c",VECTORS),
                                 "OBSERVED" if active else "NOT_OBSERVED")
                _, work, fence, duplicate, owner, foreign = mock.call_args.args
                self.assertEqual(work["request_id"],601)
                self.assertEqual(len(work["input"]["texts"]),32)
                self.assertEqual(duplicate,dict(work,input={"text":""}))
                self.assertEqual([fence,owner["request_id"],foreign["request_id"]],[602,603,604])

    def test_cross_connection_framed_socketpair_causality(self):
        # Actual in-process duplex streams; fake daemon only answers each
        # ordered message when it arrives. No local address bind or native model.
        fence_sent, foreign_replied = threading.Event(), threading.Event()
        errors = []
        with ExitStack() as stack:
            streams = []
            for _ in range(2):
                a,b = socket.socketpair()
                stack.callback(a.close)
                stack.callback(b.close)
                a.settimeout(2)
                b.settimeout(2)
                streams.append((stack.enter_context(a.makefile("rwb",buffering=0)),
                                stack.enter_context(b.makefile("rwb",buffering=0))))
            (owner, owner_server), (foreign, foreign_server) = streams
            def authenticate(stream, sid):
                self.assertEqual(raw_ipc.receive(stream),{"type":"handshake","token":"test","protocol_version":"V1"})
                raw_ipc.send(stream,{"type":"handshake_ack","session_id":sid,
                                     "protocol_version":"V1","features":["typed_inference_v1"]})
            def owner_logic():
                authenticate(owner_server,"a")
                work=raw_ipc.receive(owner_server)
                self.assertEqual(work,d.embed("e",{"texts":[d.TEXTS[i%3] for i in range(32)]},601))
                self.assertEqual(raw_ipc.receive(owner_server),{"type":"cancel_request","request_id":602})
                raw_ipc.send(owner_server,ack(602,False))
                fence_sent.set()
                duplicate=raw_ipc.receive(owner_server)
                self.assertTrue(foreign_replied.is_set())
                self.assertEqual(duplicate,dict(work,input={"text":""}))
                raw_ipc.send(owner_server,protocol(409,"Duplicate active request ID"))
                raw_ipc.send(owner_server,result(601,batch([VECTORS[i%3] for i in range(32)])))
                self.assertEqual(raw_ipc.receive(owner_server),d.embed("e",{"text":d.TEXTS[0]},603))
                raw_ipc.send(owner_server,result(603,single(E)))
            def foreign_logic():
                authenticate(foreign_server,"b")
                self.assertEqual(raw_ipc.receive(foreign_server),{"type":"cancel_request","request_id":601})
                self.assertTrue(fence_sent.wait(1))
                # Setting this before send avoids observation races in test
                # bookkeeping; the client must still read the actual ACK.
                foreign_replied.set()
                raw_ipc.send(foreign_server,ack(601,False))
                self.assertEqual(raw_ipc.receive(foreign_server),d.classify("c",{"text":"I loved this movie."},604))
                raw_ipc.send(foreign_server,result(604,label("POSITIVE")))
            def run(fn):
                try:
                    fn()
                except Exception as exc:
                    errors.append(exc)
            threads=[threading.Thread(target=run,args=(fn,),daemon=True) for fn in (owner_logic,foreign_logic)]
            for t in threads:
                t.start()
            with patch.object(raw_ipc,"_connect",side_effect=[owner,foreign]) as connect:
                verdict=d.cross_connection_cancel({"CORE_AUTH_TOKEN":"test","GG_CORE_SOCKET_PATH":"unused"},
                                                    "e","c",VECTORS)
            for t in threads:
                t.join(3)
            self.assertFalse(any(t.is_alive() for t in threads))
            self.assertEqual(errors,[])
            self.assertEqual(verdict,"OBSERVED")
            self.assertEqual(connect.call_count,2)

    def test_cross_connection_forbidden_witnesses(self):
        report=isolation_report()
        corrupt = [
            dict(report, distinct_sessions=False),
            dict(report, fence=ack(602,True)),
            dict(report, foreign_ack=ack(601,True)),
            dict(report, foreign_ack=ack(True,False)),
            dict(report, early_terminal=True),
            dict(report, owner_replies=[report["owner_replies"][0],protocol(409,"busy")]),
            dict(report, owner_replies=[report["owner_replies"][0],protocol(400,"Duplicate active request ID")]),
            dict(report, owner_replies=[report["owner_replies"][0],refused(601,"cancelled","Request cancelled")]),
            dict(report, owner_replies=[refused(601,"cancelled","Request cancelled"),protocol(409,"Duplicate active request ID")]),
            dict(report, owner_replies=[result(601,batch([E]*32)),protocol(409,"Duplicate active request ID")]),
            dict(report, owner_replies=[report["owner_replies"][0]]),
            dict(report, owner_recovery=result(603,single(VECTORS[2]))),
            dict(report, foreign_recovery=result(604,label("NEGATIVE"))),
        ]
        for candidate in corrupt:
            with self.subTest(case=len(str(candidate))), patch.object(raw_ipc,"cancel_isolation",return_value=candidate):
                with self.assertRaises(cli.JourneyError):
                    d.cross_connection_cancel({},"e","c",VECTORS)
        with patch.object(raw_ipc,"cancel_isolation",side_effect=raw_ipc.RawIpcError("raw-ipc-timeout")):
            with self.assertRaisesRegex(cli.JourneyError,"raw-ipc-timeout"):
                d.cross_connection_cancel({},"e","c",VECTORS)

    def test_corrupt_probes_cannot_pass(self):
        for corrupt in ("order","refusal","decoder","recovery"):
            with self.subTest(corrupt=corrupt),patch.object(raw_ipc,"session",side_effect=self.fixture(corrupt=corrupt)):
                with self.assertRaises(cli.JourneyError):
                    d.exercise({},"e","c")

    def test_exact_refusals(self):
        good=refused(1,"input_invalid","text cannot be empty")
        d.refusal(good,1,"input_invalid","text cannot be empty")
        for change in ({"request_id":True},{"request_id":2},{"error":"generic"},{"error_code":"execution_failed"},
                       {"result":{}},{"extra":"opaque"},{"type":"error"}):
            with self.subTest(change=change),self.assertRaises(cli.JourneyError):
                d.refusal(dict(good,**change),1,"input_invalid","text cannot be empty")
        for reply in (protocol(400.0,"Serialization error"),protocol(401,"Serialization error"),
                      dict(protocol(400,"Serialization error"),result={}),protocol(400,"busy")):
            with self.assertRaises(cli.JourneyError):
                d.protocol_error(reply,400,"serialization error")

    def test_cancel_roster_exact_ack_and_terminal(self):
        good=refused(1,"cancelled","Request cancelled")
        self.assertEqual(d.cancel_verdict([good,ack(1,True)],1,1),"OBSERVED")
        for replies in ([good,good],[ack(1,True),ack(1,True)],[ack(1,False),good],
                        [ack(2,True),good],[ack(True,True),good],[ack(1,1),good],
                        [ack(1,True),dict(good,request_id=True)],[ack(1,True),dict(good,result={})],
                        [ack(1,True),refused(1,"execution_failed","Request cancelled")]):
            with self.subTest(replies=replies),self.assertRaises(cli.JourneyError):
                d.cancel_verdict(replies,1,1)

    def test_deadline_specific_not_transport_or_arbitrary_failure(self):
        self.assertEqual(d.deadline_verdict(refused(1,"deadline_exceeded","Deadline exceeded"),1,1),"OBSERVED")
        for reply in (None,refused(2,"deadline_exceeded","Deadline exceeded"),
                      refused(1,"deadline_exceeded","generic"),refused(1,"execution_failed","Deadline exceeded"),
                      result(1,batch([])),dict(refused(1,"deadline_exceeded","Deadline exceeded"),result={})):
            with self.assertRaises(cli.JourneyError):
                d.deadline_verdict(reply,1,1)

    def test_shape_norm_and_label(self):
        d.unit_vector(single(E))
        for value in ([0.5]*384,[float("nan")]+E[1:],[True]+E[1:],E[:-1]):
            with self.assertRaises(cli.JourneyError):
                d.unit_vector(single(value))
        d.expect_label(label("POSITIVE"),"POSITIVE")
        for change in ({"all_labels":None},{"all_labels":3},{"all_labels":[]},
                       {"all_labels":[{"label":"POSITIVE","confidence":0.9}]*2},
                       {"label":"NEGATIVE"},{"confidence":0.1}):
            with self.assertRaises(cli.JourneyError):
                d.expect_label(dict(label("POSITIVE"),**change),"POSITIVE")
        with self.assertRaises(cli.JourneyError):
            d.expect_label(label("NEGATIVE"),"POSITIVE")

    def test_transport_and_missing_roster_never_count_as_proof(self):
        with patch.object(raw_ipc,"session",side_effect=raw_ipc.RawIpcError("raw-ipc-timeout")):
            with self.assertRaisesRegex(cli.JourneyError,"raw-ipc-timeout"):
                d.exercise({},"e","c")
        with patch.object(raw_ipc,"session",return_value=[]):
            with self.assertRaisesRegex(cli.JourneyError,"reply-roster"):
                d.exercise({},"e","c")

if __name__ == "__main__":
    unittest.main()
