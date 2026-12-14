import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "opt67"))
import report69 as report

SH = report.WATER[0]
DIGEST = 'a' * 64
PROGRAM = f"Opt69 program window=1 queue=0 phase=11 name=scene_water pso=1 stage=compute shader={SH} ticks=20 ms_frame=0.2 draws=0 direct=0 direct_groups=0 indirect=22 stretches=23 direct_shape=unknown"
PHASE = "Opt69 phase window=1 queue=0 phase=11 name=scene_water total_ms=0.25 listed_ms=0.2 unparsed_ms=0.01 overflow_ms=0 unattributed_ms=0.04 total_ticks=25 listed_ticks=20 unparsed_ticks=1 overflow_ticks=0 unattributed_ticks=4 keys=1 overflow=0"
BINARY = f"Opt69 binary shader={SH} dxil_blake3={DIGEST} bytes=100"
CAP = {"1":dict(report="42",window="1",heavy="1",band="high",frames="120",capture="complete",readback="1")}
OBS = {"42":dict(frames=120,verified68=1)}
STATIC = [dict(shader=SH, dxil_blake3=DIGEST, target="gfx1100", vgpr="144")]
INDIRECT = f"Opt69 indirect report=42 shader={SH} overflow=0 logical=133 host=133"
DISPATCH = f"Opt69 dispatch report=42 shader={SH} status=paired sample=10 queue=0 executions=1 ordinal=1 phase=11 split=0 host=1 stride=12 max=1 counted=0 fallback=0 recorded_report=42 submit_report=42 fence=10 x0=12 y0=2 z0=1 nonempty=1 groups=24 ticks=2400 hz=100000000"
PAIR = f"Opt69 pairs report=42 queue=0 phase=11 shader={SH} ordinal=1 nonempty=1 samples=1 groups=24 gpu_us=24 ns_group=1000"


def water(*lines):
    events, _ = report.parse(lines)
    return list(report.water_pairs(events,CAP,OBS))[0]


class Opt69(unittest.TestCase):
    def test_mixed_ansi_and_continuation(self):
        ev, version = report.parse(["overriding upscaler version \x1b[3mselected\x1b[0m=4.1.2",
                                   "  " + PROGRAM, PHASE, BINARY])
        self.assertEqual(version, "4.1.2")
        validated, joined = report.programs(ev,CAP,OBS,STATIC)
        self.assertEqual(validated[0]["status"], "ok")
        self.assertEqual(joined[0]["isa_status"], "dxil_match")
        self.assertEqual(report.hotspots(validated,joined)[0]["ms_frame"], 0.2)

    def test_missing_or_ambiguous_digest_cannot_match(self):
        for logs, expected in [([], "not_observed"), ([BINARY.replace(DIGEST,'f'*64)],"unmatched"),
                               ([BINARY,BINARY.replace(DIGEST,'f'*64)],"ambiguous")]:
            ev, _ = report.parse([PROGRAM,PHASE,*logs])
            self.assertEqual(report.programs(ev,CAP,OBS,STATIC)[1][0]["isa_status"], expected)

    def test_stage_and_tick_closure(self):
        for lines in ([PROGRAM], [PROGRAM,PHASE,PHASE], [PROGRAM,PHASE,PROGRAM],
                      [PROGRAM,PHASE.replace("total_ticks=25","total_ticks=26")],
                      [PROGRAM,PHASE.replace("overflow=0","overflow=1")],
                      [PROGRAM.replace("stage=compute","stage=invalid"), PHASE],
                      [PROGRAM.replace("ms_frame=0.2","ms_frame=nan"), PHASE]):
            ev, _ = report.parse(lines)
            self.assertFalse(report.hotspots(*report.programs(ev,CAP,OBS,STATIC)))

    def test_graphics_partial_quality_and_queue(self):
        ev, _ = report.parse([PROGRAM.replace("stage=compute","stage=pixel"),PHASE,BINARY])
        rows, joined = report.programs(ev,CAP,OBS,STATIC)
        self.assertEqual(joined[0]["isa_status"], "graphics")
        self.assertEqual(report.programs(ev,CAP,{},STATIC)[0][0]["status"],"unverified_window")
        self.assertEqual(report.hotspots(rows+[dict(rows[0],window="2",frames=360)], joined)[0]["ms_frame"], .05)
        self.assertEqual(report.hotspots(rows+[dict(rows[0],queue="1")],joined)[0]["ms_frame"], .2)

    def test_water_sparse_instance(self):
        value = water(INDIRECT,DISPATCH,PAIR)
        self.assertEqual((value["samples"],value["groups"],value["gpu_us"],value["ns_group"]), (1,24,24.,1000.))

    def test_invalid_water_join(self):
        for before, after in (("recorded_report=42","recorded_report=41"),("submit_report=42","submit_report=43"),
                             ("executions=1","executions=2"),("x0=12","x0=4"),("ticks=2400","ticks=240"),
                             ("phase=11","phase=1"), ("split=0","split=1"), ("fence=10","fence=0")):
            self.assertIsNone(water(INDIRECT,DISPATCH.replace(before,after),PAIR)["ns_group"])
        for lines in ([INDIRECT,DISPATCH,DISPATCH,PAIR], [INDIRECT,DISPATCH,PAIR,PAIR],
                      [INDIRECT,DISPATCH], [INDIRECT.replace("overflow=0","overflow=1"),DISPATCH,PAIR]):
            self.assertIsNone(water(*lines)["groups"])

    def test_rgp_request_does_not_prove_a_profile(self):
        with tempfile.TemporaryDirectory() as d:
            s = Path(d)/"demo"
            text = "UTC Opt68 request band=high report=42 draws=9500\nUTC Opt68 result status=file band=high report=42 bytes=5 fixed=0"
            Path(f"{s}.rgp.trigger.txt").write_text(text)
            self.assertEqual(report.external(s,"high")["status"],"unverified")
            Path(f"{s}.rgp").write_bytes(b"dummy")
            self.assertEqual(report.external(s,"low")["status"],"unverified")
            self.assertEqual(report.external(s,"high")["status"],"file_uninspected")

    def test_margin_and_actual_dimensions(self):
        size = dict(report="5",epoch="2",preset="quality",render="2560x1440",output="3840x2160",source="fsr_record",
                    frames="2",presents="2",covered="2",success="2",failed="0",skipped="0",missing="0",
                    duplicate="0",mixed="0",switched="0")
        frame = dict(report="5",frames=2,configured_fg="off",draws=9000,present_us=80000)
        mem = dict(report=5,phase="window",margin_mib=639,commit_low=25)
        parts = dict(framewindows67=[frame],sizes67=[size],memory67=[mem])
        def make():
            return report.route(parts,[dict(report="5",frames="2",requests_s="3000")],"4.1.2",dict(fsr68="4.1.2"),4)
        got = make()[0]
        self.assertEqual((got["band"],got["budget"],got["verified68"],got["rgp_after_request"]),("high","below",1,1))
        self.assertEqual(list(report.summaries(make()))[0]["fps"],25.)
        parts["stream68"] = [dict(report="5",requests="120")]
        light = report.route(parts, [], "4.1.2", dict(fsr68="4.1.2"), 0)[0]
        self.assertEqual((light["band"],light["requests_s"]), ("middle",1500))
        mem["margin_mib"] = None
        self.assertEqual(make()[0]["budget"],"unknown")
        for key, value in (("covered","1"),("mixed","1"),("switched","1"),("render","2224x1248")):
            parts["sizes67"]=[dict(size,**{key:value})]
            self.assertFalse(make()[0]["verified68"])

    def test_versions_can_be_ambiguous(self):
        self.assertEqual(report.parse(["overriding upscaler version selected="+v for v in ("4.1.2","3.1.6")])[1],"unknown")


if __name__ == "__main__":
    unittest.main()
