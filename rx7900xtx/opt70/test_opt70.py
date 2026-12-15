import sys
from collections import defaultdict
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

ROOT = Path(__file__).resolve().parent
sys.path[:0] = [str(ROOT),str(ROOT.parent/"opt69"),str(ROOT.parent/"opt67")]
import hints70
import report70


def event(key, a, b, frame=3):
    return dict(event="wait",key=key*32,kind="0",ready="1",begin_us=str(a),end_us=str(b),
                elapsed_us=str(b-a),frame=str(frame))


def source(*events):
    return hints70.source("Opt70 pso "+" ".join(f"{k}={v}" for k,v in e.items()) for e in events)[0]


class Opt70(unittest.TestCase):
    def test_overlap_and_same_frame(self):
        a,b = event("a",0,220000),event("b",10000,230000)
        c = event("c",220000,350000)
        self.assertFalse(source(a,b))
        self.assertFalse(source(a,a))
        self.assertFalse(source(a,dict(c,frame="4")))
        self.assertEqual(source(a,b,c),{"a"*32:220000,"b"*32:220000,"c"*32:130000})
        rows = list(report70.stalls([a,b,c]))
        self.assertEqual((rows[0]["wall_us"],rows[0]["series"]),(350000,1))

    def test_reject_malformed_wait(self):
        a = event("a",1000,401000)
        self.assertEqual(source(a),{"a"*32:400000})
        for bad in (dict(a, elapsed_us="1"),dict(a,key="0"*33),dict(a,kind="4"),
                    dict(a,ready="0"),dict(a,end_us="900")):
            self.assertFalse(source(bad))

    def test_rank_and_clock_fallback(self):
        with TemporaryDirectory() as d:
            p = Path(d)/"reference-Opt69.log"
            stamp = "2026-12-14T16:30:58."
            log = [stamp+suffix+"Z Opt65 pso event=wait key="+key*32+
                   " kind=0 frame=11769 ready=1 elapsed_us=227593 low=1\n"
                   for key,suffix in [("a","417936"),("b","645778")]]
            p.write_text("".join(log),encoding="utf-8")
            old = p.with_name("reference-Opt67.log")
            old.write_text("".join(f"Opt65 pso event=wait key={k:032x} kind=0 frame=3 ready=1 elapsed_us=900000 low=0\n"
                                   for k in range(50)),encoding="utf-8")
            order = hints70.rank([old,p])
            self.assertEqual(len(order),24)
            self.assertEqual(order[:2],["exact "+"a"*32,"exact "+"b"*32])
            p.write_text("".join(log).replace("645778","418936"),encoding="utf-8")
            self.assertEqual(hints70.rank([p]),[])

    def test_first_use_evidence(self):
        key = "a"*32
        rows=[dict(key=key,event="scheduled",rank="0"),dict(key=key,event="make",ready="1",end_us="990",blob="1")]
        self.assertIsNone(list(report70.pipeline(rows))[0]["first_ready"])
        rows.append(dict(key=key,event="first",ready="1",begin_us="1000",kind="1"))
        self.assertEqual(list(report70.pipeline(rows))[0]["ready_after_prebuild"],1)
        rows[1]["end_us"]="1001"
        self.assertEqual(list(report70.pipeline(rows))[0]["ready_after_prebuild"],0)

    def setUp(self):
        self.raw = defaultdict(list)
        self.caps = {"2":dict(report="30",window="2",capture="complete",readback="1",frames=100)}
        self.routes = {"30":dict(verified68=1,frames=100,band="high",heavy=1)}

    def test_clocks_and_queues(self):
        c = dict(window="2",valid="1",frames="100",common_ns="2000000000",gap_ns="0",
                 overlap_ns="0",minus_ns="0",plus_ns="200000",shift_ns="25")
        self.raw["clocks"]=[c]
        self.raw["queues"]=[dict(report="30",queue="0",frames="100",wait_title="5")]
        def read():
            return list(report70.clocks(self.raw,self.caps,self.routes))[0]
        self.assertEqual(read()["plus_ms_frame"],.002)
        self.assertFalse(read()["zero_at_all_offsets"])
        self.assertEqual(read()["q0_wait_title"],"5")
        c["valid"]="0"
        self.assertFalse(read()["verified"])
        c["valid"]="1"
        self.raw["clocks"].append(c)
        self.assertFalse(read()["verified"])

    def test_water_rejects_unsupported_pairs(self):
        shader = report70.WATER[0]
        meta = dict(shader=shader, report="30", queue="0", phase="11")
        row = dict(meta, ordinal="1", recorded_report="30",submit_report="30",host="1",split="0",stride="12",
                   max="1",counted="0",fallback="0",hz="1000000",ticks="300",fence="1",executions="1")
        snap = dict(row,sample="1",nonempty="0",groups="0",x0="0",y0="1",z0="1",status="zero")
        timing = dict(row,sample="2",status="timing")
        self.raw["dispatch"]=[timing]
        self.raw["water"]=[dict(meta,mode=m,samples="1",gpu_us="300",rejected="0") for m in ("snapshot","timing")]
        data = dict(dispatch69=[snap],indirect69=[dict(meta,overflow="0")])
        def valid():
            return list(report70.water(self.raw,data,self.caps,self.routes))[0]["verified"]
        self.assertTrue(valid())
        for k,v in [("sample","1"),("executions","2"),("submit_report","1"),("ordinal","2"),("groups","0")]:
            self.raw["dispatch"]=[dict(timing,**{k:v})]
            self.assertFalse(valid())
        self.raw["dispatch"]=[timing]
        self.raw["water"][0]["gpu_us"]="bad"
        self.assertFalse(valid())

    def test_texture_scope_and_missing_data(self):
        tx = dict(report="30",kind="total",lost="0",outer_us="123400",mip_record_us="50000",mirror_us="11000")
        self.assertFalse(list(report70.textures([tx],self.routes)))
        tx["tx70_calls"]="4"
        row = list(report70.textures([tx,dict(tx,kind="peak")],self.routes))[0]
        self.assertEqual(row["outer_ms_frame"],1.234)
        self.assertEqual(row["active"],1)
        tx["lost"]="1"
        self.assertEqual(list(report70.textures([tx],self.routes))[0]["verified"],0)


if __name__=="__main__":
    unittest.main()
