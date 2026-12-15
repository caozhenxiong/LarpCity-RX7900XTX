"""Join the bounded phase 36 counters to the same landed Opt69 intervals."""
from collections import defaultdict
from pathlib import Path
import re

from report67 import ANSI, PAIR

TARGETS = ("f8425d3c03df62a0", "7de0f9db96ddd295", "3d65925d7cd4a39a")
KEY = ("window", "queue", "phase", "pso", "shader")
BINS = ("zero", "g1", "g2_8", "g9_32", "g33_128", "g129_plus")
FIELDS = BINS + ("binds", "pso_sets", "heap_sets", "root_sets", "table_sets", "table_same",
                 "constant_sets", "constant_same", "planned73", "barriers", "uav", "sync")


def parse(lines):
    for line in lines:
        if "Opt71 dispatch " not in line:
            continue
        raw = ANSI.sub("", line).partition("Opt71 dispatch ")[2]
        fields = PAIR.findall(raw)
        data = dict(fields)
        if len(fields) != len(data):
            data["duplicate"] = True
        yield data


def check(event, program, enabled):
    if program.get("status") != "ok" or not program.get("frames"):
        return "unverified_window"
    if event.get("duplicate") or any(not re.fullmatch(r"[0-9]{1,20}", event.get(k, ""))
                                     for k in FIELDS + ("direct", "groups")):
        return "invalid"
    v = {k: int(event[k]) for k in FIELDS + ("direct", "groups")}
    if event["direct"] != program["direct"] or event["groups"] != program["direct_groups"]:
        return "wrong_program_counts"
    n = v["binds"]
    if (not n or sum(v[k] for k in BINS) != v["direct"]
            or v["groups"] < sum(v[k]*m for k, m in zip(BINS, (0, 1, 2, 9, 33, 129)))
            or (not v["g129_plus"] and v["groups"] > sum(v[k]*m for k, m in zip(BINS, (0, 1, 8, 32, 128))))
            or max(v[k] for k in ("heap_sets", "pso_sets", "root_sets", "planned73")) > n
            or v["table_sets"] + v["table_same"] != n
            or v["constant_sets"] + v["constant_same"] != n
            or v["uav"] + v["sync"] > v["barriers"]):
        return "inconsistent"
    if enabled not in ("0", "1") or v["planned73"] != int(enabled)*n:
        return "switch_mismatch"
    return "ok"


def join(events, programs, enabled):
    def key(r):
        return tuple(r.get(k, "") for k in KEY)

    counters, expected = defaultdict(list), defaultdict(list)
    for e in events:
        counters[key(e)].append(e)
    for p in programs:
        if p.get("phase") == "36" and p.get("stage") == "compute" and p.get("shader") in TARGETS:
            expected[key(p)].append(p)
    for k in sorted(counters.keys() | expected.keys()):
        cs, ps = counters[k], expected[k]
        p = ps[0] if len(ps) == 1 else {}
        c = cs[0] if len(cs) == 1 else {}
        if not cs:
            status = "missing_probe"
        elif len(ps) != 1 or len(cs) != 1:
            status = "unmatched_or_duplicate"
        else:
            status = check(c, p, enabled)
        row = dict(zip(KEY, k))
        row.update(status=status, report=p.get("report"), frames=p.get("frames"),
                   ms_frame=p.get("ms_frame"), direct=p.get("direct"), indirect=p.get("indirect"),
                   groups=p.get("direct_groups"), shape=p.get("direct_shape"))
        row.update({name: c.get(name) for name in FIELDS})
        if status == "ok":
            n = int(row["direct"])
            row.update(direct_frame=n/int(row["frames"]), groups_per_direct=int(row["groups"])/n if n else None)
        yield row


def collect(stem, meta, tables, data69, save):
    if meta.get("probe71") != "1":
        return ["", "## 阶段 36", "", "本轮未启用逐程序派发诊断。"]
    with Path(f"{stem}.log").open(encoding="utf-8-sig", errors="replace") as f:
        rows = list(join(parse(f), data69.get("programs69", []), meta.get("bindings73")))
    if rows:
        save(stem, "dispatch71", rows, meta.get("run", "unknown"))
    ok = [r for r in rows if r["status"] == "ok"]
    lines = ["", "## 阶段 36 派发与绑定", "",
             f"核对通过 {len(ok)}/{len(rows)} 条目标程序记录。缺测不补零。PSO 编号只在对应窗口和队列内有效。"]
    if not ok:
        return lines
    lines += ["", "| 报告窗 | 队列 | 程序 | PSO | 关联 ms/帧 | 直接派发/帧 | 组/次 | 1–8 组次数 | 紧凑绑定/观测 | UAV 屏障 |",
              "|---:|---:|---|---:|---:|---:|---:|---:|---:|---:|"]
    for r in sorted(ok, key=lambda r: (int(r["window"]), r["queue"], r["shader"])):
        groups = r["groups_per_direct"]
        mean = f"{groups:.2f}" if groups is not None else "缺测"
        lines.append(f"| {r['report']} | {r['queue']} | {r['shader']} | {r['pso']} | {float(r['ms_frame']):.4f} "
                     f"| {r['direct_frame']:.2f} | {mean} | {int(r['g1'])+int(r['g2_8'])} "
                     f"| {r['planned73']}/{r['binds']} | {r['uav']} |")
    lines += ["", "组数只含直接派发。绑定计数按准备次数统计，分段执行可产生多次派发。表和常量写入按当前列表缓存判断，"
              "不计切分时单独更新的组基址。屏障按计时区间内记录的游戏屏障条目计数，可能涉及后续消费者。"
              "关联耗时包含准备和依赖，无法据此推断纯着色器耗时或屏障开销。"]
    return lines
