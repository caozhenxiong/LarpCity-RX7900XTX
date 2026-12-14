//! Opt65. Exact graphics hints and real first-use observations remain separate.
//! No instrumentation on a draw that has already asked and is ready.
use super::{Pending, SHARED, prefetch};
use std::collections::HashSet;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

pub(in crate::pipeline) fn enabled() -> bool {
    static ACTIVE: OnceLock<bool> = OnceLock::new();
    if let Some(&active) = ACTIVE.get() {
        return active;
    }
    let Some(host) = crate::host::host_if_initialized() else {
        return false;
    };
    *ACTIVE.get_or_init(|| {
        cfg!(windows)
            && !cfg!(feature = "diagnostics")
            && std::env::var("LARP_OPT65_PSO").as_deref() == Ok("1")
            && host.opt24_adapter()
    })
}

static FIRST_READY: AtomicU64 = AtomicU64::new(0);
static FIRST_LATE: AtomicU64 = AtomicU64::new(0);
static MESH_REUSE: AtomicU64 = AtomicU64::new(0);

pub(in crate::pipeline) fn mesh_reused() {
    MESH_REUSE.fetch_add(1, Relaxed);
}

#[derive(Default)]
struct Waits {
    count: AtomicU64,
    total: AtomicU64,
    max: AtomicU64,
}

impl Waits {
    fn add(&self, us: u64) -> u64 {
        self.total.fetch_add(us, Relaxed);
        self.max.fetch_max(us, Relaxed);
        self.count.fetch_add(1, Relaxed)
    }
}

static WAITS: Waits = Waits {
    count: AtomicU64::new(0),
    total: AtomicU64::new(0),
    max: AtomicU64::new(0),
};

fn ready(p: &Pending) -> bool {
    matches!(p.made.get(), Some(Some(_)))
}

pub(super) fn event(event: &str, p: &Pending, frame: u64, us: u64) {
    record(event, p, frame, us, ready(p));
}

fn record(event: &str, p: &Pending, frame: u64, us: u64, ready: bool) {
    let kind = p.prefetch.load(Relaxed);
    let low = u8::from(super::DRAWN_COMMIT_LOW.load(Relaxed));
    let ready = u8::from(ready);
    tracing::info!(
        "Opt65 pso event={event} key={} kind={kind} frame={frame} ready={ready} elapsed_us={us} low={low}",
        p.key()
    );
}

pub(super) fn begin(p: &Pending) -> Option<Instant> {
    (p.prefetch.load(Relaxed) != 0 && enabled()).then(Instant::now)
}

pub(super) fn published(p: &Pending, elapsed: Duration) {
    event("published", p, crate::frame::current(), elapsed.as_micros() as u64);
}

// Called only by the winner of the first real request's compare_exchange.
// The exact-key counters deliberately exclude speculative related/live hits.
pub(super) fn first(p: &Pending, frame: u64, ready: bool) {
    let kind = p.prefetch.load(Relaxed);
    if kind == 0 || !enabled() {
        return;
    }
    if kind == prefetch::HOT {
        (if ready { &FIRST_READY } else { &FIRST_LATE }).fetch_add(1, Relaxed);
    }
    record("first", p, frame, 0, ready);
}

// Aggregate full blocking waits on ordinary graphics PSOs after loading,
// including keys outside the hints. Bound detailed records independently.
pub(super) fn wait(p: &Pending, frame: u64, elapsed: Duration) {
    if !super::PHASES_DONE.load(Relaxed) || p.base.is_some() || p.computes() || !enabled() {
        return;
    }
    let us = elapsed.as_micros() as u64;
    let index = WAITS.add(us);
    if index < 64 || p.prefetch.load(Relaxed) == prefetch::HOT || us >= 250_000 {
        event("wait", p, frame, us);
    }
}

pub(super) fn report(report: u64, keys: &HashSet<String>) {
    // At most 24 lookups. Never take this lock from ready() or a worker.
    let resident = {
        let shared = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        shared.as_ref().map_or(0, |all| {
            keys.iter().filter(|key| all.get(*key).is_some_and(|p| ready(p))).count()
        })
    };
    tracing::info!(
        "Opt65 summary report={report} exact={} resident={resident} first_ready={} first_late={} waits={} wait_us={} max_us={} mesh_reuse={}",
        keys.len(),
        FIRST_READY.load(Relaxed),
        FIRST_LATE.load(Relaxed),
        WAITS.count.load(Relaxed),
        WAITS.total.load(Relaxed),
        WAITS.max.load(Relaxed),
        MESH_REUSE.load(Relaxed),
    );
}

// The final partial window may include long stalls. Never enter the shared
// pipeline map at teardown. Keep residency from the last periodic report.
pub(in crate::pipeline) fn finish() {
    if enabled() {
        tracing::info!(
            "Opt65 totals first_ready={} first_late={} waits={} wait_us={} max_us={} mesh_reuse={}",
            FIRST_READY.load(Relaxed),
            FIRST_LATE.load(Relaxed),
            WAITS.count.load(Relaxed),
            WAITS.total.load(Relaxed),
            WAITS.max.load(Relaxed),
            MESH_REUSE.load(Relaxed),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt65_worker_waits_are_counted_independently_of_the_log_limit() {
        let waits = Waits::default();
        std::thread::scope(|scope| {
            for cost in [1, 2, 1_000, 500_000] {
                let waits = &waits;
                scope.spawn(move || {
                    for _ in 0..64 {
                        waits.add(cost);
                    }
                });
            }
        });
        assert_eq!(waits.count.load(Relaxed), 256);
        assert_eq!(waits.total.load(Relaxed), 64 * 501_003);
        assert_eq!(waits.max.load(Relaxed), 500_000);
    }
}
