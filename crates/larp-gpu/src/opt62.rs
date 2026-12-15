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
    pipeline: Vec<Pipeline>,
    idle: Vec<Span>,
    credit: Vec<Credit>,
}
#[derive(Clone, Copy)]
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
        pipeline: Vec::new(),
        idle: Vec::new(),
        credit: Vec::new(),
    })
}; LANES];
static LOST: AtomicU64 = AtomicU64::new(0);
use std::sync::atomic::{
    AtomicBool,
    Ordering::{AcqRel, Acquire, Release},
};
static ARMED: AtomicBool = AtomicBool::new(false);
const SLOTS: usize = 512;
static OPEN: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
static UNTRACKED: AtomicU64 = AtomicU64::new(0);
#[derive(Clone, Copy)]
struct Pipeline {
    span: Span,
    thread: u32,
    frame: u64,
    key: u128,
    making: bool,
}
// A GPU list may land in the next report after its CPU scopes closed.
// Keep the suffix in a report-only buffer. Its floor is the latest end
// time of any omitted row. Never infer complete coverage below that floor.
#[derive(Default)]
struct Tail {
    floor: u64,
    rows: Trace,
}

static TAIL: Mutex<Option<Tail>> = Mutex::new(None);
const TAIL_US: u64 = 200_000;
const TAIL_LIMIT: usize = 8192;

fn carry<T: Copy>(
    input: &[T],
    edge: u64,
    end: impl Fn(&T) -> u64,
    floor: &mut u64,
) -> Vec<T> {
    let mut kept = Vec::new();
    // Lanes are unordered across threads. Account for every omitted
    // timestamp, even when the last writer is not the latest in time.
    for row in input {
        let at = end(row);
        if at > edge && kept.len() < TAIL_LIMIT {
            kept.push(*row);
        } else {
            *floor = (*floor).max(at);
        }
    }
    kept
}

impl Tail {
    fn keep(rows: &Trace, horizon: u64, mut floor: u64) -> Self {
        let edge = horizon.saturating_sub(TAIL_US);
        let rows = Trace {
            calls: carry(&rows.calls, edge, |c| c.end, &mut floor),
            waits: carry(&rows.waits, edge, |v| v.1, &mut floor),
            pipeline: carry(&rows.pipeline, edge, |p| p.span.1, &mut floor),
            idle: carry(&rows.idle, edge, |v| v.1, &mut floor),
            credit: carry(&rows.credit, edge, |v| v.span.1, &mut floor),
        };
        Self { floor, rows }
    }
}

pub(crate) fn begin() {
    if enabled() && !ARMED.swap(true, AcqRel) {
        // Both the normal and legacy schedulers serialize starts and
        // cuts on Run. Do not clear OPEN: some waits span the boundary.
        *TAIL.lock().unwrap_or_else(|e| e.into_inner()) = Some(Tail {
            floor: now_us(),
            ..Default::default()
        });
    }
}
/// Register even just before a burst begins. A completed row is published
/// before its slot is cleared. Closing ACTIVE cannot disarm the last cut.
#[must_use]
pub(crate) struct Open(Option<usize>);
impl Drop for Open {
    fn drop(&mut self) {
        if let Some(i) = self.0 {
            OPEN[i].store(0, Release);
        } else {
            incomplete();
            UNTRACKED.fetch_sub(1, AcqRel);
        }
    }
}
pub(crate) fn open() -> Option<Open> {
    if !enabled() {
        return None;
    }
    let at = now_us() + 1;
    let first = LANE.with(|lane| *lane * (SLOTS / LANES));
    for i in (first..SLOTS).chain(0..first) {
        if OPEN[i].compare_exchange(0, at, AcqRel, Relaxed).is_ok() {
            return Some(Open(Some(i)));
        }
    }
    UNTRACKED.fetch_add(1, AcqRel);
    Some(Open(None))
}
pub(crate) fn incomplete() {
    if sampling() {
        LOST.fetch_add(1, Relaxed);
    }
}
pub(crate) fn pipeline(start: u64, end: u64, making: bool, id: Option<(u64, u128)>) {
    if !sampling() || end <= start {
        return;
    }
    let Some((frame, key)) = id else {
        incomplete();
        return;
    };
    push(
        |t| &mut t.pipeline,
        Pipeline {
            span: (start, end),
            thread: crate::host::thread_id(),
            frame,
            key,
            making,
        },
    );
}
fn intersecting_open(starts: &[u64], to: u64) -> usize {
    starts.iter().filter(|&&s| s != 0 && s - 1 < to).count()
}
fn complete(lost: u64, open: usize, calls: usize) -> bool {
    lost == 0 && open == 0 && calls > 0
}
pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_OPT62_GAPS").as_deref() == Ok("1"))
        && crate::opt56::diagnose()
}
#[inline]
fn sampling() -> bool {
    ARMED.load(Acquire)
}
fn push<T>(field: impl Fn(&mut Trace) -> &mut Vec<T>, item: T) {
    // More threads than lanes are normal. On contention or saturation
    // try two other bounded lanes rather than invalidating a whole burst.
    let first = LANE.with(|n| *n);
    for offset in [0, 1, 7] {
        if let Ok(mut t) = TRACE[(first + offset) % LANES].try_lock() {
            let v = field(&mut t);
            if v.len() < LIMIT {
                v.push(item);
                return;
            }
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

// Reuse the same calibrated common horizon and open-scope accounting as
// Opt62. Fields overlap (e.g. post_observation is a subset of both reasons).
#[derive(Clone, Copy)]
struct Credit {
    span: Span,
    results: bool,
    observed: Option<u64>,
}

pub(crate) fn credit(start: u64, end: u64, results: bool, observed: Option<u64>) {
    if start < end && sampling() {
        push(|t| &mut t.credit, Credit { span: (start, end), results, observed });
    }
}

fn credit_overlap(rows: &[Credit], holes: &[Span]) -> [u64; 5] {
    let covered = |f: fn(&Credit) -> Option<Span>| {
        intersect(holes, &merge(rows.iter().filter_map(f).collect()))
    };
    [
        covered(|c| Some(c.span)),
        covered(|c| (!c.results).then_some(c.span)),
        covered(|c| c.results.then_some(c.span)),
        covered(|c| c.observed.map(|at| (c.span.0.max(at), c.span.1))),
        covered(|c| c.observed.is_none().then_some(c.span)),
    ]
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
    // Snapshot open registrations before taking any completed records.
    // When a scope closes concurrently we err on the side of incomplete.
    let cut = now_us();
    let started: [u64; SLOTS] = std::array::from_fn(|i| OPEN[i].load(Acquire));
    let untracked = UNTRACKED.load(Acquire) as usize;
    let continuing = crate::cardzones::sample::active();
    if !continuing {
        ARMED.store(false, Release);
    }
    let Tail { floor, mut rows } = TAIL
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .unwrap_or_else(|| Tail { floor: cut, ..Default::default() });
    let carried_calls = rows.calls.len();
    for lane in &TRACE {
        let part = std::mem::take(&mut *lane.lock().unwrap_or_else(|e| e.into_inner()));
        rows.pipeline.extend(part.pipeline);
        rows.calls.extend(part.calls);
        rows.waits.extend(part.waits);
        rows.idle.extend(part.idle);
        rows.credit.extend(part.credit);
    }
    let lost = LOST.swap(0, Relaxed);
    // An event dropped at this cut may overlap the next horizon too.
    // Its exact position is unavailable. Propagate that uncertainty.
    let next_floor = if lost == 0 { floor } else { floor.max(now_us()) };
    let mapped = offset(origin, hz).and_then(|(delta, error)| {
        holes(&convert(delta, gfx), &convert(delta, other)).map(|(h, g)| (error, h, g))
    });
    if continuing {
        // On calibration failure use the host cut only for retention.
        // The next calibrated window must still prove its own coverage.
        let horizon = mapped.as_ref().map_or(cut, |(_, (_, end), _)| (*end).min(cut));
        let next = Tail::keep(&rows, horizon, next_floor);
        *TAIL.lock().unwrap_or_else(|e| e.into_inner()) = Some(next);
    }
    let Some((error, (from, to), mut spaces)) = mapped.filter(|_| dropped == 0) else {
        tracing::info!(
            "Opt62 coverage window={window} valid=0 gpu_valid=0 cpu_complete=0 open_scopes={} lost_events={lost} lost={lost} dropped={dropped} reason=clock_or_queue",
            intersecting_open(&started, u64::MAX) + untracked
        );
        return;
    };
    let Trace { calls, pipeline, waits, idle, credit } = rows;
    // Retained history alone must not turn an otherwise empty sample
    // into a complete one. Fresh CPU submission work can precede the GPU.
    let observed_calls = calls[carried_calls..].iter().filter(|c| c.end > floor && c.enter <= cut).count()
        + calls[..carried_calls].iter().filter(|c| c.enter < to && c.end > from).count();
    let tail_lost = u8::from(from < floor);
    let open = intersecting_open(&started, to) + untracked;
    let cpu = u8::from(tail_lost == 0 && to <= cut && complete(lost, open, observed_calls));
    let pso_wait = merge(
        pipeline
            .iter()
            .filter(|p| !p.making)
            .map(|p| p.span)
            .collect(),
    );
    let pso_make = merge(
        pipeline
            .iter()
            .filter(|p| p.making)
            .map(|p| p.span)
            .collect(),
    );
    let waits = merge(waits);
    let idle = merge(idle);
    let lock = merge(
        calls
            .iter()
            .map(|c| (c.marks.lock_begin, c.marks.locked))
            .collect(),
    );
    let body = merge(calls.iter().map(|c| (c.enter, c.end)).collect());
    let known = merge(
        lock.iter()
            .chain(&waits)
            .chain(&pso_wait)
            .copied()
            .collect(),
    );
    let captured = merge(
        known
            .iter()
            .chain(&body)
            .chain(&pso_make)
            .copied()
            .collect(),
    );
    let overlap = |v: &[Span]| intersect(&spaces, v);
    let missing = sum(&spaces);
    if crate::opt56::probe71() {
        let [union_us, quota_us, results_us, after_observe_us, unknown_us] = credit_overlap(&credit, &spaces);
        tracing::info!(
            "Opt71 overlap window={window} cpu_complete={cpu} uncovered_us={missing} union_us={union_us} \
             quota_us={quota_us} results_us={results_us} after_observe_us={after_observe_us} unknown_us={unknown_us}"
        );
    }
    let unobserved = missing - overlap(&captured);
    let make_us = overlap(&pso_make);
    let wait_us = overlap(&pso_wait);
    let mut ordered: Vec<_> = pipeline
        .iter()
        .filter(|p| p.span.0 < to && p.span.1 > from)
        .collect();
    ordered.sort_unstable_by_key(|p| std::cmp::Reverse(p.span.1 - p.span.0));
    let detail_omitted = ordered.len().saturating_sub(64);
    for p in ordered.into_iter().take(64) {
        let role = if p.making { "make" } else { "wait" };
        let overlap_us = overlap(&[p.span]);
        tracing::info!(
            "Opt62 pipeline window={window} role={role} thread={} frame={} key={:032x} begin_us={} end_us={} overlap_us={overlap_us} cpu_complete={cpu}",
            p.thread,
            p.frame,
            p.key,
            p.span.0,
            p.span.1
        );
    }
    // Unknown excludes recorded submitting bodies, PSO make and waits
    // on any observed thread. Concurrency alone is not causal evidence.
    tracing::info!(
        "Opt62 coverage window={window} valid={cpu} gpu_valid=1 cpu_complete={cpu} open_scopes={open} lost_events={lost} pso_make_us={make_us} pso_wait_us={wait_us} detail_omitted={detail_omitted} lost={lost} dropped={dropped} bracket_us={error} from_us={from} to_us={to} calls={observed_calls} holes={} uncovered_us={missing} in_api_us={} lock_us={} scoped_us={} known_union_us={} unknown_us={unobserved} observer_us={} floor_us={floor} cut_us={cut} tail_lost={tail_lost}",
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
            "Opt62 gap window={window} cpu_complete={cpu} pso_make_us={} pso_wait_us={} begin_us={start} end_us={end} duration_us={} api_us={} lock_us={} waits_us={} unknown_us={} observer_us={} next_id={id} thread={thread} queue={queue} thread_gap_us={thread_gap} thread_known_us={thread_known} thread_unknown_us={} queue_gap_us={queue_gap}",
            clip(&pso_make),
            clip(&pso_wait),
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
    fn opt62_boundary_retains_open_before_rejecting_cpu_attribution() {
        let case = [0, 1, 301, 901]; // 0 = unused, other values = begin + 1.
        assert_eq!(intersecting_open(&case, 300), 1);
        assert_eq!(intersecting_open(&case, 400), 2);
        assert!(!complete(0, 1, 5));
        assert!(!complete(1, 0, 5));
        assert!(!complete(0, 0, 0));
        assert!(complete(0, 0, 5));
        let tasks = merge(vec![(90, 110), (95, 135), (145, 150)]);
        assert_eq!(intersect(&[(50, 100)], &tasks), 10);
        assert_eq!(intersect(&[(100, 200)], &tasks), 40);
    }
    #[test]
    fn opt71_calibrated_gap_intersections_clip_and_merge_concurrent_waits() {
        let c = [
            Credit { span: (5, 50), results: false, observed: Some(25) },
            Credit { span: (35, 70), results: true, observed: None },
        ];
        assert_eq!(credit_overlap(&c, &[(10, 30), (40, 60)]), [40, 30, 20, 15, 20]);
    }

    #[test]
    fn opt62_keeps_cpu_suffix_for_the_next_gpu_window() {
        let edge = 500_000;
        let rows = Trace {
            calls: vec![Call {
                thread: 4, queue: 0, marks: Marks { id: 17, ..Default::default() },
                previous: 12, queued: 13, enter: edge - 10, end: edge + 25, known: 0,
            }],
            waits: vec![(10, 12), (edge - 10, edge + 25), (edge + 50, edge + 70)],
            idle: vec![(edge - 2, edge + 4)],
            credit: vec![Credit { span: (edge - 5, edge + 30), results: false, observed: Some(edge + 8) }],
            pipeline: vec![Pipeline {
                span: (edge - 3, edge + 7), thread: 4, frame: 19, key: 42, making: false,
            }],
        };
        let next = Tail::keep(&rows, edge, 5);
        assert_eq!(next.floor, 12);
        assert_eq!(next.rows.calls[0].marks.id, 17);
        assert_eq!(next.rows.pipeline[0].key, 42);
        assert_eq!(credit_overlap(&next.rows.credit, &[(edge, edge + 20)]), [20, 20, 0, 12, 0]);
        assert_eq!(intersect(&[(edge, edge + 60)], &next.rows.idle), 4);
        assert_eq!(intersect(&[(edge - 50, edge)], &rows.waits), 10);
        assert_eq!(intersect(&[(edge, edge + 60)], &next.rows.waits), 35);
        // After another cut these rows no longer affect coverage.
        let later = Tail::keep(&next.rows, edge + TAIL_US + 100, next.floor);
        assert_eq!(later.floor, edge + 70);
        assert!(later.rows.waits.is_empty());
    }

    #[test]
    fn opt62_tail_overflow_tracks_the_latest_omission_across_unsorted_lanes() {
        let mut rows = Trace::default();
        rows.waits.resize(TAIL_LIMIT, (1, 2));
        rows.waits.extend([(11, 73), (4, 18)]);
        let tail = Tail::keep(&rows, 5, 0);
        assert_eq!(tail.rows.waits.len(), TAIL_LIMIT);
        assert_eq!(tail.floor, 73);
        // Even a valid later cut cannot erase an earlier unknown interval.
        assert_eq!(Tail::keep(&rows, 5, 110).floor, 110);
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
