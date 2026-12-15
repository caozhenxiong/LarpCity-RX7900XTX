//! Opt70. Cost-ranked exact PSOs are normal worker jobs. No fabricated
//! shader state, changes to blob identity, or first-use bookkeeping.
use super::{DRAWN_COMMIT_LOW, NOT_QUEUED, PHASES_DONE, Pending, SHARED, opt65, prefetch};
use crate::host::{now_us, thread_id};
use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

pub(super) fn enabled() -> bool {
    static REQUESTED: OnceLock<bool> = OnceLock::new();
    *REQUESTED.get_or_init(|| std::env::var("LARP_OPT70_PSO").as_deref() == Ok("1"))
        && opt65::enabled()
        && crate::opt55::enabled(48)
}

pub(super) fn plan() {
    tracing::info!(
        "Opt70 pso policy exact={} retries_per_key=1 events_per_kind={LIMIT}",
        prefetch::ordered().len()
    );
}

pub(super) fn scheduled(p: &Pending, new: bool, at: u64) {
    if let Some(rank) = prefetch::rank(p.key()) {
        tracing::info!(
            "Opt70 pso event=scheduled key={} rank={rank} promoted={} at_us={at} thread={}",
            p.key(),
            u8::from(!new),
            thread_id()
        );
    }
}

// Only the progress thread resubmits. A paused worker merely sets one bit.
// Observe warmed and queue_state after the worker's release, never query
// Windows commit or take SHARED under QUEUE or on a real draw.
static DEFERRED: AtomicU32 = AtomicU32::new(0);

pub(super) fn defer(p: &Pending) {
    if p.prefetch.load(Ordering::Relaxed) == prefetch::HOT
        && enabled()
        && let Some(rank) = prefetch::rank(p.key())
    {
        DEFERRED.fetch_or(1 << rank, Ordering::Release);
    }
}

fn candidates(deferred: &AtomicU32, retried: u32, paused: bool) -> u32 {
    if paused || deferred.load(Ordering::Relaxed) == 0 {
        return 0;
    }
    deferred.swap(0, Ordering::Acquire) & !retried
}

pub(super) fn retry(retried: &mut u32) {
    let mut todo = candidates(
        &DEFERRED,
        *retried,
        DRAWN_COMMIT_LOW.load(Ordering::Relaxed),
    );
    while todo != 0 {
        let rank = todo.trailing_zeros() as usize;
        let bit = 1 << rank;
        todo &= !bit;
        if DRAWN_COMMIT_LOW.load(Ordering::Relaxed) {
            DEFERRED.fetch_or(todo | bit, Ordering::Release);
            break;
        }
        let key = &prefetch::ordered()[rank];
        let pending = SHARED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|map| map.get(key).cloned());
        let Some(p) = pending else { continue };
        if p.asked.load(Ordering::Relaxed) != u64::MAX
            || p.made.get().is_some()
            || p.queue_state.load(Ordering::Relaxed) != NOT_QUEUED
        {
            continue;
        }
        // Do not race a worker still clearing the previous compile slot.
        if p.maker.load(Ordering::Acquire) != 0 {
            DEFERRED.fetch_or(bit, Ordering::Release);
            continue;
        }
        if !super::workers() {
            continue;
        }
        *retried |= bit;
        tracing::info!(
            "Opt70 pso event=retry key={key} rank={rank} frame={}",
            crate::frame::current()
        );
        // Reuses all existing skip, identity, queue and worker commit checks.
        super::queue(&p);
    }
}

const LIMIT: u32 = 4096;
static FIRSTS: AtomicU32 = AtomicU32::new(0);
static WAITS: AtomicU32 = AtomicU32::new(0);
static MAKES: AtomicU32 = AtomicU32::new(0);

fn room(counter: &AtomicU32, event: &str) -> bool {
    let index = counter.fetch_add(1, Ordering::Relaxed);
    if index == LIMIT {
        tracing::warn!("Opt70 pso truncated event={event} limit={LIMIT}");
    }
    index < LIMIT
}

fn ordinary(p: &Pending) -> bool {
    p.base.is_none() && !p.computes()
}

fn low() -> u8 {
    u8::from(DRAWN_COMMIT_LOW.load(Ordering::Relaxed))
}

// Called once per PSO by the winning first-ask CAS. Exclude routine
// non-hinted, already-ready binds so they cannot crowd out real misses.
pub(super) fn first(p: &Pending, frame: u64, kind: u8, ready: bool) {
    if (kind == 0 && (ready || !PHASES_DONE.load(Ordering::Relaxed)))
        || !ordinary(p)
        || !enabled()
        || !room(&FIRSTS, "first")
    {
        return;
    }
    let at = now_us();
    tracing::info!(
        "Opt70 pso event=first key={} kind={kind} frame={frame} ready={} low={} begin_us={at} end_us={at} elapsed_us=0 thread={}",
        p.key(),
        u8::from(ready),
        low(),
        thread_id()
    );
}

pub(super) fn wait_begin(p: &Pending) -> Option<u64> {
    (PHASES_DONE.load(Ordering::Relaxed) && ordinary(p) && enabled()).then(now_us)
}

// [begin_us, end_us) uses the Opt57/62 clock. Merge intervals by frame
// for wall time. Multiple waiters on a worker are not separate stalls.
pub(super) fn wait(p: &Pending, frame: u64, begin: u64, owner: bool) {
    let end = now_us();
    if !room(&WAITS, "wait") {
        return;
    }
    tracing::info!(
        "Opt70 pso event=wait key={} kind={} frame={frame} ready={} low={} begin_us={begin} end_us={end} elapsed_us={} thread={} owner={}",
        p.key(),
        p.prefetch.load(Ordering::Relaxed),
        u8::from(matches!(p.made.get(), Some(Some(_)))),
        low(),
        end.saturating_sub(begin),
        thread_id(),
        u8::from(owner)
    );
}

#[derive(Clone, Copy, Default)]
struct Driver {
    elapsed: Duration,
    attempts: u32,
    refused: u32,
    blob: Option<bool>,
}

thread_local! {
    static DRIVER: Cell<Option<Driver>> = const { Cell::new(None) };
}

// Only actual creation calls in this thread's current Pending::make.
// A cache probe, an existing shared PSO and a rejected blob are not hits.
pub(in crate::pipeline) fn attempt(blob: bool, ok: bool, elapsed: Duration) {
    if let Some(mut d) = DRIVER.get() {
        d.attempts += 1;
        d.elapsed += elapsed;
        if ok {
            d.blob = Some(blob);
        } else if blob {
            d.refused += 1;
        }
        DRIVER.set(Some(d));
    }
}

pub(super) struct Make {
    begin: u64,
    frame: u64,
    outer: Option<Driver>,
}

impl Make {
    fn capture(frame: u64) -> Self {
        Self {
            begin: now_us(),
            frame,
            outer: DRIVER.replace(Some(Driver::default())),
        }
    }

    pub(super) fn begin(p: &Pending) -> Option<Self> {
        (ordinary(p)
            && (p.prefetch.load(Ordering::Relaxed) != 0 || PHASES_DONE.load(Ordering::Relaxed))
            && enabled())
        .then(|| Self::capture(crate::frame::current()))
    }

    pub(super) fn finish(self, p: &Pending, ready: bool, admitted: bool) {
        let end = now_us();
        let d = DRIVER.get().unwrap_or_default();
        let kind = p.prefetch.load(Ordering::Relaxed);
        if (kind == 0 && !ready && d.attempts == 0) || !room(&MAKES, "make") {
            return;
        }
        tracing::info!(
            "Opt70 pso event=make key={} kind={kind} frame={} ready={} low={} begin_us={} end_us={end} elapsed_us={} thread={} blob={} driver_us={} attempts={} refused={} admitted={}",
            p.key(),
            self.frame,
            u8::from(ready),
            low(),
            self.begin,
            end.saturating_sub(self.begin),
            thread_id(),
            d.blob.map_or(-1, i32::from),
            d.elapsed.as_micros(),
            d.attempts,
            d.refused,
            u8::from(admitted)
        );
    }
}

impl Drop for Make {
    fn drop(&mut self) {
        DRIVER.set(self.outer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt70_retry_is_once_per_exact_key_and_survives_commit_pause() {
        let pending = AtomicU32::new(0b011);
        assert_eq!(candidates(&pending, 0, true), 0);
        assert_eq!(candidates(&pending, 0, false), 0b011);
        pending.store(0b110, Ordering::Release);
        assert_eq!(candidates(&pending, 0b011, false), 0b100);
        assert_eq!(candidates(&pending, 0, false), 0);
    }

    #[test]
    fn opt70_driver_cost_includes_refusal_without_reporting_a_cache_hit() {
        let us = Duration::from_micros;
        let outer = Make::capture(1);
        attempt(true, false, us(12));
        {
            let _inner = Make::capture(2);
            attempt(true, true, us(200));
            assert_eq!(DRIVER.get().unwrap().blob, Some(true));
        }
        assert_eq!(DRIVER.get().unwrap().blob, None);
        attempt(false, true, us(30));
        let d = DRIVER.get().unwrap();
        assert_eq!((d.blob, d.attempts, d.refused), (Some(false), 2, 1));
        assert_eq!(d.elapsed, us(42));
        drop(outer);
        assert!(DRIVER.get().is_none());
    }
}
