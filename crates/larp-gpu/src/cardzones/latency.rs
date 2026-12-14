//! Opt13. Observe work completed between presents, including long frames
//! outside the short GPU sample. Counts are concurrent observations, not a
//! causal attribution of a stall to an individual request.
use crate::submitzones::peaks::NAMES;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

#[inline]
pub fn enabled() -> bool {
    super::sample::stream_enabled()
}

static PHASE: AtomicU64 = AtomicU64::new(0);
static REQUESTS: AtomicU64 = AtomicU64::new(0);
static FILE_BYTES: AtomicU64 = AtomicU64::new(0);
static CACHED: AtomicU64 = AtomicU64::new(0);
static WORK_US: AtomicU64 = AtomicU64::new(0);
static QUEUE_US: AtomicU64 = AtomicU64::new(0);
static THROTTLED: AtomicU64 = AtomicU64::new(0);
static SAVED: AtomicU64 = AtomicU64::new(0);
static SPILL: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Counts successful scratch checkouts and their capacity, per report.
pub fn spill_read(bytes: u64, reused: bool) {
    if enabled() {
        let slot = usize::from(reused);
        SPILL[slot].fetch_add(1, Relaxed);
        SPILL[slot + 2].fetch_add(bytes, Relaxed);
    }
}

pub(super) fn take_spill() -> [u64; 4] {
    SPILL.each_ref().map(|v| v.swap(0, Relaxed))
}

static LONG: AtomicU64 = AtomicU64::new(0);
static TOTAL: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

#[inline]
fn peak(counter: &AtomicU64, value: u64) {
    if value > counter.load(Relaxed) {
        counter.fetch_max(value, Relaxed);
    }
}

pub(crate) fn phase(stage: usize, us: u64) {
    // Duration and phase sampled together even if workers overlap.
    peak(&PHASE, (us.min(u64::MAX >> 8) << 8) | stage as u64);
}

fn unpack(value: u64) -> (&'static str, u64) {
    if value == 0 {
        return ("none", 0);
    }
    (NAMES[(value & 255) as usize], value >> 8)
}

/// One finished storage request. Source bytes exclude memory-only operations.
/// A cache hit charges the decoded payload, not its original compressed size.
pub fn storage(file_bytes: u64, cached: bool, queue_us: u64, work_us: u64) {
    REQUESTS.fetch_add(1, Relaxed);
    FILE_BYTES.fetch_add(file_bytes, Relaxed);
    if cached {
        CACHED.fetch_add(1, Relaxed);
    }
    peak(&WORK_US, work_us);
    peak(&QUEUE_US, queue_us);
}

/// Optional disk-cache writes not enqueued under memory pressure.
pub fn deferred(bytes: u64) {
    if enabled() {
        THROTTLED.fetch_add(bytes, Relaxed);
    }
}

/// Scratch capacity not retained after returning a large read buffer.
pub fn released(bytes: u64) {
    if enabled() {
        SAVED.fetch_add(bytes, Relaxed);
    }
}

pub(crate) fn present(index: usize, us: u32) {
    let (stage, peak_us) = unpack(PHASE.swap(0, Relaxed));
    let work = WORK_US.swap(0, Relaxed);
    let queue = QUEUE_US.swap(0, Relaxed);
    let [requests, bytes, cached] = [&REQUESTS, &FILE_BYTES, &CACHED].map(|c| c.swap(0, Relaxed));
    for (c, n) in TOTAL.iter().zip([requests, bytes, cached]) {
        if n != 0 {
            c.fetch_add(n, Relaxed);
        }
    }
    // Never synchronously query the adapter, disk or system memory here.
    if us >= 50_000 {
        LONG.fetch_add(1, Relaxed);
        let sampling = u8::from(super::sample::active());
        let pressure = u8::from(crate::hostmem::pressure());
        let tag = super::sample::tag();
        tracing::info!(
            "{tag} hitch idx={index} frame_us={us} sampling={sampling} phase={stage} phase_us={peak_us} \
             requests={requests} file_bytes={bytes} cached={cached} queue_us={queue} work_us={work} pressure={pressure}"
        );
    }
}

pub(super) fn report(seq: u64) {
    let [requests, bytes, cached] = TOTAL.each_ref().map(|v| v.swap(0, Relaxed));
    let long = LONG.swap(0, Relaxed);
    let skipped = THROTTLED.swap(0, Relaxed);
    let released = SAVED.swap(0, Relaxed);
    let tag = super::sample::tag();
    tracing::info!(
        "{tag} stream report={seq} slow_frames={long} requests={requests} file_bytes={bytes} cached={cached} \
         skipped_cache_bytes={skipped} released_scratch_bytes={released}"
    );
}

#[test]
fn opt13_phase_and_duration_are_never_torn() {
    let c = AtomicU64::new(0);
    assert_eq!(unpack(c.load(Relaxed)), ("none", 0));
    for (n, us) in [(2, 300), (10, 98_000), (0, 5000)] {
        peak(&c, (us << 8) | n);
    }
    assert_eq!(unpack(c.swap(0, Relaxed)), ("texture", 98_000));
    assert_eq!(unpack(c.load(Relaxed)), ("none", 0));
}
