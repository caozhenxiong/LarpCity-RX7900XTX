"""Offline checks for the pinned Opt02 shadow transformation."""

import itertools
import unittest
from unittest.mock import patch

import opt02
from verify_opt02 import prove


class ShadowTransformTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.original = opt02.SOURCE.read_text(encoding="utf-8")
        cls.classified = opt02.classify(cls.original)
        cls.linear = opt02.math_ops(cls.classified)
        cls.updated = opt02.regions(cls.linear)

    def test_all_statement_guards_and_rejoin_match(self):
        prove(self.linear, self.updated)
        for instruction in (
            "GroupMemoryBarrierWithGroupSync();",
            "WaveActiveAnyTrue(",
            "SampleCmpLevelZero(",
        ):
            self.assertEqual(self.updated.count(instruction), self.original.count(instruction))

    def test_material_ladder_rejects_one_bad_code(self):
        for i in range(len(opt02.FLAGS)):
            wrong = list(opt02.FLAGS)
            wrong[i] ^= 1
            with self.subTest(code=i), patch.object(opt02, "FLAGS", wrong), self.assertRaises(ValueError):
                opt02.classify(self.original)

    def test_unbounded_byte_cannot_skip_legacy_tests(self):
        altered = opt02.once(
            self.classified,
            "v27 = asuint(float(v27 & 0xffu)); // 0290c",
            "v27 = asuint(float(v27)); // 0290c",
        )
        with self.assertRaisesRegex(ValueError, "byte extraction"):
            opt02.math_ops(altered)

    def test_wrong_edge_is_detected(self):
        broken = opt02.once(self.updated, "live && ex) { // 00818", "live && vcc) { // 00818")
        with self.assertRaises(ValueError):
            prove(self.linear, broken)

    def test_wave64_stripes_cover_all_pixels_in_any_order(self):
        shader = opt02.wave64(self.updated)
        self.assertEqual(shader.count("GroupMemoryBarrierWithGroupSync();"), 1)
        self.assertEqual(shader.count("WaveActiveAnyTrue(live && vcc)"), 2)
        self.assertNotIn("wave_flags[", shader)
        for order in itertools.permutations(range(4)):
            ids = [stripe * 64 + lane for stripe in order for lane in range(64)]
            self.assertEqual(sorted(ids), list(range(256)))
            for start in range(0, 256, 64):
                stripe = ids[start : start + 64]
                self.assertEqual({i >> 6 for i in stripe}, {order[start // 64]})
                self.assertEqual([i & 63 for i in stripe], list(range(64)))

    def test_changed_statement_is_detected(self):
        broken = opt02.once(self.updated, "v6 = v3; // 07d98", "v6 = v4; // 07d98")
        with self.assertRaisesRegex(ValueError, "control predicate changed"):
            prove(self.linear, broken)


if __name__ == "__main__":
    unittest.main()
