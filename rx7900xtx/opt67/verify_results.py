"""Recompute the published Opt67 diagnostic data with Python's standard library."""

import csv
import math
from collections import defaultdict
from pathlib import Path

DATE = "2026-12-14"


def read(name):
    with Path(__file__).with_name(f"{name}-{DATE}.csv").open(encoding="utf-8", newline="") as src:
        return list(csv.DictReader(src))


def check(ok, label):
    if not ok:
        raise ValueError(label)


def metrics(values):
    ordered = sorted(values)
    n = len(ordered)
    total = sum(ordered)
    slow = (n + 99) // 100
    met = sum(t <= 33333 for t in ordered)
    counts = {f"ge{ms}": sum(t >= 1000 * ms for t in ordered) for ms in (50, 100)}
    return dict(frames=n, present_us=total, worst1pct_frames=slow,
                fps=n * 1e6 / total, low1=slow * 1e6 / sum(ordered[-slow:]),
                mean_ms=total / (n * 1000), max_ms=ordered[-1] / 1000,
                **{f"p{p}_ms": ordered[(n * p - 1) // 100] / 1000 for p in (50, 95, 99)},
                met30=met, met30_pct=100 * met / n, **counts,
                **{k + "_min": number * 60e6 / total for k, number in counts.items()})


def groups(w):
    yield "all"
    if int(w["quality"]) != 1:
        return
    yield "quality"
    heavy = int(w["draws"]) >= 9000
    if int(w["ge100"]) == 0:
        yield "nospikes"
        if heavy:
            yield "heavy_clean"
    if heavy:
        yield "heavy"
    if int(w["pure"]):
        yield "pure"
        if not heavy:
            yield "ordinary"
        elif float(w["requests_s"]) < 1500:
            yield "low"
        elif float(w["requests_s"]) >= 3000:
            yield "hi"


def compare(record, data):
    for key, value in data.items():
        check(math.isclose(float(record[key]), value, rel_tol=0, abs_tol=0.00000051),
              (record.get("report", record.get("group")), key, record[key], value))


def main():
    frames = defaultdict(list)
    for f in read("frames"):
        times = frames[f["report"]]
        check(int(f["frame_in_window"]) == len(times) + 1 and int(f["present_us"]) > 0, f)
        times.append(int(f["present_us"]))
    modes = {r["report"]: r for r in read("sizes")}
    check(len(modes) == 70 and len(frames) == 64 and sum(map(len, frames.values())) == 9288, "sample")
    buckets = defaultdict(list)
    reports = {}
    for w in read("windows"):
        i = w["report"]
        reports[i] = w
        times = frames.pop(i)
        compare(w, metrics(times))
        size = modes[i]
        quality = (size["render"] == "2560x1440" and size["output"] == "3840x2160"
                   and size["source"] == "fsr_record" and int(size["epoch"]) > 0
                   and size["preset"] == "quality" and size["target"] == "1"
                   and all(int(size[k]) == len(times) for k in ("presents", "frames", "success", "covered"))
                   and all(size[k] == "0" for k in ("missing", "duplicate", "failed", "skipped", "mixed", "switched")))
        check(int(w["quality"]) == quality and int(w["draws"]) >= 5000, i)
        check(int(w["pure"]) == (w["sampling"] == w["transition"] == w["copied_or_pending"] == "0"), i)
        for group in groups(w):
            buckets[group].append(times)
    check(not frames and len(buckets) == 9, "window linkage")
    for row in read("summary"):
        batches = buckets.pop(row["group"])
        compare(row, dict(windows=len(batches), **metrics(t for b in batches for t in b)))
    check(not buckets, "missing summary")
    aligned = read("aligned")
    check(len(aligned) == len({r["window"] for r in aligned}) == 8, "GPU windows")
    for r in aligned:
        w = reports[r["report"]]
        check(w["window"] == r["window"] and w["frames"] == r["frames"] and
              r["gpu_valid"] == r["cpu_complete"] == r["eligible"] == "1" and
              all(r[k] == "0" for k in ("open_scopes", "lost_events", "dropped", "tail_lost")), r)
        for metric in ("uncovered", "unknown", "in_api", "known_union"):
            check(abs(float(r[metric + "_ms_frame"]) - int(r[metric + "_us"]) /
                      int(w["frames"]) / 1000) <= 0.0000051, metric)
    check(sum(int(r["samples"]) for r in read("cost")) == 192, "paired dispatches")
    waits = [int(e["elapsed_us"]) for e in read("pso") if e["event"] == "wait"]
    compare(read("firstuse")[0], dict(waits=len(waits), wait_us=sum(waits), max_us=max(waits)))
    check(len(read("system")) == 355, "system samples")
    finish, = (r for r in read("memory") if r["phase"] == "finish")
    check(finish["drained"] == finish["callback_done"] == finish["target_valid"] == "1"
          and finish["target"] == finish["finished"] and finish["deadline"] == "0", "drain")
    print("Verified 9,288 frames, 64 windows, 9 groups, GPU coverage, PSO waits and exit.")


if __name__ == "__main__":
    main()
