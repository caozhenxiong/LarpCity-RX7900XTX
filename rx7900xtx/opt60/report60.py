"""Read-only interpretation of Opt59/60 telemetry. Missing counters stay blank."""
from collections import Counter, defaultdict
import re

WATCH = ("54a563afa3ceec3a55e22ddee3eb38be", "ebe59859cc0fb561d5a5e8dda69a270b",
         "55b95563e16bf63c97e9e0711dee4b87")
ANSI = re.compile(r"\x1b\[[0-9;]*m")


def pipelines(path):
    # Re-read the recorded decision, never infer residence from a hint file
    # that might since have been replaced by a more recent launch.
    result = {}

    def entry(key):
        return result.setdefault(key, dict(pso=key, opt56_stall=int(key in WATCH),
                                           resident_logged=0, first_ready="", max_logged_wait_ms=""))

    for key in WATCH:
        entry(key)
    with path.open(encoding="utf-8-sig", errors="replace") as handle:
        for line in handle:
            # tracing can style the key, '=' and the value separately.
            if "pso" not in line:
                continue
            line = ANSI.sub("", line)
            key = re.search(r"\bpso=([a-f0-9]{32})\b", line)
            if not key:
                continue
            if "Opt19 priority resident" in line:
                entry(key[1])["resident_logged"] = 1
            elif "Opt19 first" in line:
                status = re.search(r"\bready=(true|false)\b", line)
                if status:
                    entry(key[1])["first_ready"] = status[1]
            elif "waited for its pipeline in play" in line:
                wait = re.search(r"\bin play ms=(\d+)\b", line)
                if wait:
                    r = entry(key[1])
                    r["max_logged_wait_ms"] = max(int(wait[1]), r["max_logged_wait_ms"] or 0)
    return list(result.values())


def unique(rows, key):
    counts = Counter(r[key] for r in rows)
    return {r[key]: r for r in rows if counts[r[key]] == 1}


def analyze(meta, events, windows, plan, phases, programs, queues, spans):
    prepared = unique(events["prepare"], "report")
    sampling = unique(events["sampling"], "report")
    q = unique([r for r in queues if r["queue"] == "0"], "report")
    mirrors = unique([r for r in events.get("texture", []) if r.get("kind") == "total"], "report")
    phase = {(r["window"], r["name"]): r for r in phases if r["queue"] == "0"}
    gpu = {r["window"]: r for r in spans if r["queue"] == "graphics"}
    water = defaultdict(list)
    for row in programs:
        if (row["queue"] == "0" and row["status"] == "observed" and row["phase"] == "scene_water"
                and row["stage"] == "compute" and row["shader"] == "8bbcbda6008eaa37"):
            water[row["window"]].append(float(row["msPerFrame"]))
    out = []
    for w in windows:
        key, ix, n = str(w["report"]), w["window"], w["frames"]
        a, b = prepared.get(key, {}), sampling.get(key, {})
        r = dict(report=key, frames=n, fps=round(w["fps"], 3), heavy=int(w["heavy"]),
                 stream=w["stream_group"], requests_s=w["requests_s"], max_ms=w["max_ms"],
                 margin_mib=w["margin_mib"], cpu_comparable=int(w["no_capture"] and w["valid_texture"]),
                 outer_ms=w.get("outer_ms"), mirror_ms=w.get("mirror_ms"),
                 gfx_wait_ms=q.get(key, {}).get("gfx_wait_ms"), idle_ms=w["idle_ms"],
                 mirror_lookup_hits=mirrors.get(key, {}).get("mirror_lookup_hits"),
                 mip59=a.get("enabled"), slow=b.get("slow"), step=b.get("step"), reason=b.get("reason"),
                 scheduled_credit=b.get("credit"), full_gpu=int(w["full_gpu"]), window=ix)
        for field in ("candidates", "attempted", "staged", "hits", "pressure", "busy", "limited",
                      "failed", "discarded", "live", "live_bytes", "staged_bytes"):
            r[field] = a.get(field)
        for field in ("producer_us", "producer_query_us", "mip_us", "mip_query_us", "mip_race_us",
                      "other_us", "other_query_us", "other_race_us"):
            r[field.removesuffix("_us") + "_ms_per_frame"] = (
                round(int(a[field]) / (1000*n), 6) if a.get("sampled") == "1" and field in a else None)
        if w["full_gpu"]:
            for k in ("lighting", "scene_water", "g_buffer_trees", "scene_post_effects"):
                r[k + "_ms"] = phase.get((ix, k), {}).get("total_ms")
            r["gfx_span_ms"] = gpu.get(ix, {}).get("gfxSpanMs")
            r["idle_in_submit_ms"] = gpu.get(ix, {}).get("idleDuringSubmitMs")
            r["water_8bbc_ms"] = round(sum(water[ix]), 6) if water.get(ix) else None
        out.append(r)
    lines = ["## 预热和纹理提前创建", "",
             "| 前次长帧管线 | 驻留记录 | 首次请求就绪 | 实玩最大等待 ms |",
             "|---|---|---|---:|"]
    for r in plan:
        if r["opt56_stall"]:
            status = {"true":"是", "false":"否"}.get(r["first_ready"], "未记录")
            logged = "有" if r["resident_logged"] else "未记录"
            lines.append(f"| {r['pso'][:12]} | {logged} | {status} | {r['max_logged_wait_ms'] or '未记录'} |")
    lines += ["", "未出现首次请求记录时，不能证明预热避免了卡顿。"]
    for label, rows in (("prepare", prepared.values()), ("mirror", events["mirror"])):
        expected = meta["mip59" if label == "prepare" else "mirror59"]
        if {r.get("enabled") for r in rows} != {expected}:
            lines.append(f"警告，{label} 的运行时状态缺失或不符。")
    active = [r for r in out if r["mip59"] == "1"]
    if active:
        def total(k):
            return sum(int(r[k]) for r in active)
        lines += ["", f"实玩 {len(active)} 窗，尝试 {total('attempted')} 次，成功预备 {total('staged')} 次，"
                  f"提交采用 {total('hits')} 次，未采用释放 {total('discarded')} 次，"
                  f"内存保护回退 {total('pressure')} 次，容量限制 {total('limited')} 次，创建失败 {total('failed')} 次。",
                  "预备和采用可能跨窗口。下表采用无 GPU 捕获的重载窗口，耗时为 ms/帧。生产线程累计工作可能并行。", "",
                  "| 流送 | 帧 | 采用次数 | 提交端 mip 首次创建 | 其余首次创建 | 生产线程预备 |",
                  "|---|---:|---:|---:|---:|---:|"]
        for band in ("low", "high"):
            group = [r for r in active if r["stream"] == band and r["heavy"] and r["cpu_comparable"]
                     and r["mip_ms_per_frame"] is not None]
            count = sum(x["frames"] for x in group)
            if count:
                values = [sum(x[k + "_ms_per_frame"] * x["frames"] for x in group) / count
                          for k in ("mip", "other", "producer")]
                lines.append(f"| {band} | {count} | {sum(int(x['hits']) for x in group)} | " +
                             " | ".join(f"{v:.4f}" for v in values) + " |")
    lines += ["", "## 后半程和持续慢帧", ""]
    if meta.get("sample60") == "1" and not sampling:
        lines.append("缺少新采样器记录，请检查实际生效状态。")
    for row in sampling.values():
        if row.get("step") == "begin":
            lines.append(f"- #{row['report']} 窗结束后触发 {row['reason']}，下一窗开始采集。")
    slow = [r for r in out if r["heavy"] and r["slow"] == "1"]
    if sampling:
        lines += ["", f"重载慢窗 {len(slow)} 个，完整 GPU 覆盖 {sum(r['full_gpu'] for r in slow)} 个。"
                  "逐窗队列等待、主队列跨度、光照、水面、植被、后处理和水面 8bbc 程序见 focus60.csv。"
                  "空白代表缺少对应观测。触发所用的预测窗口与最终覆盖分开统计。"]
    return out, lines + [""]
