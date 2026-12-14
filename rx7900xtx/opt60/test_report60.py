import tempfile
import unittest
from pathlib import Path

import report60 as rpt


class Diagnostics(unittest.TestCase):
    def test_first_ask_and_wait_have_independent_evidence(self):
        a, b, _ = rpt.WATCH
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp)/"example.log"
            path.write_text(f"Opt19 priority resident pso={a}\nOpt19 first pso={a} kind=1 ready=true\n"
                            f"waited for its pipeline in play ms=404 compute=false pso\x1b[0m\x1b[2m=\x1b[0m{b} quad=false\n")
            first, second, unseen = rpt.pipelines(path)
            self.assertEqual(first["resident_logged"], 1)
            self.assertEqual(first["first_ready"], "true")
            self.assertEqual(second["max_logged_wait_ms"], 404)
            self.assertEqual(unseen["first_ready"], "")

    def test_exclude_shutdown_partial_and_dont_transfer_missing_gpu_measurements(self):
        flags = {"mip59":"1", "mirror59":"0", "sample60":"1"}
        base = dict(enabled="1", sampled="1", hits="3", attempted="6", staged="4", discarded="1",
                    pressure="7", limited="1", failed="0", mip_us="2000", other_us="1000", producer_us="3000")
        ev = dict(mirror=[dict(enabled="0")], prepare=[dict(report=str(i), **base) for i in (1, 2, 3)],
                  sampling=[dict(report="1", step="begin", reason="coverage", slow="1")])
        win = dict(frames=100, fps=20, heavy=True, stream_group="high", requests_s=3200, max_ms=90,
                   margin_mib=500, valid_texture=True, idle_ms=1, window="1")
        windows = [dict(report=1, full_gpu=False, no_capture=True, **win),
                   dict(report=2, full_gpu=True, no_capture=False, **win)]
        water = dict(queue="0", status="observed", phase="scene_water", stage="compute",
                     shader="8bbcbda6008eaa37", window="1", msPerFrame="0.38")
        rows, summary = rpt.analyze(flags, ev, windows, [], [], [water, water], [], [])
        self.assertEqual(len(rows), 2)
        self.assertEqual(rows[0]["mip_ms_per_frame"], 0.02)
        self.assertNotIn("water_8bbc_ms", rows[0])
        self.assertEqual(rows[1]["water_8bbc_ms"], 0.76)
        self.assertIn("提交采用 6 次", "\n".join(summary))
        self.assertEqual(sum(r["cpu_comparable"] for r in rows), 1)
