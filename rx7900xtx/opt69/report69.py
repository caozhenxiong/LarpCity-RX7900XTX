"""Offline Opt68–69. Preserve window identity, classify incomplete evidence, never score a capture."""
import csv
import math
import re
from collections import Counter, defaultdict
from pathlib import Path

from report67 import ANSI, PAIR, integer as number, get_rows

EVENT = re.compile(r"\bOpt69 (binary|program|phase|dispatch|indirect|pairs) (.*)")
WATER = ("915ed81ea580a276", "8bbcbda6008eaa37")
SHA = re.compile("[a-f0-9]{64}")
# Opt63 checks 512 MiB + 64 MiB private capacity + a 64 MiB heap block.
RESERVE_MIB = 640


def group(rows, *keys):
    out = defaultdict(list)
    for item in rows:
        out[tuple(item.get(k) for k in keys)].append(item)
    return out


def index(rows, key):
    return {v: r[0] for (v,), r in group(rows, key).items() if v is not None and len(r) == 1}


def parse(lines):
    events = defaultdict(list)
    versions = set()
    for line in lines:
        if "Opt69 " in line:
            m = EVENT.search(ANSI.sub("", line))
            if m:
                events[m[1]].append(dict(PAIR.findall(m[2])))
        if "overriding upscaler version" in line:
            versions.update(re.findall(r"\bselected=([\d.]+)", ANSI.sub("", line)))
    return events, next(iter(versions)) if len(versions) == 1 else "unknown"


def external(stem, requested):
    path = Path(f"{stem}.rgp")
    log = Path(f"{path}.trigger.txt")
    size = path.stat().st_size if path.is_file() else 0
    lines = log.read_text(encoding="utf-8-sig", errors="replace").splitlines() if log.is_file() else []
    def single(tag):
        matches = [dict(PAIR.findall(s)) for s in lines if f" Opt68 {tag} " in s]
        return matches[0] if len(matches) == 1 else {}
    result, trigger = single("result"), single("request")
    status = result.get("status", "off" if requested.lower() == "off" else "unknown")
    band = requested.lower()
    if status == "file" or size:
        ok = (size > 0 and number(result, "bytes") == size and status == "file"
              and result.get("band") == trigger.get("band") == band and number(trigger, "report") > 0
              and result.get("report") == trigger.get("report") and result.get("fixed") == "0")
        status = "file_uninspected" if ok else "unverified"
    return dict(band=band, status=status, report=number(trigger, "report"), bytes=size,
                requests_s=trigger.get("requests_s"), draws=trigger.get("draws"))


def finite(r, k):
    try:
        n = float(r[k])
        return n if math.isfinite(n) and n >= 0 else None
    except (TypeError, KeyError, ValueError):
        return None


def route(tables, schedule, version, meta, trigger):
    mem = index([m for m in tables.get("memory67", []) if m.get("phase") == "window"], "report")
    sizes = index(tables.get("sizes67", []), "report")
    aligned = index(tables.get("aligned67", []), "report")
    samples = index(schedule, "report")
    streams = index(tables.get("stream68", []), "report")
    target = "balanced" if meta.get("experiment68", "").lower() == "balanced" else "quality"
    expected = {"quality": "2560x1440", "balanced": "2224x1248"}[target]
    out = []
    for frame in tables.get("framewindows67", []):
        key = frame["report"]
        size, load = sizes.get(key, {}), samples.get(key, {})
        clock, memory = aligned.get(key, {}), mem.get(int(key), {})
        margin = finite(memory, "margin_mib")
        rate = finite(load, "requests_s") if number(load, "frames") == frame["frames"] else None
        source = "scheduler" if rate is not None else "unknown"
        if not schedule and key in streams and number(streams[key], "requests", -1) >= 0 and frame["present_us"] > 0:
            rate = round(number(streams[key], "requests") * 1e6 / frame["present_us"], 3)
            source = "requests_per_present_time"
        band = ("unknown" if rate is None else "low" if rate < 1500 else "high" if rate >= 3000 else "middle")
        valid = (version != "unknown" and version == meta.get("fsr68") and size.get("source") == "fsr_record"
                 and size.get("preset") == target and size.get("render") == expected and number(size, "epoch") > 0
                 and size.get("output") == "3840x2160" and frame.get("configured_fg") == "off"
                 and all(number(size, k) == frame["frames"] for k in ("frames","presents","covered","success"))
                 and all(size.get(k) == "0" for k in ("missing","failed","skipped","duplicate","mixed","switched")))
        out.append(dict(frame, verified68=int(valid), runtime=version, requests_s=rate, rate_source=source, band=band,
                        heavy=int(frame["draws"] >= 9000), margin_mib=margin, commit_low=memory.get("commit_low"),
                        budget="unknown" if margin is None else "below" if margin < RESERVE_MIB else "above",
                        system_limit=memory.get("system_limit"), ready=memory.get("ready"), adopted=memory.get("hits"),
                        uncovered_ms=clock.get("uncovered_ms_frame"), unknown_ms=clock.get("unknown_ms_frame"),
                        cpu_complete=clock.get("eligible"), rgp_after_request=int(bool(trigger) and int(key) > trigger)))
    return out


def summaries(rows):
    groups = defaultdict(list)
    for r in rows:
        if r["verified68"]:
            groups["all", "all", "all"].append(r)
            groups[r["heavy"], r["band"], r["budget"]].append(r)
    for (heavy, band, budget), values in groups.items():
        frames = sum(r["frames"] for r in values)
        total = sum(r["present_us"] for r in values)
        known = [number(r, "commit_low") for r in values if r.get("commit_low") is not None]
        yield dict(heavy=heavy, band=band, budget=budget, windows=len(values), frames=frames,
                   fps=round(frames * 1e6 / total, 4), ms=round(total / frames / 1000, 5),
                   denied_windows=len(known), commit_low=sum(known) if known else None)


def isa_lookup(binaries, baseline):
    built = defaultdict(set)
    for entry in binaries:
        built[entry.get("shader")].add(entry.get("dxil_blake3", ""))
    static = group(baseline, "shader", "dxil_blake3")

    def match(stage, shader):
        if stage != "compute":
            return dict(isa_status="graphics")
        seen = built.get(shader, set())
        if len(seen) != 1:
            return dict(isa_status="ambiguous" if seen else "not_observed")
        digest, = seen
        matches = static.get((shader, digest), [])
        if len(matches) != 1 or not SHA.fullmatch(digest):
            return dict(isa_status="unmatched", dxil_blake3=digest)
        selected = matches[0]
        return dict(isa_status="dxil_match", dxil_blake3=digest,
                    **{k: selected.get(k) for k in ("source","target","wave","vgpr","sgpr",
                                                       "scratch_bytes","lds_bytes","isa_bytes","root_sha256",
                                                       "peak_live_vgpr","allocated_vgpr","allocation_granularity")})
    return match


def check_phase(phase, rows):
    parts = ["listed", "unparsed", "overflow", "unattributed"]
    ticks = [number(phase, k+"_ticks", -1) for k in parts]
    ms = [finite(phase, k+"_ms") for k in parts]
    total = finite(phase, "total_ms")
    if min(ticks) < 0 or sum(ticks) != number(phase, "total_ticks", -1) or total is None or None in ms:
        return "bad_total"
    if (abs(total - sum(ms)) > 1e-7 or len(rows) != number(phase, "keys", -1)
            or len(group(rows, "pso", "stage", "shader")) != len(rows)):
        return "incomplete"
    for r in rows:
        if (r.get("name") != phase.get("name") or r.get("stage") not in {"compute", "pixel", "mesh", "vertex"}
                or not re.fullmatch("[0-9a-f]{16}", r.get("shader", ""))
                or finite(r, "ms_frame") is None
                or any(number(r, k, -1) < 0 for k in ("pso","ticks","draws","direct","direct_groups","indirect","stretches"))):
            return "bad_program"
    if (sum(int(r["ticks"]) for r in rows) != ticks[0] or
            abs(sum(float(r["ms_frame"]) for r in rows) - ms[0]) > 1e-8 * (len(rows)+1)):
        return "bad_sum"
    return "overflow" if ticks[2] or number(phase, "overflow") else "ok"


def programs(ev, captures, observed, baseline):
    lookup = isa_lookup(ev["binary"], baseline)
    fields = ("window", "queue", "phase")
    by_key = group(ev["program"], *fields)
    validated, joined = [], []
    phases = group(ev["phase"], *fields)
    for key in sorted(phases.keys() | by_key.keys(), key=str):
        win, queue, phase = key
        rows, headers = by_key[key], phases[key]
        header = headers[0] if len(headers) == 1 else {}
        c = captures.get(win, {})
        evidence = observed.get(c.get("report"), {})
        status = check_phase(header, rows) if header and queue in ("0","1") else "missing_or_duplicate"
        if status == "ok" and (c.get("capture") != "complete" or not evidence.get("verified68")
                               or c.get("frames") != str(evidence.get("frames"))):
            status = "unverified_window"
        context = dict(report=c.get("report"), window=win, queue=queue, phase=phase, status=status,
                       frames=number(c, "frames"), heavy=c.get("heavy"), band=c.get("band"),
                       rgp_after_request=evidence.get("rgp_after_request"))
        validated.append(dict(header, **context))
        for r in rows:
            joined.append(dict(r, **context, **lookup(r.get("stage"), r.get("shader"))))
    return validated, joined


def hotspots(validated, joined):
    # Missing programs count as zero only within a complete phase table.
    # Discard overflowed tables, never the unparsed/unattributed residual.
    out = []
    valid = [r for r in validated if r["status"] == "ok"]
    for (queue, phase), phases in group(valid, "queue", "phase").items():
        rows = [r for r in joined if r["status"] == "ok" and r["queue"] == queue and r["phase"] == phase]
        for band in ("all", "low", "high"):
            selected = [r for r in phases if band == "all" or (r["heavy"] == "1" and r["band"] == band)]
            frames = sum(r["frames"] for r in selected)
            if not frames:
                continue
            wins = {r["window"] for r in selected}
            for (stage, shader), matches in group([r for r in rows if r["window"] in wins], "stage", "shader").items():
                first = matches[0]
                duration = sum(float(r["ms_frame"])*r["frames"] for r in matches)
                shapes = sorted({r.get("direct_shape", "unknown") for r in matches if number(r, "direct")})
                shape = shapes[0] if len(shapes) == 1 else "mixed" if shapes else "unknown"
                data = {k: first.get(k) for k in ("name","isa_status","dxil_blake3","source","target","wave","vgpr",
                                                    "sgpr","scratch_bytes","lds_bytes","isa_bytes","peak_live_vgpr",
                                                    "allocated_vgpr","allocation_granularity")}
                out.append(dict(data, queue=queue, phase=phase, stage=stage, shader=shader, band=band,
                                windows=len(wins), seen=len({r["window"] for r in matches}), frames=frames,
                                direct_shape=shape, ms_frame=round(duration/frames, 8), **{k:sum(int(r[k]) for r in matches)
                                    for k in ("draws","direct","direct_groups","indirect","stretches")}))
    return sorted(out, key=lambda r: (r["queue"], r["band"], -r["ms_frame"], r["shader"]))


def water_pairs(ev, captures, observed):
    """Rebuild the sparse same-flight water aggregates from raw rows, then compare."""
    summary = group(ev["pairs"], "report", "shader")
    counts = group(ev["indirect"], "report", "shader")
    records = group(ev["dispatch"], "report", "shader")
    sample_ids = Counter(r.get("sample") for r in ev["dispatch"])
    for c in captures.values():
        report = c["report"]
        for shader in WATER:
            key = report, shader
            parts = summary[key]
            control = counts[key][0] if len(counts[key]) == 1 else {}
            rows = [r for r in records[key] if r.get("status") == "paired" and
                    r.get("recorded_report") == r.get("submit_report") == report and
                    all(r.get(k) == v for k, v in dict(queue="0", phase="11", ordinal="1", executions="1",
                         host="1", split="0", stride="12", max="1", counted="0", fallback="0", nonempty="1").items())]
            valid = all(number(r, "sample") > 0 and sample_ids[r["sample"]] == 1 and
                        min(number(r, k) for k in ("fence","ticks","hz","x0","y0","z0")) > 0
                        and number(r, "groups") == math.prod(number(r, k) for k in ("x0","y0","z0")) for r in rows)
            item = parts[0] if len(parts) == 1 else {}
            groups = sum(number(r, "groups") for r in rows)
            us = sum(1e6 * number(r, "ticks") / number(r, "hz") for r in rows) if valid else 0
            status = "paired"
            if c.get("capture") != "complete" or not observed.get(report, {}).get("verified68"):
                status = "unverified_window"
            elif c.get("readback") != "1":
                status = "disabled"
            elif not rows and not parts:
                status = "no_pairs"
            elif (not valid or not us or not groups or control.get("overflow") != "0"
                  or (item.get("phase"), item.get("queue"), item.get("ordinal"), item.get("nonempty")) != ("11","0","1","1")
                  or number(item, "samples") != len(rows) or number(item, "groups") != groups
                  or not math.isclose(finite(item, "gpu_us") or -1, us, abs_tol=1e-7)
                  or not math.isclose(finite(item, "ns_group") or -1, us*1000/groups, abs_tol=1e-7)):
                status = "unverified_pair"
            matched = status == "paired"
            yield dict(report=report, window=c["window"], queue=0, phase=11, shader=shader, status=status,
                       band=c.get("band"), heavy=c.get("heavy"), samples=len(rows) if matched else None,
                       groups=groups if matched else None, gpu_us=round(us, 8) if matched else None,
                       ns_group=round(us*1000/groups, 8) if matched else None, logical=control.get("logical"),
                       host=control.get("host"), replay=control.get("replay"), pending=control.get("pending"),
                       rgp_after_request=observed.get(report, {}).get("rgp_after_request"))


def describe(stem, meta, version, rgp, route_rows, margins, phases, hot, pairs, baseline):
    mode = meta.get("experiment68") or ("Diagnose" if meta.get("diagnose") == "1" else "Play")
    lines = ["# Opt68–69 · RX 7900 XTX", "",
             f"{mode} · FSR 请求 {meta.get('fsr68','未知')}，日志确认 {version}。进程退出码 {meta.get('exit_code','未知')}。",
             f"[帧时间、1% Low、内存与退出状态]({Path(stem).name}.opt67.md)", "",
             "诊断及切档实验仅用于定位。按实际记录的 FSR 尺寸、版本和关闭插帧筛选，按帧数加权。",
             "内存分组采用窗末系统提交余量，低于 640 MiB 为 below。拒绝计数来自窗口内各次检查，"
             "窗末余量无法说明每次检查时的状态。高流送为每秒至少 3000 次请求，低流送低于 1500。", "",
             "| 重载 | 流送 | 提交余量 | 窗数 | 帧数 | FPS | ms/帧 | 提交余量拒绝 |",
             "|---|---|---|---:|---:|---:|---:|---:|"]
    for r in margins:
        lines.append("| " + " | ".join(str(v) if v is not None else "缺测" for v in
                     (r["heavy"], r["band"], r["budget"], r["windows"], r["frames"], r["fps"], r["ms"], r["commit_low"])) + " |")
    if not margins:
        lines += ["", "没有验证通过的窗口。请检查实际尺寸、FSR 版本、插帧设置与帧记录。"]
    lines += ["", "## 硬件抓取与时间边界", "",
              f"RGP 目标 {rgp['band']}，状态 {rgp['status']}，请求依据窗口 {rgp['report'] or '无'}，文件 {rgp['bytes']} 字节。",
              "请求发生在窗口结束后。route68 的 rgp_after_request 标记后续窗口，无法仅凭此字段定位被抓取的帧。"
              "文件存在时仍需由 Radeon GPU Profiler 检查有效性和硬件计数器。"]
    gaps = [r for r in route_rows if r["verified68"] and r["heavy"] and r["uncovered_ms"] is not None]
    if gaps:
        gap = max(gaps, key=lambda r:r["uncovered_ms"])
        lines.append(f"重载共同时间轴上空档最大的是第 {gap['report']} 窗，{gap['uncovered_ms']} ms/帧，"
                     f"CPU 未解释部分 {gap['unknown_ms'] if gap['cpu_complete'] else '缺测'}。不能直接归因到具体线程。")
    if meta.get("gpu69") != "1":
        lines += ["", "此模式关闭了 Opt69 GPU 明细采集。"]
        return lines
    valid = [r for r in phases if r["status"] == "ok"]
    lines += ["", "## GPU 阶段与程序", "",
              f"可核对的队列阶段记录 {len(valid)}/{len(phases)}。静态 ISA 清单 {len(baseline)} 项。"
              "只按计算程序和成功创建管线的完整 DXIL BLAKE3 精确匹配。静态寄存器数无法单独证明运行瓶颈。"]
    if not valid:
        return lines + ["", "未采得可用的 Opt69 明细。沿用 Opt67 报告中的完整阶段总量。"]
    lines += ["", "| 队列 | 阶段 | 帧数 | 阶段 ms/帧 | 归属到程序 ms/帧 | 未解析 ms/帧 | 其他 ms/帧 |",
              "|---|---|---:|---:|---:|---:|---:|"]
    for (queue, phase, name), rows in sorted(group(valid, "queue","phase","name").items()):
        frames = sum(r["frames"] for r in rows)
        ms = [sum(float(r[k])*r["frames"] for r in rows)/frames for k in
              ("total_ms","listed_ms","unparsed_ms","unattributed_ms")]
        lines.append(f"| {queue} | {phase} {name} | {frames} | " + " | ".join(f"{n:.4f}" for n in ms) + " |")
    lines += ["", "各队列可能重叠。以下按完整阶段窗口内的时间戳区间排序，含绑定与依赖成本。"
              "未出现的程序只在同一阶段明细完整时按零计算。PSO 序号仅在本队列本窗口内有效。", "",
              "| 队列 | 阶段 | 类型 | Shader | ms/帧 | 出现窗/阶段窗 | ISA 对应 |", "|---|---|---|---|---:|---:|---|"]
    for queue in ("0","1"):
        for r in [h for h in hot if h["queue"] == queue and h["band"] == "all"][:12]:
            lines.append(f"| {queue} | {r['name']} | {r['stage']} | {r['shader']} | {r['ms_frame']:.4f} | "
                         f"{r['seen']}/{r['windows']} | {r['isa_status']} |")
    lines += ["", "## gfx1100 静态分析与实测程序关联", "",
              "| 主队列程序 | 阶段 | ms/帧 | Wave | 峰值活跃 / 分配 VGPR | LDS B | Scratch B |",
              "|---|---|---:|---:|---:|---:|---:|"]
    for r in hot:
        if r["queue"] == "0" and r["band"] == "all" and r["isa_status"] == "dxil_match":
            lines.append(f"| {r['shader']} | {r['name']} | {r['ms_frame']:.4f} | {r['wave']} | "
                         f"{r.get('peak_live_vgpr') or '?'} / {r.get('allocated_vgpr') or '?'} | "
                         f"{r['lds_bytes']} | {r['scratch_bytes']} |")
    lines += ["", "## 水体间接派发", "", "只用同一执行的参数与时间戳。未配对或跨窗的记录保留在原始明细。", "",
              "| 程序 | 重载流送 | 窗 | 派发样本 | 每次组数 | ns/组 |", "|---|---|---:|---:|---:|---:|"]
    for shader in WATER:
        for band in ("low","high"):
            selected = [r for r in pairs if r["shader"] == shader and r["status"] == "paired"
                        and r["heavy"] == "1" and r["band"] == band]
            n = sum(r["samples"] for r in selected)
            groups = sum(r["groups"] for r in selected)
            us = sum(r["gpu_us"] for r in selected)
            metrics = f"{groups/n:.2f} | {1000*us/groups:.3f}" if n else "缺测 | 缺测"
            lines.append(f"| {shader} | {band} | {len(selected)} | {n} | {metrics} |")
    return lines


def collect(stem, meta, tables, schedule, save):
    with Path(f"{stem}.log").open(encoding="utf-8-sig", errors="replace") as f:
        ev, version = parse(f)
    baseline = []
    for path in (Path(__file__).with_name("baseline.csv"), Path(__file__).parent/"isa"/"baseline.csv"):
        if path.is_file():
            with path.open(encoding="utf-8-sig", newline="") as f:
                baseline = list(csv.DictReader(f))
            live_path = path.with_name("liveness.csv")
            if live_path.is_file():
                with live_path.open(encoding="utf-8-sig", newline="") as f:
                    live = index([r for r in csv.DictReader(f) if r.get("variant") == "active"], "shader")
                for r in baseline:
                    metric = live.get(r["shader"], {})
                    if metric.get("machine_sha256") and metric["machine_sha256"] == r.get("machine_sha256"):
                        for key in ("peak_live_vgpr", "allocated_vgpr", "allocation_granularity"):
                            r[key] = metric.get(key)
            break
    rgp = external(stem, meta.get("band68", "off"))
    tables = dict(tables, stream68=get_rows(stem, "stream.csv"))
    route_rows = route(tables, schedule, version, meta, rgp["report"])
    observed = index(route_rows, "report")
    margins = list(summaries(route_rows))
    captures = index(tables.get("gpuwindows67", []), "window")
    phases, joined = programs(ev, captures, observed, baseline)
    hot = hotspots(phases, joined)
    pairs = list(water_pairs(ev, captures, observed)) if meta.get("gpu69") == "1" else []
    outputs = dict(route68=route_rows, margin68=margins, capture68=[rgp], stages69=phases,
                   programs69=joined, hotspots69=hot, water69=pairs)
    for k in ("binary","indirect","dispatch","pairs"):
        outputs[k+"69"] = ev[k]
    for name, records in outputs.items():
        if records:
            save(stem, name, records, meta.get("run","unknown"))
    lines = describe(stem, meta, version, rgp, route_rows, margins, phases, hot, pairs, baseline)
    Path(f"{stem}.opt69.md").write_text("\n".join(lines)+"\n", encoding="utf-8")
    print(f"Opt69: {stem}.opt69.md")
    return outputs
