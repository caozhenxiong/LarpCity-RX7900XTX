//! Opt07 submission counters. These are commands and dependency decisions,
//! not durations. No fence polling, queue flush or GPU work on this path.
use super::opt07;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

const REASONS: usize = crate::queues::WHY_FETCH + 1;
struct Counters {
    batches: AtomicU64,
    lists: AtomicU64,
    waits: [AtomicU64; REASONS],
    copy: AtomicU64,
    conflicts: [AtomicU64; 3],
    indirect: [AtomicU64; 2],
}
impl Counters {
    const fn new() -> Self {
        Self {
            batches: AtomicU64::new(0),
            lists: AtomicU64::new(0),
            copy: AtomicU64::new(0),
            waits: [const { AtomicU64::new(0) }; REASONS],
            conflicts: [const { AtomicU64::new(0) }; 3],
            indirect: [const { AtomicU64::new(0) }; 2],
        }
    }
}

static STATS: [Counters; 2] = [const { Counters::new() }; 2];
static CLOCK: Mutex<(f64, [f64; 6])> = Mutex::new((0., [0.; 6]));
static SERIES: AtomicU64 = AtomicU64::new(0);

// Host totals, not queue execution time. Only multi-entry global groups
// need scanning. Early copies may overlap work already in flight.
static GLOBALS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static EARLY: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

static TARGETS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

#[inline]
pub(crate) fn targets_bound(saved: bool) {
    if matches!(super::queue_tag(), Some("Opt19" | "Opt25" | "Opt30" | "Opt40")) {
        TARGETS[usize::from(saved)].fetch_add(1, Relaxed);
    }
}

static SCOPES: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

#[inline]
pub(crate) fn copy_tiles_scope(global_skipped: bool) {
    if super::stream_enabled() {
        SCOPES[usize::from(global_skipped)].fetch_add(1, Relaxed);
    }
}

#[inline]
pub(crate) fn async_covered() {
    if super::stream_enabled() {
        SCOPES[2].fetch_add(1, Relaxed);
    }
}

pub(crate) fn early_busy() {
    if opt07() {
        EARLY[4].fetch_add(1, Relaxed);
    }
}

#[inline]
pub(crate) fn globals(entries: usize, folded: usize) {
    if opt07() {
        GLOBALS[0].fetch_add(entries as u64, Relaxed);
        if folded != 0 {
            GLOBALS[1].fetch_add(folded as u64, Relaxed);
        }
    }
}

pub(crate) fn early_heap(requests: usize, bytes: u64, lead_us: u64) {
    if opt07() {
        for (counter, n) in EARLY.iter().zip([1, requests as u64, bytes, lead_us]) {
            counter.fetch_add(n, Relaxed);
        }
    }
}

#[inline]
pub(crate) fn submitted(q: usize, lists: usize) {
    if opt07() && lists > 0 {
        STATS[q].batches.fetch_add(1, Relaxed);
        STATS[q].lists.fetch_add(lists as u64, Relaxed);
    }
}
#[inline]
pub(crate) fn wait(q: usize, reason: usize) {
    if opt07() {
        STATS[q].waits[reason].fetch_add(1, Relaxed);
    }
}
#[inline]
pub(crate) fn copy_wait(q: usize) {
    if opt07() {
        STATS[q].copy.fetch_add(1, Relaxed);
    }
}
#[inline]
pub(crate) fn conflicts(q: usize, count: [u64; 3]) {
    if opt07() {
        for (stat, n) in STATS[q].conflicts.iter().zip(count) {
            if n != 0 {
                stat.fetch_add(n, Relaxed);
            }
        }
    }
}
#[inline]
pub(crate) fn indirect(q: usize, count: [u32; 2]) {
    if opt07() {
        for (stat, n) in STATS[q].indirect.iter().zip(count) {
            if n != 0 {
                stat.fetch_add(n.into(), Relaxed);
            }
        }
    }
}

pub(crate) fn clock(frames: f64, ms: [f64; 6]) {
    let mut c = CLOCK.lock().unwrap_or_else(|e| e.into_inner());
    c.0 += frames;
    for (to, v) in c.1.iter_mut().zip(ms) {
        *to += v * frames;
    }
}

pub(super) fn report(draws: f64, frames: f64, transition: bool) -> (u64, u64, [u16; 3]) {
    let report = SERIES.fetch_add(1, Relaxed) + 1;
    let sampling = u8::from(super::active());
    let (n, total) = std::mem::take(&mut *CLOCK.lock().unwrap_or_else(|e| e.into_inner()));
    let [idle, behind, host_wait, ready, gfx_wait, async_wait] =
        total.map(|t| if n > 0. { t / n } else { f64::NAN });
    let tag = super::tag();
    let [globals, folded] = GLOBALS.each_ref().map(|v| v.swap(0, Relaxed));
    let [early, requests, bytes, lead, busy] = EARLY.each_ref().map(|v| v.swap(0, Relaxed));
    let [tiles, scoped, covered] = SCOPES.each_ref().map(|v| v.swap(0, Relaxed));
    let mut stream = 0;
    let mut pairs = [0; 3];
    if super::stream_enabled() {
        stream = crate::cardzones::latency::report(report);
        if tag == "Opt40" {
            if crate::opt55::enabled(48) {
                crate::opt55::report(report);
                pairs = crate::opt56::report(report);
            }
            crate::opt40::report(report);
            crate::opt47::report(report, frames, draws, sampling, transition, behind);
            crate::host::ready47::report(report);
            if sampling != 0 { crate::host::opt32::report(report); }
        }
        if matches!(tag, "Opt30" | "Opt40") {
            crate::host::opt28::report(report);
        }
        if matches!(tag, "Opt25" | "Opt30" | "Opt40") {
            crate::host::opt25_report(report);
            crate::barriers::opt25_report(report);
        }
        if matches!(tag, "Opt19" | "Opt25" | "Opt30" | "Opt40") {
            crate::pipeline::prefetch_report(report);
            let [bound, reused] = TARGETS.each_ref().map(|v| v.swap(0, Relaxed));
            let [alloc, spare, allocated, recycled] = crate::cardzones::latency::take_spill();
            tracing::info!(
                "{tag} render report={report} frames={frames:.0} draws={draws:.0} sampling={sampling} transition={transition} \
                 om_bound={bound} om_saved={reused} scratch_new={alloc} scratch_reused={spare} \
                 scratch_new_bytes={allocated} scratch_reused_bytes={recycled}"
            );
        }
    }
    for (queue, s) in STATS.iter().enumerate() {
        let batches = s.batches.swap(0, Relaxed);
        let lists = s.lists.swap(0, Relaxed);
        let copy = s.copy.swap(0, Relaxed);
        let [title, shared, send, unknown, setup, fetch] =
            s.waits.each_ref().map(|v| v.swap(0, Relaxed));
        let [textures, ranges, held] = s.conflicts.each_ref().map(|v| v.swap(0, Relaxed));
        let [indirect, bracket] = s.indirect.each_ref().map(|v| v.swap(0, Relaxed));
        tracing::info!(
            "{tag} queues report={report} queue={queue} frames={frames:.0} draws={draws:.0} \
             sampling={sampling} transition={transition} batches={batches} lists={lists} \
             wait_title={title} wait_shared={shared} wait_upload={send} wait_unknown={unknown} \
             wait_setup={setup} wait_fetch={fetch} wait_copy={copy} \
             texture_pairs={textures} buffer_pairs={ranges} held_pairs={held} indirect={indirect} bracket={bracket} \
             clock_frames={n:.0} idle_ms={idle:.4} host_wait_ms={host_wait:.4} both_ready_ms={ready:.4} \
             gfx_wait_ms={gfx_wait:.4} async_wait_ms={async_wait:.4} \
             host_multi_globals={globals} host_folded_globals={folded} host_early_batches={early} \
             host_early_requests={requests} host_early_bytes={bytes} host_early_lead_us={lead} host_early_busy={busy} \
             host_tile_same={tiles} host_tile_scoped={scoped} host_async_covered={covered}"
        );
    }
    (report, stream, pairs)
}

#[cfg(test)]
pub(crate) fn opt19_target_counts() -> [u64; 2] {
    TARGETS.each_ref().map(|v| v.load(Relaxed))
}
