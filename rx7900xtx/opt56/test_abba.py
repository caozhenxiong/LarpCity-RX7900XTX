"""Run with python -B -m unittest test_abba.py in this directory."""

import csv
import hashlib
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

    def frozen(self, bundle=True, opt70=False):
        for i, base in enumerate(self.stems):
            self.write(i)
            b = int(i in (1, 2))
            active, mip = (1, 1) if opt70 else ((b, 1) if bundle else (1, b))
            info, log, warm = (Path(str(base) + k) for k in (".run.txt", ".log", ".warm67.log"))
            switches = dict(drain61=active, gaps62=0, prepare63=active, phases64=0,
                            pso65=active, late66=0, recheck67=active)
            hot = "Opt19 plan hot_keys=21 related_budget=24 live_budget=24"
            ident = "Opt65 identity id=00abcd state=match entries=80" if active else ""
            warm.write_text(f"Offline pipeline store: C:/test/blobs-windows-v1-{'a'*64}-{'1'*16}-plain\n"
                            f"{hot}\n{ident}\nOffline warmup finished=86 loaded=32 already_cached=48 new=0 "
                            "pending_writes=0 omitted=6 skipped_bad=0 guard_caught=0 failures=0 shader_hits=4 shader_misses=0\n")
            meta = info.read_text().replace("profile=retain", "profile=base").replace("case=Retain", "case=Default")
            info.write_text(meta + f"edition=67\nmip59={mip}\nmirror59=0\nsample60=0\nlearnpso=1\nhints_sha256={'d'*64}\n"
                            f"frozen=1\nfrozen_verified=1\nfreeze_id={'a'*32}\nsizes67=1\nbaseline67={1-active}\n"
                            f"history_sha256={'c'*64}\ncontrols_sha256={'f'*64}\ndata_sha256={'e'*64}\nhot_keys=21\n"
                            f"warm_sha256={hashlib.sha256(warm.read_bytes()).hexdigest()}\n" +
                            "".join(f"{k}={v}\n" for k, v in switches.items()))
            data = log.read_text().replace("profile=Retain", "profile=Base").replace("retain=1", "retain=0")
            flags = " ".join(f"LARP_OPT{k[-2:]}_{k[:-2].upper()}={v}" for k, v in switches.items())
            data += (f"\nlaunch LARP_OPT67_SIZES=1 LARP_OPT67_FROZEN=1 {flags}\n{hot}\n{ident}\n"
                     f"Opt59 prepare report=1 enabled={mip}\nOpt59 mirror report=1 enabled=0\n"
                     "pipeline warm manifest: loaded, entries=80\n"
                     "the title gets its input made=86 created_without_blob=0 shader_cache_misses=0 manifest_skipped=48\n")
            n = 5 * [24, 26, 27, 25][i]
            for r in range(1, 6):
                data += (f"Opt67 sizes report={r} frames={n} epoch=2 render=2560x1440 output=3840x2160 "
                         f"preset=quality target=1 success={n} failed=0 skipped=0 covered={n} missing=0 "
                         f"duplicate=0 mixed=0 switched=0 transition=0 source=fsr_record presents={n}\n")
            data += "Opt67 reads stale=0 overlap=0\n"
            if active:
                data += ("Opt61 lifecycle phase=finish drained=1 target_valid=1 callback_done=1 deadline=0 reason=target_met\n"
                         f"Opt63 prepare report=1 enabled={mip}\nOpt67 resources report=1\n")
            if opt70:
                info.write_text(info.read_text().replace(
                    "edition=67", "edition=70\nband68=Off\ngpu69=0\nbaseline69=0\nfsr68=4.1.2\n"
                    f"pso70={b}\ntexture70={b}\nprobe70=0\namd70=Off\nbaseline70={1-b}"))
                data = data.replace("launch LARP_", "launch LARP_OPT36_PSO=1 LARP_OPT69_GPU=0 "
                                    f"LARP_OPT70_PSO={b} LARP_OPT70_TEXTURE={b} LARP_OPT70_PROBE=0 LARP_")
                if b:
                    data += "Opt70 pso policy exact=21 retries_per_key=1 events_per_kind=512\n"
            log.write_text(data)

    def frozen73(self, shader=False, distinct=True):
        self.frozen(opt70=True)
        for i, base in enumerate(self.stems):
            b = int(i in (1, 2))
            g, s = int(b and not shader), int(b and shader)
            info, log, warm = (Path(str(base) + k) for k in (".run.txt", ".log", ".warm67.log"))
            meta = info.read_text().replace("edition=70", "edition=73").replace(
                "pso70=0", "pso70=1").replace("texture70=0", "texture70=1").replace("baseline70=1", "baseline70=0")
            data = log.read_text().replace("LARP_OPT70_PSO=0", "LARP_OPT70_PSO=1").replace(
                "LARP_OPT70_TEXTURE=0", "LARP_OPT70_TEXTURE=1").replace(
                "launch LARP_", f"launch LARP_OPT71=0 LARP_OPT72={s} LARP_OPT73={g} LARP_")
            data += f"\nOpt73 policy probe71=0 shader72={s} bindings73={g}\n"
            if s:
                data += "Opt72 validated=1 expected=1\nOpt72 active hash=919bafe017d59512 metadata=preserved\n"
                if distinct:
                    previous = hashlib.sha256(warm.read_bytes()).hexdigest()
                    warm.write_text(warm.read_text().replace("id=00abcd", "id=72abcd"))
                    meta = meta.replace(previous, hashlib.sha256(warm.read_bytes()).hexdigest())
                    data = data.replace("id=00abcd", "id=72abcd")
            info.write_text(meta + f"probe71=0\nshader72={s}\nbindings73={g}\nbaseline73={1-b}\n")
            log.write_text(data)

    def test_opt73_separates_bindings_and_shader_trials(self):
        for shader, trial, wrong in [(True, "shader72", "bindings73"), (False, "bindings73", "shader72")]:
            self.frozen73(shader)
            result = {(g, k): vs for g, k, *vs in compare(self.stems, trial=trial)}
            self.assertEqual(result["qualified_low", "windows"][:4], [3] * 4)
            for mode in (wrong, "opt70", "mip", "bundle"):
                with self.subTest(trial=trial, mode=mode), self.assertRaises(ValueError):
                    compare(self.stems, trial=mode)
        self.assertTrue(compare(self.stems, trial="opt73"))
        self.frozen73(True, distinct=False)
        with self.assertRaisesRegex(ValueError, "warm identities"):
            compare(self.stems, trial="shader72")

    def test_opt73_rejects_mixed_flags_or_inactive_candidate(self):
        for shader, leg, ext, key, value in (
                (False, 0, "run.txt", "baseline73=1", "baseline73=0"),
                (False, 2, "run.txt", "bindings73=1", "bindings73=0"),
                (False, 1, "log", "LARP_OPT73=1", "LARP_OPT73=0"),
                (False, 2, "log", "bindings73=1", "bindings73=0"),
                (False, 0, "log", "LARP_OPT71=0", "LARP_OPT71=1"),
                (False, 0, "log", "LARP_OPT70_PSO=1", "LARP_OPT70_PSO=0"),
                (False, 3, "log", "Opt73 policy", "Opt71 relay\nOpt73 policy"),
                (False, 1, "log", "Opt73 policy", "Opt72 validated=1\nOpt73 policy"),
                (True, 2, "log", "validated=1", "validated=0"),
                (True, 1, "log", "metadata=preserved", "metadata=missing"),
                (True, 2, "log", "LARP_OPT72=1", "LARP_OPT72=0"),
                (True, 1, "run.txt", "bindings73=0", "bindings73=1")):
            with self.subTest(leg=leg, key=key):
                self.frozen73(shader)
                path = Path(str(self.stems[leg]) + "." + ext)
                original = path.read_text()
                self.assertIn(key, original)
                path.write_text(original.replace(key, value))
                with self.assertRaises(ValueError):
                    compare(self.stems, trial="shader72" if shader else "bindings73")

    def test_opt70_requires_a_separate_frozen_pair(self):
        self.frozen()
        with self.assertRaisesRegex(ValueError, "edition=70"):
            compare(self.stems, trial="opt70")
        self.frozen(opt70=True)
        rows = {(g, k): vals for g, k, *vals in compare(self.stems, trial="opt70")}
        self.assertEqual(rows["route", "windows"][:4], [5] * 4)
        for trial in ("mip", "bundle"):
            with self.subTest(trial=trial), self.assertRaisesRegex(ValueError, "trial opt70"):
                compare(self.stems, trial=trial)
        with self.assertRaisesRegex(ValueError, "Opt70 frozen Play leg"):
            compare([self.stems[i] for i in (1, 0, 3, 2)], trial="opt70")

    def test_opt70_checks_both_legs_and_inherited_launch_switches(self):
        self.frozen(opt70=True)
        for i, ext, key, value in (
                (3, "run.txt", "edition=70", "edition=69"),
                (0, "run.txt", "baseline70=1", "baseline70=0"),
                (2, "run.txt", "baseline70=0", "baseline70=1"),
                (3, "run.txt", "pso70=0", "pso70=1"),
                (1, "run.txt", "texture70=1", "texture70=0"),
                (3, "run.txt", "probe70=0", "probe70=1"),
                (2, "run.txt", "amd70=Off", "amd70=Timeline"),
                (1, "run.txt", "frozen=1", "frozen=0"),
                (1, "run.txt", "mip59=1", "mip59=0"),
                (2, "run.txt", "band68=Off", "band68=High"),
                (3, "run.txt", "baseline69=0", "baseline69=1"),
                (2, "run.txt", "history_sha256=c", "history_sha256=b"),
                (2, "log", "LARP_OPT36_PSO=1", "LARP_OPT36_PSO=0"),
                (2, "log", "LARP_OPT69_GPU=0", "LARP_OPT69_GPU=1"),
                (3, "log", "LARP_OPT70_PSO=0", "LARP_OPT70_PSO=1"),
                (1, "log", "LARP_OPT70_TEXTURE=1", "LARP_OPT70_TEXTURE=0"),
                (2, "log", "LARP_OPT70_PROBE=0", "LARP_OPT70_PROBE=1"),
                (0, "log", "LARP_OPT70_PROBE=0", ""),
                (1, "log", "LARP_OPT70_PSO=1", "LARP_OPT70_PSO=0 LARP_OPT70_PSO=1"),
                (0, "log", "Opt67 reads", "Opt70 clocks window=1 valid=1\nOpt67 reads")):
            with self.subTest(leg=i, key=key, value=value):
                path = Path(str(self.stems[i]) + "." + ext)
                original = path.read_text()
                self.assertIn(key, original)
                path.write_text(original.replace(key, value))
                try:
                    with self.assertRaises(ValueError):
                        compare(self.stems, trial="opt70")
                finally:
                    path.write_text(original)

    def test_opt70_rejects_os_error_1455_in_play_or_warmup(self):
        self.frozen(opt70=True)
        log, info, warm = (Path(str(self.stems[2]) + k) for k in (".log", ".run.txt", ".warm67.log"))
        original = log.read_text()
        message = '\nWARN larp_gpu::pager: streamed memory: refused error="(os error 1455)"\n'
        log.write_text(original + message)
        with self.assertRaisesRegex(ValueError, "1455"):
            compare(self.stems, trial="opt70")
        log.write_text(original + "\nOpt70 pso event=wait elapsed_us=1455\n")
        self.assertTrue(compare(self.stems, trial="opt70"))
        old = hashlib.sha256(warm.read_bytes()).hexdigest()
        warm.write_text(warm.read_text() + message)
        info.write_text(info.read_text().replace(old, hashlib.sha256(warm.read_bytes()).hexdigest()))
        with self.assertRaisesRegex(ValueError, "1455"):
            compare(self.stems, trial="opt70")

    def test_opt69_frozen_play_rejects_captures_and_experiments(self):
        self.frozen()
        for base in self.stems:
            info, log = (Path(str(base) + suffix) for suffix in (".run.txt", ".log"))
            info.write_text(info.read_text().replace("edition=67", "edition=69\nband68=Off\ngpu69=0\n"
                                                    "baseline69=0\nfsr68=4.1.2"))
            log.write_text(log.read_text().replace("launch LARP_", "launch LARP_OPT69_GPU=0 LARP_"))
        self.assertTrue(compare(self.stems, trial="bundle"))
        for path, key, value in (
            (info, "edition=69", "edition=67"), (info, "gpu69=0", "gpu69=1"),
            (info, "band68=Off", "band68=High"), (info, "fsr68=4.1.2", "fsr68=3.1.6"),
            (info, "baseline69=0", "baseline69=0\nexperiment68=Quality"),
            (log, "LARP_OPT69_GPU=0", "LARP_OPT69_GPU=1"),
            (log, "Opt67 reads", "Opt69 phase\nOpt67 reads")
        ):
            old = path.read_text()
            path.write_text(old.replace(key, value))
            with self.subTest(value=value), self.assertRaises(ValueError):
                compare(self.stems, trial="bundle")
            path.write_text(old)

    def test_opt67_bundle_is_a_distinct_trial(self):
        self.frozen()
        self.assertTrue(compare(self.stems, trial="bundle"))
        with self.assertRaises(ValueError):
            compare(self.stems)
        self.frozen(bundle=False)
        self.assertTrue(compare(self.stems))
        with self.assertRaises(ValueError):
            compare(self.stems, trial="bundle")

    def test_opt67_rejects_warm_drift_capture_bad_drain_and_unknown_sizes(self):
        for ext, key, value in (
                ("run.txt", "history_sha256=c", "history_sha256=d"),
                ("run.txt", "data_sha256=e", "data_sha256=f"),
                ("run.txt", "freeze_id=a", "freeze_id=b"),
                ("run.txt", "frozen_verified=1", "frozen_verified=0"),
                ("run.txt", "baseline67=0", "baseline67=1"),
                ("log", "LARP_OPT65_PSO=1", "LARP_OPT65_PSO=0"),
                ("log", "state=match", "state=stale"),
                ("log", "shader_cache_misses=0", "shader_cache_misses=1"),
                ("log", "target_met", "target_pending"),
                ("log", "reads stale=0", "reads stale=1"),
                ("log", "overlap=0", "overlap=1"),
                ("log", "Opt67 reads", "missing reads"),
                ("log", "switched=0", "switched=1"),
                ("log", "success=130", "success=129"),
                ("log", "preset=quality", "preset=balanced"),
                ("log", "sizes report=3", "suppressed report=3"),
                ("log", "report=3 frames=130 epoch=2", "report=3 frames=130 epoch=3"),
                ("log", "target=1", "target=0"),
                ("log", "sampling=0", "sampling=1"),
                ("warm67.log", "new=0", "new=1")):
            with self.subTest(key=key):
                self.frozen()
                path = Path(str(self.stems[1]) + "." + ext)
                original = path.read_text()
                self.assertIn(key, original)
                path.write_text(original.replace(key, value))
                with self.assertRaises(ValueError):
                    compare(self.stems, trial="bundle")

    def test_opt67_keeps_verified_pso_long_frame(self):
        self.frozen()
        for stem in self.stems:
            log = Path(str(stem) + ".log")
            log.write_text(log.read_text().replace("transition=false", "transition=true").replace("transition=0", "transition=1"))
            q = Path(str(stem) + ".queues.csv")
            q.write_text(q.read_text(encoding="utf-8-sig").replace("false", "true"))
        values = {(g, k): vals for g, k, *vals in compare(self.stems, trial="bundle")}
        self.assertEqual(values["route", "windows"][0], 5)
        self.assertGreater(values["route", "ge100_per_min"][0], 4)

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
