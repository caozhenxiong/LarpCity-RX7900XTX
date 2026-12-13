import math
import struct
import unittest

from rt import (
    LANE_MASK_COUNT, POSITION, PROBES, SOURCES, SQUARES,
    simplify_lane_index, simplify_probe_squares,
)


class TransformTests(unittest.TestCase):
    def test_lane_formulas_for_every_wave32_lane(self):
        for lane in range(32):
            self.assertEqual(((1 << lane) - 1).bit_count(), lane)
            for first in range(32):
                self.assertEqual(((first & 0xffffffE0) + lane) % 32, lane)

    def test_signed_zero_square_and_nonzero_inputs(self):
        # The precise multiplication is identical on nonzero operands.
        # Exercise both signs across normal, subnormal and exceptional inputs.
        for sign in (0, 0x80000000):
            for exponent in range(256):
                for fraction in (0, 1, 0x003fffff, 0x00400000, 0x007fffff):
                    bits = sign | (exponent << 23) | fraction
                    value = struct.unpack("<f", struct.pack("<I", bits))[0]
                    product = value * value
                    original = 0.0 if value == 0.0 else product
                    if math.isnan(original):
                        self.assertTrue(math.isnan(product))
                    else:
                        self.assertEqual(struct.pack("<d", original), struct.pack("<d", product))

    def test_actual_sources_keep_wave_queries_atomics_and_square_operations(self):
        for shader, path in SOURCES.items():
            source = path.read_text(encoding="utf-8")
            candidate = simplify_lane_index(shader, source)
            if shader == PROBES:
                candidate = simplify_probe_squares(candidate)
                for result, operand in SQUARES.items():
                    self.assertIn(f"precise float {result} = {operand} * {operand};", candidate)
                    self.assertNotIn(f"? 0.0f : {result}", candidate)
            self.assertNotIn(LANE_MASK_COUNT, candidate)
            for op in ("TraceRayInline(", "InterlockedAdd(", "WaveActiveSum(", "WaveActiveBallot("):
                self.assertEqual(source.count(op), candidate.count(op))
            if shader == POSITION:
                self.assertEqual(source.count("WaveReadLaneFirst(") - 1, candidate.count("WaveReadLaneFirst("))
            with self.assertRaisesRegex(ValueError, "32-lane"):
                simplify_lane_index(shader, source.replace("[WaveSize(32)]", "[WaveSize(64)]"))


if __name__ == "__main__":
    unittest.main()
