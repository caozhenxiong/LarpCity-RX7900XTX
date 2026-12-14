"""Join GPU captures by report and window. Never extrapolate sampled XYZ to a phase."""
from collections import Counter, defaultdict
from math import isclose, isfinite

WATCH = ("a53a7977fe762268", "2dc364df5d3278b8", "71883e40620a567a")


def _int(row, name, default=-1):
    try:
        return int(row[name])
    except (KeyError, ValueError, TypeError):
        return default


def _value(row, name):
    try:
        v = float(row[name])
        return v if isfinite(v) and v >= 0 else None
    except (KeyError, ValueError, TypeError):
        return None


def _by(items, *keys):
    out = defaultdict(list)
    for row in items:
        out[tuple(row.get(k) for k in keys)].append(row)
    return out


def _one(items):
    return items[0] if len(items) == 1 else {}


def _size_status(r, control, sizes):
    """Never accept a context ceiling, a last-dispatch snapshot or a pooled count."""
    if not sizes or sizes.get("source") != "fsr_record":
        return "missing_size_record"
    if (_int(sizes, "epoch") < 1 or any(r.get(k) != sizes.get(k)
            for k in ("report", "epoch", "preset", "target", "render", "output"))):
        return "size_mismatch"
    n = _int(control, "frames")
    if (n <= 0 or any(_int(sizes, k) != n for k in ("frames", "presents", "success", "covered"))
            or any(_int(sizes, k) != 0 for k in
                   ("failed", "skipped", "missing", "duplicate", "mixed", "switched", "transition"))):
        return "incomplete_sizes"
    return "complete"


def _capture(r, control, distinct, sizes):
    if not distinct:
        return "ambiguous_window"
    if r.get("preset") != "quality" or r.get("target") != "1":
        return "non_target"
    if (r.get("render"), r.get("output")) != ("2560x1440", "3840x2160"):
        return "size_mismatch"
    if r.get("aligned") != "1":
        return "transition"
    if r.get("step") not in ("read", "finish") or not 1 <= _int(r, "window") <= 8:
        return "not_captured"
    if not control:
        return "missing_schedule"
    if control.get("window") != r.get("window") or control.get("step") != r.get("step"):
        return "boundary"
    if control.get("full") != "1" or r.get("full") != "1" or _int(control, "frames") <= 0:
        return "partial"
    return _size_status(r, control, sizes)


def _phase_table(rows, captures, programs):
    out = []
    seen = _by(rows, "window", "queue", "phase")
    for key, records in seen.items():
        window, queue, phase = key
        r = records[0]
        sample = captures.get(window, {})
        status = sample.get("capture", "unmatched")
        totals = [_value(r, k) for k in ("total_ms", "compute_ms", "graphics_ms", "listed_ms", "other_ms")]
        total, compute, graphics, listed, other = totals
        leaders = programs.get(key, [])
        if len(records) != 1 or queue not in ("0", "1") or not r.get("name"):
            status = "ambiguous_phase"
        elif None in totals or not isclose(total, listed + other, abs_tol=2e-7):
            status = "invalid_total"
        valid = (len(leaders) == min(12, _int(r, "keys"))
                 and len(_by(leaders, "stage", "shader")) == len(leaders)
                 and all(p.get("name") == r.get("name") and _value(p, "ms_frame") is not None
                         for p in leaders)
                 and listed is not None
                 and isclose(listed, sum(_value(p, "ms_frame") for p in leaders), abs_tol=2e-7))
        # Full phase totals remain usable if some program details are missing.
        top = max(leaders, key=lambda p: _value(p, "ms_frame"), default={}) if valid else {}
        out.append(dict(report=sample.get("report"), window=window, queue=queue, phase=phase,
                        name=r.get("name"), preset=sample.get("preset"), status=status,
                        heavy=sample.get("heavy"), band=sample.get("band"),
                        frames=sample.get("frames"), total_ms=total, compute_ms=compute,
                        graphics_ms=graphics, listed_ms=listed, other_ms=other,
                        ranking_valid=int(valid), overflow=r.get("overflow"), top_stage=top.get("stage"),
                        top_shader=top.get("shader"), top_ms=top.get("ms_frame")))
    return out


def _pair_status(capture, control, light, bins, indirect):
    if capture != "complete":
        return capture
    if control.get("readback") == "0":
        return "no_readback"
    if control.get("readback") != "1":
        return "missing_readback_flag"
    if light.get("status") != "complete" or light.get("name") != "lighting":
        return "missing_lighting"
    if any(_int(r, "overflow", 0) for r in indirect):
        return "overflow"
    if not bins:
        return "missing_pairs"
    if len(_by(bins, "shader", "nonempty")) != len(bins):
        return "duplicate_pairs"
    count = Counter()
    for r in bins:
        shader = r.get("shader")
        us, ns = _value(r, "gpu_us"), _value(r, "ns_group")
        groups, n = _int(r, "groups"), _int(r, "samples")
        if (shader not in WATCH or r.get("queue") != "0" or r.get("phase") != "1"
                or not 1 <= _int(r, "nonempty") <= (1 if shader == WATCH[0] else 4)
                or groups <= 0 or n <= 0 or not us or not ns
                or not isclose(ns, 1000 * us / groups, abs_tol=6e-6, rel_tol=1e-7)):
            return "invalid_pairs"
        count[shader] += n
    if any(count[shader] != _int(control, f"pairs{i}") for i, shader in enumerate(WATCH)):
        return "cross_window_or_lost"
    if control.get("paired") != "1" or min(count[shader] for shader in WATCH) < 3:
        return "few_pairs"
    return "paired"


def analyze(rows):
    schedules = _by(rows.get("Opt60 sampling", []), "report")
    samples = rows.get("Opt66 sampling", [])
    sizes = _by(rows.get("Opt67 sizes", []), "report")
    identities = _by(samples, "report")
    by_window = _by(samples, "window")
    pairs = _by(rows.get("Opt64 pairs", []), "report")
    indirect = _by(rows.get("Opt58 indirect", []), "report")
    captures = {}
    for r in samples:
        report, ix = r.get("report"), r.get("window")
        if _int(r, "window") <= 0:
            continue
        control = _one(schedules.get((report,), []))
        distinct = len(by_window[ix,]) == len(identities[report,]) == 1 and _int(r, "report") > 0
        state = _capture(r, control, distinct, _one(sizes.get((report,), [])))
        counts = indirect.get((report,), [])
        captures[ix] = dict(report=report, window=ix, preset=r.get("preset"), render=r.get("render"),
                            output=r.get("output"), epoch=r.get("epoch"), frames=control.get("frames"),
                            heavy=r.get("heavy"), band=r.get("band"), capture=state,
                            readback=control.get("readback"), credit=r.get("credit"),
                            replay=sum(_int(x, "replay", 0) for x in counts) if counts else None,
                            pending=sum(_int(x, "pending", 0) for x in counts) if counts else None)
    phases = _phase_table(rows.get("Opt64 phase", []), captures,
                          _by(rows.get("Opt64 program", []), "window", "queue", "phase"))
    lighting = _by(phases, "window", "queue", "phase")
    costs = []
    for ix, cap in captures.items():
        report = cap["report"]
        light = _one(lighting.get((ix, "0", "1"), []))
        bins = pairs.get((report,), [])
        state = _pair_status(cap["capture"], _one(schedules.get((report,), [])), light,
                             bins, indirect.get((report,), []))
        cap["pair_status"] = state
        ready_shaders = {b.get("shader") for b in bins if state == "paired" and _int(b, "samples") >= 3}
        cap["ready_shaders"] = len(ready_shaders)
        cap["comparable"] = int(ready_shaders == set(WATCH))
        # The Rust sampler aggregates only single-execution records whose recording,
        # submission and landing report agree. Never share a denominator across bins.
        for b in bins:
            n, groups, us = _int(b, "samples"), _int(b, "groups"), _value(b, "gpu_us")
            ready = state == "paired" and n >= 3
            costs.append(dict(**cap, queue=b.get("queue"), phase=b.get("phase"), shader=b.get("shader"),
                              nonempty=b.get("nonempty"), samples=n, groups=groups, gpu_us=us,
                              ready=int(ready), groups_call=round(groups / n, 6) if ready else None,
                              ns_group=round(1000 * us / groups, 8) if ready else None))

    full = [r for r in captures.values() if r["capture"] == "complete"]
    seen = {r["report"] for r in captures.values()}
    orphans = sum(len(v) for (report,), v in pairs.items() if report not in seen)
    lines = ["## GPU 派发尺寸与同窗配对", "",
             "尺寸来自每次呈现间隔内成功录制的 FSR 调用。每个间隔须恰好一次，整窗尺寸和代际一致。"
             "该观测不证明 GPU 已执行或画面已显示。", "",
             f"采集 {len(captures)} 个窗口，完整 4K 质量档 {len(full)} 个，"
             f"无对应采集窗的工作组记录 {orphans} 条。"]
    if not samples:
        lines.append("未启用或缺少 Opt66 详细采样，无法给出分阶段单位成本。")
    lines += ["", "| 质量档重载 | 观察窗 | 完整 GPU 窗 | 三程序配对窗 | 三程序分层均足量 | 缺口或结果 |",
              "|---|---:|---:|---:|---:|---|"]
    bands = []
    for band, label in (("low", "低流送"), ("high", "高流送")):
        observed = [w for w in samples if w.get("band") == band and w.get("heavy") == "1"
                    and w.get("target") == "1" and w.get("aligned") == "1" and w.get("preset") == "quality"
                    and (w.get("render"), w.get("output")) == ("2560x1440", "3840x2160")
                    and len(identities[w.get("report"),]) == 1
                    and _size_status(w, _one(schedules.get((w.get("report"),), [])),
                                     _one(sizes.get((w.get("report"),), []))) == "complete"]
        matched = [w for w in captures.values() if w["band"] == band and w["heavy"] == "1"]
        complete = [w for w in matched if w["capture"] == "complete"]
        good = [w for w in complete if w["pair_status"] == "paired"]
        comparable = [w for w in good if w["comparable"]]
        rejected = Counter(w["pair_status"] for w in matched if w["pair_status"] != "paired")
        if len(good) > len(comparable):
            rejected["thin_strata"] = len(good) - len(comparable)
        if not observed and not matched:
            reason = "no_observation"
        elif not matched:
            reason = "exhausted" if any(w.get("reason") == "exhausted" for w in observed) else "not_captured"
        else:
            reason = ", ".join(f"{k}×{count}" for k, count in sorted(rejected.items())) or "paired"
        bands.append(dict(band=band, observed=len(observed), captured=len(matched), full=len(complete),
                          paired=len(good), comparable=len(comparable), reason=reason))
        lines.append(f"| {label} | {len(observed)} | {len(complete)} | {len(good)} | {len(comparable)} | {reason} |")
    lines += ["", "阶段时间按各窗口帧数加权，单位为 ms/帧。程序排名只列前 12 项，其余工作保留在阶段总时间内。"]
    leaders = _by([p for p in phases if p["status"] == "complete"], "queue", "name", "heavy", "band")
    if leaders:
        lines += ["", "| 队列 | 阶段 | 重载 | 流送 | 窗口数 | 总耗时 | 计算 | 绘制 |", "|---|---|---|---|---:|---:|---:|---:|"]
        for (queue, name, heavy, stream), group in sorted(leaders.items(), key=lambda x: str(x[0])):
            n = sum(_int(p, "frames") for p in group)
            avg = [sum(_int(p, "frames") * p[k] for p in group) / n
                   for k in ("total_ms", "compute_ms", "graphics_ms")]
            lines.append(f"| {queue} | {name} | {heavy} | {stream} | {len(group)} | {avg[0]:.3f} | {avg[1]:.3f} | {avg[2]:.3f} |")
    else:
        lines.append("无完整阶段数据，空缺不计为零。")
    lines += ["", "每组成本仅使用同次执行的时间和工作组数。按程序与非空段数拆分后，"
              "同窗至少三次有效样本才给出数值。缺少完整配对窗时仅报告缺口。"]
    # Cross-band comparisons require the same shader and nonempty-part count.
    # A fully paired window may have no strata with three observations.
    groups = _by([c for c in costs if c["ready"] and c["heavy"] == "1"
                  and c["band"] in ("low", "high")], "shader", "nonempty")
    comparisons = []
    for (shader, parts), group in sorted(groups.items()):
        row = dict(shader=shader, nonempty=parts)
        for band in ("low", "high"):
            part = [c for c in group if c["band"] == band]
            work = sum(c["groups"] for c in part)
            us = sum(c["gpu_us"] for c in part)
            row[band + "_windows"] = len(part)
            row[band + "_ns_group"] = round(us * 1000 / work, 8) if work else None
        row["matched"] = int(bool(row["low_windows"] and row["high_windows"]))
        comparisons.append(row)
    coverage = len({item["shader"] for item in comparisons if item["matched"]})
    lines += ["", f"重载低流送和高流送均有同一非空段数样本的程序共 {coverage}/3。"
              "配对窗按程序合计，分层足量要求三个程序各有至少一组非空段数相同且至少三次的样本。"]
    return {"gpuwindows67": list(captures.values()), "cost67": costs, "phases67": phases,
            "bands67": bands, "strata67": comparisons}, lines
