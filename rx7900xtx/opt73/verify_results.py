"""Recompute published Opt73 frame, queue, and GPU records with the standard library."""
import csv
from collections import Counter, defaultdict
from pathlib import Path

DATA = Path(__file__).with_name("data-2026-12-15")


def read(name):
    with (DATA / (name + ".csv")).open(encoding="utf-8", newline="") as f:
        return list(csv.DictReader(f))


def check(ok, detail):
    if not ok:
        raise ValueError(detail)


def unique(rows, *keys):
    indexed = {tuple(row[k] for k in keys): row for row in rows}
    check(len(indexed) == len(rows), ("duplicate", keys))
    return indexed


def metrics(times):
    t = sorted(times)
    n, total = len(t), sum(t)
    slow = (n + 99) // 100
    met = sum(x <= 33333 for x in t)
    return dict(frames=n, present_us=total, fps=1e6*n/total, low1=1e6*slow/sum(t[-slow:]),
                mean_ms=total/n/1000, p99_ms=t[(99*n-1)//100]/1000, max_ms=t[-1]/1000,
                met30=met, pct30=100*met/n, **{f"ge{m}": sum(x >= m*1000 for x in t)
                                              for m in (50, 100, 250)})


def summaries(windows, frames):
    q = [r for r in windows if str(r["quality"]) == "1"]
    heavy = [r for r in q if int(r["draws"]) >= 9000]
    filtered = [r for r in heavy if int(r["no_capture"]) and int(r["valid_tx"]) and not int(r["pso_waits"])]
    groups = dict(quality=q, heavy=heavy, first35=q[:35], first35_filtered=[r for r in q[:35] if r in filtered],
                  first26=q[:26], last26=q[26:], last12=q[-12:], filtered=filtered,
                  sampled=[r for r in q if r["sampling"] == "1"], uninstrumented_gpu=[r for r in q if r["sampling"] == "0"])
    for b in ("low", "middle", "high"):
        groups["quality_" + b] = [r for r in q if r["band"] == b]
        groups["heavy_" + b] = [r for r in heavy if r["band"] == b]
        groups["filtered_" + b] = [r for r in filtered if r["band"] == b]
    for label, group in groups.items():
        if not group:
            continue
        times = [t for r in group for t in frames[r["report"]]]
        n = len(times)
        tx = {k+"_ms": sum(int(r[k+"_us"]) for r in group)/n/1000 for k in ("outer", "mip_record", "mirror", "init")}
        weighted = {k: sum(float(r[k])*int(r["frames"]) for r in group)/n
                    for k in ("draws", "requests_s", "prep_ms", "host_wait_ms", "idle_ms", "game3DavgPct")}
        yield dict(group=label, windows=len(group), **metrics(times), **tx, **weighted,
                   reports=" ".join(r["report"] for r in group))


def frames_and_waits():
    frames = defaultdict(list)
    for f in read("frames"):
        seq = frames[f["report"]]
        check(int(f["frame_in_window"]) == len(seq)+1 and int(f["present_us"]) > 0, f)
        seq.append(int(f["present_us"]))
    windows = read("windows")
    sizes = unique(read("sizes"), "report")
    waits = unique(read("waits"), "report", "reason")
    relay = unique(read("relay"), "report")
    tx = unique([r for r in read("texture") if r["kind"] == "total"], "report")
    check(len(frames) == len(unique(windows, "report")) == len(sizes) == len(relay) == 59, "windows")
    check(sum(map(len, frames.values())) == 9338 and len(waits) == 118, "counts")
    for w in windows:
        k = w["report"]
        s, t = sizes[k,], frames[k]
        check(len(t) == int(w["reported_frames"]) - (k == "1"), k)
        for field, value in metrics(t).items():
            check(abs(float(w[field])-value) < 1e-6, (k, field))
        quality = (int(w["draws"]) >= 5000 and w["configured_fg"] == "off" and
                   s["source"] == "fsr_record" and s["target"] == "1" and s["preset"] == "quality"
                   and int(s["epoch"]) > 0 and s["render"] == "2560x1440" and s["output"] == "3840x2160"
                   and all(s[a] == w["frames"] for a in ("presents", "frames", "success", "covered"))
                   and all(s[a] == "0" for a in ("failed", "skipped", "missing", "duplicate", "mixed", "switched")))
        check(quality == (w["quality"] == "1"), k)
        check((w["no_capture"] == "1") == (w["sampling"] == w["transition"] == w["readback_rows"] == "0"), k)
        if quality:
            check(w["valid_tx"] == "1" and w["lost"] == "0", k)
            check(int(w["outer_us"]) == sum(int(tx[k,][b+"_us"]) for b in ("mip", "take", "drain", "due", "linger", "other")), k)
        total = 0
        for reason in ("quota", "results"):
            x = waits[k, reason]
            check(int(x["blocked_us"]) == sum(int(x[b+"_us"]) for b in
                  ("observe", "merge", "publish", "return", "resume", "unknown")), (k, reason))
            check(int(x["matched"]) + int(x["crossings"]) <= int(x["count"]), (k, reason))
            total += int(x["total_us"])
        check(total == int(relay[k,]["most_us"]), ("counter cut", k))
    hitches = {(r["report"], int(r["idx"]), int(r["frame_us"])) for r in read("hitches")}
    check(hitches == {(k, i, t) for k, seq in frames.items() for i, t in enumerate(seq, 1) if t >= 50000}, "hitches")
    for row in read("contexts"):
        if row["offset"] == "0":
            check(row["anchor_us"] == row["frame_us"], row["anchor_frame"])
    for row in read("submissions"):
        check(int(row["thread_gap_us"]) == int(row["known_us"])+int(row["unknown_us"]), row["id"])
    expected = list(summaries(windows, frames))
    published = read("summary")
    check(len(published) == len(expected), "groups")
    for row, recorded in zip(expected, published):
        for key, val in row.items():
            check(recorded[key] == val if isinstance(val, str) else abs(float(recorded[key])-val) < 1e-6, (row["group"], key))


def gpu():
    timeline = unique(read("timeline"), "window")
    overlaps = unique(read("overlap"), "window")
    captures = read("gpu")
    check(len(captures) == len(timeline) == len(overlaps) == 6, "GPU windows")
    check(sum(int(c["frames"]) for c in captures) == 849, "GPU frames")
    for c in captures:
        key = c["window"]
        t, o = timeline[key,], overlaps[key,]
        check(c["capture"] == "complete" and t["eligible"] == o["cpu_complete"] == "1", key)
        check(c["frames"] == o["frames"] == t["frames"] and c["report"] == t["report"] == o["report"], key)
        check(c["lostIntervals"] == c["missedMarksAllQueues"] == c["allocationFailures"] == "0", key)
        check(o["status"] == "ok" and o["uncovered_us"] == t["uncovered_us"], key)
        check(int(o["after_observe_us"]) <= int(o["union_us"]) <= int(t["uncovered_us"]), key)
    rows = read("programs")
    fields = ("window", "queue", "phase")
    detail = unique(rows, *fields, "stage", "pso", "shader")
    ticks = Counter()
    for r in rows:
        ticks[tuple(r[k] for k in fields)] += int(r["ticks"])
    stages = unique(read("stages"), *fields)
    check(len(rows) == 11389 and len(stages) == 147 and ticks.keys() <= stages.keys(), "attribution")
    for k, s in stages.items():
        check(s["status"] == "ok" and ticks[k] == int(s["listed_ticks"]), k)
        check(int(s["total_ticks"]) == sum(int(s[field+"_ticks"]) for field in
              ("listed", "unparsed", "overflow", "unattributed")), k)
    records = read("bindings")
    check(len(unique(records, *fields, "pso", "shader")) == 14, "binding count")
    for b in records:
        p = detail[b["window"], b["queue"], "36", "compute", b["pso"], b["shader"]]
        check(b["status"] == "ok" and p["direct_groups"] == b["groups"] and p["direct"] == b["direct"], b)
        check(int(p["direct"]) == sum(int(b[field]) for field in ("zero", "g1", "g2_8", "g9_32", "g33_128", "g129_plus")), b)
        check(b["planned73"] == b["binds"] and all(int(b["binds"]) == int(b[f+"_sets"])+int(b[f+"_same"])
              for f in ("table", "constant")), b)
    candidate = "7b2597ead04731e61e5038a86f79ec6f2f26e0265e9d30f7c63692580f5529d2"
    identity = {r["dxil_blake3"] for r in read("program-identities") if r["shader"] == "919bafe017d59512"}
    check(identity == {candidate}, "PSO bytecode")
    check(len(read("gather")) == 6, "Gather windows")
    for g in read("gather"):
        selected = [r for r in rows if all(g[k] == r[k] for k in ("window", "queue", "shader")) and r["phase"] == "11"]
        check(g["dxil_blake3"] == candidate and g["status"] == "ok", g)
        check(sum(int(r["direct"])+int(r["indirect"]) for r in selected) == int(g["calls"]), g)
        check(abs(sum(float(r["ms_frame"]) for r in selected)-float(g["ms_frame"])) < 1e-8, g)


if __name__ == "__main__":
    frames_and_waits()
    gpu()
    print("Opt73 verified: 59 windows, 9338 intervals, 6 GPU captures, 11389 program records.")
