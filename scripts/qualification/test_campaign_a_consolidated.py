import unittest
import campaign_a_consolidated as a
from journey_cli import JourneyError

class ConsolidatedContracts(unittest.TestCase):
    def test_refusal_shape_and_exact_id(self):
        reply={"type":"structured_inference_response","request_id":1,
               "outcome":{"status":"refused","error":"x","error_code":"cancelled"}}
        a.refused(reply,"structured",1,"cancelled")
        with self.assertRaises(JourneyError):
            a.refused(reply,"structured",2,"cancelled")
        reply["outcome"]["json"]="{}"
        with self.assertRaises(JourneyError):
            a.refused(reply,"structured",1,"cancelled")

    def test_comparison_quality_is_not_json_syntax_alone(self):
        self.assertTrue(a.is_exact_color('{"color":"blue"}'))
        for raw in ('{"color":"red"}','{"color":"blue","other":1}',
                    '{"color":"blue","color":"blue"}','bad',None):
            self.assertFalse(a.is_exact_color(raw))

    def test_request_shape_and_shared_sampling(self):
        s=a.request("structured",1,"a")
        u=a.request("inference",1,"a")
        self.assertEqual(s["prompt"],u["prompt"])
        self.assertEqual(s["parameters"],{k:v for k,v in u["parameters"].items() if k!="stream"})
        t=a.request("typed",1,"b",timeout=1,batch=True)
        self.assertEqual(len(t["input"]["texts"]),32)
        self.assertEqual(t["timeout_ms"],1)

if __name__=="__main__":
    unittest.main()
