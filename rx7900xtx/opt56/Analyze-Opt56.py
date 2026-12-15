"""Opt56–60 local report. No runtime log contents are executed or exported externally."""
import argparse
import csv
import re
from collections import Counter, defaultdict
from pathlib import Path

import sys

# The launcher uses isolated Python. Import only the sibling report module.
sys.path.insert(0, str(Path(__file__).resolve().parent))
import light60

ESC = re.compile(r"\x1b\[[0-9;]*m")
EVENT = re.compile(r"\bOpt(56|57|58|59|60) (policy|partial|texture|timeline|summary|context|indirect|dispatch|prepare|sampling|mirror) (.*)")
FIELDS = re.compile(r"(?:^|\s)([a-z][a-z0-9_]*)=([a-zA-Z0-9_.-]+)(?=\s|$)")
BUCKETS = ("mip", "take", "drain", "due", "linger", "other")
NAMES = ("mip 处理", "取事件", "复制与发布", "到期更新", "延迟回收", "未归类")
UNITS = {"shows": "shows", "remake": "slots", "init": "initialized", "retire": "retires",
         "same_retire": "same_retire", "due": "scanned_due", "linger": "scanned_linger",
         "trim": "trim_locks", "drain": "drain_uploads", "mip": "mip_calls"}
STAGES = ("outer", *BUCKETS, "trim", "mip_take", "mip_record", "mip_submit", "shows", "slots",
          "remake", "init", "other_init", "retire", "same_retire", "worker_wait", "detile",
          "drain_record", "drain_submit", "mirror")


def rows(stem, extension):
    path = Path(f"{stem}.{extension}.csv")
    if not path.exists():
        return []
    with path.open(encoding="utf-8-sig", newline="") as handle:
        return list(csv.DictReader(handle))


def save(stem, extension, values, run):
    if not values:
        return
    fields = dict.fromkeys(k for row in values for k in row)
    # "run" in Opt58 is the execution index within a flight.
    with Path(f"{stem}.{extension}.csv").open("w", encoding="utf-8-sig", newline="") as out:
        writer = csv.DictWriter(out, fieldnames=["run_id", *fields])
        writer.writeheader()
        for row in values:
            writer.writerow(dict(run_id=run, **row))


def read_events(path):
    out = defaultdict(list)
    with path.open(encoding="utf-8-sig", errors="replace") as f:
        for line in f:
            m = EVENT.search(ESC.sub("", line))
            if not m:
                continue
            row = dict(FIELDS.findall(m[3]))
            if row.get("report", "").isdigit():
                out[m[2]].append(row)
    return out


def num(r, key):
    return int(r.get(key) or 0)


def indexed(values, key):
    """Only unambiguous keys may participate in joins."""
    freq = Counter(x[key] for x in values)
    return {x[key]: x for x in values if freq[x[key]] == 1}


def texture_valid(t):
    required = ["calls", "lost", "outer_us", *(k + "_us" for k in BUCKETS)]
    return (all(t.get(k, "").isdigit() for k in required)
            and num(t, "lost") == 0 and num(t, "calls") > 0
            and num(t, "outer_us") == sum(num(t, k + "_us") for k in BUCKETS))


def collect(stem, ev):
    qs = indexed([q for q in rows(stem, "queues") if q["queue"] == "0"], "endUTC")
    ss = indexed(rows(stem, "stream"), "report")
    texture = indexed([a for a in ev["texture"] if a.get("kind") == "total"], "report")
    partial = {r["report"] for r in ev["partial"]}
    gpu = {r["window"]: r for r in rows(stem, "gpu") if r["queue"] == "graphics"}
    dirty = {r["report"] for r in ev["indirect"]
             if any(num(r, k) for k in ("pending", "captured", "overflow", "invalid"))}
    for r in ev["dispatch"]:
        dirty.update(r.get(k) for k in ("report", "recorded_report", "submit_report"))
    result = []
    for i, w in enumerate(rows(stem, "windows")):
        q = qs.get(w["endUTC"])
        if not q or q["frames"] != w["frames"] or q["draws"] != w["draws"]:
            continue
        report = q["report"]
        frames, draws, secs = num(w, "frames"), num(w, "draws"), float(w["estSeconds"])
        if (frames <= 0 or secs <= 0 or draws < 5000 or report in partial
                or (i == 0 and float(w["maxMs"]) >= 500)):
            continue
        req = int(ss[report]["requests"]) / secs if report in ss else None
        stream = ("unknown" if req is None else "high" if req >= 3000 else "low" if req < 1500 else "middle")
        t = texture.get(report, {})
        ok = texture_valid(t)
        g = gpu.get(q["window"], {})
        complete = (q["sampling"] == "1" and q["transition"] == "false"
                    and g.get("transition") == "false" and num(g, "clockFrames") == frames
                    and num(g, "lostIntervals") == 0 and num(g, "missedMarksAllQueues") == 0)
        clean = q["sampling"] == "0" and q["transition"] == "false" and report not in dirty
        r = dict(report=int(report), window=q["window"], frames=frames, draws=draws, fps=frames / secs,
                 seconds=secs, heavy=draws >= 9000, requests_s=req, stream_group=stream,
                 full_gpu=complete, copied_or_pending=report in dirty, no_capture=clean,
                 valid_texture=ok, lost=t.get("lost"), margin_mib=w.get("systemMarginMinMiB"),
                 prep_ms=w["prepMs"], max_ms=w["maxMs"], idle_ms=q["idle_ms"])
        if ok:
            for name in STAGES:
                field = name + "_us"
                if t.get(field, "").isdigit():
                    r[name + "_ms"] = int(t[field]) / (1000 * frames)
            for name, units in UNITS.items():
                if num(t, units) and name + "_us" in t:
                    r[name + "_us_unit"] = num(t, name + "_us") / num(t, units)
            for key in ("same_keep", "keeps", "saved_retire", "shows", "mip_bytes", "initialized", "other_init",
                        "scanned_due", "due_slots", "scanned_linger", "nulled"):
                r[key] = t.get(key)
        result.append(r)
    return result


def segments(data):
    result, previous = 0, None
    for report in sorted({r["report"] for r in data}):
        if previous is None or report != previous + 1:
            result += 1
        previous = report
    return result


def mean(data, key):
    n = sum(r["frames"] for r in data)
    return sum(r["frames"] * float(r[key]) for r in data) / n


def cpu_report(windows):
    text = ["## 提交线程的纹理工作", "",
            "仅使用五段与外层核账一致、未丢记录且无 GPU 采样或未完成参数捕获的完整窗口。按帧数加权，单位为毫秒/帧。", "",
            "| 分组 | 窗口 | 帧 | FPS | 纹理总计 | mip | 取事件 | 复制与发布 | 到期更新 | 延迟回收 | 其他 |",
            "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|"]
    good = [w for w in windows if w["valid_texture"] and w["no_capture"]]
    low = [w for w in good if w["heavy"] and w["stream_group"] == "low"]
    high = [w for w in good if w["heavy"] and w["stream_group"] == "high"]
    for name, group in [("中等负载", [w for w in good if not w["heavy"]]), ("重载低流送", low), ("重载高流送", high)]:
        if not group:
            continue
        n = sum(w["frames"] for w in group)
        values = [n / sum(w["seconds"] for w in group), *(mean(group, key+"_ms") for key in ("outer", *BUCKETS))]
        text.append(f"| {name} | {len(group)} | {n} | " + " | ".join(f"{v:.3f}" for v in values) + " |")
    text += ["", f"有效游玩窗口 {len(windows)} 个，满足上述条件 {len(good)} 个。"]
    if not low or not high:
        text.append("缺少可比的高、低流送重载窗口，暂不选择优化路径。")
        return text
    diffs = {k: mean(high, k+"_ms") - mean(low, k+"_ms") for k in BUCKETS}
    key = max(diffs, key=diffs.get)
    text += ["", f"高流送减低流送的最大分项差异为{NAMES[BUCKETS.index(key)]} {diffs[key]:+.3f} ms/帧。"
             "跨场景差异只用于筛查。下列子项属于上表各阶段，彼此可能嵌套。", ""]
    for k in STAGES[7:]:
        if all(k+"_ms" in r for r in high+low):
            hi, lo = mean(high, k+"_ms"), mean(low, k+"_ms")
            if max(hi, lo) > 0:
                text.append(f"- {k} 在低、高流送时分别为 {lo:.4f}、{hi:.4f} ms/帧。")
    if key == "other" or diffs[key] <= 0 or mean(high, "other_ms") >= diffs[key]:
        text += ["", "未归类时间或组间差异不足以支持选择候选，先查残差和样本。"]
    if all("same_retire_ms" in r for r in high):
        repeat = [w for w in high if w["same_retire_ms"] > 0]
        cost = mean(high, "same_retire_ms")
        saved = sum(num(w, "saved_retire") for w in high)
        same = sum(num(w, "same_keep") for w in high)
        keeps = sum(num(w, "keeps") for w in high)
        text += ["", f"高流送组中，保留引用操作 {keeps} 次，同一资源重复保留 {same} 次，"
                 f"跳过重复退休 {saved} 次。实际重复退休耗时 {cost:.4f} ms/帧。"]
        if saved:
            text.append("引用保留候选已触发。跳过次数不能换算为节省的时间，请与关闭候选的同路线对照。")
        elif segments(repeat) < 2:
            text.append("未见两个分开的高流送区间复现重复退休耗时。建议保留基线。")
        else:
            text.append("单独核对引用保留候选前请先查看创建成本。此指标本身不能证明帧时间收益。")
    return text


def correlate(ev):
    # Bounded tail samples are sparse. Never construct predecessors from them.
    tails = indexed([t for t in ev["texture"] if t.get("kind") == "tail" and num(t, "id")], "id")
    candidates = []
    for t in ev["timeline"]:
        if not num(t, "id") or not (0 < num(t, "outer_enter_us") <= num(t, "outer_return_us")):
            continue
        gap = num(t, "thread_gap_us")
        if num(t, "known_us") + num(t, "unknown_us") != gap:
            continue
        start = num(t, "prev_return_us")
        end = num(t, "outer_enter_us")
        gap_start = start if start and end-start == gap else end
        candidates.append((gap_start, end, num(t, "outer_return_us"), t))
    linked = []
    for a in ev["context"]:
        if a.get("offset") != "0" or a.get("anchor_seq") != a.get("present_seq"):
            continue
        until = num(a, "at_us")
        since = until - num(a, "frame_us")
        last = num(a, "last_id")
        group = []
        for gap_start, enter, leave, t in candidates:
            body = max(0, min(until, leave) - max(since, enter))
            gap_overlap = max(0, min(until, enter) - max(since, gap_start))
            # Events at a shared frame boundary belong to the earlier frame.
            sent = num(t, "sent_us")
            entered = since < enter <= until
            dispatched = enter <= sent <= leave and since < sent <= until
            if not (body or gap_overlap or entered or dispatched):
                continue
            # A later call on a worker can have a thread gap covering the
            # entire frame. Keep it for inspection, never rank it as a stall.
            scope = ("enter_send" if entered and dispatched else "send" if dispatched else
                     "enter" if entered else "body" if body else "silent")
            previous = num(t, "prev_sent_us")
            send_overlap = None
            if (dispatched and num(t, "prev_sent_id") and 0 < previous <= sent
                    and t.get("send_gap_us") and sent - previous == num(t, "send_gap_us")):
                send_overlap = sent - max(since, previous)
            ident = num(t, "id")
            by_id = ("unknown" if not last else "last" if ident == last else
                     "earlier" if ident < last else "later")
            tx = tails.get(t["id"], {})
            if tx.get("tid") != t.get("thread") or tx.get("queue") != t.get("queue"):
                tx = {}
            group.append(dict(report=a["report"], anchor_seq=a["anchor_seq"], frame_us=a["frame_us"],
                               partial=a["partial"], submit_report=t["report"], submit=t["id"],
                               thread=t["thread"], queue=t["queue"], body_overlap_us=body,
                               gap_overlap_us=gap_overlap, thread_gap_us=t["thread_gap_us"],
                               known_whole_gap_us=t["known_us"], unknown_whole_gap_us=t["unknown_us"],
                               unknown_overlap_min_us=max(0, gap_overlap - num(t,"known_us")),
                               unknown_overlap_max_us=min(gap_overlap, num(t,"unknown_us")),
                               texture_whole_call_us=tx.get("outer_us"), last_release_id=a.get("last_id"),
                               scope=scope, release_id_relation=by_id, prev_thread_id=t.get("prev_thread_id"),
                               prev_sent_id=t.get("prev_sent_id"), send_gap_overlap_us=send_overlap,
                               lock_wait_us=t.get("lock_wait_us"), hold_us=t.get("hold_us")))
        # IDs are assigned under the lock. A higher ID is weaker evidence,
        # not grounds to discard a call actually observed in this interval.
        group.sort(key=lambda r: (
            r["scope"] == "silent", r["scope"] == "body", r["release_id_relation"] == "later",
            -max(r["gap_overlap_us"], r["body_overlap_us"]),
            r["queue"] != "0", -num(r, "send_gap_overlap_us"),
            r["release_id_relation"] != "last", num(r, "submit")))
        for rank, r in enumerate(group, 1):
            r["active_rank"] = rank if r["scope"] != "silent" else None
        linked.extend(group)
    return linked


def timeline_report(ev, linked, windows):
    lines = ["## 长帧与提交时间线", ""]
    valid = {w["report"] for w in windows}
    anchors = [r for r in ev["context"] if r.get("offset") == "0"
               and num(r, "report") in valid and r.get("anchor_seq") == r.get("present_seq")]
    if not anchors:
        return lines + ["没有可用的实玩窗口最慢帧锚点。加载和未结束窗口仅保留在原始记录中。"]
    a = max(anchors, key=lambda r: num(r, "frame_us"))
    related = [r for r in linked if r["report"] == a["report"] and r["anchor_seq"] == a["anchor_seq"]]
    lines.append(f"共 {len(anchors)} 个实玩锚点。已捕获的最慢帧在报告 {a['report']}，耗时 {num(a,'frame_us')/1000:.3f} ms，"
                 f"前后帧上下文{'不完整' if num(a, 'partial') else '完整'}。")
    if len(anchors) != len(valid) or max(float(w["max_ms"]) for w in windows) > num(a, "frame_us")/1000 + .1:
        lines.append("帧时间表与锚点覆盖不完全一致。请核对缺失窗口、跨窗编号和退出状态。")
    active = [r for r in related if r["active_rank"]]
    if active:
        r = active[0]
        observed = {"enter_send": "进入并发送", "enter": "进入", "send": "发送", "body": "执行区间重叠"}
        lo, hi = r["unknown_overlap_min_us"], r["unknown_overlap_max_us"]
        unknown = f"{lo/1000:.3f}" if lo == hi else f"{lo/1000:.3f}–{hi/1000:.3f}"
        lines.append(f"帧内有 {len(active)} 条已保留的提交记录。优先核对线程 {r['thread']}、队列 {r['queue']}、"
                     f"提交 {r['submit']}（{observed[r['scope']]}）。调用本身与该帧重叠 {r['body_overlap_us']/1000:.3f} ms，"
                     f"同线程提交前间隔与该帧重叠 {r['gap_overlap_us']/1000:.3f} ms，"
                     f"其中 {unknown} ms 未被已记录的等待解释。")
        if r["send_gap_overlap_us"] is not None:
            lines.append(f"同队列前次发送为提交 {r['prev_sent_id']}，两次发送间隔与该帧重叠 "
                         f"{r['send_gap_overlap_us']/1000:.3f} ms。")
        if r["lock_wait_us"] is not None and r["hold_us"] is not None:
            lines.append(f"该调用全程锁等待 {num(r,'lock_wait_us')/1000:.3f} ms，持锁 {num(r,'hold_us')/1000:.3f} ms。")
    else:
        lines.append("没有保留下来的帧内提交，无法据此定位。")
    silent = [r for r in related if r["scope"] == "silent"]
    if silent:
        threads = "、".join(sorted({r["thread"] for r in silent}))
        lines.append(f"另有 {len(silent)} 条跨帧未提交记录（线程 {threads}），仅后续调用的前驱间隔重叠，已排除在排序外。")
    lines.append("只显示时间交叠。不同线程会并行，提交间隔不能换算为 GPU 空闲，最近释放的提交也不一定绘制该帧。")
    return lines


def main(stem):
    meta = dict(l.split("=", 1) for l in Path(f"{stem}.run.txt").read_text(encoding="utf-8-sig").splitlines() if "=" in l)
    run = meta.get("run", "legacy")
    ev = read_events(Path(f"{stem}.log"))
    for event, code in {"policy":56, "partial":56, "texture":56, "summary":57, "timeline":57, "context":57,
                        "indirect":58, "dispatch":58, "prepare":59, "mirror":59, "sampling":60}.items():
        save(stem, f"{event}{code}", ev[event], run)
    opt73 = meta.get("edition") == "73"
    opt70 = opt73 or meta.get("edition") == "70"
    opt69 = opt70 or meta.get("edition") == "69"
    opt67 = opt69 or meta.get("edition") == "67"
    opt60 = opt67 or meta.get("edition") == "60"
    if opt60:
        import report60
        plan = report60.pipelines(Path(f"{stem}.log"))
        save(stem, "priority60", plan, run)
    if opt67:
        import report67
        tables = report67.collect(stem, meta, save)
        if opt69:
            import report69
            data69 = report69.collect(stem, meta, tables, ev["sampling"], save)
            if opt70:
                import report70
                report70.collect(stem, meta, tables, data69, ev["texture"], save)
                if opt73:
                    import report73
                    report73.collect(stem, meta, tables, data69, save)
    if meta.get("diagnose") != "1":
        return
    windows = collect(stem, ev)
    if opt60 and meta.get("sample60") == "1":
        # Resolve a complete GPU window only if the runtime AND independent
        # timestamp export agree on its identity, phase data and coverage.
        complete = indexed(ev["sampling"], "report")
        for w in windows:
            sample = complete.get(str(w["report"]), {})
            w["full_gpu"] = (w["full_gpu"] and sample.get("full") == "1"
                             and sample.get("window") == w["window"]
                             and num(sample, "frames") == w["frames"])
    save(stem, "windows56", windows, run)
    linked = correlate(ev)
    save(stem, "links57", linked, run)
    # Recovered traces and legacy Opt55 captures are useful but never scored.
    version = "Opt73" if opt73 else "Opt70" if opt70 else "Opt69" if opt69 else "Opt67" if opt67 else "Opt60" if opt60 else "Opt56"
    lines = [f"# {version} 持续低帧诊断", "", "仅用于定位。正式性能以无详细采样的配对游玩为准。", ""]
    if len(ev["policy"]) != 1 or ev["policy"][0].get("diagnose") != "1":
        lines.append("缺少 Opt56 运行时策略记录。旧日志不能补算缺失的子阶段和派发参数。")
    if meta.get("exit_code") != "0" or "-recovered-" in Path(stem).name:
        lines.append("退出状态缺失或属于恢复日志。请检查采集是否完整。")
    if opt60:
        detail, summary = report60.analyze(meta, ev, windows, plan, rows(stem, "phase"), rows(stem, "gpu55"),
                                          rows(stem, "queues"), rows(stem, "gpu"))
        save(stem, "focus60", detail, run)
        lines.extend(summary)
    lines.extend(["", *cpu_report(windows), "", *timeline_report(ev, linked, windows), ""])
    groups, coverage, advice = light60.analyze(ev["dispatch"], ev["indirect"], windows,
                                                rows(stem, "phase"), rows(stem, "gpu55"))
    save(stem, "light60", groups, run)
    save(stem, "coverage60", coverage, run)
    lines.extend(["## GPU 光照", "", *advice, ""])
    if opt67:
        lines.insert(1, "\n[Opt61–67 专项诊断](%s.opt67.md)\n" % Path(stem).name)
    if opt69:
        lines.insert(1, "\n[Opt68–69 硬件与程序诊断](%s.opt69.md)\n" % Path(stem).name)
    if opt70:
        lines.insert(1, "\n[Opt70 预建、提交与队列对照](%s.opt70.md)\n" % Path(stem).name)
    if opt73:
        lines.insert(1, "\n[Opt71–73 派发、回收和独立实验](%s.opt73.md)\n" % Path(stem).name)
    Path(f"{stem}.diagnosis.md").write_text("\n".join(lines), encoding="utf-8")
    print(f"{version} diagnostics: {len(windows)} windows, {len(ev['dispatch'])} argument rows. {stem}.diagnosis.md")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--stem", type=Path, required=True)
    main(parser.parse_args().stem)
