//! Admission and teardown of *optional* texture creation. Storage lanes
//! also own required game work, so never join a lane or clear its queue.
//! The scope ends only after the private resource reaches OPS (or drops).
use super::{LIVE, MASK};
use crate::{cardmem, host};
use std::sync::OnceLock;
use std::sync::atomic::{
    AtomicU64,
    Ordering::{AcqRel, Acquire, Relaxed, Release},
};

const CLOSED: u64 = 1 << 63;
static PUBLISHERS: AtomicU64 = AtomicU64::new(0);
static BEGIN: OnceLock<std::time::Instant> = OnceLock::new();
static CANCELED: AtomicU64 = AtomicU64::new(0);
static DRAINED: AtomicU64 = AtomicU64::new(0);

pub(super) fn enabled() -> bool {
    static ACTIVE: OnceLock<bool> = OnceLock::new();
    let Some(device) = host::host_if_initialized() else {
        return false;
    };
    *ACTIVE.get_or_init(|| {
        cfg!(windows)
            && !cfg!(feature = "diagnostics")
            && std::env::var("LARP_OPT61_DRAIN").as_deref() == Ok("1")
            && device.opt24_adapter()
    })
}

pub(crate) struct Publisher<'a>(&'a AtomicU64);

impl Drop for Publisher<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Release);
    }
}

fn enter(state: &AtomicU64) -> Option<Publisher<'_>> {
    state
        .fetch_update(AcqRel, Acquire, |old| (old < CLOSED - 1).then(|| old + 1))
        .ok()
        .map(|_| Publisher(state))
}

pub(super) fn publisher() -> Option<Publisher<'static>> {
    enter(&PUBLISHERS)
}

fn snapshot(phase: &str, report: u64) {
    let live = LIVE.load(Relaxed);
    let active = PUBLISHERS.load(Acquire) & !CLOSED;
    let elapsed = BEGIN.get().map_or(0, |start| start.elapsed().as_micros());
    let (used, limit) = host::system_commit().unwrap_or_default();
    let (retired, reaper) = host::retirement_snapshot61();
    let (vram, budget) = cardmem::last_figures().map_or((0, 0), |f| (f.used, f.budget));
    tracing::info!(
        "Opt61 lifecycle phase={phase} report={report} active={active} live={} live_bytes={} retired={retired} \
         finished={} system_used={used} system_limit={limit} elapsed_us={elapsed} canceled={} started={} \
         reaper_bytes={reaper} private_bytes={} ram_available={} vram_used={vram} vram_budget={budget} drained={}",
        live >> 32,
        live & MASK,
        host::finished(),
        CANCELED.load(Relaxed),
        host::started(),
        host::private_bytes(),
        host::available_physical_ram().unwrap_or_default(),
        DRAINED.load(Acquire)
    );
}

pub(super) fn report(report: u64) {
    if enabled() {
        snapshot(if BEGIN.get().is_some() { "closing" } else { "window" }, report);
    }
}

/// Close atomically before any suspend callback can issue new requests.
/// Required uploads keep the original synchronous first-use fallback.
pub fn begin_opt61() {
    if enabled() && PUBLISHERS.fetch_or(CLOSED, AcqRel) & CLOSED == 0 {
        BEGIN.get_or_init(std::time::Instant::now);
        snapshot("begin", 0);
    }
}

/// Called on the suspend worker after save callbacks, outside all HLE
/// locks. A driver stall cannot block the existing shutdown watchdog.
/// Never advance FINISHED or manually reclaim a submitted resource. Let
/// the existing fence/retire path release published work, and sample its
/// progress against a fixed watermark rather than chasing new submits.
pub fn drain_opt61() {
    if BEGIN.get().is_none() {
        return;
    }
    let target = host::started();
    let start = std::time::Instant::now();
    let mut cleared = false;
    loop {
        if !cleared && PUBLISHERS.load(Acquire) == CLOSED
            && let Some(canceled) = crate::mips::cancel_private61()
        {
            CANCELED.store(canceled as u64, Relaxed);
            cleared = true;
        }
        if cleared && LIVE.load(Acquire) == 0 && host::finished() >= target {
            DRAINED.store(1, Release);
            snapshot("drained", 0);
            return;
        }
        if start.elapsed() >= std::time::Duration::from_millis(16) {
            snapshot("timeout", 0);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// The deadline can win while suspend is still running. Report what was
/// observed, without taking GPU locks or forcing an unsafe final drain.
pub fn finish_opt61() {
    if BEGIN.get().is_some() {
        snapshot("finish", 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt61_close_stops_new_work_and_counts_until_publication() {
        let state = AtomicU64::new(0);
        let first = enter(&state).unwrap();
        let second = enter(&state).unwrap();
        assert_eq!(state.fetch_or(CLOSED, AcqRel), 2);
        assert!(enter(&state).is_none());
        drop(second);
        assert_eq!(state.load(Acquire), CLOSED + 1);
        drop(first);
        assert_eq!(state.load(Acquire), CLOSED);
        assert!(enter(&state).is_none());
    }

    #[test]
    fn opt61_close_and_publish_are_not_separate_checks() {
        let state = AtomicU64::new(0);
        let published = AtomicU64::new(0);
        std::thread::scope(|scope| {
            let permit = enter(&state).unwrap();
            scope.spawn(|| {
                state.fetch_or(CLOSED, AcqRel);
                while state.load(Acquire) != CLOSED {
                    std::thread::yield_now();
                }
                assert_eq!(published.load(Relaxed), 1);
                assert!(enter(&state).is_none());
            });
            published.store(1, Relaxed);
            drop(permit);
        });
    }
}
