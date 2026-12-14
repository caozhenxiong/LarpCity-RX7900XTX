import csv
import importlib.util
import tempfile
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location("analysis", Path(__file__).with_name("Analyze-Opt56.py"))
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)


class DiagnosticTests(unittest.TestCase):
    def test_slowest_anchor_ignores_loading_and_shutdown(self):
        frames = [dict(report=str(i), offset="0", anchor_seq=str(i), present_seq=str(i), frame_us=str(us))
                  for i, us in enumerate([1692000, 139876, 510000], 1)]
        text = " ".join(m.timeline_report({"context": frames}, [], [dict(report=2, max_ms=139.9)]))
        self.assertIn("139.876 ms", text)
        self.assertNotIn("1692.000 ms", text)

    def test_top_level_only(self):
        t = dict(lost="0", calls="8", outer_us="150", mip_us="70", take_us="20", drain_us="33",
                 due_us="19", linger_us="7", other_us="1", init_us="63")
        self.assertTrue(m.texture_valid(t))
        self.assertFalse(m.texture_valid(dict(t, lost="1")))
        self.assertFalse(m.texture_valid(dict(t, calls="0")))
        self.assertFalse(m.texture_valid(dict(t, mip_us="71")))
        self.assertFalse(m.texture_valid(dict(t, outer_us="149")))
        self.assertFalse(m.texture_valid({}))

    def test_match_one_thread_and_queue_without_counting_full_gap(self):
        t = dict(report="2", thread="131", queue="0", id="6", outer_enter_us="100", outer_return_us="110",
                 prev_return_us="50", thread_gap_us="50", known_us="30", unknown_us="20")
        a = dict(report="1", anchor_seq="11", present_seq="11", last_id="1", offset="0", partial="1",
                 frame_us="40", at_us="105")
        tx = dict(kind="tail", tid="131", queue="0", id="6", outer_us="8")
        e = dict(context=[a], timeline=[t], texture=[tx])
        hit, = m.correlate(e)
        self.assertEqual((hit["body_overlap_us"], hit["gap_overlap_us"]), (5, 35))
        self.assertEqual((hit["unknown_overlap_min_us"], hit["unknown_overlap_max_us"]), (5, 20))
        self.assertEqual(hit["texture_whole_call_us"], "8")
        self.assertIsNone(m.correlate(dict(e, texture=[dict(tx, tid="132")]))[0]["texture_whole_call_us"])
        self.assertFalse(m.correlate(dict(e, timeline=[dict(t, unknown_us="50")])))

    def test_frame67_excludes_silent_worker_in_next_window(self):
        a = dict(report="67", anchor_seq="10608", present_seq="10608", last_id="327372",
                 offset="0", partial="0", frame_us="756263", at_us="342720839")
        call = dict(report="67", id="327329", thread="28956", queue="0",
                    outer_enter_us="342696578", outer_return_us="342697465",
                    prev_return_us="341989925", thread_gap_us="706653", known_us="0", unknown_us="706653",
                    sent_us="342697457", prev_sent_id="327327", prev_sent_us="341989842",
                    send_gap_us="707615", lock_wait_us="0", hold_us="671")
        worker = dict(report="68", id="327688", thread="2124", queue="1",
                      outer_enter_us="342923908", outer_return_us="342923999",
                      prev_return_us="341833210", thread_gap_us="1090698", known_us="0", unknown_us="1090698")
        ev = dict(context=[a], timeline=[worker, call], texture=[])
        links = m.correlate(ev)
        first, silent = links
        self.assertEqual((first["submit"], first["active_rank"], first["scope"]), ("327329", 1, "enter_send"))
        self.assertEqual((first["gap_overlap_us"], first["send_gap_overlap_us"]), (706653, 707615))
        self.assertEqual((silent["scope"], silent["active_rank"], silent["gap_overlap_us"]),
                         ("silent", None, 756263))
        text = " ".join(m.timeline_report(ev, links, [dict(report=67, max_ms=756.3)]))
        for expected in ("28956", "327329", "706.653 ms", "707.615 ms", "0.671 ms", "2124"):
            self.assertIn(expected, text)
        self.assertEqual(text.count("756.263 ms"), 1)  # Only the duration of the frame.
        self.assertIn("无法据此定位", " ".join(m.timeline_report(ev, [silent], [dict(report=67, max_ms=756.3)])))

    def test_observed_send_before_body_only_and_clip_queue_predecessor(self):
        a = dict(report="3", anchor_seq="7", present_seq="7", last_id="23", offset="0",
                 partial="0", at_us="130", frame_us="30")
        body = dict(report="4", id="24", thread="1", queue="0", outer_enter_us="70", sent_us="140",
                    outer_return_us="145", thread_gap_us="0", known_us="0", unknown_us="0")
        sent = dict(body, id="23", queue="1", sent_us="104", outer_return_us="110",
                    prev_sent_us="50", prev_sent_id="15", send_gap_us="54")
        entered = dict(body, id="25", outer_enter_us="102")
        ev = dict(context=[a], timeline=[body, entered, sent], texture=[])
        links = m.correlate(ev)
        self.assertEqual([r["scope"] for r in links], ["send", "enter", "body"])
        self.assertEqual(links[0]["release_id_relation"], "last")
        self.assertEqual(links[0]["send_gap_overlap_us"], 4)
        self.assertIsNone(links[1]["send_gap_overlap_us"])
        bad = dict(sent, prev_sent_us="51")
        self.assertIsNone(m.correlate(dict(ev, timeline=[bad]))[0]["send_gap_overlap_us"])

    def test_readback_and_partial_reports_are_not_cpu_baselines(self):
        with tempfile.TemporaryDirectory() as temp:
            stem = Path(temp, "play-Opt56-Diagnose")
            def data(key, values):
                with Path(f"{stem}.{key}.csv").open("w", newline="") as f:
                    w = csv.DictWriter(f, fieldnames=values[0])
                    w.writeheader()
                    w.writerows(values)
            ids = range(1, 7)
            data("windows", [dict(endUTC=n, frames=100, draws=9000, estSeconds=5, maxMs=70, prepMs=5) for n in ids])
            data("queues", [dict(report=n, endUTC=n, frames=100, draws=9000, queue=0,
                                 idle_ms=1, sampling=0, transition="false", window="") for n in ids])
            data("stream", [dict(report=n, requests=15000) for n in ids])
            Path(f"{stem}.log").write_text(
                "Opt56 policy report=1 profile=Capture diagnose=1 capture=1 retain=0\n"
                "Opt58 dispatch report=4 recorded_report=2 submit_report=3 run=0 status=zero\n"
                "Opt58 indirect report=5 captured=0 pending=1\n"
                "Opt56 partial report=6 shutdown=1\n"
                "Opt57 context report=1 offset=-12\n"
                "Opt56 texture report=1 kind=total calls=3 outer_us=150 mip_us=70 take_us=20 drain_us=33 "
                "due_us=19 linger_us=7 other_us=1 lost=0\n")
            ev = m.read_events(Path(f"{stem}.log"))
            self.assertEqual(ev["context"][0]["offset"], "-12")
            windows = m.collect(stem, ev)
            self.assertEqual(len(windows), 5)
            self.assertEqual([w["report"] for w in windows if w["no_capture"]], [1])
            self.assertTrue(windows[0]["valid_texture"])
            self.assertEqual(windows[0]["stream_group"], "high")
            self.assertFalse(windows[1]["valid_texture"])
            self.assertNotIn("outer_ms", windows[1])
            self.assertAlmostEqual(windows[0]["outer_ms"], 0.0015)


if __name__ == "__main__":
    unittest.main()
