//! Submit-local metrics. Only the outer texture call is additive. Its five
//! phases do not overlap. All other clocks are nested and must not be added
//! to their enclosing phase. The diagnostic path never waits to publish.
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard};

macro_rules! counters {
    ($($field:ident),+ $(,)?) => {
        #[derive(Clone, Copy, Default)]
        pub(crate) struct Metrics {
            $(pub(crate) $field: u64,)+
        }
        impl Metrics {
            fn merge(&mut self, peak: &mut Self, row: &Self) {
                $(
                    self.$field = self.$field.saturating_add(row.$field);
                    peak.$field = peak.$field.max(row.$field);
                )+
            }
        }
        impl std::fmt::Display for Metrics {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                $(write!(f, concat!(" ", stringify!($field), "={}"), self.$field)?;)+
                Ok(())
            }
        }
    }
}

counters! {
    calls, outer_us, mip_us, take_us, drain_us, due_us, linger_us, other_us,
    mip_calls, take_calls, drain_calls, due_calls, linger_calls,
    trim_us, evictions, evicted_bytes, mip_take_us, mip_nonempty, mip_record_us,
    mip_submit_us, mip_uploads, mip_bytes, mip_upload_subs, mip_copies, mip_copy_subs,
    mip_barriers, mip_textures, shows, shows_us, shows_made, slots, slots_us, remake_us,
    take_retry, unread, worker_waits, worker_wait_us, take_reads, take_read_us, detile_us,
    drain_uploads, drain_bytes, drain_subs, drain_textures, drain_unbind, drain_barriers,
    drain_record_us, drain_submit_us, mirrors, mirror_us, mirror_lookup_hits,
    scanned_due, due_slots, scanned_linger, by_fence, by_age, by_held, by_freed,
    linger_expired, linger_candidates, nulled,
    mip_writes, drain_writes, due_writes, keeps, same_keep, saved_retire,
    retires, retire_us, same_retire, same_retire_us,
    initialized, init_us, already, other_init, other_init_us, failed,
    trim_locks, trim_samples, trim_wait_us, ops_locks, ops_samples, ops_wait_us,
    mips_locks, mips_samples, mips_wait_us, registry_locks, registry_samples, registry_wait_us,
    publish_mips_locks, publish_mips_samples, publish_mips_wait_us,
    publish_registry_locks, publish_registry_samples, publish_registry_wait_us,
    queue_locks, queue_samples, queue_wait_us, held_locks, held_samples, held_wait_us,
    linger_locks, linger_samples, linger_wait_us, slot_locks, slot_samples, slot_wait_us,
    tx70_calls, tx70_mip_borrowed, tx70_alloc_hits, tx70_alloc_queries,
    tx70_entry_hits, tx70_slot_reused, tx70_desc_saved,
}

#[derive(Default, Clone, Copy)]
struct Row {
    id: u64,
    queue: usize,
    tid: u32,
    frame: u64,
    metrics: Metrics,
}

impl Row {
    fn emit(&self, report: u64, kind: &str, rank: usize, lost: u64) {
        tracing::info!(
            "Opt56 texture report={report} kind={kind} rank={rank} id={} queue={} frame={} tid={} lost={lost}{}",
            self.id,
            self.queue,
            self.frame,
            self.tid,
            self.metrics
        );
    }
}

#[derive(Default)]
struct Window {
    total: Row,
    peak: Row,
    tails: [Row; 4],
    count: usize,
}

impl Window {
    fn add(&mut self, row: Row) {
        self.total
            .metrics
            .merge(&mut self.peak.metrics, &row.metrics);
        // Keep whole rows, never construct a fictitious slow submission
        // from independent field peaks.
        let slot = self.tails[..self.count]
            .partition_point(|r| r.metrics.outer_us >= row.metrics.outer_us);
        if slot < self.tails.len() {
            self.count = (self.count + 1).min(self.tails.len());
            self.tails[slot..self.count].rotate_right(1);
            self.tails[slot] = row;
        }
    }
}

static WINDOW: Mutex<Option<Window>> = Mutex::new(None);
static LOST: AtomicU64 = AtomicU64::new(0);

pub(super) fn report(report: u64) {
    let (w, lost) = {
        let mut slot = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        (slot.take(), LOST.swap(0, Relaxed))
    };
    let w = w.unwrap_or_default();
    w.total.emit(report, "total", 0, lost);
    w.peak.emit(report, "peak", 0, 0);
    for (i, row) in w.tails[..w.count].iter().enumerate() {
        row.emit(report, "tail", i + 1, 0);
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum Phase {
    #[default]
    Mip,
    Take,
    Drain,
    Due,
    Linger,
    Done,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum Site {
    #[default]
    Normal,
    Trim,
    Publish,
}

#[derive(Default)]
struct Local {
    row: Row,
    start: u64,
    last: u64,
    phase: Phase,
    site: Site,
}
impl Local {
    fn boundary(&mut self, next: Phase, at: u64) {
        let us = at.saturating_sub(self.last);
        let m = &mut self.row.metrics;
        match self.phase {
            Phase::Mip => {
                m.mip_us += us;
                m.mip_calls += 1;
            }
            Phase::Take => {
                m.take_us += us;
                m.take_calls += 1;
            }
            Phase::Drain => {
                m.drain_us += us;
                m.drain_calls += 1;
            }
            Phase::Due => {
                m.due_us += us;
                m.due_calls += 1;
            }
            Phase::Linger => {
                m.linger_us += us;
                m.linger_calls += 1;
            }
            Phase::Done => {}
        }
        self.phase = next;
        self.last = at;
    }

    fn finish(&mut self, at: u64) -> Row {
        let m = &mut self.row.metrics;
        m.calls = 1;
        m.outer_us = at.saturating_sub(self.start);
        m.other_us = m
            .outer_us
            .saturating_sub(m.mip_us + m.take_us + m.drain_us + m.due_us + m.linger_us);
        self.row
    }
}

// No TLS access to another thread's worker tasks. All borrows are tiny
// arithmetic updates; never hold one over a lock, driver call or callback.
thread_local! {
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    static LOCAL: RefCell<Local> = RefCell::new(Local::default());
}

#[inline]
pub(crate) fn active() -> bool {
    ACTIVE.get()
}

#[inline]
pub(crate) fn record(f: impl FnOnce(&mut Metrics)) {
    if active() {
        LOCAL.with_borrow_mut(|s| f(&mut s.row.metrics));
    }
}

#[inline]
pub(crate) fn clock() -> Option<u64> {
    active().then(crate::host::now_us)
}

#[inline]
pub(crate) fn elapsed(start: Option<u64>, f: impl FnOnce(&mut Metrics, u64)) {
    if let Some(t) = start {
        let us = crate::host::now_us().saturating_sub(t);
        record(|m| f(m, us));
    }
}

#[inline]
pub(crate) fn phase(next: Phase) {
    if active() {
        let at = crate::host::now_us();
        LOCAL.with_borrow_mut(|s| s.boundary(next, at));
    }
}

#[inline]
pub(crate) fn site(label: Site) {
    if active() {
        LOCAL.with_borrow_mut(|s| s.site = label);
    }
}

#[inline]
pub(crate) fn descriptor_write() {
    if active() {
        LOCAL.with_borrow_mut(|s| match s.phase {
            Phase::Mip => s.row.metrics.mip_writes += 1,
            Phase::Drain => s.row.metrics.drain_writes += 1,
            Phase::Due => s.row.metrics.due_writes += 1,
            _ => {}
        });
    }
}

pub(crate) struct Scope(bool);

impl Scope {
    #[inline]
    pub(crate) fn begin(id: u64, queue: usize) -> Self {
        if !super::diagnose() {
            return Self(false);
        }
        // The host submission lock serializes these scopes.
        if active() {
            LOST.fetch_add(1, Relaxed);
            return Self(false);
        }
        LOCAL.with_borrow_mut(|s| {
            let row = Row {
                id,
                queue,
                tid: crate::host::thread_id(),
                frame: crate::frame::current(),
                ..Row::default()
            };
            let start = crate::host::now_us();
            *s = Local {
                row,
                start,
                last: start,
                ..Local::default()
            };
        });
        ACTIVE.set(true);
        Self(true)
    }
}

impl Drop for Scope {
    #[inline]
    fn drop(&mut self) {
        if self.0 {
            self.publish();
        }
    }
}

impl Scope {
    #[inline(never)]
    fn publish(&self) {
        let at = crate::host::now_us();
        ACTIVE.set(false);
        let row = LOCAL.with_borrow_mut(|s| (s.phase == Phase::Done).then(|| s.finish(at)));
        if let Some(row) = row
            && let Ok(mut w) = WINDOW.try_lock()
        {
            w.get_or_insert_with(Window::default).add(row);
        } else {
            LOST.fetch_add(1, Relaxed);
        }
    }
}

pub(crate) enum Lock {
    Mips,
    Ops,
    Registry,
    Queue,
    Held,
    Linger,
    Slot,
}

// Rotating 1/8 sample of hot locks, census on submission-level operations.
// Timings report acquisition time of sampled calls only, never extrapolated.
#[inline]
pub(crate) fn lock<T>(mutex: &Mutex<T>, kind: Lock) -> MutexGuard<'_, T> {
    if !active() {
        // MIPS contention between submissions is still relevant on the
        // caller timeline. Keep unrelated hot-path locks untouched here.
        let _wait =
            matches!(kind, Lock::Mips).then(|| crate::opt57::waiting(crate::opt57::Wait::Resource));
        return mutex.lock().unwrap_or_else(|e| e.into_inner());
    }
    let sample = LOCAL.with_borrow_mut(|s| {
        let m = &mut s.row.metrics;
        let (n, census) = match (&kind, s.site) {
            (Lock::Mips, Site::Trim) => (&mut m.trim_locks, true),
            (Lock::Mips, Site::Publish) => (&mut m.publish_mips_locks, false),
            (Lock::Registry, Site::Publish) => (&mut m.publish_registry_locks, false),
            (Lock::Mips, _) => (&mut m.mips_locks, false),
            (Lock::Ops, _) => (&mut m.ops_locks, true),
            (Lock::Registry, _) => (&mut m.registry_locks, false),
            (Lock::Queue, _) => (&mut m.queue_locks, true),
            (Lock::Held, _) => (&mut m.held_locks, false),
            (Lock::Linger, _) => (&mut m.linger_locks, true),
            (Lock::Slot, _) => (&mut m.slot_locks, false),
        };
        *n += 1;
        census || n.wrapping_add(s.row.id) % 8 == 0
    });
    if !sample {
        return mutex.lock().unwrap_or_else(|e| e.into_inner());
    }
    let wait = crate::opt57::waiting(crate::opt57::Wait::Resource);
    let start = crate::host::now_us();
    let guard = mutex.lock().unwrap_or_else(|e| e.into_inner());
    let us = crate::host::now_us().saturating_sub(start);
    drop(wait);
    LOCAL.with_borrow_mut(|s| {
        let m = &mut s.row.metrics;
        let (samples, total) = match (kind, s.site) {
            (Lock::Mips, Site::Trim) => (&mut m.trim_samples, &mut m.trim_wait_us),
            (Lock::Mips, Site::Publish) => {
                (&mut m.publish_mips_samples, &mut m.publish_mips_wait_us)
            }
            (Lock::Registry, Site::Publish) => (
                &mut m.publish_registry_samples,
                &mut m.publish_registry_wait_us,
            ),
            (Lock::Mips, _) => (&mut m.mips_samples, &mut m.mips_wait_us),
            (Lock::Ops, _) => (&mut m.ops_samples, &mut m.ops_wait_us),
            (Lock::Registry, _) => (&mut m.registry_samples, &mut m.registry_wait_us),
            (Lock::Queue, _) => (&mut m.queue_samples, &mut m.queue_wait_us),
            (Lock::Held, _) => (&mut m.held_samples, &mut m.held_wait_us),
            (Lock::Linger, _) => (&mut m.linger_samples, &mut m.linger_wait_us),
            (Lock::Slot, _) => (&mut m.slot_samples, &mut m.slot_wait_us),
        };
        *samples += 1;
        *total += us;
    });
    guard
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt56_phase_partition_with_and_without_drain() {
        for drain in [false, true] {
            let mut s = Local {
                start: 10,
                last: 10,
                ..Local::default()
            };
            s.boundary(Phase::Take, 15);
            if drain {
                s.boundary(Phase::Drain, 18);
            }
            s.boundary(Phase::Due, 24);
            s.boundary(Phase::Linger, 26);
            s.boundary(Phase::Done, 30);
            let m = s.finish(31).metrics;
            assert_eq!(m.outer_us, 21);
            assert_eq!(m.other_us, 1);
            assert_eq!(
                m.mip_us + m.take_us + m.drain_us + m.due_us + m.linger_us + m.other_us,
                m.outer_us
            );
            assert_eq!(m.drain_calls, u64::from(drain));
            assert_eq!(m.drain_us, if drain { 6 } else { 0 });
            assert_eq!(
                (m.mip_calls, m.take_calls, m.due_calls, m.linger_calls),
                (1, 1, 1, 1)
            );
        }
    }

    #[test]
    fn opt56_tails_are_whole_submissions_and_reset_together() {
        let mut w = Window::default();
        for (id, mip, take) in [
            (1, 3, 9),
            (2, 10, 1),
            (3, 1, 4),
            (4, 3, 5),
            (5, 2, 1),
            (6, 8, 5),
        ] {
            let metrics = Metrics {
                calls: 1,
                outer_us: mip + take,
                mip_us: mip,
                take_us: take,
                ..Metrics::default()
            };
            w.add(Row {
                id,
                metrics,
                ..Row::default()
            });
        }
        let flushed = std::mem::take(&mut w);
        assert_eq!(flushed.total.metrics.calls, 6);
        assert_eq!(flushed.total.metrics.outer_us, 52);
        assert_eq!(flushed.peak.metrics.mip_us, 10);
        assert_eq!(flushed.peak.metrics.take_us, 9);
        assert_eq!(flushed.peak.metrics.outer_us, 13);
        assert_eq!(flushed.tails.map(|r| r.id), [6, 1, 2, 4]);
        assert_eq!(flushed.tails[0].metrics.take_us, 5);
        assert_eq!(
            (w.count, w.total.metrics.calls, w.peak.metrics.take_us),
            (0, 0, 0)
        );
    }

    #[test]
    fn opt56_sampled_locks_stay_in_their_scope() {
        let mutex = Mutex::new(());
        assert!(!active());
        let previous = LOCAL.replace(Local::default());
        drop(lock(&mutex, Lock::Registry));
        ACTIVE.set(true);
        site(Site::Publish);
        for _ in 0..16 {
            drop(lock(&mutex, Lock::Registry));
        }
        site(Site::Normal);
        drop(lock(&mutex, Lock::Queue));
        descriptor_write();
        phase(Phase::Due);
        descriptor_write();
        // A worker must not be charged to this submission.
        std::thread::spawn(|| {
            assert!(!active());
            record(|m| m.due_writes += 1);
        })
        .join()
        .unwrap();
        ACTIVE.set(false);
        descriptor_write();
        let m = LOCAL.replace(previous).row.metrics;
        assert_eq!(
            (m.publish_registry_locks, m.publish_registry_samples),
            (16, 2)
        );
        assert_eq!((m.registry_locks, m.registry_samples), (0, 0));
        assert_eq!((m.queue_locks, m.queue_samples), (1, 1));
        assert_eq!((m.mip_writes, m.due_writes), (1, 1));
    }
}
