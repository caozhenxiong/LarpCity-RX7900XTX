//! Opt57. Attribute CPU intervals only to scoped waits on the calling thread.
//! No trace emission on a submission path. All timestamps use host::now_us.
use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use crate::host::now_us;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Kind {
    #[default]
    Sync,
    Late,
    Own,
}

#[derive(Clone, Copy)]
#[repr(usize)]
pub(crate) enum Wait {
    Most,
    Fence,
    Frame,
    Worker,
    Resource,
    Relay,
    PipelineWait,
    PipelineMake,
}

const N: usize = 8;
type Durations = [u64; N];

// Credit each microsecond once. If waits are nested, the first active class
// above takes priority. A boundary clips any open interval to this segment.
#[derive(Default)]
struct Clock {
    depth: [u32; N],
    last: u64,
    us: Durations,
}
impl Clock {
    fn advance(&mut self, at: u64) {
        if let Some(i) = self.depth.iter().position(|&n| n != 0) {
            self.us[i] += at.saturating_sub(self.last);
        }
        self.last = at;
    }
    fn boundary(&mut self, at: u64) -> Durations {
        self.advance(at);
        std::mem::take(&mut self.us)
    }
    fn switch(&mut self, reason: Wait, enter: bool, at: u64) {
        self.advance(at);
        let d = &mut self.depth[reason as usize];
        if enter {
            *d += 1;
        } else {
            *d = d.saturating_sub(1);
        }
    }
}

#[derive(Default, Clone, Copy)]
struct Stamp {
    key: u64,
    at: u64,
}
#[derive(Clone, Copy, Default)]
pub(crate) struct Marks {
    pub(crate) id: u64,
    pub(crate) submit: u64,
    pub(crate) lock_begin: u64,
    pub(crate) locked: u64,
    pub(crate) ready: u64,
    pub(crate) released: u64,
}
#[derive(Clone, Copy, Default)]
struct Row {
    seq: u64,
    frame: u64,
    thread: u32,
    queue: usize,
    kind: Kind,
    enter_report: u64,
    enter: u64,
    swept: u64,
    guarded: u64,
    sent: u64,
    join_start: u64,
    join_end: u64,
    returned: u64,
    marks: Marks,
    prev_thread: Stamp,
    prev_enter: Stamp,
    prev_sent: Stamp,
    gap_waits: Durations,
    body_waits: Durations,
}
fn gap(now: u64, prev: Stamp) -> u64 {
    if prev.key == 0 {
        0
    } else {
        now.saturating_sub(prev.at)
    }
}
impl Row {
    fn scores(&self) -> [u64; 3] {
        [
            self.returned.saturating_sub(self.enter),
            gap(self.enter, self.prev_thread),
            gap(self.enter, self.prev_enter).max(gap(self.sent, self.prev_sent)),
        ]
    }
    fn complete(&self) -> bool {
        let m = &self.marks;
        m.id != 0
            && [
                self.enter,
                m.submit,
                self.swept,
                self.guarded,
                m.lock_begin,
                m.locked,
                m.ready,
                self.sent,
                m.released,
                self.returned,
            ]
            .is_sorted()
    }
    fn emit(&self, report: u64) {
        let kind = match self.kind {
            Kind::Late => "late",
            Kind::Sync => "sync",
            Kind::Own => "own",
        };
        let m = &self.marks;
        let [
            most,
            fence,
            frame,
            worker,
            resource,
            relay,
            pso_wait,
            pso_make,
        ] = self.gap_waits;
        let [
            body_most,
            body_fence,
            body_frame,
            body_worker,
            body_resource,
            body_relay,
            body_pso_wait,
            body_pso_make,
        ] = self.body_waits;
        let gap_us = gap(self.enter, self.prev_thread);
        let known: u64 = self.gap_waits.iter().sum();
        let unknown = gap_us.saturating_sub(known);
        tracing::info!(
            "Opt57 timeline report={report} seq={} id={} thread={} queue={} kind={kind} frame={} enter_report={} \
             outer_enter_us={} submit_enter_us={} sweep_end_us={} guard_end_us={} lock_begin_us={} locked_us={} \
             ready_us={} sent_us={} join_begin_us={} join_end_us={} released_us={} outer_return_us={} \
             prev_thread_id={} prev_return_us={} thread_gap_us={gap_us} known_us={known} unknown_us={unknown} \
             gap_most_us={most} gap_fence_us={fence} gap_frame_us={frame} gap_worker_us={worker} gap_resource_us={resource} gap_relay_us={relay} gap_pso_wait_us={pso_wait} gap_pso_make_us={pso_make} \
             prev_queue_seq={} prev_queue_enter_us={} queue_gap_us={} prev_sent_id={} prev_sent_us={} send_gap_us={} \
             body_most_us={body_most} body_fence_us={body_fence} body_frame_us={body_frame} body_worker_us={body_worker} \
             body_resource_us={body_resource} body_relay_us={body_relay} body_pso_wait_us={body_pso_wait} body_pso_make_us={body_pso_make} hold_us={} lock_wait_us={} post_release_us={} texture_applicable={}",
            self.seq,
            m.id,
            self.thread,
            self.queue,
            self.frame,
            self.enter_report,
            self.enter,
            m.submit,
            self.swept,
            self.guarded,
            m.lock_begin,
            m.locked,
            m.ready,
            self.sent,
            self.join_start,
            self.join_end,
            m.released,
            self.returned,
            self.prev_thread.key,
            self.prev_thread.at,
            self.prev_enter.key,
            self.prev_enter.at,
            gap(self.enter, self.prev_enter),
            self.prev_sent.key,
            self.prev_sent.at,
            gap(self.sent, self.prev_sent),
            m.released - m.locked,
            m.locked - m.lock_begin,
            self.returned - m.released,
            u8::from(self.kind != Kind::Own)
        );
    }
}

#[derive(Default)]
struct Thread {
    clock: Clock,
    depth: u32,
    nested: u64,
    prev: Stamp,
    row: Row,
}
thread_local! {
    static STATE: RefCell<Thread> = RefCell::new(Thread::default());
}

#[must_use]
pub(crate) struct Waiting {
    reason: Option<Wait>,
    start: u64,
    pipeline: Option<(u64, u128)>,
    _tracked: Option<crate::opt62::Open>,
}
pub(crate) fn pipeline(making: bool, frame: u64, key: &str) -> Option<Waiting> {
    if !crate::opt62::enabled() {
        return None;
    }
    let mut scope = waiting(if making {
        Wait::PipelineMake
    } else {
        Wait::PipelineWait
    });
    if key.len() == 32
        && let Ok(hash) = u128::from_str_radix(key, 16)
    {
        scope.pipeline = Some((frame, hash));
    }
    Some(scope)
}
#[inline]
pub(crate) fn waiting(reason: Wait) -> Waiting {
    if !crate::opt56::diagnose() {
        return Waiting {
            reason: None,
            start: 0,
            pipeline: None,
            _tracked: None,
        };
    }
    let tracked = crate::opt62::open();
    let start = now_us();
    STATE.with_borrow_mut(|s| s.clock.switch(reason, true, start));
    Waiting {
        reason: Some(reason),
        start,
        pipeline: None,
        _tracked: tracked,
    }
}
impl Drop for Waiting {
    fn drop(&mut self) {
        if let Some(reason) = self.reason {
            let end = now_us();
            STATE.with_borrow_mut(|s| s.clock.switch(reason, false, end));
            if matches!(reason, Wait::PipelineMake | Wait::PipelineWait) {
                crate::opt62::pipeline(
                    self.start,
                    end,
                    matches!(reason, Wait::PipelineMake),
                    self.pipeline,
                );
            } else {
                crate::opt62::wait(self.start, end);
            }
        }
    }
}

#[must_use]
pub(crate) struct Outer(bool, Option<crate::opt62::Open>);
#[inline]
pub(crate) fn outer(kind: Kind, queue: usize) -> Outer {
    if !crate::opt56::diagnose() {
        return Outer(false, None);
    }
    let tracked = crate::opt62::open();
    STATE.with_borrow_mut(|s| {
        s.depth += 1;
        if s.depth != 1 {
            s.nested += 1;
            return;
        }
        // The predecessor is assigned in entry order, never inferred from
        // submission IDs or from whichever rows survived tail selection.
        let (entry, prev_enter, enter_report) = {
            let mut w = capture().lock().unwrap_or_else(|e| e.into_inner());
            w.serial += 1;
            let entry = Stamp {
                key: w.serial,
                at: now_us(),
            };
            let prev = std::mem::replace(&mut w.queues[queue], entry);
            (entry, prev, w.report)
        };
        let waits = s.clock.boundary(entry.at);
        s.row = Row {
            seq: entry.key,
            enter: entry.at,
            frame: crate::frame::current(),
            thread: crate::host::thread_id(),
            queue,
            kind,
            enter_report,
            prev_enter,
            prev_thread: s.prev,
            gap_waits: if s.prev.key != 0 { waits } else { [0; N] },
            ..Row::default()
        };
    });
    Outer(true, tracked)
}
impl Drop for Outer {
    fn drop(&mut self) {
        if !self.0 {
            return;
        }
        STATE.with_borrow_mut(|s| {
            s.depth -= 1;
            if s.depth != 0 {
                return;
            }
            let mut row = std::mem::take(&mut s.row);
            let nested = std::mem::take(&mut s.nested);
            row.returned = now_us();
            row.body_waits = s.clock.boundary(row.returned);
            let complete = nested == 0 && row.complete();
            if complete {
                crate::opt62::call(
                    row.thread,
                    row.queue,
                    row.marks,
                    row.prev_thread.at,
                    row.prev_enter.at,
                    row.enter,
                    row.returned,
                    row.gap_waits.iter().sum(),
                );
            } else if self.1.is_some() {
                crate::opt62::incomplete();
            }
            // The interval is published or explicitly lost. Contention
            // for the independent Opt57 history must not keep it open.
            drop(self.1.take());
            let mut w = capture().lock().unwrap_or_else(|e| e.into_inner());
            if !complete {
                w.top.nested += nested;
                w.top.incomplete += 1;
                s.prev = Stamp::default();
            } else {
                s.prev = Stamp {
                    key: row.marks.id,
                    at: row.returned,
                };
                if row.marks.released > w.last.at {
                    w.last = Stamp {
                        key: row.marks.id,
                        at: row.marks.released,
                    };
                }
                let report = w.report;
                w.top.add(row, report);
            }
        });
    }
}
#[inline]
fn mark(f: impl FnOnce(&mut Row)) {
    if crate::opt56::diagnose() {
        STATE.with_borrow_mut(|s| {
            if s.depth == 1 {
                f(&mut s.row);
            }
        });
    }
}
pub(crate) fn swept() {
    mark(|r| r.swept = now_us());
}
pub(crate) fn guarded() {
    mark(|r| r.guarded = now_us());
}
pub(crate) fn join_start() {
    mark(|r| r.join_start = now_us());
}
pub(crate) fn join_end() {
    mark(|r| r.join_end = now_us());
}
pub(crate) fn released(marks: Marks) {
    mark(|r| r.marks = marks);
}

// All callers still own Host::submitted here, so both fields belong to the
// same preceding queue submission. No monitor lock is taken inside it.
static LAST_ID: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static LAST_SENT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
pub(crate) fn sent(id: u64) {
    mark(|r| {
        let at = now_us();
        r.prev_sent = Stamp {
            key: LAST_ID[r.queue].swap(id, Relaxed),
            at: LAST_SENT[r.queue].swap(at, Relaxed),
        };
        r.sent = at;
    });
}

// Independently retain the longest bodies, thread gaps and queue gaps.
// A long interval on an idle worker cannot evict every slow submission.
const KEEP: usize = 8;
#[derive(Default)]
struct Top {
    tails: [[Row; KEEP]; 3],
    floor: [usize; 3],
    calls: u64,
    nested: u64,
    incomplete: u64,
    crossed: u64,
}
impl Top {
    fn add(&mut self, row: Row, report: u64) {
        self.calls += 1;
        self.crossed += u64::from(row.enter_report != report);
        for (i, score) in row.scores().into_iter().enumerate() {
            let set = &mut self.tails[i];
            let index = self.floor[i];
            if set[index].seq == 0 || score > set[index].scores()[i] {
                set[index] = row;
                self.floor[i] = set
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, r)| (r.seq != 0, r.scores()[i]))
                    .map_or(0, |(j, _)| j);
            }
        }
    }
}

// A moving 12-frame pre-roll, this window's maximum and the previous
// window's pending tail are independent. A new maximum replaces the anchor
// even while gathering the old maximum's post-roll.
#[derive(Clone, Copy, Default)]
struct Frame {
    report: u64,
    seq: u64,
    number: u64,
    at: u64,
    us: u32,
    last: Stamp,
}
const SIDE: usize = 12;
#[derive(Default)]
struct Context {
    rows: [Frame; SIDE * 2 + 1],
    after: usize,
}
impl Context {
    fn anchor(&self) -> Frame {
        self.rows[SIDE]
    }
    fn extend(&mut self, f: Frame) {
        if self.anchor().seq != 0 && self.after < SIDE {
            self.after += 1;
            self.rows[SIDE + self.after] = f;
        }
    }
    fn emit(&self, emit_report: u64, final_flush: bool) {
        let anchor = self.anchor();
        if anchor.seq == 0 {
            return;
        }
        let partial = u8::from(
            self.after < SIDE
                || self.rows[0].seq == 0
                || (final_flush && anchor.report == emit_report),
        );
        for (i, f) in self.rows.iter().enumerate().filter(|(_, f)| f.seq != 0) {
            tracing::info!(
                "Opt57 context report={} emit_report={emit_report} anchor_frame={} anchor_seq={} anchor_us={} offset={} \
                 frame_report={} frame={} present_seq={} at_us={} frame_us={} last_id={} last_release_us={} partial={partial}",
                anchor.report,
                anchor.number,
                anchor.seq,
                anchor.us,
                i as i32 - SIDE as i32,
                f.report,
                f.number,
                f.seq,
                f.at,
                f.us,
                f.last.key,
                f.last.at
            );
        }
    }
}
#[derive(Default)]
struct History {
    ring: [Frame; SIDE],
    next: usize,
    current: Context,
    pending: Context,
}
impl History {
    fn push(&mut self, f: Frame) {
        self.pending.extend(f);
        if self.current.anchor().seq == 0 || f.us > self.current.anchor().us {
            self.current = Context::default();
            for i in 0..SIDE {
                self.current.rows[i] = self.ring[(self.next + i) % SIDE];
            }
            self.current.rows[SIDE] = f;
        } else {
            self.current.extend(f);
        }
        self.ring[self.next] = f;
        self.next = (self.next + 1) % SIDE;
    }
    fn take(&mut self, exiting: bool) -> [Context; 2] {
        let pending = std::mem::take(&mut self.pending);
        let current = std::mem::take(&mut self.current);
        if exiting || current.after == SIDE {
            [pending, current]
        } else {
            self.pending = current;
            [pending, Context::default()]
        }
    }
}

#[derive(Default)]
struct Capture {
    report: u64,
    serial: u64,
    presents: u64,
    queues: [Stamp; 2],
    last: Stamp,
    top: Top,
    history: History,
    ended: bool,
}
fn capture() -> &'static Mutex<Capture> {
    static C: OnceLock<Mutex<Capture>> = OnceLock::new();
    C.get_or_init(|| {
        Mutex::new(Capture {
            report: 1,
            ..Capture::default()
        })
    })
}
pub(crate) fn present(us: u32) {
    let mut w = capture().lock().unwrap_or_else(|e| e.into_inner());
    w.presents += 1;
    let f = Frame {
        report: w.report,
        seq: w.presents,
        number: crate::frame::current(),
        at: now_us(),
        us,
        last: w.last,
    };
    w.history.push(f);
}
fn emit(number: Option<u64>) {
    if !crate::opt56::diagnose() {
        return;
    }
    let (report, top, contexts) = {
        let mut w = capture().lock().unwrap_or_else(|e| e.into_inner());
        if w.ended {
            return;
        }
        let report = number.unwrap_or(w.report);
        w.ended = number.is_none();
        w.report = report + 1;
        (
            report,
            std::mem::take(&mut w.top),
            w.history.take(number.is_none()),
        )
    };
    let mut rows: Vec<_> = top.tails.iter().flatten().filter(|r| r.seq != 0).collect();
    rows.sort_unstable_by_key(|r| r.seq);
    rows.dedup_by_key(|r| r.seq);
    tracing::info!(
        "Opt57 summary report={report} calls={} kept={} nested={} incomplete={} crossed={} partial={}",
        top.calls,
        rows.len(),
        top.nested,
        top.incomplete,
        top.crossed,
        u8::from(number.is_none())
    );
    for row in rows {
        row.emit(report);
    }
    for context in contexts {
        context.emit(report, number.is_none());
    }
}
pub(crate) fn report(report: u64) {
    emit(Some(report));
}
/// Flush incomplete pre/post-rolls once, after the title's suspend callback.
pub fn flush_opt57() {
    emit(None);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frame(seq: u64, us: u32) -> Frame {
        Frame {
            seq,
            us,
            ..Frame::default()
        }
    }
    #[test]
    fn opt57_replaces_first_spike_while_postroll_is_open() {
        let mut h = History::default();
        for i in 1..=60 {
            h.push(frame(
                i,
                match i {
                    22 => 52_793,
                    25 => 139_876,
                    28 => 50_301,
                    _ => 29_000,
                },
            ));
        }
        let [old, current] = h.take(false);
        assert_eq!(old.anchor().seq, 0);
        assert_eq!(current.anchor().seq, 25);
        assert_eq!(current.anchor().us, 139_876);
        assert_eq!((current.rows[0].seq, current.rows[24].seq), (13, 37));
    }
    #[test]
    fn opt57_preserves_cross_window_anchor_and_flushes_incomplete_exit() {
        let mut h = History::default();
        for i in 1..=40 {
            h.push(frame(i, if i == 39 { 90_000 } else { 30_000 }));
        }
        assert_eq!(h.take(false)[1].anchor().seq, 0);
        for i in 41..=55 {
            h.push(frame(i, if i == 43 { 120_000 } else { 30_000 }));
        }
        let [old, current] = h.take(false);
        assert_eq!((old.anchor().seq, old.rows[24].seq), (39, 51));
        assert_eq!((current.anchor().seq, current.rows[0].seq), (43, 31));
        h.push(frame(56, 30_000));
        h.take(false);
        h.push(frame(57, 31_000));
        let [old, current] = h.take(true);
        assert_eq!((old.anchor().seq, old.after), (56, 1));
        assert_eq!((current.anchor().seq, current.after), (57, 0));
        assert_eq!(h.take(true)[0].anchor().seq, 0);
    }
    #[test]
    fn opt57_overlapping_waits_are_counted_once_and_clipped_at_entry() {
        let mut clock = Clock::default();
        clock.switch(Wait::Resource, true, 20);
        clock.switch(Wait::Fence, true, 40);
        assert_eq!(clock.boundary(50), [0, 10, 0, 0, 20, 0, 0, 0]);
        clock.switch(Wait::Resource, false, 60);
        clock.switch(Wait::Fence, false, 80);
        assert_eq!(clock.boundary(90), [0, 30, 0, 0, 0, 0, 0, 0]);
    }
    #[test]
    fn opt62_pipeline_make_is_work_and_pipeline_wait_is_blocking() {
        let mut t = Clock::default();
        t.switch(Wait::PipelineMake, true, 5);
        t.switch(Wait::Fence, true, 8);
        t.switch(Wait::Fence, false, 12);
        t.switch(Wait::PipelineMake, false, 16);
        t.switch(Wait::PipelineWait, true, 20);
        assert_eq!(t.boundary(22), [0, 4, 0, 0, 0, 0, 2, 7]);
        t.switch(Wait::PipelineWait, false, 27);
        assert_eq!(t.boundary(28), [0, 0, 0, 0, 0, 0, 5, 0]);
    }
    #[test]
    fn opt57_independent_top_sets_retain_long_holds_and_queue_gaps() {
        let mut stats = Top::default();
        for seq in 1..=100 {
            let row = Row {
                seq,
                enter: 90_000,
                returned: 90_000 + seq,
                prev_enter: Stamp { key: 1, at: seq },
                enter_report: u64::from(seq != 1),
                ..Row::default()
            };
            stats.add(row, 1);
        }
        assert_eq!(stats.crossed, 1);
        assert!(stats.tails[0].iter().any(|r| r.seq == 100));
        assert!(stats.tails[2].iter().any(|r| r.seq == 1));
        assert_eq!(gap(10_000, Stamp::default()), 0);
    }
}
