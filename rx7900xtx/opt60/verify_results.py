"""Recompute the Opt56/60 diagnostic results from public frame times (stdlib only)."""

import csv
import math
from collections import defaultdict
from pathlib import Path


def read(name):
    path = Path(__file__).with_name(f"{name}-2026-12-14.csv")
    with path.open(encoding="utf-8-sig", newline="") as source:
        return list(csv.DictReader(source))


def key(row):
    return row["version"], row["report"]


def check(ok, message):
    if not ok:
        raise ValueError(message)


def metrics(samples):
    times = sorted(samples)
    n = len(times)
    elapsed = sum(times)
    worst = (n + 99) // 100
    counts = {
        "met30": sum(t <= 33333 for t in times),
        "ge50": sum(t >= 50000 for t in times),
        "ge100": sum(t >= 100000 for t in times),
    }
    return {
        **counts,
        "frames": n,
        "present_us": elapsed,
        "worst1pct_frames": worst,
        "fps": n * 1e6 / elapsed,
        "low1": worst * 1e6 / sum(times[-worst:]),
        "mean_ms": elapsed / (1000 * n),
        "max_ms": times[-1] / 1000,
        "met30_pct": 100 * counts["met30"] / n,
        "ge50_min": 60e6 * counts["ge50"] / elapsed,
        "ge100_min": 60e6 * counts["ge100"] / elapsed,
        **{f"p{p}": times[(p * n - 1) // 100] / 1000 for p in (50, 95, 99)},
    }


def compare(label, record, result):
    for name, value in result.items():
        field = name if name in record else name + "_ms"
        if field in record:
            check(math.isclose(float(record[field]), value, rel_tol=0, abs_tol=0.00000051),
                  f"{label}: {field} expected {value}, found {record[field]}")


def groups(row):
    yield "all"
    if row["preset"] != "Quality":
        return
    yield "quality"
    heavy = int(row["draws"]) >= 9000
    clean = int(row["ge100"]) == 0
    if clean:
        yield "nospikes"
    if heavy:
        yield "heavy"
        if clean:
            yield "heavy_clean"
    if row["pure"] == "1":
        yield "pure"
        if not heavy:
            yield "ordinary"
        elif float(row["requests_s"]) >= 3000:
            yield "hi"
        elif float(row["requests_s"]) < 1500:
            yield "low"


def main():
    frames = defaultdict(list)
    for row in read("frames"):
        values = frames[key(row)]
        t = int(row["present_us"])
        check(int(row["frame_in_window"]) == len(values) + 1 and t > 0, key(row))
        values.append(t)
    windows = read("windows")
    check(len(windows) == len(frames) == 139 and sum(map(len, frames.values())) == 19660,
          "Unexpected sample size")
    buckets = defaultdict(list)
    for row in windows:
        samples = frames.pop(key(row))
        compare(key(row), row, metrics(samples))
        for name in groups(row):
            buckets[row["version"], name].append(samples)
    summary = read("summary")
    check(len(summary) == len(buckets) == 18, "Unexpected group count")
    for row in summary:
        label = row["version"], row["group"]
        batches = buckets.pop(label)
        result = metrics(t for batch in batches for t in batch)
        compare(label, row, dict(result, windows=len(batches)))
        if label[1] in ("quality", "all"):
            print(f"Opt{label[0]} {label[1]}: {result['fps']:.2f} FPS, "
                  f"1% Low {result['low1']:.2f}, P99 {result['p99']:.3f} ms")
    print("Verified 19,660 frames, 139 windows and 18 group summaries.")


if __name__ == "__main__":
    main()
