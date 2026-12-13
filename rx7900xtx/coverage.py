"""Read a detailed play log and the corresponding Join-Perf3Trace windows CSV."""

import argparse
import csv
import re
from datetime import datetime
from pathlib import Path

ANSI = re.compile(r"\x1b\[[\d;]*m")
SUMMARY = re.compile(
    r"per frame over (\d+) frames: graphics queue ([\d.]+) ms in (\d+) kinds,"
    r".*?the longest stretch in ms\): (.*?); the draws of all pipelines by their last stage"
)
ENTRY = re.compile(r"(.+) ([0-9.]+) \([0-9.]+, [0-9.]+\)")
GROUPS = ("draws", "dispatches", "upscale", "rt_build", "texture", "other_layer", "other")


def visible_ms(text):
    """Only graphics-list work, excluding nested gaps and the second ranking."""
    total = 0.0
    for item in text.split("; "):
        entry = ENTRY.fullmatch(item)
        if not entry:
            raise ValueError(f"Unrecognised ranking entry: {item}")
        name, ms = entry.groups()
        if name.startswith("between lists") or name.endswith(" (compute queue)"):
            continue
        total += float(ms)
    return total


def reports(log):
    groups = None
    with log.open(encoding="utf-8-sig", errors="replace") as stream:
        for raw in stream:
            if "cardzones" not in raw:
                continue
            line = ANSI.sub("", raw)
            if "queue work by label (LARP_CARD_TIMES) queue=graphics " in line:
                groups = dict(re.findall(r"(\w+)=([\d.]+)", line))
            m = SUMMARY.search(line)
            if not m:
                continue
            frames, gfx, kinds, items = m.groups()
            gfx, frames = float(gfx), int(frames)
            shown = visible_ms(items)
            # The log prints the total to 2 decimals and each of <= 40 entries to 3.
            if shown > gfx + 0.026:
                raise ValueError("Visible list work exceeds graphics total")
            parts = {}
            if groups is not None:
                parts = {k: float(groups[k]) for k in GROUPS}
                if (int(groups["frames"]) != frames or groups["kinds"] != kinds
                        or abs(sum(parts.values()) - gfx) > 0.006):
                    raise ValueError("Category totals disagree with the queue summary")
            stamp = datetime.fromisoformat(line.split()[0])
            yield stamp, frames, gfx, shown, parts
            groups = None


def analyse(log, windows):
    rows = list(reports(log))
    used = set()
    with windows.open(encoding="utf-8-sig", newline="") as stream:
        for w in csv.DictReader(stream):
            if int(w["draws"]) < 5000:
                continue
            stamp = datetime.fromisoformat(w["endUTC"])
            n = int(w["frames"])
            matches = [i for i, (time, frames, gfx, _, _) in enumerate(rows)
                       if abs((time - stamp).total_seconds()) <= 1
                       and abs(frames - n) <= 1 and gfx == float(w["gfxMs"])]
            if len(matches) != 1 or matches[0] in used:
                raise ValueError(f'Expected a unique matching report at {w["endUTC"]}')
            used.add(matches[0])
            _, _, gfx, shown, parts = rows[matches[0]]
            yield {"frames": n, "seconds": float(w["estSeconds"]), "gfx": gfx,
                   "shown": shown, "outside": gfx - shown, **parts}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    parser.add_argument("--windows", type=Path)
    args = parser.parse_args()
    windows = args.windows or args.log.with_suffix(".windows.csv")
    data = list(analyse(args.log, windows))
    if not data or any(d.keys() != data[0].keys() for d in data):
        raise ValueError("Empty or mixed capture")
    frames = sum(d["frames"] for d in data)
    seconds = sum(d["seconds"] for d in data)
    mean = {k: sum(d["frames"] * d[k] for d in data) / frames
            for k in data[0] if k not in ("frames", "seconds")}
    print(f"windows={len(data)} frames={frames} seconds={seconds:.2f} fps={frames/seconds:.2f}")
    print("ms/frame:", " ".join(f"{k}={v:.4f}" for k, v in mean.items()))
    print(f'outside the first ranking: {100 * mean["outside"] / mean["gfx"]:.2f}% of gfx')


if __name__ == "__main__":
    main()
