"""Offline consistency and negative tests. No shader assets or GPU required."""
from pathlib import Path
import struct
import unittest
from unittest.mock import patch

from audit import FOCUS, compare, live_stats
from capture import blake3, rows, select, selection
from interface import contract, noncode, root_signature

HERE = Path(__file__).resolve().parent


def synthetic_metadata():
    # One user constant at DWORD 3, no samplers, t252/t253 as in both water CS.
    return struct.pack("<9I2BI", 1, 3, 0, 0, 0, 0, 0, 0, 2, 252, 253, 0)


class Tests(unittest.TestCase):
    def test_blake3(self):
        self.assertEqual(blake3(b"abc"), "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85")

    def test_root(self):
        sig = root_signature(synthetic_metadata(), [])
        self.assertIn("num32BitConstants=4", sig)
        self.assertIn("DescriptorTable(SRV(t252, space=1", sig)
        self.assertIn("SRV(t253, space=1, flags=DATA_VOLATILE)", sig)
        self.assertNotIn("ALLOW_INPUT_ASSEMBLER", sig)

    def test_views(self):
        sig = root_signature(synthetic_metadata(), [["0", "1", "8", "positions"], ["1", "1", "32", "positions"]])
        self.assertIn("num32BitConstants=8", sig)
        self.assertLess(sig.index("t253"), sig.index("t248"))
        self.assertEqual(sig.count("UAV(u254,"), 1)
        with self.assertRaises(ValueError):
            root_signature(synthetic_metadata(), [["4", "1", "8"]])

    def test_reject_changed_resources(self):
        sample = "; Compute Shader\n; NumThreads=(32,1,1)\n; WaveSize=32\n; Resource Bindings:\n"
        sample += '; HLSL Bind\n; cb0 t252,space1\n' + '\ntarget datalayout\n!1 = !{!"cs", i32 6, i32 6}\n'
        for a, b in [("t252", "t251"), ("WaveSize=32", "WaveSize=64"), ("32,1,1", "8,4,1")]:
            self.assertNotEqual(contract(sample), contract(sample.replace(a, b)))
        with self.assertRaises(ValueError):
            contract(sample.replace("Compute Shader", "Pixel Shader"))

    def test_bad_container(self):
        with self.assertRaises(ValueError):
            noncode(b"DXBC" + bytes(40))

    def test_liveness(self):
        text = ("  1 |   4 | ::\n  2 |   5 | ::\n"
                "Maximum # VGPR used 5, VGPRs allocated by HW: 24 (6 requested)\n"
                "VGPR allocation granularity: 24\n")
        self.assertEqual(live_stats(text)["peak_live_vgpr"], 5)
        with self.assertRaises(ValueError):
            live_stats(text.replace("used 5", "used 7"))

    def test_no_duplicate_frames(self):
        shader = "a" * 16
        r = dict(shader=shader, queue="0", stage="compute", window="1", frames="10", windowMs="3", status="observed")
        with patch("capture.rows", return_value=[r, r, dict(r, window="2", stage="pixel")]):
            frames, costs, coverage = select(None)
        self.assertEqual((frames, costs[shader], coverage[shader]), (20, 6, 10))
        with patch("capture.rows", return_value=[r, dict(r, frames="12")]):
            with self.assertRaises(ValueError):
                select(None)

    def test_no_conflicting_records(self):
        shader = FOCUS[0]
        log = f"Opt24 active hash={shader} metadata=preserved\nOpt24 original retained hash={shader}"
        with self.assertRaises(ValueError):
            selection(shader, "", log)

    def test_liveness_links(self):
        live = rows(HERE / "liveness.csv")
        sources = rows(HERE / "baseline.csv") + rows(HERE / "comparisons.csv")
        keys = {(r["shader"], r.get("comparison", "active"), r["machine_sha256"]) for r in sources}
        self.assertEqual(len(keys), len(live))
        for row in live:
            self.assertIn((row["shader"], row["variant"], row["machine_sha256"]), keys)
            self.assertGreaterEqual(int(row["allocated_vgpr"]), int(row["requested_vgpr"]))

    def test_baseline(self):
        data = rows(HERE / "baseline.csv")
        by_key = {r["shader"]: r for r in data}
        self.assertEqual(len(data), len(by_key))
        self.assertEqual(len(by_key), 12)
        for k, row in by_key.items():
            self.assertEqual(k, row["guest_blake3"][:16])
            self.assertRegex(row["dxil_blake3"], "^[0-9a-f]{64}$")
            self.assertEqual(row["target"], "gfx1100")
            self.assertIn(row["dxil_wave"], (row["wave"], "unconstrained"))
        self.assertEqual(by_key[FOCUS[0]]["source"], "opt24")
        self.assertEqual(by_key[FOCUS[1]]["source"], "translated")
        self.assertEqual(by_key[FOCUS[0]]["root_sha256"], by_key[FOCUS[1]]["root_sha256"])
        pairs = rows(HERE / "comparisons.csv")
        self.assertEqual({r["shader"] for r in pairs}, {k for k, v in by_key.items() if v["evidence"] == "active_pair"})
        for row in pairs:
            key = row["shader"]
            self.assertEqual(by_key[key]["translated_blake3"], row["comparison_dxil_blake3"])
            metrics = {k: v for k, v in row.items() if k in by_key[key] and k != "shader"}
            delta = compare(key, "translated", by_key[key], metrics, row["comparison_dxil_blake3"])
            self.assertEqual(int(row["delta_isa_bytes"]), delta["delta_isa_bytes"])
        for row in rows(HERE / "inferred.csv"):
            ref = by_key[row["shader"]]
            self.assertEqual(row["dxil_blake3"], ref["dxil_blake3"])
            self.assertNotEqual(row["root_sha256"], ref["root_sha256"])


if __name__ == "__main__":
    unittest.main()
