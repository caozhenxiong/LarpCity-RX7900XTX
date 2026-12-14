//! Submission counters aggregate at report time. Detailed timings use the
//! existing host timebase only for diagnostic runs, outside per-step loops.
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

static WORK: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];
static ELAPSED: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];
static PEAK: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

#[derive(Clone, Copy)]
pub(super) enum Phase {
    Scan,
    Lock,
    Plan,
    Begin,
    Watch,
    Record,
    Snapshot,
    Texture,
    Upload,
    Card,
}

pub(super) struct Meter(Option<u64>);

impl Meter {
    pub(super) fn new() -> Self {
        Self((crate::opt55::enabled(48) && crate::opt55::diagnose()).then(super::now_us))
    }

    #[inline]
    pub(super) fn end(&mut self, phase: Phase) {
        if let Some(previous) = &mut self.0 {
            let now = super::now_us();
            let us = now.saturating_sub(*previous);
            let slot = phase as usize;
            ELAPSED[slot].fetch_add(us, Relaxed);
            PEAK[slot].fetch_max(us, Relaxed);
            *previous = now;
        }
    }
}

pub(super) fn count(
    summaries: bool,
    runs: usize,
    repeats: u64,
    skip_plan: bool,
    skip_block: bool,
    stale: Option<(u64, u64)>,
) {
    if !crate::opt55::enabled(48) {
        return;
    }
    let (refreshes, unique) = stale.unwrap_or_default();
    let deltas = [
        1,
        runs as u64,
        repeats,
        u64::from(summaries),
        u64::from(skip_plan),
        u64::from(skip_block),
        refreshes,
        unique,
    ];
    for (dst, delta) in WORK.iter().zip(deltas) {
        if delta != 0 {
            dst.fetch_add(delta, Relaxed);
        }
    }
}

pub(super) fn report() {
    if !crate::opt55::enabled(48) {
        return;
    }
    let [
        calls,
        lists,
        repeats,
        summaries,
        skipped_plan,
        skipped_block,
        refreshes,
        unique,
    ] = WORK.each_ref().map(|x| x.swap(0, Relaxed));
    tracing::info!(
        "Opt52 prepare calls={calls} lists={lists} repeats={repeats} summaries={summaries} skipped_plan={skipped_plan} skipped_block={skipped_block} refreshes={refreshes} unique={unique}"
    );
    if crate::opt55::diagnose() {
        for (kind, counters) in [("total", &ELAPSED), ("peak", &PEAK)] {
            let [
                scan,
                lock,
                plan,
                begin,
                watch,
                record,
                snapshot,
                texture,
                upload,
                card,
            ] = counters.each_ref().map(|x| x.swap(0, Relaxed));
            tracing::info!(
                "Opt52 timing kind={kind} scan_us={scan} lock_us={lock} plan_us={plan} begin_us={begin} watch_us={watch} record_us={record} snapshot_us={snapshot} texture_us={texture} upload_us={upload} card_us={card}"
            );
        }
    }
}
