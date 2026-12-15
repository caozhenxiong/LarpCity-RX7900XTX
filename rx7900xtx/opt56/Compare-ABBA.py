"""Compare four clean runs in A-B-B-A order. Stems omit .run.txt etc.

--range START END uses elapsed seconds from the first eligible window's
estimated start. Include only complete windows in this preselected range.
The route includes intermediate low-draw windows, qualified follows the
Opt55 >=5000 draws convention. Choose comparable routes before looking at
the numbers. Deltas are B minus A in native units, not significance tests.
"""

import argparse
import csv
import datetime as dt
import hashlib
import math
import re
import sys
from pathlib import Path

ANSI = re.compile(r"\x1b\[[\d;]*m")
HOST = re.compile(r"^(\S+Z)\s+.*larp_gpu::host: ([\d.]+) fps, .*?, (\d+) draws/frame;")
NAMES = ("A1", "B1", "B2", "A2")
SHARED = ("build", "settings", "opt47", "opt55", "cache_mib", "frame_rate", "stream_budget", "workers")
FROZEN = ("67", "69", "70", "73")
PREPARE = ("60", *FROZEN)
SWITCHES67 = ("drain61", "gaps62", "prepare63", "phases64", "pso65", "late66", "recheck67")
LEGS70 = ("opt70_a", "opt70_b")
BINDINGS = ("opt73_a", "opt73_b")
SHADER = ("shader72_a", "shader72_b")
LEGS73 = (*BINDINGS, *SHADER)
TRIALS = {"bundle": ("bundle_a", "bundle_b"), "mip": ("base", "prepare"), "opt70": LEGS70,
          "bindings73": BINDINGS, "opt73": BINDINGS, "shader72": SHADER}
COMMIT_FAILURE = re.compile(r"\b(?:(?:os error|winerror)\s+1455|0x800705af)\b", re.I)


def require(ok, msg):
    if not ok:
        raise ValueError(msg)


def unique(items, key):
    result = {}
    for row in items:
        k = row[key]
        require(k and k not in result, f"empty or repeated {key} {k!r}")
        result[k] = row
    return result


def fields(line):
    pairs = re.findall(r"(?:^|\s)([a-z][a-z0-9_]*)=(\S+)", line)
    require(len(dict(pairs)) == len(pairs), "duplicate telemetry fields")
    return dict(pairs)


def records(log, label):
    return [fields(m[1]) for m in re.finditer(rf"\b{re.escape(label)} ([^\r\n]+)", log)]


def only(log, label):
    found = records(log, label)
    require(len(found) == 1, f"expected one {label}")
    return found[0]


def checked_trial(stem, meta, log, expected):
    """Verify the real cache preparation, effective runtime flags and FSR evidence."""
    bundle = expected in {"bundle_a", "bundle_b"}
    baseline = expected == "bundle_a"
    require(meta.get("frozen") == meta.get("frozen_verified") == meta.get("sizes67") == "1"
            and meta.get("baseline67") == str(int(baseline)) and meta.get("learnpso") == "1",
            "requires the matching -FrozenTrial Play leg and verified history")
    require(re.fullmatch("[0-9a-f]{32}", meta.get("freeze_id", "")), "missing trial ID")
    for key in ("history_sha256", "controls_sha256", "data_sha256", "warm_sha256"):
        require(re.fullmatch("[0-9a-f]{64}", meta.get(key, "")), f"invalid {key}")
    require(1 <= int(meta["hot_keys"]) <= 24, "invalid frozen priority count")
    require(not re.search(r"0x8007000e|did not finish suspending|device removed|Opt61 lifecycle phase=timeout"
                          r"|Opt6[246] (?:gap|capture|phases) |Opt58 (?:dispatch|indirect) ", log, re.I),
            "capture, device error or incomplete shutdown")

    launch = re.findall(r"(?m)^launch\s+(.+)$", log)
    require(len(launch) == 1, "missing launch evidence")
    flags = re.findall(r"\b(LARP_[A-Z0-9_]+)=(\S+)", launch[0])
    actual = dict(flags)
    require(len(flags) == len(actual), "duplicate runtime switch")
    require(actual.get("LARP_OPT67_SIZES") == actual.get("LARP_OPT67_FROZEN") == "1",
            "trial runtime mismatch")
    if expected in LEGS70 + LEGS73:
        active = str(int(expected != "opt70_a"))
        require(meta.get("baseline70") == str(int(expected == "opt70_a"))
                and meta.get("amd70") == "off" and meta.get("pso65") == "1"
                and actual.get("LARP_OPT69_GPU") == "0", "wrong Opt70 frozen Play leg")
        for key, value in (("pso70", active), ("texture70", active), ("probe70", "0")):
            require(meta.get(key) == actual.get(f"LARP_OPT70_{key[:-2].upper()}") == value,
                    f"wrong Opt70 leg or runtime mismatch for {key}")
        require(not re.search(r"\bOpt70 (?:clocks|water|dispatch)\b", log), "unexpected Opt70 probe")
        varied = {"LARP_OPT70_PSO", "LARP_OPT70_TEXTURE"}
        if expected in LEGS73:
            varied = {"LARP_OPT72" if expected in SHADER else "LARP_OPT73"}
            require(meta.get("baseline73") == str(int(expected in (BINDINGS[0], SHADER[0]))),
                    "wrong Opt73 baseline")
            policy = only(log, "Opt73 policy")
            for key, value in (("probe71", "0"), ("shader72", str(int(expected == SHADER[1]))),
                               ("bindings73", str(int(expected == BINDINGS[1])))):
                require(meta.get(key) == actual.get(f"LARP_OPT{key[-2:]}") == policy.get(key) == value,
                        f"wrong Opt73 leg or runtime mismatch for {key}")
            require(not re.search(r"\bOpt71 ", log), "unexpected Opt71 diagnostics")
            if expected == SHADER[1]:
                require(re.search(r"\bOpt72 validated=1 expected=1\b", log)
                        and re.search(r"\bOpt72 active hash=919bafe017d59512 metadata=preserved\b", log),
                        "Opt72 candidate missing, rejected or not adopted")
            else:
                require("Opt72 validated=1" not in log and "Opt72 active " not in log,
                        "unexpected shader candidate")
        # Lock all other launch switches, including those not in run.txt.
        meta["_inherited"] = tuple(sorted((k, v) for k, v in flags if k not in varied))
    for key in SWITCHES67:
        flag = meta.get(key)
        require(flag in {"0", "1"} and actual.get(f"LARP_OPT{key[-2:]}_{key[:-2].upper()}") == flag,
                f"trial runtime mismatch for {key}")
        if key in {"gaps62", "phases64", "late66"}:
            require(flag == "0", "capture armed")
        elif bundle:
            require(flag == str(int(not baseline)), "wrong bundle flags")
    if meta["drain61"] == "1":
        end = only(log, "Opt61 lifecycle phase=finish")
        require(end.get("drained") == end.get("callback_done") == end.get("target_valid") == "1"
                and end.get("deadline") == "0" and end.get("reason") == "target_met",
                "unclean drain")
    else:
        require("Opt61 lifecycle phase=finish" not in log, "drain unexpectedly active")
    conflicts = only(log, "Opt67 reads")
    require(conflicts.get("stale") == conflicts.get("overlap") == "0", "ownership conflict in session")
    check63 = meta["mip59"] == meta["prepare63"] == "1"
    refresh = records(log, "Opt63 prepare")
    require((not check63 or refresh) and all(r.get("enabled") == str(int(check63)) for r in refresh),
            "Opt63 runtime mismatch")
    require(bool(records(log, "Opt67 resources")) == (meta["recheck67"] == "1"), "resource check mismatch")

    warm_bytes = Path(str(stem) + ".warm67.log").read_bytes()
    require(hashlib.sha256(warm_bytes).hexdigest() == meta["warm_sha256"], "warm evidence changed")
    warm = ANSI.sub("", warm_bytes.decode("utf-8-sig", "replace"))
    require(not COMMIT_FAILURE.search(warm), "Windows commit failure (OS error 1455) during warmup")
    require(not re.search(r"\sERROR\s|panicked at|0x8007000e|device removed", warm, re.I), "warmup error")
    stores = re.findall(r"Offline pipeline store: [^\r\n]*[\\/](blobs-windows-v1-[a-f0-9]{64}-[a-f0-9]{16}-plain)\s*$",
                        warm, re.M)
    require(len(stores) == 1, "missing adapter or driver identity")
    proof = only(warm, "Offline warmup")
    require(int(proof["finished"]) > 0 and all(proof[k] == "0" for k in
            ("new", "pending_writes", "skipped_bad", "guard_caught", "failures", "shader_misses")),
            "incomplete cache preparation")
    require(all(only(t, "Opt19 plan")["hot_keys"] == meta["hot_keys"] for t in (warm, log)),
            "priority list not loaded")
    made = only(log, "the title gets its input")
    require(made["created_without_blob"] == made["shader_cache_misses"] == "0"
            and int(made["manifest_skipped"]) > 0 and "pipeline warm manifest: loaded" in log,
            "missing warm start or cache miss")
    require(int(made["made"]) >= int(proof["finished"]), "incomplete pipeline catalog")
    if meta["pso65"] == "1":
        ident = only(log, "Opt65 identity")
        require(ident["state"] == "match" and ident["id"] == only(warm, "Opt65 identity")["id"],
                "profile warm identity mismatch")
        meta["_identity"] = ident["id"]
    else:
        require(not records(log, "Opt65 identity"), "Opt65 unexpectedly active")
    meta["_cache"] = (stores[0], proof["finished"], proof["omitted"])
    return unique(records(log, "Opt67 sizes"), "report")


def quality67(row, n):
    require(row.get("source") == "fsr_record" and row.get("target") == "1"
            and row.get("preset") == "quality" and row.get("render") == "2560x1440"
            and row.get("output") == "3840x2160" and int(row["epoch"]) > 0
            and all(row.get(k) == str(n) for k in ("frames", "covered", "success", "presents"))
            and all(row.get(k) == "0" for k in ("missing", "failed", "duplicate", "mixed",
                                                 "switched", "skipped")),
            "invalid, switched or incomplete FSR evidence")


def read(stem, expected):
    def text(ext):
        return Path(str(stem) + "." + ext).read_text(encoding="utf-8-sig")

    def rows(ext):
        return csv.DictReader(text(ext + ".csv").splitlines())

    require("recovered" not in Path(stem).name.lower(), "recovered run")
    meta = {}
    for line in text("run.txt").splitlines():
        name, sep, val = line.partition("=")
        require(sep and name not in meta and val.strip(), "invalid or duplicate run field")
        meta[name] = val.strip().lower()
    edition = meta.get("edition")
    require(edition is None or edition in PREPARE, "unknown edition")
    require((edition == "70") == (expected in LEGS70), "Opt70 requires --trial opt70 and edition=70")
    require((edition == "73") == (expected in LEGS73), "Opt73 requires --trial bindings73 or shader72")
    if edition in {"69", "70", "73"}:
        require(meta.get("band68") == "off" and meta.get("gpu69") == "0" and not meta.get("experiment68")
                and meta.get("fsr68") == "4.1.2" and meta.get("baseline69") == "0", "wrong Opt69 trial")
    leg = expected
    prepared = expected in {"prepare", "bundle_a", "bundle_b"} or expected in LEGS70 + LEGS73
    if expected in {"bundle_a", "bundle_b"}:
        require(meta.get("edition") in {"67","69"}, "bundle requires Opt67")
    if prepared:
        require(edition in PREPARE, "preparation requires Opt60 or newer")
        expected = "base"
    if edition in PREPARE:
        require(expected == "base" and meta.get("mip59") == str(int(prepared))
                and meta.get("sample60") == "0" and meta.get("mirror59") in {"0", "1"}
                and meta.get("learnpso") in {"0", "1"}
                and re.fullmatch("[0-9a-f]{64}", meta.get("hints_sha256","")), "wrong Opt60 trial")
    trial = expected == "retain"
    required = dict(profile=expected, case="retain" if trial else "default", diagnose="0",
                    readback="0", rgp="false", exit_code="0", cache_mib="1024",
                    frame_rate="60", stream_budget="default", workers="5", opt55="255", opt47="126")
    require(all(meta.get(k) == v for k, v in required.items()), "wrong profile, incomplete exit or settings")
    require(meta.get("recovered", "0") in ("0", "false"), "recovered run")
    for k, n in (("run", 32), ("build", 64), ("settings", 64)):
        require(re.fullmatch(f"[0-9a-f]{{{n}}}", meta[k]), f"invalid {k}")

    log = ANSI.sub("", text("log"))
    require(not COMMIT_FAILURE.search(log), "Windows commit failure (OS error 1455)")
    if edition != "73":
        require(not ({"probe71", "shader72", "bindings73", "baseline73"} & meta.keys())
                and not re.search(r"\bLARP_OPT7[123]=|\bOpt73 policy ", log),
                "unexpected Opt73 controls in older trial")
    if edition not in {"70", "73"}:
        require(not ({"pso70", "texture70", "probe70", "amd70", "baseline70"} & meta.keys())
                and "LARP_OPT70_" not in log, "unexpected Opt70 controls in older trial")
    if edition in {"69", "70", "73"}:
        require("LARP_OPT69_GPU=0" in log and "Opt69 " not in log and "LARP_OPT69_GPU=1" not in log,
                "unexpected Opt69 capture")
    require("title: ending (suspended)" in log and not re.search(
        r" GPU sample begin|\sERROR\s|panicked at|Opt5[78] (timeline|capture) ", log),
        "missing clean shutdown, sampling or error in log")
    for label, fields in {
        "Opt47": dict(enabled=meta["opt47"], supported="true"),
        "Opt55": dict(enabled=meta["opt55"], supported="true", diagnostic="false", cache_mb="1024"),
        "Opt56": dict(profile=expected, diagnose="0", capture="0", retain=str(int(trial))),
    }.items():
        hits = re.findall(rf"{label} policy ([^\r\n]+)", log)
        require(len(hits) == 1, f"missing or repeated {label} policy")
        policy = dict(re.findall(r"(\w+)=(\S+)", hits[0].lower()))
        require(all(policy.get(k) == v for k, v in fields.items()), f"inactive or different {label} policy")

    if edition in PREPARE:
        for name, key in (("prepare", "mip59"), ("mirror", "mirror59")):
            states = re.findall(rf"\bOpt59 {name} report=\d+ enabled=([01])\b", log)
            require(states and all(v == meta[key] for v in states), "Opt59 runtime mismatch")
    sizes = checked_trial(stem, meta, log, leg) if edition in FROZEN else None
    win = unique(rows("windows"), "endUTC")
    queues = unique((q for q in rows("queues") if q["queue"] == "0"), "report")
    stream = unique(rows("stream"), "report")
    require(queues and queues.keys() == stream.keys(), "stream or queue reports incomplete")
    raw_stream = re.findall(r"Opt40 stream report=(\d+) .*?requests=(\d+)", log)
    raw_queue = re.findall(r"Opt40 queues report=(\d+) queue=0 frames=(\d+) draws=(\d+) "
                           r"sampling=(\d+) transition=(\w+)", log)
    require(len(raw_queue) == len(raw_stream) == len(queues), "missing or repeated raw reports")
    frame_times = []
    pending = None
    for line in log.splitlines():
        if " present_us [" in line:
            require(pending is None, "unmatched frame times")
            pending = list(map(int, line.split(" present_us [", 1)[1].split("]", 1)[0].split(",")))
        m = HOST.match(line)
        if m:
            require(pending and min(pending) >= 0, "missing frame times")
            frame_times.append((m[1][:23] + "Z", float(m[2]), int(m[3]), pending))
            pending = None
    require(pending is None and len(frame_times) == len(queues), "incomplete frame windows")
    selected, start, last, seen = [], None, 0, set()
    final = max((int(i) for i, q in queues.items() if int(q["draws"]) >= 5000), default=0)
    epoch = None
    for i, (key, fps, draws, us) in enumerate(frame_times, 1):
        q, s = queues[str(i)], stream[str(i)]
        when = dt.datetime.fromisoformat(key.replace("Z", "+00:00")).timestamp()
        n = int(q["frames"])
        require(when > last and q["endUTC"] == s["endUTC"] == key and int(q["draws"]) == draws
                and q["sampling"] == "0" and raw_stream[i-1] == (str(i), s["requests"])
                and raw_queue[i-1] == tuple(q[k] for k in ("report", "frames", "draws", "sampling", "transition")),
                f"mismatched or sampled report {i}")
        last = when
        require(fps > 0 and (n == len(us) or (i == 1 and n == len(us) + 1)), f"bad frame count {i}")
        seconds = n / fps
        w = win.get(key)
        if draws >= 5000:
            require(w is not None, f"missing eligible window {i}")
            seen.add(key)
            require(int(w["frames"]) == n and int(w["draws"]) == draws and float(w["fps"]) == fps
                    and abs(float(w["estSeconds"]) - seconds) <= 0.0001, f"wrong window data {i}")
            require([w[k].lower() for k in ("fsrRuntime", "fsrMaxRender", "fsrMaxOutput", "configuredMode",
                                             "configuredFrameGeneration")] ==
                    ["4.1.2", "2560x1440", "3840x2160", "quality", "off"], "different rendering settings")
            seconds = float(w["estSeconds"])
        # A >500ms PSO stall also sets transition. Keep such frames when
        # per-present FSR records prove the render epoch stayed unchanged.
        if n != len(us) or (sizes is None and q["transition"].lower() != "false"):
            continue
        if start is None:
            if draws < 5000 or (sizes is None and len(seen) == 1 and max(us) >= 500_000):
                continue
            if sizes is not None and len(seen) == 1 and sizes.get(str(i), {}).get("preset") == "switch" and sizes[str(i)].get("epoch") == "1":
                continue
            start = when - seconds
        if sizes is not None:
            if i > final:
                continue
            size = sizes.get(str(i), {})
            quality67(size, n)
            epoch = epoch or size["epoch"]
            require(size["epoch"] == epoch, "FSR epoch changed inside route")
            if not selected:
                start = when - sum(us) / 1e6
            seconds = sum(us) / 1e6
            require(seconds > 0, "empty frame interval")
        selected.append((when - start - seconds, when - start, draws, int(s["requests"]) / seconds,
                         seconds, us, w))
    require(selected and seen == win.keys(), "empty run or extra CSV windows")
    digest = hashlib.sha256(str([r[5] for r in selected]).encode("ascii")).digest()
    return meta, start, last, digest, selected


GROUPS = {
    "route": lambda d, r: True,
    "qualified": lambda d, r: d >= 5000,
    "medium": lambda d, r: 5000 <= d < 9000,
    # Keep the low-stream scene visible below the historical heavy draw threshold.
    "qualified_low": lambda d, r: d >= 5000 and r < 1500,
    "heavy": lambda d, r: d >= 9000,
    "heavy_high": lambda d, r: d >= 9000 and r >= 3000,
    "heavy_low": lambda d, r: d >= 9000 and r < 1500,
}


def stats(rows):
    if not rows:
        return {}
    times = sorted(us for w in rows for us in w[5])
    seconds = sum(w[4] for w in rows)
    n = len(times)
    slow = times[-math.ceil(n / 100):]
    require(sum(slow) > 0, "invalid frame times")
    values = dict(windows=len(rows), frames=n, seconds=seconds, fps=n / seconds,
                  mean_ms=seconds * 1000 / n, low1_fps=1e6 * len(slow) / sum(slow),
                  p99_ms=times[math.ceil(.99 * n) - 1] / 1000,
                  within_33333us_pct=100 * sum(t <= 33333 for t in times) / n,
                  ge50_per_min=60 * sum(t >= 50000 for t in times) / seconds,
                  ge100_per_min=60 * sum(t >= 100000 for t in times) / seconds)
    for field, agg in (("prepMs", None), ("systemMarginMinMiB", min), ("gameDedicatedMaxMiB", max)):
        if all(r[6] and r[6].get(field) for r in rows):
            nums = [float(r[6][field]) for r in rows]
            require(all(map(math.isfinite, nums)), "invalid telemetry")
            values[field] = agg(nums) if agg else sum(v * len(r[5]) for v, r in zip(nums, rows)) / n
    return values


def compare(stems, span=None, trial="mip"):
    require(trial in TRIALS, "invalid trial")
    a, b = TRIALS[trial]
    require(len(stems) == 4, "expected four runs")
    first = read(stems[0], a)
    edition = first[0].get("edition")
    if edition is None:
        b = "retain"
    runs = [first] + [read(s, mode) for s, mode in zip(stems[1:], (b, b, a), strict=True)]
    require(all(m.get("edition") == edition for m, *_ in runs), "mixed editions")
    if edition in PREPARE:
        keys = ("edition", "learnpso", "mirror59", "hints_sha256")
        if edition in FROZEN:
            keys += ("freeze_id", "history_sha256", "controls_sha256", "data_sha256", "hot_keys", "_cache")
            if trial != "bundle":
                keys += SWITCHES67
            if trial == "shader72":
                # Each compiled variant has its own identity. Both replicas
                # must match and use the same driver, history and pipeline set.
                ident = [r[0]["_identity"] for r in runs]
                require(ident[0] == ident[3] != ident[2] == ident[1], "wrong shader warm identities")
                keys += ("_inherited",)
            elif trial == "opt70" or edition == "73":
                keys += ("_inherited", "_identity")
        require(len({tuple(r[0][k] for k in keys) for r in runs}) == 1, "different switches or warmup lists")
    require(len({m["run"] for m, *_ in runs}) == len({r[3] for r in runs}) == 4, "duplicate run or samples")
    require(len({tuple(r[0][k] for k in SHARED) for r in runs}) == 1, "different builds/settings")
    require(all(x[2] < y[1] for x, y in zip(runs, runs[1:])), "overlapping or unordered runs")
    if span:
        a, b = span
        require(0 <= a < b and all(r[4][-1][1] >= b - .001 for r in runs), "range outside one or more runs")
    output = []
    for group, keep in GROUPS.items():
        values = [stats([w for w in r[4] if keep(w[2], w[3])
                         and (not span or (w[0] >= a - .001 and w[1] <= b + .001))]) for r in runs]
        require(group != "route" or all(values), "no full windows in selected range")
        for metric in dict.fromkeys(["windows", *(k for v in values for k in v)]):
            row = [v.get(metric) for v in values]
            args, flag = [None] * 4, "missing"
            if None not in row:
                a1, b1, b2, a2 = row
                d1, d2, drift = b1 - a1, b2 - a2, a2 - a1
                args = [d1, d2, (d1 + d2) / 2, drift]
                flag = ("mixed_or_flat" if d1 * d2 <= 0 else
                        "within_A_drift" if min(abs(d1), abs(d2)) <= abs(drift) else "same_direction")
            output.append([group, metric, *(round(x, 5) if x is not None else "" for x in row + args), flag])
    return output


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("stems", nargs=4, metavar="STEM")
    ap.add_argument("--range", nargs=2, type=float, metavar=("START", "END"))
    ap.add_argument("--trial", choices=tuple(TRIALS), default="mip",
                    help="Frozen Play A uses -NoPrepare (mip), -Opt60Baseline (bundle), "
                         "-Opt69Baseline (opt70) or -Opt70Baseline (bindings73, opt73, shader72). "
                         "Only shader72 B needs -Shader72 -NoBindings73. All Opt70/73 legs use -FrozenTrial.")
    ap.add_argument("--out", type=Path, help="new CSV file (default stdout)")
    args = ap.parse_args()
    try:
        result = compare(args.stems, args.range, args.trial)
        stream = args.out.open("x", encoding="utf-8-sig", newline="") if args.out else sys.stdout
        try:
            writer = csv.writer(stream, lineterminator="\n")
            writer.writerow(["group", "metric", *NAMES, "B1_minus_A1", "B2_minus_A2", "paired_delta",
                             "A2_minus_A1", "direction_only"])
            writer.writerows(result)
        finally:
            if args.out:
                stream.close()
    except (OSError, KeyError, TypeError, ValueError, csv.Error) as exc:
        ap.error(str(exc))


if __name__ == "__main__":
    main()
