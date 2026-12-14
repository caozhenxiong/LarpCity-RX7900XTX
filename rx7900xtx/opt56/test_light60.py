import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from light60 import WATCH, analyze


def _input(n=4):
    dispatch, counts, windows, phase, top = [], [], [], [], []
    for i in range(1, n + 1):
        windows.append(dict(report=i, window=str(i), frames=100, draws=9400, fps=27.3,
                            stream_group="low" if i <= 2 else "high", full_gpu=True, heavy=True))
        phase.append(dict(window=str(i), queue="0", name="lighting", id="1", known="1", compute_ms="5.5"))
        for h in WATCH:
            top.append(dict(window=str(i), queue="0", status="observed", shader=h, phase="lighting",
                            stage="compute", msPerFrame="0.5", overflow="0"))
        counts.append(dict(report=str(i), shader=WATCH[0], overflow="0", paired="3"))
        for j in range(3):
            row = dict(report=i, recorded_report=i, submit_report=i, submit=i, shader=WATCH[0],
                       status="paired", sample=10*i+j, frame=10*i+j, queue=0, generation=i*100+j,
                       list=j+1, run=j, executions=1, ordinal=1, phase=1, split=0, host=1, stride=12,
                       max=1, counted=0, fallback=0, fence=i+4, x0=10, y0=2, z0=1, base0=0,
                       nonempty=1, groups=20, ticks=20 if i<=2 else 30, hz=1000000,
                       gpu_us=20 if i<=2 else 30)
            dispatch.append({k: str(v) for k, v in row.items()})
    return dispatch, counts, windows, phase, top


class LightTests(unittest.TestCase):
    def test_cost_uses_exact_pairs_and_observed_residual(self):
        data = _input()
        rows, coverage, notes = analyze(*data)
        self.assertEqual(len(rows), 4)
        self.assertEqual(rows[0]["ns_per_group"], 1000)
        self.assertEqual(rows[-1]["ns_per_group"], 1500)
        self.assertEqual(coverage[0]["lighting_not_in_observed_targets_ms"], 4.0)
        self.assertIn("RGP", " ".join(notes))
        data[0][0].update(groups="40", x0="20")
        rows, _, _ = analyze(*data)
        self.assertEqual(rows[0]["ns_per_group"], 750)

    def test_more_groups_alone_does_not_trigger_rgp(self):
        data = _input()
        for row in data[0][6:]:
            row.update(groups="30", x0="15")
        _, _, notes = analyze(*data)
        self.assertIn("工作量生产者", " ".join(notes))
        self.assertNotIn("RGP", " ".join(notes))

    def test_missing_partial_and_inconsistent_are_not_zero(self):
        dispatch, counts, windows, phase, top = _input()
        windows[0]["full_gpu"] = False
        top[3]["status"] = "partial"
        phase[2]["compute_ms"] = "0.9"
        del phase[-1]
        rows, cover, _ = analyze(dispatch, counts, windows, phase, top)
        self.assertEqual([r["status"] for r in cover],
                         ["partial", "missing_targets", "inconsistent", "missing_phase"])
        self.assertEqual([r["report"] for r in rows], [2, 3])
        self.assertTrue(all(r["lighting_not_in_observed_targets_ms"] is None for r in cover))

    def test_unmatched_timing_replay_boundary_and_alias(self):
        D, I, W, P, _ = _input()
        D[0].update(executions="2")
        D[1].update(ticks="35")
        D[2].update(recorded_report="0")
        D[3].update(phase="5")
        D[4].update(groups="2000")
        D[5].update(status="zero")
        D[7].update(sample=D[6]["sample"])
        D[8].update(hz="0")
        I[3].update(overflow="1")
        rows, cover, notes = analyze(D, I, W, P)
        self.assertFalse(rows)
        self.assertFalse(any(r["matched"] for r in cover))
        self.assertIn("暂缓", " ".join(notes))

    def test_four_records_one_logical_dispatch(self):
        data = _input(1)
        for row in data[0]:
            row.update(host="4", split="1", nonempty="2", groups="115200")
            for i, x in enumerate([65535, 49665, 0, 0]):
                row.update({f"x{i}": str(x), f"y{i}": "1", f"z{i}": "1", f"base{i}": str(i*65535)})
        rows, _, _ = analyze(*data)
        self.assertEqual(rows[0]["samples"], 3)
        self.assertEqual(rows[0]["groups_per_call"], 115200)
        data[0][0].update(base1="0")
        rows, _, _ = analyze(*data)
        self.assertEqual((rows[0]["samples"], rows[0]["ready"]), (2, 0))

    def test_without_indirect_coverage(self):
        _, _, W, P, G = _input(1)
        rows, cover, notes = analyze([], [], W, P, G)
        self.assertFalse(rows)
        self.assertEqual(cover[0]["matched"], 0)
        self.assertIn("暂缓", " ".join(notes))


if __name__ == "__main__":
    unittest.main()
