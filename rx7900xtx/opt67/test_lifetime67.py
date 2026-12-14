import unittest

from lifetime67 import MIB, analyze


class LifetimeReportTests(unittest.TestCase):
    def test_partial_does_not_inflate_totals_and_exit_records_stay_separate(self):
        rows = {
            "Opt61 lifecycle": [
                dict(report="3", phase="window", system_used=str(32 * MIB), system_limit=str(34 * MIB),
                     started="12", finished="10", retired="7", ram_available=str(5 * MIB)),
                dict(report="0", phase="begin", live="3"),
                dict(report="0", phase="drained", drained="1"),
                dict(report="0", phase="finish", drained="1", canceled="3", live="0", elapsed_us="3300"),
                dict(report="4", phase="closing", system_limit="0", system_used="0"),
            ],
            "Opt59 prepare": [
                dict(report="4", enabled="1", hits="50"),
                dict(report="3", enabled="1", sampled="1", hits="4", mip_init="1"),
            ],
            "Opt63 prepare": [
                dict(report="3", enabled="1", timed="1", adopt_us="956", commit_low="2"),
                dict(report="4", enabled="1", timed="1", commit_low="70"),
            ],
        }
        tables, lines = analyze(rows)
        output = tables["memory67"]
        self.assertEqual(len(output), 5)
        self.assertEqual([r["phase"] for r in output], ["window", "closing", "begin", "drained", "finish"])
        self.assertEqual(output[0]["margin_mib"], 2)
        self.assertEqual(output[0]["in_flight"], 2)
        self.assertEqual(output[0]["adoption_pct"], 80)
        self.assertEqual(output[0]["adopt_us"], 956)
        self.assertIsNone(output[1]["margin_mib"])
        text = "\n".join(lines)
        self.assertIn("实际采用 4", text)
        self.assertNotIn("实际采用 54", text)
        self.assertIn("系统提交不足 2", text)
        self.assertIn("已排空至目标提交", text)

    def test_no_fabricated_success_or_timing(self):
        rows = {
            "Opt61 lifecycle": [dict(report="0", phase="timeout", active="3")],
            "Opt59 prepare": [dict(report="7", enabled="1", hits="3", sampled="0", mip_init="0")],
            "Opt63 prepare": [dict(report="7", enabled="1", timed="0", adopt_us="0")],
        }
        tables, lines = analyze(rows)
        entry = tables["memory67"][0]
        self.assertIsNone(entry["adopt_us"])
        self.assertIsNone(entry["adoption_pct"])
        self.assertIsNone(entry["margin_mib"])
        self.assertIn("排空等待超时", "\n".join(lines))
        self.assertIn("无法确认", "\n".join(lines))

    def test_missing_and_ambiguous_records(self):
        self.assertEqual(analyze({})[0]["memory67"], [])
        event = dict(report="4", enabled="1", hits="7")
        tables, lines = analyze({"Opt59 prepare": [event, event, dict(report="5", hits="1")],
                                 "Opt56 partial": [dict(report="5")]})
        self.assertEqual([(r["report"], r["phase"]) for r in tables["memory67"]], [(5, "closing")])
        self.assertIn("记录重复", "\n".join(lines))


if __name__ == "__main__":
    unittest.main()
