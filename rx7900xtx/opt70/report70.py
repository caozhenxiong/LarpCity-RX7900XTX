"""Opt70 diagnostics. Preserve raw counts, execution identity and clock domains."""
from collections import Counter, defaultdict
import math
from pathlib import Path
import re

from hints70 import union, wait70
from report67 import ANSI, PAIR, integer as num
from report69 import index, group, WATER, finite

EVENT = re.compile(r"\b(Opt70 (?:pso|water|dispatch|clocks)|Opt40 queues) (.*)")
COMMIT = re.compile("os error 1455|0x800705af|host refused to commit pages", re.I)


def parse(lines):
    rows = defaultdict(list)
    for line in lines:
        if COMMIT.search(line):
            rows["commit"].append(1)
        if match := EVENT.search(ANSI.sub("", line)):
            data = dict(PAIR.findall(match[2]))
            tag = match[1].split()[1]
            if tag == "pso" and match[2].startswith("truncated "):
                rows["lost"].append(data)
            elif tag != "pso" or data.get("event"):
                rows[tag].append(data)
    return rows


def stalls(events):
    spans = defaultdict(list)
    for event in events:
        if event.get("event") == "wait" and (item := wait70(event)):
            frame, key, begin, end = item
            spans[frame].append((begin, end, key))
    for frame, group_rows in sorted(spans.items()):
        wall = union((a, b) for a, b, _ in group_rows)
        single = max(b-a for a, b, _ in group_rows)
        yield dict(frame=frame, waits=len(group_rows), wall_us=wall, longest_us=single,
                   series=int(single < 250000 <= wall), keys=" ".join(sorted({k for _,_,k in group_rows})))


def pipeline(events):
    by_key = group(events, "key")
    for (key,), seq in by_key.items():
        if not key:
            continue
        def of(tag):
            return [x for x in seq if x.get("event") == tag]
        scheduled = of("scheduled")
        made = of("make")
        first = of("first")
        single = first[0] if len(first) == 1 else {}
        made_before = any(m.get("ready") == "1" and
                          0 < num(m, "end_us") <= num(single, "begin_us") for m in made)
        yield dict(key=key, rank=scheduled[0].get("rank") if scheduled else None,
                   scheduled=len(scheduled), retries=len(of("retry")), makes=len(made),
                   cached_calls=sum(m.get("blob") == "1" for m in made),
                   driver_us=sum(num(m, "driver_us") for m in made),
                   first_frame=single.get("frame"), first_ready=single.get("ready"),
                   hint_first=int(single.get("kind") == "1"),
                   ready_after_prebuild=int(made_before and single.get("ready") == "1"),
                   waits=len(of("wait")), worst_us=max((num(m, "elapsed_us") for m in of("wait")), default=0))


def clocks(raw, captures, routes):
    clocks_by_window = index(raw["clocks"], "window")
    queues = group(raw["queues"], "report", "queue")
    for c in raw["clocks"]:
        window = c.get("window")
        cap = captures.get(window, {})
        report = cap.get("report")
        route = routes.get(report, {})
        n = num(c, "frames")
        valid = (window in clocks_by_window and c.get("valid") == "1" and cap.get("capture") == "complete"
                 and route.get("verified68") and n > 0 and n == num(cap, "frames") == num(route, "frames")
                 and num(c, "common_ns") > 0 and min(num(c,k,-1) for k in
                 ("overlap_ns","minus_ns","plus_ns","gap_ns","shift_ns")) >= 0)
        entry = dict(c, report=report, verified=int(bool(valid)), band=route.get("band"), heavy=route.get("heavy"))
        if valid:
            for name in ("overlap", "minus", "plus"):
                entry[name+"_ms_frame"] = num(c, name+"_ns") / n / 1e6
            entry["zero_at_all_offsets"] = int(all(num(c,k) == 0 for k in ("overlap_ns","minus_ns","plus_ns")))
        for queue in ("0","1"):
            found = queues[report, queue]
            if len(found) == 1 and num(found[0], "frames") == n:
                entry.update({"q"+queue+"_"+k:v for k,v in found[0].items() if k.startswith("wait_")})
        yield entry


def water(raw, prior, captures, routes):
    # Reconstruct each timing sum independently. Timing controls have no XYZ.
    # Snapshot controls include valid zero work. Neither is a per-group cost.
    rows = [dict(x, mode="snapshot") for x in prior["dispatch69"]]
    rows += [dict(x, mode="timing") for x in raw["dispatch"]]
    ids = Counter(x.get("sample") for x in rows)
    groups = group(rows, "report", "shader", "mode")
    indirect = group(prior["indirect69"], "report", "shader")
    arms = group(raw["water"], "report", "shader", "mode")
    for cap in captures.values():
        report = cap["report"]
        for shader in WATER:
            record = dict(report=report, window=cap["window"], shader=shader)
            counts = indirect[report, shader]
            ok = (cap.get("capture") == "complete" and cap.get("readback") == "1"
                  and routes.get(report, {}).get("verified68") and len(counts) == 1
                  and counts[0].get("overflow") == "0")
            for mode in ("snapshot", "timing"):
                key = report, shader, mode
                valid = []
                for r in groups[key]:
                    if not (r.get("submit_report") == r.get("recorded_report") == report and
                            all(r.get(k) == v for k,v in dict(queue="0",phase="11",ordinal="1",executions="1",
                                stride="12",host="1",max="1",split="0",fallback="0",counted="0").items())
                            and min(num(r,k) for k in ("ticks","hz","fence","sample")) > 0):
                        continue
                    if mode == "timing":
                        if r.get("status") != "timing" or "groups" in r:
                            continue
                    else:
                        dims = [num(r,k,-1) for k in ("x0","y0","z0")]
                        if min(dims) < 0:
                            continue
                        xyz = math.prod(dims)
                        if xyz < 0 or xyz != num(r,"groups",-1) or (r.get("status"),r.get("nonempty")) != (
                                ("paired","1") if xyz else ("zero","0")):
                            continue
                    ok = ok and ids[r["sample"]] == 1
                    valid.append(1e6*num(r,"ticks")/num(r,"hz"))
                a = arms[key][0] if len(arms[key]) == 1 else {}
                ok = (ok and bool(valid) and a.get("queue") == "0" and a.get("phase") == "11"
                      and num(a,"samples") == len(valid) and num(a,"rejected",-1) == len(groups[key])-len(valid)
                      and math.isclose(finite(a,"gpu_us") or -1,sum(valid),abs_tol=1e-7))
                record[mode+"_n"] = len(valid)
                record[mode+"_mean_us"] = sum(valid)/len(valid) if valid else None
            record["verified"] = int(bool(ok))
            if ok:
                record["difference_us"] = record["snapshot_mean_us"] - record["timing_mean_us"]
            yield record


def textures(rows, routes):
    for report, tx in index([r for r in rows if r.get("kind") == "total"], "report").items():
        route = routes.get(report, {})
        n = num(route,"frames")
        if "tx70_calls" not in tx or not n:
            continue
        row = dict(report=report, frames=n, band=route["band"], heavy=route["heavy"],
                   verified=int(bool(route["verified68"] and tx.get("lost") == "0")),
                   active=int(num(tx,"tx70_calls") > 0), calls=tx.get("calls"))
        row.update({k:v for k,v in tx.items() if k.startswith("tx70_")})
        for stage in ("outer","mip_record","mirror"):
            row[stage+"_ms_frame"] = num(tx,stage+"_us")/n/1000
        yield row


def collect(stem, meta, tables, prior, texture, save):
    with Path(f"{stem}.log").open(encoding="utf-8-sig", errors="replace") as f:
        ev = parse(f)
    captures = index(tables.get("gpuwindows67",[]), "window")
    routes = index(prior["route68"], "report")
    events = ev["pso"]
    frames = list(stalls(events))
    keys = list(pipeline(events))
    clocks70 = list(clocks(ev,captures,routes))
    pairs = list(water(ev,prior,captures,routes)) if meta.get("probe70") == "1" else []
    tx = list(textures(texture,routes))
    rgp = prior["capture68"][0]
    path = Path(f"{stem}.rgp.trigger.txt")
    external = []
    if path.is_file():
        for line in path.read_text(encoding="utf-8-sig",errors="replace").splitlines():
            if m := re.search(r"^(\S+) Opt68 (\w+) (.*)",line):
                external.append(dict(utc=m[1], action=m[2], **dict(PAIR.findall(m[3]))))
    for name, data in dict(events70=events, pso70=keys, stalls70=frames, clocks70=clocks70, texture70=tx,
                           water70=pairs, dispatch70=ev["dispatch"], arms70=ev["water"], amd70=external).items():
        save(stem,name,data,meta.get("run","unknown"))
    lines = ["# Opt70 · RX 7900 XTX", "", " ".join(f"{k}={meta.get(k,'?')}" for k in
             ("pso70","texture70","probe70","amd70","baseline70","hints_sha256")), "",
             f"AMD 抓取状态为 {rgp['status']}，检测到 {len(ev['commit'])} 条系统提交失败记录。文件生成后仍需单独验证内容。",
             "诊断场次只用于定位，正式成绩使用冻结历史的 Play 对照。", "", "## 管线首次使用", ""]
    if ev["lost"]:
        lines.append("事件已截断，以下统计仅覆盖保留下来的样本。")
    first = [x for x in keys if x["hint_first"]]
    if events:
        scheduled = sum(bool(x["scheduled"]) for x in keys)
        lines.append(f"实际优先排队 {scheduled} 个键。")
        lines += [f"优先项首用就绪 "
                  f"{sum(x['first_ready']=='1' for x in first)}/{len(first)}。未首用的键不参与分母。"
                  if first else "没有记录到优先项的首用。",
                  f"等待区间合并后有 {sum(x['wall_us']>=250000 for x in frames)} 帧达到 250 ms，其中 "
                  f"{sum(x['series'] for x in frames)} 帧由多段短等待构成。创建耗时与等待不可相加。"]
        for r in sorted(frames,key=lambda x:-x["wall_us"])[:5]:
            lines.append(f"- 第 {r['frame']} 帧等待并集 {r['wall_us']/1000:.3f} ms，涉及 {r['waits']} 条等待。")
    else:
        lines.append("缺少 Opt70 管线事件。请核对对应开关和原始日志。")
    lines += ["", "## 纹理提交与双队列", ""]
    for band in ("low","middle","high"):
        part = [r for r in tx if r["verified"] and r["active"] and r["heavy"] and r["band"]==band]
        n = sum(r["frames"] for r in part)
        if n:
            def avg(k):
                return sum(r[k+"_ms_frame"]*r["frames"] for r in part)/n
            lines.append(f"- {band} 重载共 {n} 帧，纹理提交 {avg('outer'):.3f} ms/帧，"
                         f"其中 mip 录制 {avg('mip_record'):.3f} ms，视图发布 {avg('mirror'):.3f} ms。")
    if not any(r["verified"] and r["active"] and r["heavy"] for r in tx):
        lines.append("没有可用的重载纹理细分记录。")
    valid = [r for r in clocks70 if r["verified"]]
    if valid:
        frames = sum(num(r,"frames") for r in valid)
        overlap = sum(num(r,"overlap_ns") for r in valid)/frames/1e6
        lines.append(f"两队列时间轴共同覆盖的有效窗口内，按帧加权的重叠为 {overlap:.4f} ms/帧。")
    lines += ["",f"时钟有效窗口 {len(valid)}/{len(clocks70)}，其中 {sum(r['zero_at_all_offsets'] for r in valid)} 个在三种时钟偏移下重叠均为零。",
              f"同窗水面采样两组均有效的记录有 {sum(r['verified'] for r in pairs)}/{len(pairs)}。"
              "仅计时组没有工作组数，差值包含场景变化，不能直接归为参数复制成本。", "",
              "缺测项保留未知。等待次数不能换算成等待时长。重载窗口中仍可能含管线长等待。"]
    Path(f"{stem}.opt70.md").write_text("\n".join(lines)+"\n",encoding="utf-8")
    print(f"Opt70: {stem}.opt70.md")
