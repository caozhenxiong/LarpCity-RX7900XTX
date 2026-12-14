"""Join Opt61/63 telemetry without treating missing values as zero or merging shutdown into play."""
from collections import defaultdict


MIB = 1 << 20
MEMORY = ("active live live_bytes retired started finished reaper_bytes private_bytes ram_available "
          "vram_used vram_budget system_used system_limit elapsed_us canceled drained "
          "target_valid target after_target callback_done deadline cleanup_us "
          "ram_valid private_valid system_valid vram_valid").split()
PREP = ("candidates ready busy pressure limited attempted failed staged hits discarded "
        "mip_init mip_failed mip_us producer_us").split()
PRESSURE = "commit_low commit_missing vram_low vram_missing ram_low growth refreshing stale ram_missing".split()
DETAIL = PRESSURE + "reuse oversize count_cap bytes_cap late closed abandoned timed".split()
TIMES = "create_us queue_us adopt_us adopt_max_us".split()


def number(value):
    try:
        n = int(value)
        return n if n >= 0 else None
    except (TypeError, ValueError):
        return None


def scaled(value, divisor):
    return round(value / divisor, 4) if value is not None and divisor else None


def field(row, key):
    return number(row.get(key))


def join_row(report, phase, memory, prep, detail):
    entry = dict(report=report, phase=phase, reason=memory.get("reason"),
                 opt59=field(prep, "enabled"), opt63=field(detail, "enabled"))
    for row, names in ((memory, MEMORY), (prep, PREP), (detail, DETAIL)):
        entry.update((name, field(row, name)) for name in names)
    # Older traces used zero on failed queries. Only an explicit valid bit
    # distinguishes real zero available RAM from a failed probe.
    for valid, keys in (("ram_valid", ("ram_available",)), ("private_valid", ("private_bytes",)),
                        ("system_valid", ("system_used", "system_limit")),
                        ("vram_valid", ("vram_used", "vram_budget"))):
        if entry[valid] == 0 or (entry[valid] is None and not entry[keys[-1]]):
            for key in keys:
                entry[key] = None
    if entry["target_valid"] != 1:
        entry["target"] = entry["after_target"] = entry["cleanup_us"] = None
    target, done = entry["target"], entry["finished"]
    entry["target_met"] = int(done >= target) if target is not None and done is not None else None
    for name in TIMES:
        entry[name] = field(detail, name) if entry["timed"] == 1 else None
    used, limit = entry["system_used"], entry["system_limit"]
    margin = limit - used if limit and used is not None else None
    entry["margin_mib"] = scaled(margin, MIB)
    for key in ("private_bytes", "ram_available", "vram_used", "live_bytes", "reaper_bytes"):
        value = entry[key]
        entry[key + "_mib"] = scaled(value, MIB)
    issued, done = entry["started"], entry["finished"]
    entry["in_flight"] = issued - done if issued is not None and done is not None and issued >= done else None
    hits, on_demand = entry["hits"], entry["mip_init"]
    entry["adoption_pct"] = None
    # Opt59 counts onsite creation only while texture timing is active.
    if field(prep, "sampled") == 1 and hits is not None and on_demand is not None:
        entry["adoption_pct"] = scaled(100 * hits, hits + on_demand)
    return entry


def total(entries, name):
    if not entries or any(e[name] is None for e in entries):
        return None
    return sum(e[name] for e in entries)


def show(value):
    return "缺测" if value is None else str(value)


def analyze(rows):
    memory = rows.get("Opt61 lifecycle", [])
    streams = (memory, rows.get("Opt59 prepare", []), rows.get("Opt63 prepare", []))
    indexed = defaultdict(lambda: [[], [], []])
    for slot, source in enumerate(streams):
        for event in source:
            key = field(event, "report")
            if key:
                indexed[key][slot].append(event)
    partial = {field(r, "report") for r in rows.get("Opt56 partial", [])}
    result, duplicate = [], 0
    for key in sorted(indexed):
        groups = indexed[key]
        if any(len(g) > 1 for g in groups):
            duplicate += 1
            continue
        mem, prep, detail = (g[0] if g else {} for g in groups)
        phase = "closing" if key in partial else mem.get("phase", "unknown")
        result.append(join_row(key, phase, mem, prep, detail))
    shutdown = [join_row(0, m["phase"], m, {}, {}) for m in memory
                if m.get("phase") in ("begin", "observed", "drained", "timeout", "finish")
                and field(m, "report") == 0]
    # Keep lifecycle order here. These events intentionally share report zero.
    result.extend(shutdown)
    lines = ["## Opt61 内存与退出 · Opt63 纹理预备", ""]
    if not result:
        return {"memory67": []}, lines + ["无内存或预备记录，无法判断退出状态和回退原因。", ""]
    if duplicate:
        lines.append(f"{duplicate} 个窗口的记录重复，已排除以避免错误配对。")
    known = [r for r in result if r["phase"] == "window"]
    observed = [r for r in known if r["margin_mib"] is not None]
    lines.append("以下按报告编号对齐，常规窗口包含加载期，关闭期另列。内存为窗口采样点，"
                 "不等同于窗内最低值。退休数仅含已入队对象，显存数取最近一次预算快照。")
    if observed:
        low = sorted(observed, key=lambda r: r["margin_mib"])[:5]
        lines += ["", "| 窗口 | 系统提交余量 MiB | 进程私有提交 MiB | 可用 RAM MiB | 显存 MiB | "
                  "在途提交 | 退休队列 | 预备中 | 采用 | 现场创建 | 提交余量不足回退 |",
                  "|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|"]
        for r in low:
            cols = ("report", "margin_mib", "private_bytes_mib", "ram_available_mib", "vram_used_mib",
                    "in_flight", "retired", "active", "hits", "mip_init", "commit_low")
            lines.append("| " + " | ".join(show(r[k]) for k in cols) + " |")
    else:
        lines.append("缺少有效的 Opt61 常规窗口内存快照。")
    lines.append("")
    paired = [r for r in result if r["phase"] in ("window", "unknown")
              and r["opt59"] == 1 and r["opt63"] == 1]
    if paired:
        labels = ("系统提交不足", "系统预算缺测", "显存余量不足", "显存预算缺测", "物理内存不足",
                  "堆增长受限", "刷新冲突", "探测过期", "物理内存缺测")
        values = [f"{label} {show(total(paired, key))}" for key, label in zip(PRESSURE, labels)]
        lines.append(f"共 {len(paired)} 个预备记录配对窗口。按拒绝时首个命中的条件统计，"
                     + "、".join(values) + "。")
        labels = {"reuse": "刷新期间仍在有效期的判定复用", "oversize": "单项大小限制", "count_cap": "在途个数限制",
                  "bytes_cap": "在途字节限制", "failed": "创建失败", "late": "首次请求已抢先创建",
                  "abandoned": "未发布释放", "hits": "实际采用"}
        lines.append("、".join(f"{text} {show(total(paired, key))}" for key, text in labels.items()) + "。")
        timed = [r for r in paired if r["timed"] == 1]
        if timed:
            values = [show(scaled(total(timed, name), 1000)) for name in TIMES[:3]]
            lines.append(f"{len(timed)} 个计时窗累计创建 {values[0]} ms，创建完成至准备入队 {values[1]} ms，"
                         f"入队前至提交采用 {values[2]} ms。资源可跨窗，各线程可并行，"
                         "累计时间无法直接折算为帧时间收益。")
    else:
        lines.append("未观测到同时启用 Opt59 与 Opt63 的完整配对。")
    finish = [r for r in shutdown if r["phase"] == "finish"]
    if len(finish) == 1:
        end = finish[0]
        confirmed = (end["drained"] == end["callback_done"] == end["target_met"] == 1
                     and end["active"] == end["live"] == end["live_bytes"] == 0
                     and end["reason"] == "target_met")
        state = "可选预备已清空，固定目标提交已完成" if confirmed else "尚未确认排空"
        lines += ["", f"结束快照{state}，关闭经过 {show(scaled(end['elapsed_us'], 1000))} ms，"
                  f"取消未发布资源 {show(end['canceled'])} 项，活动生产者 {show(end['active'])} 个，"
                  f"剩余预备 {show(end['live'])} 项，系统提交余量 {show(end['margin_mib'])} MiB。"]
        reasons = {
            "callback_deadline": "挂起回调未在截止前完成",
            "observation_pending": "回调已结束，尚未建立观察目标",
            "cleanup_deadline": "挂起回调已完成，清理期间到达截止时间",
            "cleanup_pending": "尚在清理",
            "budget_skip": "临近截止，跳过可选清理",
            "publishers_busy": "清理时仍有预备任务",
            "ops_busy": "未取得上传队列锁",
            "private_live": "仍有私有资源在途",
            "target_pending": "固定目标提交尚未完成",
            "target_met": "已观察到目标完成" if confirmed else "结束记录不完整或矛盾",
        }
        reason = reasons.get(end["reason"], "缺少原因或使用旧版日志")
        lines.append(f"{reason}。回调完成标记 {show(end['callback_done'])}，截止线程接管标记 "
                     f"{show(end['deadline'])}，清理观察耗时 {show(scaled(end['cleanup_us'], 1000))} ms。")
        lines.append(f"回调结束时固定提交号 {show(end['target'])}，结束快照已完成至 {show(end['finished'])}，"
                     f"目标之后启动 {show(end['after_target'])} 次提交。仍有 {show(end['retired'])} 项已入退休队列，"
                     f"异步释放积压 {show(end['reaper_bytes_mib'])} MiB。固定目标完成不保证后续提交和回收全部结束。")
    else:
        lines += ["", "缺少唯一的退出快照，无法确认排空状态。"]
    if any(r["phase"] == "timeout" for r in shutdown):
        lines.append("预备排空等待超时。保留原有 GPU 完成条件，需结合挂起与分配失败日志复核。")
    return {"memory67": result}, lines + [""]
