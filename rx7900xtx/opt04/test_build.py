"""Offline regression checks against the pinned Opt03 source set."""
import random
import re
import unittest

import build as b


class Batch(unittest.TestCase):
    def test_only_pure_guard_and_region_wrappers_change_in_tiles(self):
        before = b.original(b.SHADOW).read_text(encoding="utf-8")
        after = b.tile_shader(before)
        self.assertEqual(after.count("[branch] if (live) { // "), len(b.REGIONS))
        for start, end in reversed(b.REGIONS):
            tag = f"    [branch] if (live) {{ // {start}..{end}\n"
            a, body = after.split(tag)
            body, rest = body.split("    }\n    live = live || j_" + end + ";", 1)
            self.assertTrue(all(s.startswith("    ") for s in body.splitlines()))
            after = a + "".join(s[4:] for s in body.splitlines(keepends=True)) + "    live = live || j_" + end + ";" + rest
        after = after.replace("or(a == 0.0f, b == 0.0f)", "(a == 0.0f || b == 0.0f)")
        self.assertEqual(before, after)

    def test_reject_outside_join_or_barrier(self):
        before = b.original(b.SHADOW).read_text(encoding="utf-8")
        for extra in ["j_02648 = j_02648 || (!ex);", "GroupMemoryBarrierWithGroupSync();"]:
            at = " // 0102c\n" if "Barrier" in extra else " // 0013c\n"
            self.assertIn(at, before)
            with self.assertRaises(ValueError):
                b.tile_shader(before.replace(at, at + extra + "\n", 1))

    def test_same_wave_leaders_counts_and_atomics(self):
        rng = random.Random(7900)
        for case in range(2048):
            keys = [rng.choice((0, 0xFFFF, 0xFFFFFFFF, 0x40000000, rng.randrange(1 << (case % 32)))) for _ in range(32)]
            mask = [0, 1, 1 << 31, 0xFFFFFFFF, 0x55555555, rng.getrandbits(32)][min(case, 5)]
            active = [i for i in range(32) if mask & (1 << i)]
            pending = list(active)
            reference = []
            while pending:
                first = pending[0]
                key = keys[first]
                if key != 65535:
                    reference.append((first, key, sum(keys[i] == key for i in pending)))
                pending = [i for i in pending if keys[i] != key]
            bins = []
            for lane in active:
                if keys[lane] != 65535:
                    peers = sum(1 << i for i in active if keys[lane] == keys[i])
                    if peers & -peers == 1 << lane:
                        bins.append((lane, keys[lane], peers.bit_count()))
            self.assertEqual(reference, bins)

    def test_queries_and_opaque_records_stay_put(self):
        for key, expected in ((b.rt.POSITION, 2), (b.rt.PROBES, 1)):
            before = b.original(key).read_text(encoding="utf-8")
            after = b.rt_shader(key, before)
            self.assertEqual(after.count("WaveMatch("), expected)
            self.assertEqual(after.count(".InterlockedAdd("), before.count(".InterlockedAdd("))
            pattern = r"^.*\.(?:TraceRayInline|Proceed|CommitNonOpaqueTriangleHit|Abort)\(.*$"
            self.assertEqual(re.findall(pattern, before, re.M), re.findall(pattern, after, re.M))
            self.assertNotIn("WaveReadLaneFirst(", after)
            with self.assertRaises(ValueError):
                b.rt_shader(key, before.replace("[WaveSize(32)]", "[WaveSize(64)]"))


if __name__ == "__main__":
    unittest.main()
