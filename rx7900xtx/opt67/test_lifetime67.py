import unittest

from lifetime67 import MIB, analyze


class LifetimeReportTests(unittest.TestCase):
    def test_partial_does_not_inflate_totals_and_exit_records_stay_separate(self):
        rows = {
            "Opt61 lifecycle": [
                dict(report="3", phase="window", system_used=str(32 * MIB), system_limit=str(34 * MIB),
                     started="12", finished="10", retired="7", ram_available=str(5 * MIB)),
                dict(report="0", phase="begin", live="3"),
                dict(report="0", phase="observed", drained="0", reason="target_pending"),
                dict(report="0", phase="finish", drained="1", canceled="3", live="0", elapsed_us="3300",
                     active="0", live_bytes="0", target_valid="1", target="34", started="36", after_target="2",
                     finished="34", callback_done="1", deadline="0", reason="target_met", retired="9"),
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
        self.assertEqual([r["phase"] for r in output], ["window", "closing", "begin", "observed", "finish"])
        self.assertEqual(output[0]["margin_mib"], 2)
        self.assertEqual(output[0]["in_flight"], 2)
        self.assertEqual(output[0]["adoption_pct"], 80)
        self.assertEqual(output[0]["adopt_us"], 956)
        self.assertIsNone(output[1]["margin_mib"])
        text = "\n".join(lines)
        self.assertIn("实际采用 4", text)
        self.assertNotIn("实际采用 54", text)
        self.assertIn("系统提交不足 2", text)
        self.assertIn("固定目标提交已完成", text)
        self.assertIn("目标之后启动 2 次提交", text)
        self.assertIn("9 项已入退休队列", text)

    def test_unavailable_memory_stays_missing_and_zero_ram_requires_valid_bit(self):
        memory = [
            dict(report="1", phase="window", ram_available="0", private_bytes="0", vram_budget="0",
                 system_used="0", system_limit="0"),
            dict(report="2", phase="window", ram_available="0", ram_valid="1", vram_valid="1",
                 vram_used="0", vram_budget="10"),
            dict(report="3", phase="window", ram_available="0", ram_valid="0", private_bytes="12",
                 private_valid="0", system_valid="0", system_used="1", system_limit="77"),
        ]
        tables, lines = analyze({"Opt61 lifecycle": memory, "Opt59 prepare": [dict(report="3", enabled="1")],
                                "Opt63 prepare": [dict(report="3", enabled="1", ram_missing="5")]})
        a, b, c = tables["memory67"]
        for row in (a, c):
            for key in ("ram_available", "ram_available_mib", "private_bytes_mib", "margin_mib"):
                self.assertIsNone(row[key])
        self.assertEqual(b["ram_available_mib"], 0)
        self.assertEqual(b["vram_used_mib"], 0)
        self.assertIn("物理内存缺测 5", "\n".join(lines))

    def test_deadline_and_fixed_target_are_not_inferred_from_drained_flag(self):
        for reason, expected in (("callback_deadline", "挂起回调未在截止前完成"),
                                 ("cleanup_deadline", "清理期间到达截止时间"),
                                 ("budget_skip", "跳过可选清理"),
                                 ("target_met", "记录不完整或矛盾")):
            end = dict(report="0", phase="finish", drained="1", target_valid="0", target="0", finished="7",
                       reason=reason, active="0", live="0", live_bytes="0", deadline="1")
            tables, lines = analyze({"Opt61 lifecycle": [end]})
            self.assertIsNone(tables["memory67"][0]["target_met"])
            self.assertIn(expected, "\n".join(lines))
            self.assertNotIn("固定目标提交已完成", "\n".join(lines))

    def test_fixed_target_must_have_been_reached(self):
        end = dict(report="0", phase="finish", drained="1", target_valid="1", target="8", finished="7",
                   callback_done="1", reason="target_met", active="0", live="0", live_bytes="0")
        tables, lines = analyze({"Opt61 lifecycle": [end]})
        self.assertEqual(tables["memory67"][0]["target_met"], 0)
        self.assertIn("尚未确认排空", "\n".join(lines))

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
