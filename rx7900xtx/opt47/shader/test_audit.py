"""Quick checks for the Opt47 offline selection policy. No installed game required."""
from collections import Counter
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from audit import clean_delta, rank


class AuditTests(unittest.TestCase):
    def test_only_reduced_guard_and_spacing_counts(self):
        base = Counter(s_min_u32=3, s_delay_alu=1, s_waitcnt=1, s_buffer_load_b32=1)
        candidate = Counter(s_min_u32=1, s_waitcnt=1, s_buffer_load_b32=1)
        self.assertEqual(clean_delta(base, candidate), Counter(s_min_u32=2, s_delay_alu=1))
        self.assertIsNone(clean_delta(base, base))
        self.assertIsNone(clean_delta(base, base - Counter(s_delay_alu=1)))
        self.assertIsNone(clean_delta(base, candidate + Counter(s_waitcnt=1)))
        self.assertIsNone(clean_delta(base, candidate - Counter(s_buffer_load_b32=1)))
        self.assertIsNone(clean_delta(base, candidate + Counter(v_cmp_eq_u32=1)))

    def test_one_weight_per_window_and_unranked_windows_in_denominator(self):
        with TemporaryDirectory() as tmp:
            profile = Path(tmp) / "gpu.csv"
            text = ("window,transition,heavy,frames,missedMarksAllQueues,allocationFailures,lostIntervals,stage,shader,msPerFrame\n"
                    "1,false,1,100,0,0,0,compute,a,2.0\n"
                    "1,false,1,100,0,0,0,compute,a,0.5\n"
                    "2,false,1,25,0,0,0,pixel,x,1.0\n"
                    "3,true,1,150,0,0,0,compute,a,3.0\n"
                    "4,false,0,150,0,0,0,compute,a,7.0\n")
            profile.write_text(text, encoding="ascii")
            self.assertEqual(rank(profile), (125, {"a": 2.0}))
            profile.write_text(text.replace("100,0,0,0", "100,0,0,1"), encoding="ascii")
            with self.assertRaises(AssertionError):
                rank(profile)


if __name__ == "__main__":
    unittest.main()
