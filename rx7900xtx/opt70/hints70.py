"""Learn up to 24 ordinary graphics keys. Output is validated and installed by PowerShell."""
import collections
import datetime
from pathlib import Path
import re
import sys

ANSI = re.compile(r"\x1b\[[0-9;]*m")
KEY = r"[a-f0-9]{32}"
OLD = re.compile(r"\bwaited for its pipeline in play ms=(\d{1,8}) (?:made_by_this_thread=(?:true|false) )?"
                 r"compute=false (?:lasting=(?:true|false) )?shaders=\[(mesh|vertex) ([a-f0-9]{16})"
                 r"(?:, pixel ([a-f0-9]{16}))?\] (?:nth=\d+ frame=\d+ )?pso=("+KEY+r") quad=false(?: |$)")
WAIT = re.compile(r"\bOpt65 pso event=wait key=("+KEY+r") kind=[0-3] frame=(\d+) ready=1 elapsed_us=(\d{1,15}) low=[01]$")
LIMIT = 250_000


def union(spans):
    end = total = 0
    for start, stop in sorted(spans):
        total += max(0, stop - max(end, start))
        end = max(end, stop)
    return total


def wait70(fields):
    if not (re.fullmatch(KEY, fields.get("key", "")) and fields.get("ready") == "1"
            and fields.get("kind") in {"0", "1", "2", "3"}
            and all(re.fullmatch("[0-9]{1,19}", fields.get(k, "")) for k in
                    ("frame", "begin_us", "end_us", "elapsed_us"))):
        return
    start, stop = int(fields["begin_us"]), int(fields["end_us"])
    if stop > start and abs(stop-start-int(fields["elapsed_us"])) <= 2:
        return int(fields["frame"]), fields["key"], start, stop


def source(lines):
    longest = collections.Counter()
    labels = {}
    grouped = collections.defaultdict(list)
    for line in lines:
        if "pso event=wait" not in line and "waited for its pipeline in play" not in line:
            continue
        line = ANSI.sub("", line).strip()
        if "Opt70 pso event=wait " in line:
            parts = line.split("Opt70 pso ", 1)[1].split()
            fields = dict(x.split("=", 1) for x in parts if "=" in x)
            row = wait70(fields) if len(fields) == len(parts) else None
            if row:
                frame, key, start, end = row
                grouped[frame, "mono"].append((key, start, end))
                longest[key] = max(longest[key], end-start)
            continue
        if match := WAIT.search(line):
            key, frame, us = match.groups()
            duration = int(us)
            # Older logs have no monotonic intervals. Approximate the end using
            # UTC solely for ranking hints. Never mix the two clocks in a frame.
            stamp = line.partition(" ")[0]
            if stamp.endswith("Z"):
                try:
                    end = int(datetime.datetime.fromisoformat(stamp).timestamp() * 1_000_000)
                    grouped[int(frame), "utc"].append((key, end-duration, end))
                except (ValueError, OSError, OverflowError):
                    pass
        elif match := OLD.search(line):
            ms, stage, shader, pixel, key = match.groups()
            duration = int(ms) * 1000
            if stage == "mesh" and pixel:
                labels[key] = f"{key} {shader} {pixel}"
        else:
            continue
        longest[key] = max(longest[key], duration)

    scores = {key: us for key, us in longest.items() if us >= LIMIT}
    for (frame, clock), items in grouped.items():
        if not frame or (clock == "utc" and (frame, "mono") in grouped):
            continue
        # Ignore incidental tiny waits. Serial medium waits can stall a frame
        # even when no individual PSO would have reached the legacy threshold.
        items = [(key,a,b) for key,a,b in items if b-a >= 50_000]
        if len({key for key,_,_ in items}) < 2:
            continue
        wall = union((a,b) for _,a,b in items)
        if wall >= LIMIT:
            for key, a, b in items:
                scores[key] = max(scores.get(key,0), b-a)
    return scores, labels


def rank(files):
    # Prefer the current route over legacy history. Never count how many
    # threads reported a stall, nor how often an archived log was replayed.
    ranked, labels = {}, {}
    for path in files:
        with path.open(encoding="utf-8-sig", errors="replace") as f:
            scores, names = source(f)
        labels.update(names)
        recent = int(path.name.startswith(("reference-Opt69.", "reference-Opt70.", "play-Opt70", "play-Opt73")))
        for key, cost in scores.items():
            ranked[key] = max(ranked.get(key, (0,0)), (recent, cost))
    order = sorted(ranked, key=lambda k: (-ranked[k][0], -ranked[k][1], k))
    return [labels.get(k, "exact "+k) for k in order[:24]]


if __name__ == "__main__":
    for hint in rank(map(Path, sys.argv[1:])):
        print(hint)
