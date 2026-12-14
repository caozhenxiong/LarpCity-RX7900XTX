//! Correlate host work with holes in *observed* calibrated list coverage.
//! Host fence observers give a second estimate. Neither proves GPU idleness.
//! Instrumentation is bounded, non-blocking on callers and diagnostic only.
use crate::{host::now_us, opt57::Marks};
use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};

type Span = (u64, u64);
// Partition writers by thread so a wait ending next to a submission
// cannot routinely drop the same sample. Report takes each lane briefly.
const LANES: usize = 16;
const LIMIT: usize = 16_384;
thread_local! {
    static LANE: usize = {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        (NEXT.fetch_add(1, Relaxed) as usize) % LANES
    };
}
const TOP: usize = 12;
#[derive(Default)]
struct Trace {
    calls: Vec<Call>,
    waits: Vec<Span>,
    idle: Vec<Span>,
}
struct Call {
    thread: u32,
    queue: usize,
    marks: Marks,
    previous: u64,
    queued: u64,
    enter: u64,
    end: u64,
    known: u64,
}
static TRACE: [Mutex<Trace>; LANES] = [const {
    Mutex::new(Trace {
        calls: Vec::new(),
        waits: Vec::new(),
        idle: Vec::new(),
    })
}; LANES];
static LOST: AtomicU64 = AtomicU64::new(0);
fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_OPT62_GAPS").as_deref() == Ok("1"))
        && crate::opt56::diagnose()
}
#[inline]
fn sampling() -> bool {
    crate::cardzones::sample::active() && enabled()
}
fn push<T>(field: impl FnOnce(&mut Trace) -> &mut Vec<T>, item: T) {
    if let Ok(mut t) = TRACE[LANE.with(|n| *n)].try_lock() {
        let v = field(&mut t);
        if v.len() < LIMIT {
            v.push(item);
            return;
        }
    }
    LOST.fetch_add(1, Relaxed);
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn call(
    thread: u32,
    queue: usize,
    marks: Marks,
    previous: u64,
    queued: u64,
    enter: u64,
    end: u64,
    known: u64,
) {
    if sampling() {
        push(
            |t| &mut t.calls,
            Call {
                thread,
                queue,
                marks,
                previous,
                queued,
                enter,
                end,
                known,
            },
        )
    }
}
pub(crate) fn wait(start: u64, end: u64) {
    if end > start && sampling() {
        push(|t| &mut t.waits, (start, end))
    }
}
pub(crate) fn observed_idle(us: u64) {
    if us > 0 && sampling() {
        let end = now_us();
        push(|t| &mut t.idle, (end.saturating_sub(us), end));
    }
}
fn merge(mut v: Vec<Span>) -> Vec<Span> {
    v.retain(|&(a, b)| a < b);
    v.sort_unstable();
    let mut out: Vec<Span> = Vec::with_capacity(v.len());
    for (a, b) in v {
        if let Some(last) = out.last_mut()
            && last.1 >= a
        {
            last.1 = last.1.max(b);
        } else {
            out.push((a, b));
        }
    }
    out
}
fn sum(v: &[Span]) -> u64 {
    v.iter().map(|&(a, b)| b - a).sum()
}
fn intersect(a: &[Span], b: &[Span]) -> u64 {
    let (mut i, mut j, mut total) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        let (s, t) = a[i];
        let (u, v) = b[j];
        total += t.min(v).saturating_sub(s.max(u));
        if t <= v {
            i += 1;
        }
        if v <= t {
            j += 1;
        }
    }
    total
}
// Only use the interior shared horizon of both queues. The unobserved
// leading/trailing sections and a missing queue must never count as holes.
fn holes(a: &[Span], b: &[Span]) -> Option<(Span, Vec<Span>)> {
    let lo = a.first()?.0.max(b.first()?.0);
    let hi = a.last()?.1.min(b.last()?.1);
    if lo >= hi {
        return None;
    }
    let coverage = merge(a.iter().chain(b).copied().collect());
    let gaps = coverage
        .windows(2)
        .filter_map(|p| {
            let s = p[0].1.max(lo);
            let t = p[1].0.min(hi);
            (s < t).then_some((s, t))
        })
        .collect();
    Some(((lo, hi), gaps))
}
// GPU endpoints are ns relative to origin_qpc. Bracket the QPC read with
// host timestamps to map it to the same microsecond epoch as Opt57.
fn offset(origin_qpc: u64, hz: u64) -> Option<(i128, u64)> {
    if hz == 0 {
        return None;
    }
    let mut point = 0;
    let before = now_us();
    // SAFETY: valid writable QPC output, no borrowed data escapes.
    let ok =
        unsafe { windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut point) };
    let after = now_us();
    if ok == 0 || after - before > 50 {
        return None;
    }
    let mid = before + (after - before) / 2;
    Some((
        i128::from(mid) * 1000
            + (i128::from(origin_qpc) - i128::from(point)) * 1_000_000_000 / i128::from(hz),
        after - before,
    ))
}
fn convert(ns: i128, spans: &[(i64, i64)]) -> Vec<Span> {
    let stamp = |v: i64| ((ns + i128::from(v)).max(0) / 1000) as u64;
    merge(spans.iter().map(|&(a, b)| (stamp(a), stamp(b))).collect())
}
pub(crate) fn aligned(
    window: u8,
    origin: u64,
    hz: u64,
    gfx: &[(i64, i64)],
    other: &[(i64, i64)],
    dropped: usize,
) {
    if !enabled() {
        return;
    }
    let mut calls = Vec::new();
    let mut waits = Vec::new();
    let mut idle = Vec::new();
    for lane in &TRACE {
        let part = std::mem::take(&mut *lane.lock().unwrap_or_else(|e| e.into_inner()));
        calls.extend(part.calls);
        waits.extend(part.waits);
        idle.extend(part.idle);
    }
    let lost = LOST.swap(0, Relaxed);
    let mapped = offset(origin, hz).and_then(|(delta, error)| {
        holes(&convert(delta, gfx), &convert(delta, other)).map(|(h, g)| (error, h, g))
    });
    let Some((error, (from, to), mut spaces)) = mapped.filter(|_| dropped == 0) else {
        tracing::info!(
            "Opt62 coverage window={window} valid=0 lost={lost} dropped={dropped} reason=clock_or_queue"
        );
        return;
    };
    let waits = merge(waits);
    let idle = merge(idle);
    let lock = merge(
        calls
            .iter()
            .map(|c| (c.marks.lock_begin, c.marks.locked))
            .collect(),
    );
    let body = merge(calls.iter().map(|c| (c.enter, c.end)).collect());
    let known = merge(lock.iter().chain(&waits).copied().collect());
    let captured = merge(known.iter().chain(&body).copied().collect());
    let overlap = |v: &[Span]| intersect(&spaces, v);
    let missing = sum(&spaces);
    let unobserved = missing - overlap(&captured);
    // Unknown means no recorded submitting API body and no known wait
    // on any observed thread. Concurrency alone is not causal evidence.
    tracing::info!(
        "Opt62 coverage window={window} valid={} lost={lost} dropped={dropped} bracket_us={error} from_us={from} to_us={to} calls={} holes={} uncovered_us={missing} in_api_us={} lock_us={} scoped_us={} known_union_us={} unknown_us={unobserved} observer_us={}",
        u8::from(lost == 0 && !calls.is_empty()),
        calls.len(),
        spaces.len(),
        overlap(&body),
        overlap(&lock),
        overlap(&waits),
        overlap(&known),
        overlap(&idle)
    );
    spaces.sort_unstable_by_key(|&(s, t)| std::cmp::Reverse(t - s));
    for (start, end) in spaces.into_iter().take(TOP) {
        let clip = |v: &[Span]| intersect(&[(start, end)], v);
        let next = calls
            .iter()
            .filter(|c| c.marks.ready >= start && c.enter <= to)
            .min_by_key(|c| c.marks.ready);
        let (id, thread, queue, thread_gap, thread_known, queue_gap) =
            next.map_or((0, 0, 2, 0, 0, 0), |c| {
                let span = |previous| {
                    if previous > 0 {
                        c.enter.saturating_sub(previous)
                    } else {
                        0
                    }
                };
                let gap = span(c.previous);
                (
                    c.marks.id,
                    c.thread,
                    c.queue,
                    gap,
                    c.known.min(gap),
                    span(c.queued),
                )
            });
        tracing::info!(
            "Opt62 gap window={window} begin_us={start} end_us={end} duration_us={} api_us={} lock_us={} waits_us={} unknown_us={} observer_us={} next_id={id} thread={thread} queue={queue} thread_gap_us={thread_gap} thread_known_us={thread_known} thread_unknown_us={} queue_gap_us={queue_gap}",
            end - start,
            clip(&body),
            clip(&lock),
            clip(&known),
            end - start - clip(&captured),
            clip(&idle),
            thread_gap - thread_known
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opt62_intersects_queue_horizons_and_excludes_missing_edges() {
        let a = [(1, 3), (5, 7), (14, 18), (22, 28)];
        let b = [(2, 4), (9, 12), (24, 26)];
        assert_eq!(
            holes(&a, &b),
            Some(((2, 26), vec![(4, 5), (7, 9), (12, 14), (18, 22)]))
        );
        assert!(holes(&a, &[]).is_none());
        assert!(holes(&a, &[(29, 31)]).is_none());
    }
    #[test]
    fn opt62_waits_are_unioned_once_and_clipped_to_holes() {
        let waits = merge(vec![(8, 17), (4, 11), (5, 7), (20, 22), (22, 22)]);
        assert_eq!(waits, vec![(4, 17), (20, 22)]);
        assert_eq!(intersect(&[(1, 6), (9, 18), (19, 21)], &waits), 11);
        assert_eq!(
            convert(3000, &[(-5000, -1000), (3000, 4500)]),
            vec![(0, 2), (6, 7)]
        );
    }
}
