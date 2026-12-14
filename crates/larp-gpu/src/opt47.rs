//! Switches for a single experimental build. Remove this mask after the A/B runs.
//! The pre-device shader loader may stage candidates. Execution needs the actual adapter.
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};

fn bit(n: u8) -> u8 {
    if (41..=47).contains(&n) {
        1 << (n - 41)
    } else {
        0
    }
}

fn request() -> u8 {
    static MASK: OnceLock<u8> = OnceLock::new();
    *MASK.get_or_init(|| {
        std::env::var("LARP_OPT47_MASK")
            .ok()
            .and_then(|s| s.parse::<u8>().ok())
            .filter(|m| *m < 128)
            .unwrap_or(0)
    })
}

pub fn requested(n: u8) -> bool {
    request() & bit(n) != 0
}

fn effective(mask: u8, supported: bool) -> u8 {
    if !supported {
        return 0;
    }
    if mask & bit(44) == 0 {
        mask & !bit(45)
    } else {
        mask
    }
}

pub fn enabled(n: u8) -> bool {
    static ACTIVE: OnceLock<u8> = OnceLock::new();
    if let Some(m) = ACTIVE.get() {
        return *m & bit(n) != 0;
    }
    if request() == 0 {
        return false;
    }
    // Never cache "unsupported" just because initialization hasn't completed.
    let Some(host) = crate::host::host_if_initialized() else {
        return false;
    };
    let m = ACTIVE.get_or_init(|| {
        let supported = cfg!(windows) && !cfg!(feature = "diagnostics") && host.opt24_adapter();
        let mask = effective(request(), supported);
        tracing::info!(
            "Opt47 policy requested={} supported={supported} enabled={mask}",
            request()
        );
        mask
    });
    *m & bit(n) != 0
}

const N: usize = 15;
static TOTAL: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
static WAIT_MAX: AtomicU64 = AtomicU64::new(0);
static HOLD_MAX: AtomicU64 = AtomicU64::new(0);
static GAP_MAX: AtomicU64 = AtomicU64::new(0);
static TAILS: AtomicU64 = AtomicU64::new(0);
static LAST: AtomicU64 = AtomicU64::new(0);

/// All times use the host clock. Do not emit trace lines under the submission lock.
#[derive(Default)]
pub(crate) struct Timeline {
    on: bool,
    arrival: u64,
    waiting: u64,
    locked: u64,
    planned: u64,
    prep: u64,
    ready: u64,
    ordered: u64,
    sent: u64,
    gap: u64,
    pub(crate) id: u64,
    pub(crate) queue: usize,
    pub(crate) before: u64,
    pub(crate) after: u64,
    pub(crate) steps: u64,
    pub(crate) static_plan: bool,
    pub(crate) fallback: bool,
}
impl Timeline {
    pub(crate) fn start(queue: usize) -> Self {
        let on = enabled(41);
        let arrival = if on { crate::host::now_us() } else { 0 };
        let gap = if on {
            let prev = LAST.fetch_max(arrival, Relaxed);
            if prev == 0 {
                0
            } else {
                arrival.saturating_sub(prev)
            }
        } else {
            0
        };
        Self {
            on,
            queue,
            arrival,
            gap,
            ..Self::default()
        }
    }
    pub(crate) fn wait(&mut self) {
        if self.on {
            self.waiting = crate::host::now_us();
        }
    }
    pub(crate) fn lock(&mut self) {
        if self.on {
            self.locked = crate::host::now_us();
        }
    }
    pub(crate) fn plan(&mut self) {
        if self.on {
            self.planned = crate::host::now_us();
        }
    }
    pub(crate) fn prepare(&mut self) {
        if self.on {
            self.prep = crate::host::now_us();
        }
    }
    pub(crate) fn ready(&mut self) {
        if self.on {
            self.ready = crate::host::now_us();
        }
    }
    pub(crate) fn order(&mut self) {
        if self.on {
            self.ordered = crate::host::now_us();
        }
    }
    pub(crate) fn send(&mut self) {
        if self.on {
            self.sent = crate::host::now_us();
        }
    }
    pub(crate) fn released(self) {
        if !self.on {
            return;
        }
        let end = crate::host::now_us();
        crate::opt57::released(crate::opt57::Marks {
            id: self.id,
            submit: self.arrival,
            lock_begin: self.waiting,
            locked: self.locked,
            ready: self.ready,
            released: end,
        });
        let hold = end - self.locked;
        let wait = self.locked - self.waiting;
        let work = [
            1,
            self.waiting - self.arrival,
            wait,
            hold,
            self.planned - self.locked,
            self.prep - self.planned,
            self.ready - self.prep,
            self.ordered - self.ready,
            self.sent - self.ordered,
            end - self.sent,
            self.steps,
            u64::from(self.static_plan),
            u64::from(self.fallback),
            u64::from(self.after > self.before),
            u64::from(self.queue == 1),
        ];
        for (to, v) in TOTAL.iter().zip(work) {
            if v != 0 {
                to.fetch_add(v, Relaxed);
            }
        }
        WAIT_MAX.fetch_max(wait, Relaxed);
        HOLD_MAX.fetch_max(hold, Relaxed);
        GAP_MAX.fetch_max(self.gap, Relaxed);
        if crate::opt55::enabled(48) {
            let event = crate::opt55::Tail {
                id: self.id,
                queue: self.queue,
                frame: crate::frame::current(),
                arrival: self.arrival,
                wait,
                hold,
                prep: work[6],
                order: work[7],
                send: work[8],
                release: work[9],
                gap: self.gap,
                before: self.before,
                after: self.after,
            };
            crate::opt55::submitted(event);
            if hold >= 5_000 || wait >= 2_000 || self.gap >= 50_000 {
                TAILS.fetch_add(1, Relaxed);
                crate::opt55::tail(event);
            }
            return;
        }
        if (hold >= 5_000 || wait >= 2_000 || self.gap >= 50_000)
            && TAILS.fetch_add(1, Relaxed) < 24
        {
            tracing::info!(
                "Opt47 submit_tail id={} queue={} frame={} arrival_us={} wait_us={wait} hold_us={hold} prep_us={} order_us={} send_us={} release_us={} gap_us={} copy_before={} copy_after={}",
                self.id,
                self.queue,
                crate::frame::current(),
                self.arrival,
                work[6],
                work[7],
                work[8],
                work[9],
                self.gap,
                self.before,
                self.after
            );
        }
    }
}

pub(crate) fn report(
    report: u64,
    frames: f64,
    draws: f64,
    sampling: u8,
    transition: bool,
    behind: f64,
) {
    if !enabled(41) {
        return;
    }
    let [
        calls,
        front,
        wait,
        hold,
        plan,
        blocked,
        prep,
        order,
        send,
        release,
        steps,
        plans,
        fallback,
        expanded,
        compute,
    ] = TOTAL.each_ref().map(|a| a.swap(0, Relaxed));
    let omitted = TAILS.swap(0, Relaxed).saturating_sub(24);
    if crate::opt55::enabled(48) {
        crate::opt55::flush(report);
    }
    let (max_wait, max_hold, max_gap) = (
        WAIT_MAX.swap(0, Relaxed),
        HOLD_MAX.swap(0, Relaxed),
        GAP_MAX.swap(0, Relaxed),
    );
    tracing::info!(
        "Opt47 submit report={report} frames={frames:.0} draws={draws:.0} sampling={sampling} transition={transition} calls={calls} compute={compute} front_us={front} wait_us={wait} hold_us={hold} plan_us={plan} blocked_setup_us={blocked} prep_us={prep} order_us={order} send_us={send} release_us={release} max_wait_us={max_wait} max_hold_us={max_hold} max_gap_us={max_gap} behind_ms={behind:.4} plans={plans} steps={steps} fallback={fallback} expanded={expanded} omitted={omitted}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opt47_requires_hardware_and_resource_proof() {
        assert_eq!(effective(127, false), 0);
        assert_eq!(effective(127, true), 127);
        assert_eq!(effective(bit(45) | bit(41), true), bit(41));
        assert_eq!(bit(48) | bit(40), 0);
    }
}
