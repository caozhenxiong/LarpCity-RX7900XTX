import unittest
from gpu67 import WATCH, analyze


def fixture():
    return {
        "Opt67 sizes": [dict(report="66", frames="125", epoch="3", render="2560x1440",
            output="3840x2160", preset="quality", target="1", success="125", failed="0",
            skipped="0", covered="125", missing="0", duplicate="0", mixed="0", switched="0",
            transition="0", source="fsr_record", presents="125")],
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
        tables = analyze(rows)[0]
        self.assertEqual([v["ready"] for v in tables["cost67"]], [1, 0, 1, 0])
        self.assertEqual(tables["bands67"][0]["paired"], 1)
        self.assertEqual(tables["bands67"][0]["comparable"], 0)
        self.assertIn("thin_strata", tables["bands67"][0]["reason"])
        rows["Opt58 indirect"] = [dict(report="66", overflow="1", replay="7")]
        result = analyze(rows)[0]["gpuwindows67"][0]
        self.assertEqual((result["replay"], result["pair_status"]), (7, "overflow"))

    def test_fsr_needs_successful_recordings_for_every_present(self):
        for key, value in (("source", "context"), ("frames", "126"), ("covered", "124"),
                           ("presents", "124"), ("epoch", "4"), ("render", "2224x1248"),
                           ("success", "126"), ("duplicate", "1"), ("missing", "1"),
                           ("failed", "1"), ("skipped", "1"), ("mixed", "1"),
                           ("transition", "1"), ("switched", "1")):
            with self.subTest(key=key):
                rows = fixture()
                rows["Opt67 sizes"][0][key] = value
                tables = analyze(rows)[0]
                self.assertFalse(tables["gpuwindows67"][0]["comparable"])
                self.assertTrue(all(c["ns_group"] is None for c in tables["cost67"]))
        for count in (0, 2):
            rows = fixture()
            rows["Opt67 sizes"] *= count
            tables = analyze(rows)[0]
            self.assertEqual(tables["gpuwindows67"][0]["capture"], "missing_size_record")
            self.assertEqual(tables["bands67"][0]["observed"], 0)

    def test_stream_cost_requires_same_nonempty_count(self):
        rows, high = fixture(), fixture()
        high["Opt66 sampling"][0]["band"] = "high"
        high["Opt64 pairs"][1]["nonempty"] = "2"
        for event, records in high.items():
            for item in records:
                if "report" in item:
                    item["report"] = "60"
                if "window" in item:
                    item["window"] = "6"
            rows[event].extend(records)
        result = analyze(rows)[0]
        self.assertEqual([b["comparable"] for b in result["bands67"]], [1, 1])
        self.assertEqual(sum(v["matched"] for v in result["strata67"]), 2)
        for r in result["strata67"]:
            if r["shader"] == WATCH[1]:
                self.assertFalse(r["matched"])
                self.assertTrue(None in (r["low_ns_group"], r["high_ns_group"]))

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
