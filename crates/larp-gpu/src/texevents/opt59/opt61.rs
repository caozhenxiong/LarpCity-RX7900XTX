//! Admission and teardown of *optional* texture creation. Storage lanes
//! also own required game work, so never join a lane or clear its queue.
//! The scope ends only after the private resource reaches OPS (or drops).
use super::{LIVE, MASK};
use crate::{cardmem, host};
use std::sync::OnceLock;
use std::sync::atomic::{
    AtomicU64,
    Ordering::{AcqRel, Acquire, Release},
};
use std::time::{Duration, Instant};

const CLOSED: u64 = 1 << 63;
static PUBLISHERS: AtomicU64 = AtomicU64::new(0);
static BEGIN: OnceLock<std::time::Instant> = OnceLock::new();

// A successful observation is local to numbered submissions through this
// watermark. FINISHED may precede bury(), and later submissions can run.
static OBSERVATION: OnceLock<Observation> = OnceLock::new();
struct Observation {
    target: u64,
    at: Instant,
    attempt: OnceLock<(Attempt, u128)>,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Attempt {
    SkipDeadline,
    Publishers,
    Contended,
    Cleared(usize),
}

fn cleanup(remaining: Duration, publishers: u64, cancel: impl FnOnce() -> Option<usize>) -> Attempt {
    // This is a skip threshold, not a sleep or a promise about driver time.
    if remaining <= Duration::from_millis(16) {
        Attempt::SkipDeadline
    } else if publishers != CLOSED {
        Attempt::Publishers
    } else {
        cancel().map_or(Attempt::Contended, Attempt::Cleared)
    }
}

fn outcome(
    target: Option<u64>,
    attempt: Option<Attempt>,
    active: u64,
    live: u64,
    finished: u64,
    callback_done: bool,
    deadline: bool,
) -> (&'static str, bool) {
    if !callback_done {
        return (if deadline { "callback_deadline" } else { "not_observed" }, false);
    }
    let Some(target) = target else { return ("observation_pending", false) };
    match attempt {
        None => (if deadline { "cleanup_deadline" } else { "cleanup_pending" }, false),
        Some(Attempt::SkipDeadline) => ("budget_skip", false),
        Some(Attempt::Publishers) => ("publishers_busy", false),
        Some(Attempt::Contended) => ("ops_busy", false),
        Some(Attempt::Cleared(_)) if active != 0 => ("publishers_busy", false),
        Some(Attempt::Cleared(_)) if live != 0 => ("private_live", false),
        Some(Attempt::Cleared(_)) if finished < target => ("target_pending", false),
        Some(Attempt::Cleared(_)) => ("target_met", true),
    }
}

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

fn snapshot(phase: &str, report: u64, deadline: bool, callback_done: bool) {
    // Read immutable attempt state before sampling activity. A deadline
    // racing cleanup can report pending but cannot mix a late success
    // flag with measurements taken before that success.
    let observation = OBSERVATION.get();
    let done = observation.and_then(|x| x.attempt.get().copied());
    let attempt = done.map(|x| x.0);
    let target = observation.map(|x| x.target);
    let canceled = if let Some(Attempt::Cleared(n)) = attempt { n } else { 0 };
    let cleanup_us = done.map_or_else(|| observation.map_or(0, |x| x.at.elapsed().as_micros()), |x| x.1);
    let active = PUBLISHERS.load(Acquire) & !CLOSED;
    let live = LIVE.load(Acquire);
    let finished = host::finished();
    let started = host::started();
    let (reason, drained) = outcome(target, attempt, active, live, finished, callback_done, deadline);
    let elapsed = BEGIN.get().map_or(0, |start| start.elapsed().as_micros());
    let system = host::system_commit();
    let (used, limit) = system.unwrap_or_default();
    let (retired, reaper) = host::retirement_snapshot61();
    let figures = cardmem::last_figures();
    let (vram, budget) = figures.map_or((0, 0), |f| (f.used, f.budget));
    let private = host::private_bytes();
    let ram = host::available_physical_ram();
    tracing::info!(
        "Opt61 lifecycle phase={phase} report={report} active={active} live={} live_bytes={} retired={retired} \
         finished={finished} system_used={used} system_limit={limit} elapsed_us={elapsed} canceled={canceled} started={started} \
         reaper_bytes={reaper} private_bytes={private} ram_available={} vram_used={vram} vram_budget={budget} drained={} \
         target_valid={} target={} after_target={} callback_done={} deadline={} cleanup_us={cleanup_us} reason={reason} \
         ram_valid={} private_valid={} system_valid={} vram_valid={}",
        live >> 32,
        live & MASK,
        ram.unwrap_or_default(),
        u8::from(drained),
        u8::from(target.is_some()),
        target.unwrap_or_default(),
        target.map_or(0, |t| started.saturating_sub(t)),
        u8::from(callback_done),
        u8::from(deadline),
        u8::from(ram.is_some()),
        u8::from(private != 0),
        u8::from(system.is_some()),
        u8::from(figures.is_some())
    );
}

pub(super) fn report(report: u64) {
    if enabled() {
        snapshot(if BEGIN.get().is_some() { "closing" } else { "window" }, report, false, OBSERVATION.get().is_some());
    }
}

/// Close atomically before any suspend callback can issue new requests.
/// Required uploads keep the original synchronous first-use fallback.
pub fn begin_opt61() {
    if enabled() && PUBLISHERS.fetch_or(CLOSED, AcqRel) & CLOSED == 0 {
        BEGIN.get_or_init(std::time::Instant::now);
        snapshot("begin", 0, false, false);
    }
}

/// Called on the suspend worker after save callbacks, outside all HLE
/// locks. A driver stall cannot block the existing shutdown watchdog.
/// Never advance FINISHED or manually reclaim a submitted resource. Let
/// the existing fence/retire path release published work, and sample its
/// progress against a fixed watermark rather than chasing new submits.
pub fn drain_opt61(remaining: Duration) {
    if BEGIN.get().is_none() {
        return;
    }
    let observation = OBSERVATION.get_or_init(|| Observation {
        target: host::started(),
        at: Instant::now(),
        attempt: OnceLock::new(),
    });
    observation.attempt.get_or_init(|| {
        let attempt = cleanup(remaining, PUBLISHERS.load(Acquire), crate::mips::cancel_private61);
        (attempt, observation.at.elapsed().as_micros())
    });
    if remaining > Duration::from_millis(16) {
        snapshot("observed", 0, false, true);
    }
}

/// The deadline can win while suspend is still running. Report what was
/// observed, without taking GPU locks or forcing an unsafe final drain.
pub fn finish_opt61(deadline: bool, callback_done: bool) {
    if BEGIN.get().is_some() {
        snapshot("finish", 0, deadline, callback_done);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering::Relaxed;

    #[test]
    fn opt61_cleanup_no_retry_and_no_wait_near_deadline() {
        let spare = Duration::from_millis(17);
        assert_eq!(cleanup(Duration::from_millis(16), CLOSED, || panic!()), Attempt::SkipDeadline);
        assert_eq!(cleanup(spare, CLOSED + 1, || panic!()), Attempt::Publishers);
        assert_eq!(cleanup(spare, CLOSED, || None), Attempt::Contended);
        assert_eq!(cleanup(spare, CLOSED, || Some(4)), Attempt::Cleared(4));
    }

    #[test]
    fn opt61_numbered_target_is_distinct_from_cleanup_and_deadline() {
        let cleared = Some(Attempt::Cleared(3));
        assert_eq!(outcome(None, None, 0, 0, 99, false, true), ("callback_deadline", false));
        assert_eq!(outcome(Some(8), None, 0, 0, 9, true, true), ("cleanup_deadline", false));
        assert_eq!(outcome(Some(8), cleared, 0, 1, 9, true, false), ("private_live", false));
        assert_eq!(outcome(Some(8), cleared, 0, 0, 7, true, false), ("target_pending", false));
        assert_eq!(outcome(Some(8), cleared, 0, 0, 8, true, false), ("target_met", true));
        assert_eq!(outcome(Some(0), cleared, 0, 0, 0, true, false), ("target_met", true));
    }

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
