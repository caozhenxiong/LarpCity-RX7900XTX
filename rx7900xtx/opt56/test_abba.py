"""Run with python -B -m unittest test_abba.py in this directory."""

import csv
import runpy
import tempfile
import unittest
from pathlib import Path

compare = runpy.run_path(str(Path(__file__).with_name("Compare-ABBA.py")))["compare"]


class Scorer(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.stems = [Path(tmp.name) / k for k in ("A1", "B1", "B2", "A2")]
        for i in range(4):
            self.write(i)

    def write(self, i, *, sampling=0, rate=None, samples=None, time=None, duplicate=False):
        stem = self.stems[i]
        def file(ext):
            return Path(str(stem) + "." + ext)

        trial = int(i in (1, 2))
        mode = "retain" if trial else "base"
        fps = [24, 26, 27, 25][i] if rate is None else rate
        phase = i if time is None else time
        ns = i if samples is None else samples
        file("run.txt").write_text(
            f"run={i:032x}\nprofile={mode}\ncase={'Retain' if trial else 'Default'}\n"
            "opt47=126\nopt55=255\ncache_mib=1024\ndiagnose=0\nrgp=False\nreadback=0\n"
            f"frame_rate=60\nstream_budget=default\nworkers=5\nbuild={'b'*64}\nsettings={'c'*64}\nexit_code=0\n",
            encoding="utf-8")
        messages = [
            "Opt47 policy requested=126 supported=true enabled=126",
            "Opt55 policy requested=255 enabled=255 supported=true diagnostic=false cache_mb=1024",
            f"Opt56 policy report=1 profile={mode.title()} diagnose=0 capture=0 retain={trial}",
        ]
        windows = [["endUTC", "frames", "estSeconds", "fps", "draws", "fsrRuntime", "fsrMaxRender",
                    "fsrMaxOutput", "configuredMode", "configuredFrameGeneration"]]
        queues = [["report", "queue", "endUTC", "frames", "draws", "sampling", "transition"]]
        streams = [["report", "endUTC", "requests"]]
        for j, draws in enumerate([5500, 6000, 4500, 9000, 9900], 1):
            n = 5 * fps
            us = [round(1e6 / fps) + ns] * n
            if j == 1:
                us[0] = 600000
            elif j == 4:
                us[0:2] = [100000, 50000]
            utc = f"2026-12-14T00:0{phase}:{j*5:02d}.000Z"
            requests = 15000 if j == 4 else 4000
            messages.extend([f"Opt40 present_us {us}",
                             f"{utc} INFO larp_gpu::host: {fps} fps, meter, {draws} draws/frame;",
                             f"Opt40 queues report={j} queue=0 frames={n} draws={draws} sampling={sampling} transition=false",
                             f"Opt40 stream report={j} slow_frames=0 requests={requests}"])
            queues.append([j, 0, utc, n, draws, sampling, "false"])
            streams.append([j, utc, requests])
            if draws >= 5000:
                windows.append([utc, n, 5, fps, draws, "4.1.2", "2560x1440", "3840x2160", "quality", "off"])
        if duplicate:
            windows.append(windows[-1])
        messages.append("title: ending (suspended)")
        file("log").write_text("\n".join(messages), encoding="utf-8")
        for ext, data in [("windows", windows), ("queues", queues), ("stream", streams)]:
            with file(ext + ".csv").open("w", encoding="utf-8-sig", newline="") as out:
                csv.writer(out).writerows(data)

    def test_paired_and_route(self):
        data = {(g, k): vals for g, k, *vals in compare(self.stems)}
        self.assertEqual(data["route", "windows"][0], 4)
        self.assertEqual(data["qualified", "windows"][0], 3)
        self.assertEqual(data["heavy_high", "fps"], [24, 26, 27, 25, 2, 2, 2, 1, "same_direction"])
        self.assertEqual(data["heavy_high", "ge50_per_min"][0], 24)
        self.assertEqual(data["heavy_high", "ge100_per_min"][0], 12)
        self.assertEqual(data["heavy_high", "p99_ms"][0], 50)
        self.assertAlmostEqual(data["heavy_high", "low1_fps"][0], 1e6 / 75000, places=4)
        self.assertEqual(data["heavy_low", "windows"][0], 1)
        sliced = {(g, k): vals for g, k, *vals in compare(self.stems, [0, 5])}
        self.assertEqual(sliced["route", "windows"][0], 1)
        self.assertEqual(sliced["heavy", "windows"][-1], "missing")
        with self.assertRaises(ValueError):
            compare(self.stems, [0, 21])

    def test_wrong_order_and_drift(self):
        with self.assertRaisesRegex(ValueError, "unordered"):
            compare([self.stems[i] for i in (0, 2, 1, 3)])
        self.write(3, rate=26)
        self.assertEqual(next(r[-1] for r in compare(self.stems) if r[:2] == ["route", "fps"]), "within_A_drift")

    def test_metadata_and_runtime(self):
        for ext, key, replacement in [
            ("run.txt", "exit_code=0", "exit_code=1"), ("run.txt", "rgp=False", "rgp=True"),
            ("run.txt", "readback=0", "readback=1"), ("run.txt", "build=b", "build=a"),
            ("run.txt", "settings=c", "settings=d"), ("log", "retain=1", "retain=0"),
            ("log", "title: ending (suspended)", "interrupted"), ("stream.csv", "15000", "15001"),
            ("log", "sampling=0", "sampling=1"),
            ("windows.csv", "quality", "balanced"),
        ]:
            with self.subTest(key=key):
                self.write(1)
                path = Path(str(self.stems[1]) + "." + ext)
                path.write_text(path.read_text(encoding="utf-8-sig").replace(key, replacement), encoding="utf-8")
                with self.assertRaises(ValueError):
                    compare(self.stems)

    def test_opt60_mip_trial_isolates_the_candidate(self):
        for i, base in enumerate(self.stems):
            on = int(i in (1, 2))
            info, log = (Path(str(base) + k) for k in (".run.txt", ".log"))
            meta = info.read_text().replace("profile=retain", "profile=base").replace("case=Retain", "case=Default")
            info.write_text(meta + f"edition=60\nmip59={on}\nmirror59=0\nsample60=0\nlearnpso=1\nhints_sha256={'d'*64}\n")
            data = log.read_text().replace("profile=Retain", "profile=Base").replace("retain=1", "retain=0")
            log.write_text(data + f"\nOpt59 prepare report=1 enabled={on}\nOpt59 mirror report=1 enabled=0\n")
        self.assertTrue(compare(self.stems))
        meta = info.read_text()
        info.write_text(meta.replace("hints_sha256=d", "hints_sha256=e"))
        with self.assertRaisesRegex(ValueError, "warmup lists"):
            compare(self.stems)
        info.write_text(meta)
        log.write_text(log.read_text().replace("prepare report=1 enabled=0", "prepare report=1 enabled=1"))
        with self.assertRaisesRegex(ValueError, "runtime mismatch"):
            compare(self.stems)

    def test_duplicate_or_sampled_run(self):
        self.write(2, sampling=1)
        with self.assertRaisesRegex(ValueError, "sampled"):
            compare(self.stems)
        self.write(2, duplicate=True)
        with self.assertRaisesRegex(ValueError, "repeated"):
            compare(self.stems)
        self.write(2, rate=26, samples=1)
        with self.assertRaisesRegex(ValueError, "duplicate run or samples"):
            compare(self.stems)
