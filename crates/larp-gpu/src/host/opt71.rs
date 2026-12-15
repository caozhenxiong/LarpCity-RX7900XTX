//! Diagnostic accounting only. The relay owns the publication marker under
//! LINE. No new fence waits, no trace calls while a queue lock is held.
use super::{Late, Line, now_us, thread_id};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{LazyLock, Mutex};

const LIMIT: usize = 32;
static SERIAL: AtomicU64 = AtomicU64::new(0);
static NOTIFY: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy)]
pub(super) enum Ticket {
    Quota(u64, usize),
    Results(u64, usize),
}

#[derive(Clone, Copy, Default)]
struct Batch {
    seq: u64,
    observed: u64,
    merged: u64,
    published: u64,
    returned: u64,
}

pub(super) struct Publication {
    // The worker can already be on the next batch when a waiter resumes.
    pub(super) observed: u64,
    last: Batch,
}
impl Publication {
    pub(super) const EMPTY: Self = Self {
        observed: 0,
        last: Batch {
            seq: 0,
            observed: 0,
            merged: 0,
            published: 0,
            returned: 0,
        },
    };
    pub(super) fn returned(&mut self, merged: u64, published: u64) {
        self.last = Batch {
            seq: self.last.seq + 1,
            observed: self.observed,
            merged,
            published,
            returned: now_us(),
        };
    }
}

pub(super) fn before_notify() {
    NOTIFY.store(now_us(), Relaxed);
}

#[derive(Default, Clone, Copy)]
struct Head {
    flight: u64,
    queue: usize,
    target: u64,
    completed: u64,
    ready_behind: usize,
    valid: bool,
}

fn inspect(mut flights: impl Iterator<Item = (u64, usize, u64)>, completed: [u64; 2]) -> Head {
    let Some((flight, queue, target)) = flights.next() else {
        return Head::default();
    };
    let valid = !completed.contains(&u64::MAX);
    // A completed flight on another queue is a candidate, not proof it
    // is independent or that it can publish before the head.
    let ready_behind = if valid && completed[queue] < target {
        flights
            .filter(|&(_, q, fence)| q != queue && completed[q] >= fence)
            .count()
    } else {
        0
    };
    Head {
        flight,
        queue,
        target,
        completed: completed[queue],
        ready_behind,
        valid,
    }
}

pub(super) struct Start {
    reason: usize,
    id: u64,
    queue: usize,
    tid: u32,
    frame: u64,
    at: u64,
    seq: u64,
    lists: usize,
    settling: bool,
    sample: bool,
    head: Head,
}

pub(super) fn begin(line: &Line, ticket: Ticket) -> Option<Start> {
    if !crate::opt56::probe71() {
        return None;
    }
    let (reason, id, queue) = match ticket {
        Ticket::Quota(id, q) => (0, id, q),
        Ticket::Results(id, q) => (1, id, q),
    };
    // No calls to the driver for ordinary waits. Limit fence inspection
    // to every 64th quota wait, plus the first drain in a report.
    let sample = if reason == 1 {
        !DRAIN_SEEN.swap(true, Relaxed)
    } else {
        SERIAL.fetch_add(1, Relaxed) % 64 == 0
    };
    let mut head = Head::default();
    if sample
        && !line.settling
        && let Some(host) = super::host_if_initialized()
    {
        // SAFETY: the two host fences remain live. These are read-only queries.
        let completed = host
            .fences
            .each_ref()
            .map(|f| unsafe { f.GetCompletedValue() });
        let flights = line.line.iter().filter_map(|item| match item {
            Late::Run(f) => Some((f.number, f.queue, f.fence)),
            _ => None,
        });
        head = inspect(flights, completed);
    }
    Some(Start {
        reason,
        id,
        queue,
        tid: thread_id(),
        frame: crate::frame::current() as u64,
        at: now_us(),
        seq: line.opt71.last.seq,
        lists: line.lists,
        settling: line.settling,
        sample,
        head,
    })
}

pub(super) struct Event {
    start: Start,
    last: Batch,
    notify: u64,
    resumed: u64,
    remaining: usize,
}

impl Start {
    pub(super) fn resumed(self, line: &Line) -> Event {
        let notify = NOTIFY.load(Relaxed);
        let last = line.opt71.last;
        let resumed = now_us();
        let single = split(self.at, self.seq, last, resumed).map(|_| last.observed);
        crate::opt62::credit(self.at, resumed, self.reason == 1, single);
        Event {
            start: self,
            last,
            remaining: line.lists,
            resumed,
            notify: if notify >= last.returned && notify <= resumed {
                notify
            } else {
                0
            },
        }
    }
}

// The initial interval ends at the first host observation of an ordered
// prefix. It includes any delay in observing the fence. Clip an already
// active landing. Never price a multi-batch drain as a single landing.
fn split(begin: u64, seq: u64, last: Batch, resumed: u64) -> Option<[u64; 5]> {
    if seq + 1 != last.seq || last.observed == 0 || last.returned < begin {
        return None;
    }
    let stamps = [
        last.observed,
        last.merged,
        last.published,
        last.returned,
        resumed,
    ];
    if stamps.windows(2).any(|p| p[0] > p[1]) {
        return None;
    }
    let mut prior = begin;
    Some(stamps.map(|at| {
        let delta = at.saturating_sub(prior);
        prior = prior.max(at);
        delta
    }))
}

#[derive(Default)]
struct Reason {
    n: u64,
    us: u64,
    blocked: u64,
    matched: u64,
    parts: [u64; 5],
    unknown: u64,
    crossings: u64,
    samples: u64,
    valid_heads: u64,
    ready_behind: u64,
}

impl Reason {
    fn add(&mut self, e: &Event, us: u64, boundary: u64) {
        self.n += 1;
        self.us += us;
        let duration = e.resumed.saturating_sub(e.start.at);
        self.blocked += duration;
        if e.start.at < boundary {
            self.crossings += 1;
            self.unknown += duration;
        } else if let Some(parts) = split(e.start.at, e.start.seq, e.last, e.resumed) {
            self.matched += 1;
            add(&mut self.parts, parts);
        } else {
            self.unknown += duration;
        }
        if e.start.sample {
            self.samples += 1;
            self.valid_heads += u64::from(e.start.head.valid);
            self.ready_behind += u64::from(e.start.head.ready_behind != 0);
        }
    }
}

fn add<const N: usize>(dst: &mut [u64; N], src: [u64; N]) {
    for (slot, n) in dst.iter_mut().zip(src) {
        *slot += n;
    }
}

#[derive(Default)]
struct Window {
    since: u64,
    parts: [Reason; 2],
    waits: [u64; 11],
    relay: [u64; 5],
    inflight: [u64; 4],
    passes: u64,
    enabled: u64,
    samples: Vec<Event>,
    omitted: u64,
}

static DRAIN_SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static WINDOW: LazyLock<Mutex<Window>> = LazyLock::new(|| Mutex::new(Window::default()));

fn window() -> std::sync::MutexGuard<'static, Window> {
    WINDOW.lock().unwrap_or_else(|e| e.into_inner())
}

pub(super) fn waited(counts: [u64; 11]) {
    add(&mut window().waits, counts);
}

pub(super) fn relay(counts: [u64; 5], inflight: Option<[u64; 4]>) {
    let mut w = window();
    add(&mut w.relay, counts);
    w.passes += 1;
    if let Some(values) = inflight {
        add(&mut w.inflight, values);
        w.enabled += 1;
    }
}

pub(super) fn record(e: Event, us: u64) {
    let mut w = window();
    let since = w.since;
    w.parts[e.start.reason].add(&e, us, since);
    if e.start.sample {
        if w.samples.len() == LIMIT {
            w.omitted += 1;
        } else {
            w.samples.push(e);
        }
    }
}

pub(crate) fn report(report: u64) {
    let w = {
        let mut current = window();
        DRAIN_SEEN.store(false, Relaxed);
        std::mem::replace(
            &mut *current,
            Window {
                since: now_us(),
                ..Window::default()
            },
        )
    };
    let [landings, flights, fence_us, fetch_us, landing_us] = w.relay;
    let [pieces, bytes, overflow, fallback] = w.inflight;
    tracing::info!(
        "Opt71 relay report={report} since_us={} passes={} inflight_passes={} landings={landings} flights={flights} \
         fence_us={fence_us} fetch_us={fetch_us} landing_us={landing_us} pieces={pieces} bytes={bytes} \
         overflow={overflow} fallback={fallback} sync_us={} value_us={} stale_us={} read_us={} run_us={} \
         most_us={} blocking_fence_us={} omitted={}",
        w.since,
        w.passes,
        w.enabled,
        w.waits[super::WHY_SYNC],
        w.waits[super::WHY_VALUE],
        w.waits[super::WHY_STALE],
        w.waits[super::WHY_READ],
        w.waits[super::WHY_RUN],
        w.waits[super::WHY_MOST],
        w.waits[super::WHY_FENCE],
        w.omitted
    );
    let reasons = ["quota", "results"];
    for (reason, p) in reasons.iter().zip(w.parts) {
        let [observe_us, merge_us, publish_us, return_us, resume_us] = p.parts;
        tracing::info!(
            "Opt71 waits report={report} reason={reason} count={} total_us={} blocked_us={} matched={} \
             observe_us={observe_us} merge_us={merge_us} publish_us={publish_us} return_us={return_us} \
             resume_us={resume_us} unknown_us={} crossings={} samples={} valid_heads={} ready_behind={}",
            p.n,
            p.us,
            p.blocked,
            p.matched,
            p.unknown,
            p.crossings,
            p.samples,
            p.valid_heads,
            p.ready_behind
        );
    }
    for event in w.samples {
        let s = event.start;
        let b = event.last;
        let h = s.head;
        tracing::info!(
            "Opt71 sample report={report} reason={} id={} queue={} tid={} frame={} lists={} remaining={} \
             settling={} head_valid={} flight={} head_queue={} target={} completed={} ready_behind={} \
             batches={} begin_us={} observed_us={} merged_us={} published_us={} returned_us={} notify_us={} resumed_us={}",
            reasons[s.reason],
            s.id,
            s.queue,
            s.tid,
            s.frame,
            s.lists,
            event.remaining,
            u8::from(s.settling),
            u8::from(h.valid),
            h.flight,
            h.queue,
            h.target,
            h.completed,
            h.ready_behind,
            b.seq.saturating_sub(s.seq),
            s.at,
            b.observed,
            b.merged,
            b.published,
            b.returned,
            event.notify,
            event.resumed
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt71_head_distinguishes_completed_other_queue_from_ordered_release() {
        let flights = [(1, 1, 4), (2, 0, 5), (3, 0, 9), (4, 1, 6)];
        let head = inspect(flights.into_iter(), [7, 2]);
        assert!(head.valid);
        assert_eq!(
            (head.queue, head.target, head.completed, head.ready_behind),
            (1, 4, 2, 1)
        );
        assert_eq!(inspect(flights.into_iter(), [7, 4]).ready_behind, 0);
        assert!(!inspect(flights.into_iter(), [u64::MAX, 2]).valid);
        assert!(!inspect(std::iter::empty(), [0, 0]).valid);
    }

    #[test]
    fn opt71_clip_in_progress_and_reject_ambiguous_events() {
        let batch = Batch {
            seq: 2,
            observed: 10,
            merged: 20,
            published: 30,
            returned: 60,
        };
        assert_eq!(split(1, 1, batch, 77), Some([9, 10, 10, 30, 17]));
        assert_eq!(split(25, 1, batch, 77), Some([0, 0, 5, 30, 17]));
        assert_eq!(split(25, 0, batch, 77), None);
        assert_eq!(split(25, 1, batch, 59), None);
        assert_eq!(
            split(
                25,
                1,
                Batch {
                    observed: 0,
                    ..batch
                },
                77
            ),
            None
        );
    }

    #[test]
    fn opt71_cross_window_and_multiple_batches_remain_unknown() {
        let mut p = Reason::default();
        let mut e = Event {
            start: Start {
                reason: 0,
                id: 7,
                queue: 0,
                tid: 9,
                frame: 20,
                at: 100,
                seq: 0,
                lists: 256,
                settling: false,
                sample: false,
                head: Head::default(),
            },
            last: Batch {
                seq: 1,
                observed: 105,
                merged: 110,
                published: 120,
                returned: 180,
            },
            resumed: 190,
            remaining: 223,
            notify: 182,
        };
        p.add(&e, 102, 100);
        p.add(&e, 93, 111);
        e.last.seq = 2;
        p.add(&e, 97, 70);
        assert_eq!((p.matched, p.crossings, p.unknown, p.us), (1, 1, 180, 292));
        assert_eq!(p.parts.iter().sum::<u64>() + p.unknown, p.blocked);
    }
}
