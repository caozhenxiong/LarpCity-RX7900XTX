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

    def test_performance_uses_fsr_recordings_even_in_play_and_keeps_stalls(self):
        from unittest.mock import mock_open, patch

        stamp = "2026-01-01T12:00:00.123Z"
        line = ("Opt40 present_us [40000, 904000]\n"
                f"{stamp} INFO larp_gpu::host: 2.1 fps, 472.0 ms/frame, 9500 draws/frame; ok\n")
        base = dict(endUTC=stamp, frames="2", draws="9500")
        windows = [dict(base, configuredFrameGeneration="off", fsrMaxRender="2224x1248")]
        queues = [dict(base, report="9", queue="0", sampling="0")]
        sizes = dict(report="9", frames="2", presents="2", success="2", covered="2",
                     epoch="3", preset="quality", target="1", render="2560x1440",
                     output="3840x2160", source="fsr_record", missing="0",
                     duplicate="0", failed="0", skipped="0", mixed="0", switched="0", transition="1")

        def run(row):
            with patch.object(report, "get_rows", side_effect=[queues, windows]), \
                    patch.object(report.Path, "open", mock_open(read_data=line)):
                return report.performance("play", row, {"diagnose": "0"})[0]

        result = run({"Opt67 sizes": [sizes]})
        self.assertEqual(result["framewindows67"][0]["render"], "2560x1440")
        self.assertEqual([r["group"] for r in result["framesummary67"]], ["all", "quality", "heavy"])
        self.assertEqual(result["framesummary67"][1]["p99_ms"], 904.)
        windows[0]["fsrMaxRender"] = "2560x1440"
        for invalid in ([], [sizes, sizes], [dict(sizes, skipped="1")], [dict(sizes, switched="1")],
                        [dict(sizes, covered="1")], [dict(sizes, epoch="0")], [dict(sizes, source="max")]):
            bad = run({"Opt67 sizes": invalid, "Opt66 sampling": [dict(sizes, aligned="1")]})
            self.assertEqual([r["group"] for r in bad["framesummary67"]], ["all"])
        windows[0]["configuredFrameGeneration"] = "on"
        self.assertEqual(run({"Opt67 sizes": [sizes]})["framewindows67"][0]["quality"], 0)

    def test_pooled_low_uses_ceiling_and_worst_frame_times(self):
        metrics = report.frame_stats([20000]*99+[50000,150000])
        self.assertEqual(metrics["low1"],10)
        self.assertEqual(metrics["p99_ms"],50)
        self.assertEqual(metrics["within30"],98.02)

    def test_missing_clocks_and_non_target_samples_exclude_alignment(self):
        rows = {"Opt62 coverage":[dict(valid="1",window="1",unknown_us="3000",gpu_valid="1",
                                      cpu_complete="1",open_scopes="0",lost_events="0",dropped="0",calls="1"),
                                 dict(valid="0",window="2",unknown_us="3000"),
                                 dict(valid="1",window="3",unknown_us="3000")]}
        measured = report.coverage(rows,[dict(window=str(i),frames=3,report=i,
                              capture="complete" if i<3 else "non_target") for i in [1,2,3]])
        self.assertEqual([m["unknown_ms_frame"] for m in measured],[1.,None,None])

    def test_alignment_cpu_incomplete_retains_only_gpu_coverage(self):
        c = [dict(window="1", frames=2, report="4", capture="complete")]
        row = dict(valid="1", window="1", gpu_valid="1", dropped="0", cpu_complete="1", open_scopes="0",
                   lost_events="0", calls="2", uncovered_us="7000", pso_make_us="3000", pso_wait_us="2000")
        def read(**change):
            return report.coverage({"Opt62 coverage":[dict(row, **change)]}, c)[0]
        self.assertEqual(read()["pso_make_ms_frame"], 1.5)
        for k, v in [("open_scopes","2"),("cpu_complete","0"),("lost_events","1"),("tail_lost","1"),("calls","0")]:
            r = read(**{k:v})
            self.assertEqual((r["eligible"],r["uncovered_ms_frame"],r["pso_wait_ms_frame"]),(0,3.5,None))
        self.assertIsNone(read(dropped="1")["uncovered_ms_frame"])
        self.assertFalse(report.coverage({"Opt62 coverage":[row,row]},c)[0]["gpu_eligible"])

    def test_first_ready_rate_uses_final_exact_counters_and_ready_publish(self):
        rows = report.events(["Opt65 summary exact=24 resident=20 first_ready=0 first_late=0",
                              "Opt65 pso event=published key=a ready=0"])[0]
        self.assertIsNone(report.pipeline_totals(rows)[0]["first_ready_pct"])
        self.assertEqual(report.pipelines(rows)[0]["published"],0)
        rows["Opt65 totals"] = [dict(first_ready="3", first_late="1")]
        r = report.pipeline_totals(rows)[0]
        self.assertEqual((r["resident"],r["first_seen"],r["first_ready_pct"]),("20",4,75))
