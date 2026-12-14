//! Opt67. Recheck only address ranges where the normal tracker actually
//! saw stale bytes during an upscaler transition. Never release a resource,
//! alter a slot or redirect a partial overlap to a different allocation.
use std::sync::{
    Mutex, OnceLock,
    atomic::{
        AtomicBool, AtomicU64,
        Ordering::{Acquire, Relaxed, Release},
    },
};
const CAP: usize = 64;
const GRACE: u64 = 180;
#[derive(Clone, Copy, Default)]
struct Hazard {
    epoch: u64,
    start: u64,
    end: u64,
    after: u64,
    done: bool,
}
#[derive(Default)]
struct Context {
    epoch: u64,
    render: [u32; 2],
    output: [u32; 2],
    changed: Option<u64>,
    hazards: Vec<Hazard>,
    dropped: u64,
}
impl Context {
    fn opened(&mut self, render: [u32; 2], output: [u32; 2], frame: u64) -> bool {
        let switching = self.epoch != 0;
        self.epoch += 1;
        self.render = render;
        self.output = output;
        // A pending address may already refer to a different allocation.
        // Retire obsolete notifications, never resources or their references.
        self.dropped += self.hazards.iter().filter(|h| !h.done).count() as u64;
        self.hazards.clear();
        if switching {
            self.changed = Some(frame);
        }
        switching
    }
    fn closed(&mut self, epoch: u64, frame: u64) {
        if epoch == self.epoch {
            self.changed = Some(frame);
        }
    }
    fn note(&mut self, start: u64, len: u64, frame: u64, after: u64) -> bool {
        let Some(end) = start.checked_add(len).filter(|_| len > 0) else {
            return false;
        };
        if !self
            .changed
            .is_some_and(|since| frame >= since && frame - since <= GRACE)
        {
            return false;
        }
        if let Some(h) = self
            .hazards
            .iter_mut()
            .find(|h| h.epoch == self.epoch && h.start == start && h.end == end)
        {
            // Collapse repeats without authorizing an earlier sweep.
            h.after = h.after.max(after);
            return false;
        }
        if self.hazards.len() >= CAP {
            self.dropped += 1;
            return false;
        }
        self.hazards.push(Hazard {
            epoch: self.epoch,
            start,
            end,
            after,
            done: false,
        });
        true
    }
    fn ready(&mut self, finished: u64) -> Option<Hazard> {
        let h = self
            .hazards
            .iter_mut()
            .find(|h| !h.done && h.after <= finished)?;
        h.done = true;
        Some(*h)
    }
}
static PENDING: AtomicBool = AtomicBool::new(false);
static TOTAL: AtomicU64 = AtomicU64::new(0);
fn state() -> &'static Mutex<Context> {
    static C: OnceLock<Mutex<Context>> = OnceLock::new();
    C.get_or_init(Default::default)
}
fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_OPT67_RECHECK").as_deref() == Ok("1"))
        && crate::opt55::enabled(48)
}
pub(crate) fn created(render: [u32; 2], output: [u32; 2]) -> u64 {
    if !enabled() {
        return 0;
    }
    let frame = crate::frame::current();
    let mut c = state().lock().unwrap_or_else(|e| e.into_inner());
    let old = c.render;
    let switch = c.opened(render, output, frame);
    let epoch = c.epoch;
    drop(c);
    tracing::info!(
        "Opt67 context event=created epoch={epoch} frame={frame} rebuild={} old={}x{} render={}x{} output={}x{} started={} finished={} seq={}",
        u8::from(switch),
        old[0],
        old[1],
        render[0],
        render[1],
        output[0],
        output[1],
        crate::host::started(),
        crate::host::finished(),
        crate::descriptor::stage::seq()
    );
    epoch
}
pub(crate) fn destroyed(epoch: u64, ok: bool) {
    if epoch == 0 {
        return;
    }
    let frame = crate::frame::current();
    let mut c = state().lock().unwrap_or_else(|e| e.into_inner());
    if ok {
        c.closed(epoch, frame);
    }
    let current = c.epoch;
    drop(c);
    tracing::info!(
        "Opt67 context event=destroyed epoch={epoch} current={current} frame={frame} ok={} started={} finished={}",
        u8::from(ok),
        crate::host::started(),
        crate::host::finished()
    );
}
pub(crate) fn conflict(at: usize, len: usize, window: bool) {
    if !enabled() {
        return;
    }
    let frame = crate::frame::current();
    let started = crate::host::started();
    let mut c = state().lock().unwrap_or_else(|e| e.into_inner());
    let epoch = c.epoch;
    let queued = c.note(at as u64, len as u64, frame, started);
    if queued {
        PENDING.store(true, Release);
    }
    drop(c);
    if queued {
        tracing::info!(
            "Opt67 ownership epoch={epoch} frame={frame} bytes={len} window={} started={started} finished={} seq={} moved={}",
            u8::from(window),
            crate::host::finished(),
            crate::descriptor::stage::seq(),
            crate::descriptor::stage::moved()
        );
    }
}
// At most one interval per outer submission. Never wait on a fence, nor
// hold the hazard lock while entering the existing shadow -> stage order.
pub(crate) fn sweep() {
    if !PENDING.load(Acquire) {
        return;
    }
    let finished = crate::host::finished();
    let task = {
        let mut c = state().lock().unwrap_or_else(|e| e.into_inner());
        let next = c.ready(finished);
        PENDING.store(c.hazards.iter().any(|h| !h.done), Release);
        next
    };
    if let Some(h) = task {
        let before = crate::descriptor::stage::seq();
        crate::shadow::recheck67(h.start, h.end);
        TOTAL.fetch_add(1, Relaxed);
        tracing::info!(
            "Opt67 recheck epoch={} frame={} after={} finished={finished} bytes={} before={before} seq={} moved={}",
            h.epoch,
            crate::frame::current(),
            h.after,
            h.end - h.start,
            crate::descriptor::stage::seq(),
            crate::descriptor::stage::moved()
        );
    }
}
pub(crate) fn report(report: u64) {
    if !enabled() {
        return;
    }
    let c = state().lock().unwrap_or_else(|e| e.into_inner());
    let (epoch, render, pending, lost) = (
        c.epoch,
        c.render,
        c.hazards.iter().filter(|h| !h.done).count(),
        c.dropped,
    );
    drop(c);
    let [taken, bytes] = crate::regions::taken_now();
    tracing::info!(
        "Opt67 resources report={report} epoch={epoch} render={}x{} pending={pending} lost={lost} rechecked={} stale={} overlap={} taken={taken} taken_bytes={bytes} seq={} moved={} started={} finished={}",
        render[0],
        render[1],
        TOTAL.load(Relaxed),
        crate::regions::STALE[0].load(Relaxed),
        crate::regions::WINDOW_READS_TAKEN.load(Relaxed),
        crate::descriptor::stage::seq(),
        crate::descriptor::stage::moved(),
        crate::host::started(),
        crate::host::finished()
    );
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opt67_fixed_mode_and_delayed_old_destroy_do_not_trigger() {
        let mut c = Context::default();
        assert!(!c.opened([2560, 1440], [3840, 2160], 0));
        assert!(!c.note(42, 2, 1, 1));
        assert!(c.opened([2224, 1248], [3840, 2160], 12));
        c.closed(1, 500);
        assert!(!c.note(42, 2, 501, 5));
        assert!(c.opened([2560, 1440], [3840, 2160], 600));
        assert!(c.note(42, 2, 601, 10));
        assert!(!c.note(42, 2, 602, 11));
        assert!(c.ready(9).is_none());
        assert!(c.ready(10).is_none());
        assert_eq!(c.ready(11).unwrap().epoch, 3);
        assert!(!c.note(42, 2, 604, 14));
        assert!(c.ready(14).is_none());
    }
    #[test]
    fn opt67_reuse_is_generation_scoped_and_never_exceeds_cap() {
        let mut c = Context::default();
        c.opened([1, 1], [2, 2], 10);
        c.closed(1, 15);
        assert!(!c.note(u64::MAX, 1, 15, 0));
        assert!(c.note(1, 1, 15, 5));
        c.opened([2, 2], [2, 2], 16);
        assert!(c.note(1, 1, 17, 6));
        assert!(c.ready(5).is_none());
        assert_eq!(c.ready(6).unwrap().epoch, 2);
        for i in 2..200 {
            c.note(i, 1, 18, 7);
        }
        assert_eq!(c.hazards.len(), CAP);
        assert!(c.dropped > 0);
    }
}
