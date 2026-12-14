"""Standalone offline Opt61–67 diagnostics. Preserve missing samples and phase boundaries."""
import csv
import re
from collections import Counter, defaultdict
from pathlib import Path

import gpu67
import lifetime67

ANSI = re.compile(r"\x1b\[[0-9;]*m")
EVENT = re.compile(r"\b(Opt(?:56 partial|58 indirect|59 prepare|60 sampling|6[1-7] [a-z_]+)) (.*)")
PAIR = re.compile(r"(?:^|\s)([a-z][a-z0-9_]*)=([a-zA-Z0-9_.-]+)(?=\s|$)")


def events(lines):
    rows = defaultdict(list)
    faults = Counter()
    ending = ""
    for raw in lines:
        line = ANSI.sub("", raw)
        record = EVENT.search(line)
        if record:
            rows[record[1]].append(dict(PAIR.findall(record[2])))
        if not ending and ("title: constraining then suspending" in line or
                           "Opt61 lifecycle phase=begin " in line):
            stamp = re.match(r"^(\S+Z)\s", line)
            if stamp:
                ending = stamp[1]
        if "0x8007000E" in line:
            faults["exit_oom" if ending else "earlier_oom"] += 1
        if "did not finish suspending" in line:
            faults["timeout"] += 1
        if " ERROR " in line:
            faults["errors"] += 1
    return rows, faults, ending


def integer(r, k, default=0):
    try:
        return int(r.get(k, default))
    except (TypeError, ValueError):
        return default


def get_rows(stem, suffix):
    path = Path(f"{stem}.{suffix}")
    if not path.is_file():
        return []
    with path.open(encoding="utf-8-sig", newline="") as stream:
        return list(csv.DictReader(stream))


def windows(records, ending):
    # PDH uses ms, tracing logs use us. Normalize precision before comparing.
    def utc(text):
        try:
            from datetime import datetime
            return datetime.fromisoformat(text.replace("Z", "+00:00")).timestamp()
        except (ValueError, AttributeError):
            return None

    close = utc(ending) if ending else None
    groups = defaultdict(list)
    for r in records:
        if not r.get("utc"):
            continue
        t = utc(r["utc"])
        label = ("shutdown" if t >= close else "before_shutdown") if close is not None and t is not None else "unsplit"
        groups[label].append(r)
    out = []
    for name, part in groups.items():
        row = dict(phase=name, samples=len(part))
        for key in ("processPrivateMiB", "commitMiB", "limitMiB", "marginMiB", "availMiB",
                    "gameDedicatedMiB", "gameSharedMiB"):
            numbers = []
            for r in part:
                try:
                    numbers.append(float(r[key]))
                except (KeyError, TypeError, ValueError):
                    pass
            row[key] = (min if key in ("marginMiB", "availMiB") else max)(numbers) if numbers else None
        out.append(row)
    return out


def pipelines(rows):
    keys = defaultdict(list)
    for e in rows["Opt65 pso"]:
        if e.get("key"):
            keys[e["key"]].append(e)
    out = []
    for key, entries in keys.items():
        by = defaultdict(list)
        for entry in entries:
            by[entry.get("event")].append(entry)
        first = next(iter(by["first"]), {})
        wait = max((integer(e, "elapsed_us") for e in by["wait"]), default=None)
        out.append(dict(key=key, listed=int(bool(by["listed"])), created=int(bool(by["created"])),
                        published=int(any(r.get("ready") == "1" for r in by["published"])),
                        first_kind=first.get("kind"), first_frame=first.get("frame"),
                        first_ready=first.get("ready"), waits_seen=len(by["wait"]), longest_us=wait,
                        commit_low=int(any(e.get("low") == "1" for e in entries))))
    return sorted(out, key=lambda r: -(r["longest_us"] or 0))


def pipeline_totals(rows):
    periodic, final = rows["Opt65 summary"], rows["Opt65 totals"]
    if not periodic and not final:
        return []
    r = dict(periodic[-1]) if periodic else {}
    if final:
        r.update(final[-1])
    ready, late = integer(r, "first_ready", -1), integer(r, "first_late", -1)
    count = ready + late if min(ready, late) >= 0 else 0
    return [dict(r, final=int(bool(final)), first_seen=count,
                 first_ready_pct=round(100 * ready / count, 2) if count > 0 else None)]


def coverage(rows, captures):
    unique = Counter(c["window"] for c in captures)
    index = {c["window"]: c for c in captures if unique[c["window"]] == 1}
    records = rows["Opt62 coverage"]
    clocks = Counter(r.get("window") for r in records)
    out = []
    for row in records:
        c = index.get(row.get("window"), {})
        frames = integer(c, "frames")
        gpu = (c.get("capture") == "complete" and frames > 0 and clocks[row.get("window")] == 1
               and row.get("gpu_valid") == "1" and row.get("dropped") == "0")
        complete = (gpu and row.get("valid") == row.get("cpu_complete") == "1"
                    and row.get("lost_events") == row.get("open_scopes") == "0"
                    and row.get("tail_lost", "0") == "0" and integer(row, "calls") > 0)
        item = dict(row, report=c.get("report"), frames=frames or None,
                    gpu_eligible=int(gpu), eligible=int(complete))
        for k in ("uncovered", "in_api", "observer", "known_union", "unknown", "pso_make", "pso_wait"):
            t = integer(row, k + "_us", -1)
            valid = gpu if k == "uncovered" else complete
            item[k + "_ms_frame"] = round(t / frames / 1000, 5) if valid and t >= 0 else None
        out.append(item)
    return out


def frame_stats(times):
    ordered = sorted(times)
    n = len(ordered)
    us = sum(ordered)
    if not n or us <= 0 or min(ordered) < 0:
        return {}
    count = (n + 99) // 100
    return dict(frames=n, present_us=us, fps=round(1e6*n/us, 4),
                low1=round(1e6*count/sum(ordered[-count:]), 4),
                p99_ms=ordered[(99*n-1)//100]/1000, within30=round(100*sum(t<=33333 for t in times)/n, 3),
                over50_min=round(6e7*sum(t>=50000 for t in times)/us, 3),
                over100_min=round(6e7*sum(t>=100000 for t in times)/us, 3))


def _frame_mode(mode, n):
    """Match the per-window Opt67 ABBA evidence checks, not the context maximum."""
    if mode.get("source") != "fsr_record":
        return "unverified"
    if (mode.get("target") != "1" or mode.get("preset") != "quality"
            or mode.get("render") != "2560x1440" or mode.get("output") != "3840x2160"):
        return "non_target"
    if (integer(mode, "epoch") <= 0
            or any(mode.get(key) != str(n) for key in ("frames", "presents", "success", "covered"))
            or any(mode.get(key) != "0" for key in
                   ("failed", "skipped", "missing", "duplicate", "mixed", "switched"))):
        return "incomplete"
    # transition also covers long PSO waits. It does not imply a size change.
    return "verified"


def performance(stem, rows, meta):
    # Same time/count/draw linkage as the published Opt60 frame data.
    def unique(records, key):
        counts = Counter(r.get(key) for r in records)
        return {r[key]: r for r in records if r.get(key) and counts[r[key]] == 1}

    q = unique([r for r in get_rows(stem, "queues.csv") if r.get("queue") == "0"], "endUTC")
    w = unique(get_rows(stem, "windows.csv"), "endUTC")
    if not w or not q:
        return {}, ["逐帧报告缺失，保留已采集的独立指标。"]
    modes = unique(rows.get("Opt67 sizes", []), "report")
    partial = {r.get("report") for r in rows.get("Opt56 partial", [])}
    host = re.compile(r"^(\S+Z)\s+.*larp_gpu::host: ([\d.]+) fps, .*?, (\d+) draws/frame;")
    stats, samples = [], defaultdict(list)
    pending = None
    with Path(f"{stem}.log").open(encoding="utf-8-sig", errors="replace") as src:
        for raw in src:
            line = ANSI.sub("", raw)
            if " present_us [" in line:
                try:
                    pending = [int(x) for x in line.split(" present_us [", 1)[1].split("]", 1)[0].split(",")]
                except ValueError:
                    pending = None
            m = host.match(line)
            if not m:
                continue
            values, pending = pending, None
            stamp = m[1][:23]+"Z"
            win, queue = w.get(stamp, {}), q.get(stamp, {})
            report = queue.get("report")
            draws = int(m[3])
            if (not values or not report or report in partial or draws < 5000
                    or len(values) != integer(win,"frames") or len(values) != integer(queue,"frames")
                    or draws != integer(win,"draws") or draws != integer(queue,"draws")):
                continue
            metrics = frame_stats(values)
            if not metrics:
                continue
            mode = modes.get(report, {})
            proof = _frame_mode(mode, len(values))
            quality = proof == "verified" and win.get("configuredFrameGeneration") == "off"
            stats.append(dict(report=report, draws=draws, preset=mode.get("preset", "unverified"),
                              source=mode.get("source"), epoch=mode.get("epoch"), size_status=proof,
                              render=mode.get("render"), output=mode.get("output"), quality=int(quality),
                              transition=mode.get("transition"), sampling=queue.get("sampling"),
                              configured_fg=win.get("configuredFrameGeneration"), **metrics))
            samples["all"].extend(values)
            if quality:
                samples["quality"].extend(values)
                if draws >= 9000:
                    samples["heavy"].extend(values)
    summary = [dict(group=k, **frame_stats(times)) for k, times in samples.items()]
    lines = ["## 有效实玩帧", "", "| 分组 | 帧数 | FPS | 1% Low | P99 ms | ≤33.333 ms 占比 | ≥50 ms/分 | ≥100 ms/分 |",
             "|---|---:|---:|---:|---:|---:|---:|---:|"]
    labels = dict(all="全部", quality="确认质量档", heavy="质量档重载")
    for r in summary:
        lines.append(f"| {labels[r['group']]} | {r['frames']} | {r['fps']:.2f} | {r['low1']:.2f} | "
                     f"{r['p99_ms']} | {r['within30']}% | {r['over50_min']} | {r['over100_min']} |")
    lines.extend(["", "每帧平均至少 5,000 次绘制，重载至少 9,000 次。按时间戳、帧数及绘制数匹配，"
                  "剔除不完整窗。1% Low 按整组最慢 1% 帧的平均时长取倒数，帧数向上取整。"
                  "确认质量档要求关闭插帧，每次呈现间隔均有一次成功的 FSR 录制，尺寸稳定在 2560×1440 → 3840×2160。"
                  "切档和不完整尺寸证据不进入质量档分组，尺寸稳定的长帧仍保留。"])
    if not modes:
        lines.append("缺少唯一的 Opt67 派发尺寸记录，无法从启动配置或上下文上限确认画质。")
    return {"framewindows67": stats, "framesummary67": summary}, lines


def collect(stem, meta, save):
    with Path(f"{stem}.log").open(encoding="utf-8-sig", errors="replace") as source:
        rows, faults, ending = events(source)
    tables, life = lifetime67.analyze(rows)
    gpu_tables, gpu = gpu67.analyze(rows)
    tables.update(gpu_tables)
    results, frame_lines = performance(stem, rows, meta)
    tables.update(results)
    tables["system67"] = windows(get_rows(stem, "csv"), ending)
    tables["pipeline67"] = pipelines(rows)
    tables["firstuse67"] = pipeline_totals(rows)
    tables["aligned67"] = coverage(rows, tables["gpuwindows67"])
    for k, group in rows.items():
        if int(k[3:5]) >= 61:
            tables[k[6:] + k[3:5]] = group
    for name, records in tables.items():
        if records:
            save(stem, name, records, meta.get("run", "unknown"))
    summary = tables["firstuse67"]
    identity = rows["Opt65 identity"]
    mode = "诊断" if meta.get("diagnose") == "1" else "轻量监控"
    lines = [f"# Opt67 专项报告 · {mode}", "", "## 运行状态", "",
             f"进程退出码 {meta.get('exit_code','缺失')}，错误日志 {faults['errors']} 条，挂起超时 {faults['timeout']} 次。",
             f"分配失败记录 0x8007000E 在关闭前 {faults['earlier_oom']} 条，退出阶段 {faults['exit_oom']} 条。"]
    if not ending:
        lines.append("未找到有效退出边界。所有前段计数均为未分段数据。")
    if meta.get("diagnose") == "1" or meta.get("experiment68") or "recovered" in Path(stem).name:
        lines.append("诊断及恢复数据不参与正式计分。")
    for r in tables["system67"]:
        label = {"before_shutdown": "退出前", "shutdown": "退出后", "unsplit": "未分段"}[r["phase"]]
        lines.extend(["", f"Windows {label}共 {r['samples']} 次采样。最低系统提交余量 {r['marginMiB']} MiB，"
                      f"最低物理可用 {r['availMiB']} MiB，进程私有提交峰值 {r['processPrivateMiB']} MiB，"
                      f"专用显存峰值 {r['gameDedicatedMiB']} MiB，共享显存峰值 {r['gameSharedMiB']} MiB。"])
    lines.extend(["", *frame_lines, "", *life, "", "## 预热和首用", ""])
    for r in identity:
        lines.append(f"清单 {r.get('state')}，记录 {r.get('entries')}，载入耗时 {r.get('load_us')} µs。")
    if summary:
        last = summary[-1]
        lines.append(f"末次记录驻留 {last.get('resident')}/{last.get('exact')}，优先项第一次请求已就绪 "
                     f"{last.get('first_ready')}，未就绪 {last.get('first_late')}，网格管线复用 {last.get('mesh_reuse')}。"
                     f"图形管线等待 {last.get('waits')} 次，累计 {last.get('wait_us')} µs，最长 {last.get('max_us')} µs。")
        count, rate = last["first_seen"], last["first_ready_pct"]
        lines.append(f"优先项首用就绪率 {rate}%（已实际首用 {count} 项）。" if count else
                     "未观测到可确认的优先项首用，就绪率未知。")
        lines.append("驻留量取最近一次周期统计，等待累计按各线程求和，不能当作整帧可节省时间。"
                     + ("已计入退出前末段。" if last["final"] else "缺少退出计数，最后一个窗口可能不完整。"))
    else:
        lines.append("无首用汇总，不能用名单长度推算节省时间。")
    resources = rows["Opt67 resources"]
    lines.extend(["", "## 切档和资源一致性", ""])
    reads = rows["Opt67 reads"]
    if len(reads) == 1:
        counts = reads[0]
        lines.append(f"退出时读取冲突 {counts.get('stale')}，窗口范围相交 {counts.get('overlap')}。")
    if len(reads) != 1 or any(reads[0].get(k) != "0" for k in ("stale", "overlap")):
        lines.append("读取范围有冲突或缺少完整性证据，本轮仅供诊断，不纳入正式对照。")
    if resources:
        last = resources[-1]
        lines.append(f"末次上下文代际 {last.get('epoch')}，上下文最大内部尺寸 {last.get('render')}。"
                     f"累计过期读 {last.get('stale')}，窗口相交 {last.get('overlap')}，重新检查 {last.get('rechecked')}，"
                     f"待处理 {last.get('pending')}，过期或超出容量的通知 {last.get('lost')}。")
        lines.append("重新检查只触发后续查找。已记录的旧读及画面正确性需另行验证。")
    else:
        lines.append("缺少资源代际记录。")
    if meta.get("diagnose") == "1":
        lines.extend(["", *gpu, "", "## 双队列时间线和主机工作", "",
                      "仅比较完整质量档窗口中两队列时间戳共同覆盖的区间。列表之间未覆盖的时段可能仍有其他工作。"
                      "各列可重叠，不能相加。未知时间扣除了已记录的提交、等待和 PSO 创建。"
                      "等待重叠只描述时序，不能证明因果。空白项表示证据不足。", "",
                      "| 报告 | GPU 窗 | 未覆盖 ms/帧 | 等待并集 | 调用内 | PSO 创建 | PSO 等待 | 未知 | 观察线程重叠 | 未结束 | 丢失 |",
                      "|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|"])
        for r in tables["aligned67"]:
            if r["gpu_eligible"]:
                lines.append("| " + " | ".join(str(r[k]) if r[k] is not None else "" for k in (
                    "report", "window", "uncovered_ms_frame", "known_union_ms_frame", "in_api_ms_frame",
                    "pso_make_ms_frame", "pso_wait_ms_frame", "unknown_ms_frame", "observer_ms_frame",
                    "open_scopes", "lost_events")) + " |")
        gpu_count = sum(r["gpu_eligible"] for r in tables["aligned67"])
        cpu_count = sum(r["eligible"] for r in tables["aligned67"])
        lines.extend(["", f"GPU 有效 {gpu_count} 窗，其中 CPU 归因完整 {cpu_count} 窗。"
                      "未结束、丢失或缺少提交记录的窗口不计算 CPU 归因。"])
        if not rows["Opt66 sampling"]:
            lines.append("缺少 Opt66 采样边界，旧采样模式的双队列数据仅保留原始记录。")
    Path(f"{stem}.opt67.md").write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"Opt67: {stem}.opt67.md")
    return tables
