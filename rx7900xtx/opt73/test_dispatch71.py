import sys
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parent
sys.path[:0] = [str(ROOT), str(ROOT.parent / "opt67")]
import report71_dispatch as rd


def data():
    row = dict(window="4", queue="0", phase="36", pso="5", shader=rd.TARGETS[0],
               direct="2", direct_groups="6", status="ok", stage="compute",
               report="32", frames=125, ms_frame="0.75", indirect="0", direct_shape="mixed")
    event = dict.fromkeys(rd.FIELDS, "0")
    event.update({k: row[k] for k in rd.KEY}, binds="2", direct="2", groups="6", zero="1",
                 g2_8="1", table_sets="1", table_same="1", constant_sets="2", planned73="2")
    return event, row


class Dispatch71(unittest.TestCase):
    def test_window_and_queue_must_match(self):
        e, p = data()
        for key in ("window", "queue", "phase", "pso", "shader"):
            rows = list(rd.join([dict(e, **{key: "x"})], [p], "1"))
            self.assertCountEqual([r["status"] for r in rows], ["missing_probe", "unmatched_or_duplicate"])
        self.assertEqual(next(rd.join([e, e], [p], "1"))["status"], "unmatched_or_duplicate")

    def test_preserve_missing_counts_and_reject_invalid_shapes(self):
        e, p = data()
        self.assertEqual(rd.check(e, p, "1"), "ok")
        self.assertEqual(rd.check(e, p, "0"), "switch_mismatch")
        self.assertEqual(rd.check(dict(e, planned73="0"), p, "0"), "ok")
        self.assertEqual(rd.check(e, dict(p, status="overflow"), "1"), "unverified_window")
        for patch in [dict(g1="1"), dict(uav="3"), dict(sync="1"), dict(groups="3"),
                      dict(table_same="-1"), dict(pso_sets="3"), dict(g1="1", g2_8="0")]:
            self.assertNotEqual(rd.check(dict(e, **patch), p, "1"), "ok")
        self.assertIsNone(next(rd.join([], [p], "1"))["binds"])

    def test_join_multiline_log_and_report(self):
        e, p = data()
        with TemporaryDirectory() as tmp:
            stem = Path(tmp) / "sample"
            text = "  Opt71 dispatch " + " ".join(f"{k}={v}" for k, v in e.items())
            Path(f"{stem}.log").write_text("Opt69 program ...\n"+text+"\n", encoding="utf8")
            self.assertEqual(rd.check(next(rd.parse([text+" binds=1"])), p, "1"), "invalid")
            outputs = {}
            lines = rd.collect(stem, {"probe71": "1", "bindings73": "1"}, {}, {"programs69": [p]},
                               lambda s, name, rows, r: outputs.update({name: rows}))
            self.assertEqual(outputs["dispatch71"][0]["groups_per_direct"], 3.0)
            self.assertIn("1/1", "\n".join(lines))
            self.assertIn("2/2", "\n".join(lines))


if __name__ == "__main__":
    unittest.main()
