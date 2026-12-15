"""Opt71 relay accounting, Opt72 verification and Opt73 bindings."""
from collections import defaultdict
from pathlib import Path
import re

from report67 import ANSI, PAIR
from report71_dispatch import collect as dispatches

EVENT = re.compile(r"\bOpt71 (relay|waits|sample|overlap) (.*)")
PARTS = ("observe_us", "merge_us", "publish_us", "return_us", "resume_us", "unknown_us")
REASONS = ("quota", "results")
HASH = "919bafe017d59512"


def parse(lines):
    rows = defaultdict(list)
    for line in lines:
        line = ANSI.sub("", line)
        if event := EVENT.search(line):
            pairs = PAIR.findall(event[2])
            row = dict(pairs)
            if len(row) != len(pairs):
                row["duplicate"] = "1"
            rows[event[1]].append(row)
        elif "Opt73 policy " in line:
            rows["policy"].append(dict(PAIR.findall(line)))
        elif "Opt72 " in line:
            if "Opt72 validated=1 expected=1" in line:
                rows["validated"].append(1)
            if f"Opt72 active hash={HASH} metadata=preserved" in line:
                rows["active"].append(1)
            if f"original retained hash={HASH}" in line:
                rows["retained"].append(1)
    return rows


def grouped(records, *keys):
    groups = defaultdict(list)
    for row in records:
        groups[tuple(str(row.get(k, "")) for k in keys)].append(row)
    return groups


def one(group):
    return group[0] if len(group) == 1 else {}


def numbers(row, keys):
    return "duplicate" not in row and all(re.fullmatch(r"[0-9]{1,20}", str(row.get(k, ""))) for k in keys)


def valid_wait(row):
    fields = (*PARTS, "count", "total_us", "matched", "crossings", "blocked_us",
              "valid_heads", "samples", "ready_behind")
    if not numbers(row, fields):
        return False
    v = {k: int(row[k]) for k in fields}
    return (v["matched"] + v["crossings"] <= v["count"]
            and v["ready_behind"] <= v["valid_heads"] <= v["samples"] <= v["count"]
            and sum(v[k] for k in PARTS) == v["blocked_us"])


def timeline(events, route_rows):
    routes = grouped(route_rows, "report")
    relay = grouped(events["relay"], "report")
    waits = grouped(events["waits"], "report", "reason")
    reports = routes.keys() | relay.keys() | {(r,) for r, _ in waits}
    for (key,) in sorted(reports, key=lambda v: (len(v[0]), v)):
        r = one(routes[key,])
        data = one(relay[key,])
        rows = [one(waits[key, reason]) for reason in REASONS]
        required = ("passes", "inflight_passes", "landings", "flights", "fence_us", "fetch_us",
                    "landing_us", "overflow", "fallback", "most_us", "omitted")
        n = int(r["frames"]) if numbers(r, ("frames",)) else 0
        status = "ok"
        if not numbers(data, required) or not all(map(valid_wait, rows)):
            status = "missing_invalid_or_duplicate"
        elif int(data["passes"]) == 0 or int(data["inflight_passes"]) > int(data["passes"]):
            status = "missing_relay"
        elif not n or str(r.get("verified68")) != "1" or str(r.get("transition")) != "0":
            status = "unverified_route"
        result = dict(report=key, status=status, frames=n, fps=r.get("fps"), draws=r.get("draws"),
                      band=r.get("band"), heavy=r.get("heavy"), sampling=r.get("sampling"))
        if status == "ok":
            result.update(data)
            # Per-second relay counters and end-of-wait counters can straddle a report.
            # Preserve both and expose skew. Never force one to equal the other.
            result["boundary_skew_us"] = int(data["most_us"]) - sum(int(row["total_us"]) for row in rows)
            for tag, row in zip(REASONS, rows):
                result.update({tag+"_"+k: val for k, val in row.items() if k not in ("report", "reason")})
            for k, val in list(result.items()):
                if k.endswith("_us") and k != "since_us":
                    result[k[:-3]+"_ms_frame"] = round(int(val)/1000/n, 6)
        yield result


def overlap(events, captures):
    windows = grouped(captures, "window")
    tagged = grouped(events, "window")
    for key in sorted(tagged.keys() | windows.keys()):
        row = one(tagged[key])
        cap = one(windows[key])
        fields = ("uncovered_us", "union_us", "quota_us", "results_us", "after_observe_us", "unknown_us")
        valid = numbers(row, fields) and numbers(cap, ("frames",)) and int(cap["frames"]) > 0
        status = "missing_invalid_or_duplicate"
        if valid:
            total, union, quota, results, after, unknown = (int(row[k]) for k in fields)
            if max(quota, results, after, unknown) <= union <= min(total, quota + results):
                status = "ok" if row.get("cpu_complete") == "1" and str(cap.get("eligible")) == "1" and str(cap.get("uncovered_us")) == str(total) else "partial"
        record = dict(row, window=key[0], report=cap.get("report"), frames=cap.get("frames"), status=status)
        if status == "ok":
            record["gap_wait_ms_frame"] = round(union/1000/int(cap["frames"]), 6)
            record["gap_after_observe_ms_frame"] = round(after/1000/int(cap["frames"]), 6)
        yield record



BASE = "d62e550f32252606afd2ff5d44948065b5465cf2b83182c9c98c4a358902f4a4"
CANDIDATE = "7b2597ead04731e61e5038a86f79ec6f2f26e0265e9d30f7c63692580f5529d2"


def gather(events, meta, prior):
    """Adoption is not proof of execution. Join the actual PSO bytes to sampled work."""
    assets = [r for r in prior.get("binary69", []) if r.get("shader") == HASH]
    digests = {r.get("dxil_blake3") for r in assets}
    digest = next(iter(digests)) if len(digests) == 1 else None
    variant = {CANDIDATE: "candidate", BASE: "original"}.get(digest, "unknown")
    flag = meta.get("shader72")
    requested = flag == "1"
    adopted = bool(events["validated"] and events["active"] and not events["retained"])
    proof = (requested and adopted and variant == "candidate") or (
        flag == "0" and not events["active"] and variant == "original")
    targets = [r for r in prior.get("programs69", []) if r.get("shader") == HASH
               and r.get("stage") == "compute" and r.get("phase") == "11"]
    for (window, queue), rows in grouped(targets, "window", "queue").items():
        head = rows[0]
        identity = {(r.get("report"), r.get("frames")) for r in rows}
        unique = len({r.get("pso") for r in rows}) == len(rows)
        valid = (proof and unique and len(identity) == 1 and all(
            r.get("status") == "ok" and numbers(r, ("direct", "indirect", "frames", "pso"))
            and int(r["frames"]) > 0 and re.fullmatch(r"\d+(?:\.\d+)?", str(r.get("ms_frame")))
            for r in rows))
        calls = sum(int(r["direct"])+int(r["indirect"]) for r in rows) if valid else None
        yield dict(report=head.get("report"), window=window, queue=queue, frames=head.get("frames"),
                   shader=HASH, variant=variant, dxil_blake3=digest, requested=flag,
                   status="ok" if calls else "no_calls" if valid else "unverified",
                   calls=calls, ms_frame=round(sum(float(r["ms_frame"]) for r in rows), 8) if calls else None)


def describe(records):
    verified = [r for r in records if r["status"] == "ok"]
    lines = ["", "## 提交等待与回收", "",
             f"共 {len(verified)} 个已核对窗口。未闭合或跨窗的等待保留未知时间。",
             "各列为 ms/帧。前两列是提交线程计时，最后两列属于回收线程，不能相加。",
             "观察后指已匹配的单批等待中，首次观察该批完成至等待线程返回的重叠部分。",
             "", "| 分组 | 帧数 | 额度等待 | 结果区等待 | 观察后 | 未拆分 | 回收线程等 fence | 额外回读 |",
             "|---|---:|---:|---:|---:|---:|---:|---:|"]
    for label, matches in (("所有合格窗", lambda r: True), ("低流送", lambda r: r.get("band") == "low"),
                           ("高流送", lambda r: r.get("band") == "high"),
                           ("重载", lambda r: str(r.get("heavy")) == "1")):
        subset = [r for r in verified if matches(r)]
        n = sum(r["frames"] for r in subset)
        if n:
            def avg(*keys):
                return sum(int(r[k]) for r in subset for k in keys)/n/1000
            after = avg(*(tag+"_"+k for tag in REASONS for k in PARTS[1:5]))
            lines.append(f"| {label} | {n} | {avg('quota_total_us'):.3f} | {avg('results_total_us'):.3f} | "
                         f"{after:.3f} | {avg('quota_unknown_us','results_unknown_us'):.3f} | "
                         f"{avg('fence_us'):.3f} | {avg('fetch_us'):.3f} |")
    return lines


def collect(stem, meta, tables, data69, save):
    with Path(f"{stem}.log").open(encoding="utf-8-sig", errors="replace") as f:
        events = parse(f)
    run = meta.get("run", "unknown")
    policy = one(events["policy"])
    ok = all(policy.get(k) == meta.get(k) in ("0", "1") for k in ("probe71", "shader72", "bindings73"))
    lines = ["# Opt73 · RX 7900 XTX", "", f"开关核对{'通过' if ok else '未通过或证据缺失'}。",
             " ".join(f"{k}={meta.get(k,'?')}" for k in ("probe71", "shader72", "bindings73")), "",
             f"Opt72 候选校验记录 {len(events['validated'])} 条，实际替换 {len(events['active'])} 条，"
             f"保留原程序 {len(events['retained'])} 条。未记录替换时不能认定候选生效。"]
    shader = list(gather(events, meta, data69))
    if shader:
        save(stem, "gather72", shader, run)
        accepted = [r for r in shader if r["status"] == "ok" and r["queue"] == "0"]
        lines += ["", "## Gather_Classified_11", "",
                  f"主队列有 {len(accepted)} 个窗口同时核对了程序摘要和派发记录。"
                  "间接派发可能为空，计时区间包含绑定与依赖。"]
        if accepted:
            lines += ["", "| 报告窗 | 实际版本 | 调用数 | 关联 ms/帧 |", "|---|---|---:|---:|"]
            lines += [f"| {r['report']} | {r['variant']} | {r['calls']} | {r['ms_frame']:.4f} |"
                      for r in sorted(accepted, key=lambda r: int(r["window"]))]
    if meta.get("probe71") == "1":
        records = list(timeline(events, data69.get("route68", [])))
        aligned = list(overlap(events["overlap"], tables.get("aligned67", [])))
        for name, data in (("relay71", records), ("waits71", events["waits"]), ("samples71", events["sample"]),
                           ("overlap71", aligned), ("counters71", events["relay"])):
            if data:
                save(stem, name, data, run)
        lines.extend(describe(records))
        good = [r for r in aligned if r["status"] == "ok"]
        lines += ["", f"双队列校准与 CPU 覆盖核对通过 {len(good)}/{len(aligned)} 个窗口。",
                  "时间戳覆盖空档与等待的交集仅说明时间重合。队首之后已完成的工作仍可能有发布依赖。"]
        if good:
            n = sum(int(r["frames"]) for r in good)
            ms = sum(int(r["union_us"]) for r in good)/n/1000
            after = sum(int(r["after_observe_us"]) for r in good)/n/1000
            lines.append(f"上述交集平均 {ms:.3f} ms/帧，其中观察后 {after:.3f} ms/帧。")
        lines.extend(dispatches(stem, meta, tables, data69, save))
    else:
        lines += ["", "本轮关闭详细采样。正式对照使用冻结名单的 Play。"]
    Path(f"{stem}.opt73.md").write_text("\n".join(lines)+"\n", encoding="utf-8")
    print(f"Opt73: {stem}.opt73.md")
