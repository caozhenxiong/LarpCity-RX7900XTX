//! Opt48..55. No requests outside the standalone launcher by default.
use std::sync::{Mutex, OnceLock};

fn bit(id: u8) -> u8 {
    if (48..=55).contains(&id) {
        1 << (id - 48)
    } else {
        0
    }
}
fn mask() -> u8 {
    static MASK: OnceLock<u8> = OnceLock::new();
    *MASK.get_or_init(|| {
        std::env::var("LARP_OPT55_MASK")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0)
    })
}
pub fn requested(id: u8) -> bool {
    mask() & bit(id) != 0
}
pub fn enabled(id: u8) -> bool {
    static ACTIVE: OnceLock<u8> = OnceLock::new();
    if let Some(&m) = ACTIVE.get() {
        return m & bit(id) != 0;
    }
    if mask() == 0 {
        return false;
    }
    let Some(host) = crate::host::host_if_initialized() else {
        return false;
    };
    let m=ACTIVE.get_or_init(||{
        let supported=cfg!(windows)&& !cfg!(feature="diagnostics") && host.opt24_adapter();
        let active=if supported {mask()} else {0};
        tracing::info!("Opt55 policy requested={} enabled={active} supported={supported} diagnostic={} cache_mb={}",mask(),diagnose(),cache_mb());
        active
    });
    *m & bit(id) != 0
}
pub fn diagnose() -> bool {
    static DIAG: OnceLock<bool> = OnceLock::new();
    *DIAG.get_or_init(|| std::env::var("LARP_OPT55_DIAG").as_deref() == Ok("1"))
}
fn cache_mb() -> u64 {
    static CAP: OnceLock<u64> = OnceLock::new();
    *CAP.get_or_init(|| {
        std::env::var("LARP_OPT55_CACHE_MB")
            .ok()
            .and_then(|m| m.parse().ok())
            .filter(|n| matches!(*n, 512 | 1024 | 2048))
            .unwrap_or(1024)
    })
}
pub(crate) fn cache_limit() -> u64 {
    cache_mb() << 20
}

// Keep the heaps' existing reserve intact. Shrink on a tighter budget,
// regrow slowly after recovery. Only idle entries are ever discarded.
pub(crate) fn budget(current: u64, ceiling: u64, free: u64, retained: u64) -> u64 {
    let goal = ceiling.min(retained.saturating_add(free.saturating_sub(128 << 20)));
    if current == 0 {
        goal.min(512 << 20)
    } else {
        goal.min(current.saturating_add(16 << 20))
    }
}

#[derive(Default, Copy, Clone, Debug)]
pub(crate) struct Tail {
    pub(crate) id: u64,
    pub(crate) queue: usize,
    pub(crate) frame: u64,
    pub(crate) arrival: u64,
    pub(crate) wait: u64,
    pub(crate) hold: u64,
    pub(crate) prep: u64,
    pub(crate) order: u64,
    pub(crate) send: u64,
    pub(crate) release: u64,
    pub(crate) gap: u64,
    pub(crate) before: u64,
    pub(crate) after: u64,
}
impl Tail {
    fn score(self) -> u64 {
        self.gap.max(self.hold).max(self.wait)
    }
    fn emit(self) {
        tracing::info!(
            "Opt47 submit_tail id={} queue={} frame={} arrival_us={} wait_us={} hold_us={} prep_us={} order_us={} send_us={} release_us={} gap_us={} copy_before={} copy_after={}",
            self.id,
            self.queue,
            self.frame,
            self.arrival,
            self.wait,
            self.hold,
            self.prep,
            self.order,
            self.send,
            self.release,
            self.gap,
            self.before,
            self.after
        );
    }
}
#[derive(Default)]
struct Worst {
    set: [Tail; 24],
    count: usize,
    bins: [u32; 6],
}
impl Worst {
    fn insert(&mut self, t: Tail) {
        let index = [5_000, 10_000, 20_000, 50_000, 100_000].partition_point(|&v| v <= t.score());
        self.bins[index] += 1;
        if self.count < self.set.len() {
            self.set[self.count] = t;
            self.count += 1;
        } else if let Some(old) = self.set.iter_mut().min_by_key(|v| v.score()) {
            if old.score() < t.score() {
                *old = t
            }
        }
    }
}
fn worst() -> &'static Mutex<Worst> {
    static W: OnceLock<Mutex<Worst>> = OnceLock::new();
    W.get_or_init(Mutex::default)
}
pub(crate) fn tail(t: Tail) {
    worst().lock().unwrap_or_else(|e| e.into_inner()).insert(t)
}
pub(crate) fn flush(report: u64) {
    let mut w = std::mem::take(&mut *worst().lock().unwrap_or_else(|e| e.into_inner()));
    let [lt5, ms5, ms10, ms20, ms50, ms100] = w.bins;
    tracing::info!(
        "Opt55 tails report={report} lt5={lt5} ms5={ms5} ms10={ms10} ms20={ms20} ms50={ms50} ms100={ms100}"
    );
    w.set[..w.count].sort_unstable_by_key(|t| t.arrival);
    for t in &w.set[..w.count] {
        t.emit()
    }
}

// All fields captured after Present. Bound both memory and output: one
// context per report, across a boundary if the slow frame came near its end.
#[derive(Default, Clone, Copy)]
struct Frame {
    at: u64,
    us: u32,
    id: u64,
    arrival: u64,
    hold: u64,
    prep: u64,
    gap: u64,
}
static LAST: Mutex<Option<Tail>> = Mutex::new(None);
pub(crate) fn submitted(t: Tail) {
    if diagnose() && !crate::opt56::diagnose() {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_none_or(|l| l.arrival < t.arrival) {
            *last = Some(t)
        }
    }
}
#[derive(Default)]
struct History {
    prev: [Frame; 12],
    next: usize,
    post: usize,
    ready: bool,
    rows: Vec<Frame>,
}
impl History {
    fn push(&mut self, f: Frame) {
        if self.post > 0 {
            self.rows.push(f);
            self.post -= 1;
        } else if self.ready && f.us >= 50_000 {
            self.ready = false;
            self.rows.extend(
                self.prev[self.next..]
                    .iter()
                    .chain(&self.prev[..self.next])
                    .filter(|r| r.at > 0),
            );
            self.rows.push(f);
            self.post = 12;
        }
        self.prev[self.next] = f;
        self.next = (self.next + 1) % self.prev.len();
    }
}
fn history() -> &'static Mutex<History> {
    static H: OnceLock<Mutex<History>> = OnceLock::new();
    H.get_or_init(|| {
        Mutex::new(History {
            ready: true,
            ..History::default()
        })
    })
}
pub(crate) fn present(us: u32) {
    if crate::opt56::diagnose() {
        crate::opt57::present(us);
        return;
    }
    let t = LAST
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .unwrap_or_default();
    let f = Frame {
        at: crate::host::now_us(),
        us,
        id: t.id,
        arrival: t.arrival,
        hold: t.hold,
        prep: t.prep,
        gap: t.gap,
    };
    history().lock().unwrap_or_else(|e| e.into_inner()).push(f);
}
pub(crate) fn report(report: u64) {
    // Emit after releasing our own locks. Context rows include the most
    // recent completed submission, not necessarily the one rendering f.
    if diagnose() && !crate::opt56::diagnose() {
        let rows = {
            let mut h = history().lock().unwrap_or_else(|e| e.into_inner());
            if h.post == 0 {
                h.ready = true;
                std::mem::take(&mut h.rows)
            } else {
                Vec::new()
            }
        };
        for f in rows {
            tracing::info!(
                "Opt55 context report={report} at_us={} frame_us={} last_id={} arrival_us={} hold_us={} prep_us={} gap_us={}",
                f.at,
                f.us,
                f.id,
                f.arrival,
                f.hold,
                f.prep,
                f.gap
            );
        }
    }
    crate::mips::report55(report);
    crate::texevents::report55();
    crate::host::report55();
    crate::draw::report_opt55();
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opt55_disjoint_bits() {
        assert_eq!(bit(47) | bit(56), 0);
        assert_eq!((48..=55).map(bit).fold(0, |a, b| a | b), 255);
    }
    #[test]
    fn opt49_idle_limit_respects_budget_and_ramps() {
        let m = 1 << 20;
        assert_eq!(budget(1024 * m, 2048 * m, 0, 100 * m), 100 * m);
        assert_eq!(budget(512 * m, 1024 * m, 4096 * m, 500 * m), 528 * m);
        assert_eq!(budget(1024 * m, 512 * m, 4096 * m, 512 * m), 512 * m);
        assert_eq!(budget(0, 1024 * m, 0, 0), 0);
    }
    #[test]
    fn opt48_retains_late_spikes_and_bounded_context() {
        let mut w = Worst::default();
        for hold in 1..=250 {
            w.insert(Tail {
                hold,
                ..Tail::default()
            })
        }
        assert_eq!(w.set.iter().map(|x| x.hold).min(), Some(227));
        let mut h = History {
            ready: true,
            ..History::default()
        };
        for at in 1..600 {
            h.push(Frame {
                at,
                us: if at == 45 || at > 80 { 65000 } else { 30000 },
                ..Frame::default()
            })
        }
        assert_eq!(h.rows.len(), 25);
        assert_eq!((h.rows[0].at, h.rows[24].at), (33, 57));
    }
}
