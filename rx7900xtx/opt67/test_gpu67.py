import unittest
from gpu67 import WATCH, analyze


def fixture():
    return {
        "Opt66 sampling": [dict(report="66", window="8", epoch="3", render="2560x1440",
            output="3840x2160", preset="quality", target="1", aligned="1", step="finish",
            band="low", heavy="1", full="1", paired="1", credit="1")],
        "Opt60 sampling": [dict(report="66", window="8", step="finish", full="1", readback="1",
            frames="125", pairs0="3", pairs1="3", pairs2="3", paired="1")],
        "Opt64 phase": [dict(window="8", queue="0", phase="1", name="lighting", total_ms="5.5",
            compute_ms="4.2", graphics_ms="1.1", listed_ms=".8", other_ms="4.7", keys="1", overflow="0")],
        "Opt64 program": [dict(window="8", queue="0", phase="1", name="lighting",
            stage="compute", shader=WATCH[0], ms_frame=".8")],
        "Opt64 pairs": [dict(report="66", queue="0", phase="1", shader=s, nonempty="1",
            samples="3", groups="1000", gpu_us="125", ns_group="125") for s in WATCH],
    }


class Gpu67Tests(unittest.TestCase):
    def test_complete_and_missing_band(self):
        tables, lines = analyze(fixture())
        self.assertEqual(tables["cost67"][0]["ns_group"], 125)
        self.assertEqual(tables["phases67"][0]["top_shader"], WATCH[0])
        self.assertEqual(tables["bands67"][0]["paired"], 1)
        self.assertEqual(tables["bands67"][1]["reason"], "no_observation")
        self.assertIn("5.500", "\n".join(lines))

    def test_no_evidence_is_not_zero_time(self):
        tables, _ = analyze({})
        self.assertFalse(tables["gpuwindows67"])
        self.assertFalse(tables["cost67"])
        self.assertFalse(tables["phases67"])

    def test_unusable_captures(self):
        for event, field, value, expected in [
            ("Opt66 sampling", "preset", "switch", "non_target"),
            ("Opt66 sampling", "render", "2224x1248", "size_mismatch"),
            ("Opt66 sampling", "full", "0", "partial"),
            ("Opt60 sampling", "readback", "0", "no_readback"),
            ("Opt60 sampling", "window", "7", "boundary"),
            ("Opt64 pairs", "report", "65", "cross_window_or_lost"),
            ("Opt64 pairs", "groups", "0", "invalid_pairs"),
            ("Opt64 pairs", "nonempty", "4", "invalid_pairs"),
            ("Opt64 pairs", "gpu_us", "nan", "invalid_pairs"),
            ("Opt64 phase", "queue", "1", "missing_lighting"),
        ]:
            with self.subTest(field=field):
                rows = fixture()
                rows[event][0][field] = value
                tables, _ = analyze(rows)
                self.assertEqual(tables["gpuwindows67"][0]["pair_status"], expected)
                self.assertTrue(all(c["ns_group"] is None for c in tables["cost67"]))

    def test_separate_nonempty_bins_and_indirect_failures(self):
        rows = fixture()
        rows["Opt64 pairs"][1]["samples"] = "2"
        rows["Opt64 pairs"].append(dict(rows["Opt64 pairs"][1], samples="1", nonempty="2"))
        costs = analyze(rows)[0]["cost67"]
        self.assertEqual([v["ready"] for v in costs], [1, 0, 1, 0])
        rows["Opt58 indirect"] = [dict(report="66", overflow="1", replay="7")]
        result = analyze(rows)[0]["gpuwindows67"][0]
        self.assertEqual((result["replay"], result["pair_status"]), (7, "overflow"))

    def test_duplicate_id_and_missing_ranking(self):
        rows = fixture()
        rows["Opt64 program"] = []
        t = analyze(rows)[0]
        self.assertEqual(t["phases67"][0]["ranking_valid"], 0)
        self.assertEqual(t["phases67"][0]["total_ms"], 5.5)
        rows["Opt66 sampling"] *= 2
        self.assertEqual(analyze(rows)[0]["gpuwindows67"][0]["capture"], "ambiguous_window")
        rows = fixture()
        rows["Opt64 pairs"] *= 2
        self.assertEqual(analyze(rows)[0]["gpuwindows67"][0]["pair_status"], "duplicate_pairs")


if __name__ == "__main__":
    unittest.main()
