import unittest

import report67 as report


class DiagnosticReport(unittest.TestCase):
    def test_exit_and_game_allocation_failures_do_not_mix(self):
        rows, faults, end = report.events([
            "2026-01-01T12:00:00.000Z WARN 0x8007000E",
            "2026-01-01T12:01:11.100Z INFO Opt61 lifecycle phase=begin report=0",
            "2026-01-01T12:01:11.120Z WARN 0x8007000E",
            "2026-01-01T12:01:11.999Z INFO title: ending (did not finish suspending in time)"])
        self.assertEqual(rows["Opt61 lifecycle"][0]["phase"], "begin")
        self.assertEqual((faults["earlier_oom"],faults["exit_oom"],faults["timeout"]), (1,1,1))
        before, after = report.windows([dict(utc="2026-01-01T12:01:11.099Z",marginMiB=11),
                                        dict(utc="2026-01-01T12:01:11.121Z",marginMiB=2)], end)
        self.assertEqual((before["marginMiB"],after["marginMiB"]), (11.,2.))

    def test_wait_is_not_inferred_from_residency(self):
        events = ["Opt65 pso event=listed key=a", "Opt65 pso event=published key=a ready=1",
                  "Opt65 pso event=wait key=b elapsed_us=450000"]
        items = report.pipelines(report.events(events)[0])
        self.assertEqual(items[0]["longest_us"],450000)
        self.assertIsNone(items[1]["first_ready"])
        self.assertIsNone(items[1]["longest_us"])

    def test_pooled_low_uses_ceiling_and_worst_frame_times(self):
        metrics = report.frame_stats([20000]*99+[50000,150000])
        self.assertEqual(metrics["low1"],10)
        self.assertEqual(metrics["p99_ms"],50)
        self.assertEqual(metrics["within30"],98.02)

    def test_missing_clocks_and_non_target_samples_exclude_alignment(self):
        rows = {"Opt62 coverage":[dict(valid="1",window="1",unknown_us="3000"),
                                 dict(valid="0",window="2",unknown_us="3000"),
                                 dict(valid="1",window="3",unknown_us="3000")]}
        measured = report.coverage(rows,[dict(window=str(i),frames=3,report=i,
                              capture="complete" if i<3 else "non_target") for i in [1,2,3]])
        self.assertEqual([m["unknown_ms_frame"] for m in measured],[1.,None,None])
