"""Check the published Opt69/70 diagnostic extracts, without a game or GPU."""
import csv
import math
from collections import defaultdict
from pathlib import Path

DATA = Path(__file__).with_name("data-2026-12-15")


def read(name):
    with (DATA / f"{name}.csv").open(encoding="utf-8", newline="") as f:
        return list(csv.DictReader(f))


def require(ok, what):
    if not ok:
        raise ValueError(what)


def metrics(times):
    t = sorted(times)
    n, total = len(t), sum(t)
    slow = (n + 99) // 100
    met = sum(x <= 33333 for x in t)
    return dict(frames=n, present_us=total, fps=1e6*n/total, low1=1e6*slow/sum(t[-slow:]),
                mean_ms=total/n/1000, p99_ms=t[(99*n-1)//100]/1000, max_ms=t[-1]/1000,
                met30=met, pct30=100*met/n, **{f"ge{m}": sum(x >= m*1000 for x in t)
                                              for m in (50, 100, 250)})


def quality(w, size):
    return (int(w["draws"]) >= 5000 and w["configured_fg"] == "off" and
            size["source"] == "fsr_record" and size["target"] == "1" and
            size["preset"] == "quality" and int(size["epoch"]) > 0 and
            size["render"] == "2560x1440" and size["output"] == "3840x2160" and
            all(size[k] == w["frames"] for k in ("presents","frames","success","covered")) and
            all(size[k] == "0" for k in ("failed","skipped","missing","duplicate","mixed","switched")))


def frame_sets():
    by_window = defaultdict(list)
    for f in read("frames"):
        seq = by_window[f["version"], f["report"]]
        require(int(f["frame_in_window"]) == len(seq)+1 and int(f["present_us"]) > 0, f)
        seq.append(int(f["present_us"]))
    sizes = {(s["version"], s["report"]): s for s in read("sizes")}
    seen = set()
    for w in read("windows"):
        key = w["version"], w["report"]
        require(key not in seen and key in by_window and key in sizes, key)
        seen.add(key)
        t = by_window[key]
        m = metrics(t)
        require(len(t) == int(w["frames"]) == int(w["reported_frames"])-(w["report"]=="1"), key)
        require(m["present_us"] == int(w["present_us"]) and max(t) == int(w["max_us"]), key)
        require(all(abs(m[k]-float(w[k])) < 0.000001 for k in ("fps","low1")), key)
        require(quality(w, sizes[key]) == (w["quality"] == "1"), key)
        if w["quality"] == "1":
            require(w["valid_tx"] == "1" and w["lost"] == "0", key)
            rate = float(w["requests_s"]) if w["requests_s"] else None
            expected = "unknown" if rate is None else "low" if rate < 1500 else "high" if rate >= 3000 else "middle"
            require(w["band"] == expected, key)
    require(len(seen) == 194 and seen == by_window.keys() == sizes.keys(), "window linkage")
    return by_window


def summarize(by_window):
    for v in ("69","70"):
        all_rows = [x for x in read("windows") if x["version"] == v]
        play = [x for x in all_rows if int(x["draws"]) >= 5000]
        q = [x for x in play if x["quality"] == "1"]
        heavy = [x for x in q if int(x["draws"]) >= 9000]
        filtered = [x for x in heavy if x["no_capture"] == x["valid_tx"] == "1" and x["pso_waits"] == "0"]
        groups = dict(play=play, quality=q, heavy=heavy, first35=q[:35],
                      first35_filtered=[x for x in q[:35] if x in filtered])
        for band in ("low","middle","high"):
            groups["heavy_"+band] = [x for x in heavy if x["band"] == band]
            groups["filtered_"+band] = [x for x in filtered if x["band"] == band]
        if v == "70":
            groups.update(first45=q[:45], last45=q[45:])
            for start in (90,95):
                tail = [x for x in q if int(x["report"]) >= start]
                groups[f"from{start}"] = tail
                groups[f"from{start}_no_timestamps"] = [x for x in tail if x["sampling"] == "0"]
        for label, rows in groups.items():
            samples = [t for x in rows for t in by_window[v,x["report"]]]
            n = len(samples)

            def avg(k):
                if not all(x[k] for x in rows):
                    return ""
                return sum(float(x[k])*int(x["frames"]) for x in rows)/n

            tx = {k+"_ms": sum(int(r[k+"_us"]) for r in rows)/n/1000
                  for k in ("outer","mip_record","mirror","init")}
            yield dict(version=v, group=label, windows=len(rows), **metrics(samples), **tx,
                       **{k:avg(k) for k in ("draws","requests_s","prep_ms","host_wait_ms","idle_ms","game3DavgPct")},
                       pso_waits=sum(int(x["pso_waits"]) for x in rows),
                       reports=" ".join(x["report"] for x in rows))


def gpu_sets():
    frames = {(r["version"],r["report"]):r for r in read("windows")}
    stages = {(r["version"],r["report"],r["phase"]):r for r in read("stages") if r["queue"] == "0"}
    gpu = read("gpu")
    valid = [x for x in gpu if x["eligible"] == "1"]
    require(len(gpu) == 15 and len(valid) == 13, "GPU window counts")
    for g in valid:
        x = frames[g["version"],g["report"]]
        require(g["capture"] == "complete" and x["quality"] == g["gpu_valid"] == g["cpu_complete"] == "1"
                and g["frames"] == x["frames"] and x["window"] == g["window"]
                and all(g[k] == "0" for k in ("open_scopes","lost_events","dropped","tail_lost","lostIntervals")), g)
    current = [r for r in valid if r["version"] == "70"]
    clocks = {c["window"]: c for c in read("clocks")}
    require(len(clocks) == len(current) == 7, "clock count")
    for g in current:
        c = clocks[g["window"]]
        require(c["verified"] == c["valid"] == "1" and c["report"] == g["report"]
                and c["frames"] == g["frames"] and
                abs(float(c["overlap_ns"])/1e6/int(c["frames"])-float(g["overlapMs"])) < 0.000001, g)
    old = [r for r in valid if r["version"] == "69"]
    for label, batch in (("69",old), ("70",current), ("70_early",current[:4]), ("70_late",current[4:])):
        v = batch[0]["version"]
        n = sum(int(g["frames"]) for g in batch)

        def weighted(fn):
            return sum(int(g["frames"])*float(fn(g)) for g in batch)/n

        overlap = weighted(lambda g:g["overlapMs"])
        union = weighted(lambda g:float(g["gfxSpanMs"])+float(g["asyncSpanMs"])) - overlap
        yield dict(group=label, windows=len(batch), frames=n, overlap_ms=overlap, union_ms=union,
                   present_ms=sum(int(frames[v,g["report"]]["present_us"]) for g in batch)/1000/n,
                   **{k+"_ms":sum(int(g[k+"_us"]) for g in batch)/1000/n for k in
                      ("uncovered","in_api","unknown")},
                   **{title:weighted(lambda g:stages[v,g["report"],pid]["total_ms"]) for title,pid in
                      (("lighting_ms","1"),("water_ms","11"),("post_ms","15"))},
                   fsr_ms=weighted(lambda g:g["upscaleMs"]), reports=" ".join(g["report"] for g in batch))


def shader_groups():
    targets = ["919bafe017d59512", "915ed81ea580a276", "8bbcbda6008eaa37",
               "5cf00dc39042edaf", "0a5ecfee6b79e13b"]
    programs = read("programs")
    clocks = {c["report"]: int(c["gfx_hz"]) for c in read("clocks")}
    for group in gpu_sets():
        if group["group"] not in ("70_early","70_late"):
            continue
        reports = group["reports"].split()
        for shader in targets:
            rows = [r for r in programs if r["version"]=="70" and r["shader"]==shader and r["report"] in reports]
            require(rows and all(r["status"] == "ok" for r in rows), shader)
            calls = sum(int(r["direct"])+int(r["indirect"]) for r in rows)
            us = sum(int(r["ticks"])*1e6/clocks[r["report"]] for r in rows)
            shapes = {r["direct_shape"] for r in rows}
            require(len(shapes) == 1 and calls > 0, shader)
            yield dict(group=group["group"], shader=shader, phase=rows[0]["phase"],
                       frames=group["frames"], calls=calls, direct_shape=shapes.pop(),
                       ms_frame=us/1000/group["frames"], span_us_call=us/calls,
                       seen_in=" ".join(r["report"] for r in rows))


def sensitivity(by_window):
    for v in ("69","70"):
        q = [w for w in read("windows") if w["version"] == v and w["quality"] == "1"]
        times = [t for w in q for t in by_window[v,w["report"]] if t < 250000]
        yield dict(version=v, **metrics(times))


def compare(saved, calculated):
    for a,b in zip(read(saved),calculated,strict=True):
        require(a.keys() == b.keys(), saved)
        for k,val in b.items():
            if isinstance(val,float):
                require(abs(float(a[k])-val) < 0.000001,(saved,k,val,a[k]))
            else:
                require(a[k] == str(val),(saved,k,val,a[k]))


def check_details():
    for run in read("runs"):
        v = run["version"]
        waits = [r for r in read("pso") if r["version"] == v and r["event"] == "wait"]
        require(len(waits) == int(run["waits"]) == sum(int(x["pso_waits"]) for x in read("windows")
                if x["version"] == v), "wait count")
        require(sum(int(x["elapsed_us"]) for x in waits) == int(run["wait_us"]), "wait time")
    events = read("events")
    hot = {x["key"] for x in events if x["event"] == "scheduled"}
    cached = {x["key"] for x in events if x["event"] == "make" and x["ready"] == x["blob"] == "1"}
    require(len(hot) == 24 and hot <= cached, "exact PSOs")
    require(not any(x["event"] == "first" and x["key"] in hot for x in events), "unexpected first use")
    waits = sorted((int(x["begin_us"]), int(x["end_us"])) for x in events if x["event"] == "wait")
    require(len(waits) == 2 and waits[0][0] < waits[1][0] < waits[0][1] and
            max(r[1] for r in waits)-waits[0][0] == 22526, "interval union")
    late = [r for r in read("submissions") if int(r["report"]) >= 90 and int(r["hold_us"]) >= 3000]
    most = [r for r in late if int(r["body_most_us"])*5 >= int(r["hold_us"])*4]
    require(len(late)==95 and len(most)==81 and all(r["kind"] == "late" and
            abs(int(r["body_most_us"])-int(r["after_join_us"])) <= 10 for r in most), "late samples")
    for frame,outer,gap in (("5208",24443,72654),("6093",22930,51788)):
        tx = next(r for r in read("texture-tail") if r["frame"]==frame and int(r["outer_us"])==outer)
        require(any(s["frame"]==frame and s["prev_thread_id"]==tx["id"] and int(s["unknown_us"])==gap
                    for s in read("submissions")), frame)
    probes = read("water-controls")
    require(len(probes) == 14 and sum(int(r["verified"]) for r in probes) == 9, "water control pairs")
    water = [s for s in read("water-samples") if int(s["report"])>=95]
    snap = [s for s in water if s["mode"]=="snapshot"]
    require(len(snap) == 24 and all(s["groups"]=="0" for s in snap), "late water snapshots")
    require(sum(s["mode"]=="timing" and s["ticks"]=="0" for s in water)==23, "zero tick controls")


if __name__ == "__main__":
    samples = frame_sets()
    compare("summary", summarize(samples))
    compare("sensitivity", sensitivity(samples))
    compare("program-summary", shader_groups())
    compare("gpu-summary", gpu_sets())
    check_details()
    print("Verified Opt69/70 frames, summary, GPU timing, PSO waits and selected submission tails.")
