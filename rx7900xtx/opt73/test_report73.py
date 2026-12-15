"""Offline Opt71 accounting checks. No capture, GPU or player data needed."""
from pathlib import Path
import sys
import unittest

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), str(HERE.parent / "opt67")]
import report73 as rep

ROUTE = dict(report="7", frames=125, verified68=1, transition="0", draws=8200, band="low", heavy=0)
RELAY = ("Opt71 relay report=7 since_us=123 passes=5 inflight_passes=5 landings=20 flights=25 "
         "fence_us=39000 fetch_us=0 landing_us=3600 pieces=0 bytes=0 overflow=0 fallback=0 "
         "most_us=700 omitted=0")
WAIT = ("Opt71 waits report=7 reason=quota count=3 total_us=350 blocked_us=300 matched=2 "
        "observe_us=120 merge_us=10 publish_us=50 return_us=20 resume_us=10 unknown_us=90 "
        "crossings=1 samples=2 valid_heads=1 ready_behind=1")
GAP = ("Opt71 overlap window=1 cpu_complete=1 uncovered_us=210 union_us=140 quota_us=120 "
       "results_us=50 after_observe_us=40 unknown_us=10")
CAPTURE = dict(report="7", window="1", frames=125, eligible=1, uncovered_us="210")


def endpoint(*rows, route=ROUTE):
    ev = rep.parse([RELAY, WAIT, WAIT.replace("quota", "results"), *rows])
    return list(rep.timeline(ev, [route]))[0]


class Accounting(unittest.TestCase):
    def test_scope_closure_and_rollup(self):
        row = endpoint()
        self.assertEqual(row["status"], "ok")
        self.assertEqual(row["quota_total_ms_frame"], 0.0028)
        self.assertEqual(row["results_total_ms_frame"], 0.0028)
        self.assertEqual(row["boundary_skew_us"], 0)
        self.assertEqual(row["fence_ms_frame"], 0.312)
        self.assertIn("低流送", "\n".join(rep.describe([row])))

    def test_invalid_and_duplicate_do_not_become_zero_samples(self):
        self.assertNotEqual(endpoint(WAIT)["status"], "ok")
        self.assertNotEqual(endpoint(RELAY)["status"], "ok")
        self.assertFalse(rep.valid_wait(rep.parse([WAIT.replace("blocked_us=300", "blocked_us=301")])["waits"][0]))
        self.assertFalse(rep.valid_wait(rep.parse([WAIT+" count=3"])["waits"][0]))
        self.assertNotIn("quota_total_ms_frame", endpoint(route=dict(ROUTE, verified68=0)))

    def test_union_does_not_add_overlapping_waits(self):
        def row(text, capture=CAPTURE):
            return list(rep.overlap(rep.parse([text])["overlap"], [capture]))[0]
        self.assertEqual(row(GAP)["gap_wait_ms_frame"], 0.00112)
        self.assertEqual(row(GAP.replace("union_us=140", "union_us=171"))["status"], "missing_invalid_or_duplicate")
        self.assertNotIn("gap_wait_ms_frame", row(GAP.replace("complete=1", "complete=0")))
        self.assertNotIn("gap_wait_ms_frame", row(GAP, dict(CAPTURE, uncovered_us="220")))
        self.assertNotIn("gap_wait_ms_frame", row(GAP, dict(CAPTURE, eligible=0)))

    def test_candidate_requires_exact_pso_bytes_and_dispatch_record(self):
        evidence = rep.parse(["Opt72 validated=1 expected=1", f"Opt72 active hash={rep.HASH} metadata=preserved"])
        program = dict(window="3", report="31", queue="0", pso="4", stage="compute", shader=rep.HASH, phase="11",
                       status="ok", frames=130, direct="0", indirect="130", ms_frame="0.42")
        data = dict(binary69=[dict(shader=rep.HASH, dxil_blake3=rep.CANDIDATE)], programs69=[program])
        def read():
            return next(rep.gather(evidence, {"shader72": "1"}, data))
        self.assertEqual(read()["status"], "ok")
        program["indirect"] = "0"
        self.assertEqual(read()["status"], "no_calls")
        program["indirect"] = "130"
        data["binary69"].append(dict(shader=rep.HASH, dxil_blake3=rep.BASE))
        self.assertIsNone(read()["ms_frame"])

    def test_absent_policy_and_candidate_not_inferred_from_request(self):
        ev = rep.parse(["Opt73 policy probe71=0 shader72=1 bindings73=0", "Opt72 validated=1 expected=1"])
        self.assertEqual(len(ev["validated"]), 1)
        self.assertFalse(ev["active"])
        ev = rep.parse([f"Opt72 active hash={rep.HASH} metadata=preserved"])
        self.assertEqual(len(ev["active"]), 1)


if __name__ == "__main__":
    unittest.main()
