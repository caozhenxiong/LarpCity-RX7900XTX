"""Opt60. Diagnose indirect lighting cost using matched, same-execution samples only."""
from collections import Counter, defaultdict
from math import isclose, isfinite

WATCH = ("a53a7977fe762268", "2dc364df5d3278b8", "71883e40620a567a")
MIN_SAMPLES, MIN_WINDOWS = 3, 2
# Descriptive triage, not a significance test or a default performance change.
CHANGE = 0.10


def _num(row, key, default=-1):
    try:
        value = int(row[key])
    except (KeyError, TypeError, ValueError, OverflowError):
        return default
    return value


def _float(row, key):
    try:
        value = float(row[key])
    except (KeyError, TypeError, ValueError, OverflowError):
        return None
    return value if isfinite(value) and value >= 0 else None


def _validate(row):
    """Recompute totals from the copied dimensions, never from dispatch counts."""
    if row.get("status") != "paired" or _num(row, "executions") != 1:
        return False
    if any(_num(row, k) < 1 for k in ("report", "sample", "submit", "list", "generation", "ordinal", "fence")):
        return False
    if _num(row, "queue") not in (0, 1) or _num(row, "run") < 0:
        return False
    if (_num(row, "max"), _num(row, "counted"), _num(row, "fallback")) != (1, 0, 0):
        return False
    stride = _num(row, "stride")
    split = _num(row, "split")
    calls = 4 if split == 1 else 1
    if split not in (0, 1) or _num(row, "host") != calls or stride < 12 or stride % 4:
        return False
    groups = nonempty = 0
    for i in range(calls):
        x, y, z = (_num(row, f"{axis}{i}") for axis in "xyz")
        if min(x, y, z) < 0 or max(x, y, z) > 65535 or _num(row, f"base{i}") != i * 65535:
            return False
        groups += x * y * z
        nonempty += int(bool(x * y * z))
    if not groups or groups != _num(row, "groups") or nonempty != _num(row, "nonempty"):
        return False
    ticks, hz = _num(row, "ticks"), _num(row, "hz")
    us = _float(row, "gpu_us")
    return ticks > 0 and hz > 0 and us is not None and isclose(ticks * 1e6 / hz, us, abs_tol=1e-6)


def _cost(rows):
    """Only sum numerator and denominator over exactly the same records."""
    groups = sum(r["groups"] for r in rows)
    samples = sum(r["samples"] for r in rows)
    us = sum(r["gpu_us"] for r in rows)
    return groups / samples, 1000 * us / groups


def _suggest(families):
    # Compare like-for-like by stream class within the same load band.
    strata = defaultdict(lambda: defaultdict(list))
    for r in families:
        if not r["ready"]:
            continue
        key = tuple(r[k] for k in ("shader", "queue", "phase", "split", "stride", "ordinal", "heavy"))
        strata[key][r["stream_group"]].append(r)
    findings = []
    for key, bins in sorted(strata.items()):
        low, high = bins["low"], bins["high"]
        if min(len(low), len(high)) < MIN_WINDOWS:
            continue
        a, b = _cost(low), _cost(high)
        group_delta, ns_delta = b[0] / a[0] - 1, b[1] / a[1] - 1
        if group_delta > CHANGE and abs(ns_delta) <= CHANGE:
            action = "优先查工作量生产者和场景差异。"
        elif abs(group_delta) <= CHANGE and ns_delta > CHANGE:
            action = "建议另用 RGP 检查寄存器、访存及队列竞争。"
        elif group_delta > CHANGE and ns_delta > CHANGE:
            action = "工作量和单位成本都增大，先按工作组形状配对复核。"
        else:
            action = "暂未看到明确的单一优化方向。"
        shader, queue, _, split, _, ordinal, heavy = key
        findings.append(
            f"{shader}，队列 {queue}，{'分段' if split else '单段'}，序号 {ordinal}，"
            f"{'重载' if heavy else '中载'}低/高流送 {len(low)}/{len(high)} 窗。"
            f"每次组数 {group_delta:+.1%}，每组时间 {ns_delta:+.1%}。{action}"
        )
    return findings


def analyze(dispatch, indirect, windows, phase, gpu55=None):
    """Return family-by-window rows, queue lighting coverage and short conclusions.

    The window for a command's recording, submission and landing must agree.
    An unpaired or partial measurement is never assigned zero cost.
    """
    win = {_num(r, "report"): r for r in windows if _num(r, "report") > 0}
    phases = {}
    for p in phase:
        if p.get("name") == "lighting" and _num(p, "known", 1):
            phases[_num(p, "window"), _num(p, "queue")] = p

    target_ms = defaultdict(lambda: defaultdict(float))
    for r in gpu55 or []:
        if (r.get("status"), r.get("phase"), r.get("stage")) != ("observed", "lighting", "compute"):
            continue
        ms = _float(r, "msPerFrame")
        if ms is not None and r.get("shader") in WATCH and _num(r, "overflow", 0) == 0:
            target_ms[_num(r, "window"), _num(r, "queue")][r["shader"]] += ms

    by_target = defaultdict(list)
    for row in indirect:
        if row.get("shader") in WATCH:
            by_target[_num(row, "report"), row["shader"]].append(row)
    reported_pairs = Counter((_num(r, "report"), r.get("shader")) for r in dispatch if r.get("status") == "paired")
    ids = Counter(_num(r, "sample") for r in dispatch)
    by_family, excluded = defaultdict(list), Counter()
    for r in dispatch:
        shader, report = r.get("shader"), _num(r, "report")
        if shader not in WATCH:
            continue
        if r.get("status") != "paired":
            excluded[r.get("status") or "invalid"] += 1
            continue
        if ids[_num(r, "sample")] != 1 or not _validate(r):
            excluded["invalid"] += 1
            continue
        if not (_num(r, "recorded_report") == _num(r, "submit_report") == report):
            excluded["boundary"] += 1
            continue
        w = win.get(report)
        if not w or not w["full_gpu"] or _num(w, "window") <= 0:
            excluded["partial"] += 1
            continue
        q, phase_id = _num(r, "queue"), _num(r, "phase")
        stage = phases.get((_num(w, "window"), q))
        if stage is None or phase_id < 1 or _num(stage, "id") != phase_id:
            excluded["phase"] += 1
            continue
        counts = by_target.get((report, shader), [])
        if (len(counts) != 1 or _num(counts[0], "overflow", 0) != 0 or
                _num(counts[0], "paired") != reported_pairs[report, shader]):
            excluded["coverage"] += 1
            continue
        key = (report, q, phase_id, shader, _num(r, "split"), _num(r, "stride"), _num(r, "ordinal"))
        by_family[key].append(r)

    families = []
    paired = Counter()
    for (report, q, ph, shader, split, stride, ordinal), rr in sorted(by_family.items()):
        w = win[report]
        groups = sum(_num(r, "groups") for r in rr)
        us = sum(_num(r, "ticks") * 1e6 / _num(r, "hz") for r in rr)
        n = len(rr)
        paired[report, q] += n
        families.append(dict(
            report=report, window=w["window"], queue=q, phase=ph, shader=shader, split=split,
            stride=stride, ordinal=ordinal, heavy=int(w["heavy"]), stream_group=w["stream_group"],
            fps=w["fps"], draws=w["draws"], samples=n, nonempty=sum(_num(r, "nonempty") for r in rr),
            groups=groups, gpu_us=round(us, 6), groups_per_call=round(groups / n, 4),
            us_per_call=round(us / n, 6), ns_per_group=round(us * 1000 / groups, 6),
            ready=int(n >= MIN_SAMPLES),
        ))

    coverage = []
    for report, w in sorted(win.items()):
        window = _num(w, "window")
        if window <= 0:
            continue
        for q in (0, 1):
            stage = phases.get((window, q))
            if not stage and q == 1:
                continue
            complete = bool(w["full_gpu"] and stage)
            total = _float(stage, "compute_ms") if complete else None
            top = target_ms[window, q] if complete else {}
            watched = sum(top.values()) if len(top) == len(WATCH) else None
            residual = None
            if total is not None and watched is not None and watched <= total + 0.00001:
                residual = round(max(total - watched, 0), 6)
            coverage.append(dict(
                report=report, window=window, queue=q, frames=w["frames"], draws=w["draws"],
                heavy=int(w["heavy"]), stream_group=w["stream_group"], full_gpu=int(w["full_gpu"]),
                status=("partial" if not w["full_gpu"] else "missing_phase" if total is None
                        else "missing_targets" if watched is None else "inconsistent" if residual is None
                        else "observed"),
                phase_ready=int(total is not None), matched=paired[report, q],
                lighting_compute_ms=total, observed_targets=len(top),
                observed_target_ms=round(watched, 6) if watched is not None else None,
                lighting_not_in_observed_targets_ms=residual,
            ))

    ready = [r for r in coverage if r["queue"] == 0 and r["phase_ready"]]
    notes = [
        f"Opt58 主队列完整光照窗口 {len(ready)} 个，重载 {sum(r['heavy'] for r in ready)} 个。"
        f"同窗配对样本 {sum(paired.values())} 个，排除 {sum(excluded.values())} 个"
        f"（跨窗 {excluded['boundary']}，部分窗口 {excluded['partial']}，零组 {excluded['zero']}，"
        f"重复执行 {excluded['replay']}，校验或覆盖异常 {excluded['invalid'] + excluded['coverage']}）。"
    ]
    residuals = [r for r in ready if r["lighting_not_in_observed_targets_ms"] is not None]
    if residuals:
        frames = sum(r["frames"] for r in residuals)
        if frames:
            residual = sum(r["frames"] * r["lighting_not_in_observed_targets_ms"] for r in residuals) / frames
            notes.append(f"三项均出现在原阶段榜单的 {len(residuals)} 个主队列完整窗口中，"
                         f"未归入这三项已观测区间的光照计算约 {residual:.3f} ms/帧。"
                         "榜单可能截断，余量也可能含目标程序未上榜的其他管线。")
    else:
        notes.append("三项目标的完整阶段区间不足，不用抽样派发耗时推算其余光照成本。")
    decisions = _suggest(families)
    if decisions:
        notes.extend(decisions)
        notes.append("10% 仅用于筛选后续调查方向。捕获会改变 GPU 时序，跨场景趋势需要同路线验证。")
    else:
        notes.append("Opt60 暂缓默认改动。同一程序、队列、阶段、布局、序号和负载档的低高流送组"
                     "各需至少两个完整窗口，每窗至少三次有效配对，才给出工作量或单位成本的初步判断。")
    return families, coverage, notes
