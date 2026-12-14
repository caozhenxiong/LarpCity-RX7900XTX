//! Opt63 keeps Opt59's cap, allocation path and strict budget margins.
//! The only admission change is to let one lane refresh an allowed sample
//! up to two ms early. Other lanes may use the still valid decision, never
//! a stale grant. A completed denial supersedes that grant immediately.
use super::{MAX_BYTES, MIB};
use crate::{cardmem, host, texheap};
use std::sync::OnceLock;
use std::sync::atomic::{
    AtomicU64,
    Ordering::{AcqRel, Acquire, Relaxed, Release},
};

pub(super) fn enabled() -> bool {
    static ACTIVE: OnceLock<bool> = OnceLock::new();
    *ACTIVE.get_or_init(|| std::env::var("LARP_OPT63_PREPARE").as_deref() == Ok("1"))
        && super::enabled()
}

const TTL: u64 = 16;
const EARLY: u64 = 2;
const BUSY: u64 = 1 << 7;
const SHIFT: u32 = 8;
const OK: u64 = 0;
const COMMIT_LOW: u64 = 1;
const COMMIT_MISSING: u64 = 2;
const VRAM_LOW: u64 = 3;
const VRAM_MISSING: u64 = 4;
const RAM_LOW: u64 = 5;
const GROWTH: u64 = 6;
const REFRESHING: u64 = 7;
const STALE: u64 = 8;
const RAM_MISSING: u64 = 9;
static CHECK: AtomicU64 = AtomicU64::new(0);
static DENIED: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];
static REUSE: AtomicU64 = AtomicU64::new(0);

fn classify(commit: Option<(u64, u64)>, vram: Option<(u64, u64)>, ram_ok: Option<bool>) -> u64 {
    let reserve = MAX_BYTES + texheap::BLOCK;
    let Some((used, limit)) = commit else { return COMMIT_MISSING };
    if limit.saturating_sub(used) < 512 * MIB + reserve {
        return COMMIT_LOW;
    }
    let Some((used, target)) = vram else { return VRAM_MISSING };
    if target.saturating_sub(used) < reserve {
        return VRAM_LOW;
    }
    match ram_ok {
        None => RAM_MISSING,
        Some(false) => RAM_LOW,
        Some(true) => OK,
    }
}

fn sample() -> u64 {
    let reason = classify(
        host::system_commit(),
        cardmem::figures().map(|f| (f.used, f.target())),
        host::host_ram_admission63(),
    );
    if reason == OK && !cardmem::may_grow(MAX_BYTES + texheap::BLOCK) {
        GROWTH
    } else {
        reason
    }
}

fn verdict(
    check: &AtomicU64,
    now_ms: impl Fn() -> u64,
    probe: impl FnOnce() -> u64,
) -> (u64, bool) {
    let old = check.load(Acquire);
    let now = now_ms();
    let until = old >> SHIFT;
    let reason = old & (BUSY - 1);
    if now < until && (reason != OK || until - now > EARLY) {
        return (reason, false);
    }
    // No spinning and no waiting under an allocator lock. A losing CAS can
    // also observe the already finished probe, including a new denial.
    if old & BUSY != 0 || check.compare_exchange(old, old | BUSY, AcqRel, Acquire).is_err() {
        let current = check.load(Acquire);
        if now_ms() >= current >> SHIFT {
            return (REFRESHING, false);
        }
        let reason = current & (BUSY - 1);
        return (reason, reason == OK);
    }
    let result = probe();
    let until = now + TTL;
    check.store((until << SHIFT) | result, Release);
    if result == OK && now_ms() >= until {
        return (STALE, false);
    }
    (result, false)
}

pub(super) fn headroom() -> bool {
    let (reason, reused) = verdict(&CHECK, host::now_ms, sample);
    if reason != OK {
        DENIED[reason as usize].fetch_add(1, Relaxed);
    } else if reused {
        REUSE.fetch_add(1, Relaxed);
    }
    reason == OK
}

pub(super) enum Limit {
    Size,
    Count,
    Bytes,
}

static LIMITED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static LATE: AtomicU64 = AtomicU64::new(0);
static ABANDONED: AtomicU64 = AtomicU64::new(0);
static CLOSED: AtomicU64 = AtomicU64::new(0);
static CREATE_US: AtomicU64 = AtomicU64::new(0);
static QUEUE_US: AtomicU64 = AtomicU64::new(0);
static ADOPT_US: AtomicU64 = AtomicU64::new(0);
static ADOPT_MAX_US: AtomicU64 = AtomicU64::new(0);

pub(super) fn limited(reason: Limit) {
    if enabled() {
        LIMITED[reason as usize].fetch_add(1, Relaxed);
    }
}

pub(super) fn closed() {
    CLOSED.fetch_add(1, Relaxed);
}

pub(super) fn discard(already_created: bool) {
    if enabled() {
        let counter = if already_created { &LATE } else { &ABANDONED };
        counter.fetch_add(1, Relaxed);
    }
}

pub(super) fn start() -> Option<u64> {
    (enabled() && crate::opt56::diagnose()).then(host::now_us)
}

// Carried by the unique prepared upload. No pointer map, global event
// queue or need to match timestamps across separate window aggregates.
pub(super) struct Timing(Option<u64>);

impl Timing {
    pub(super) fn created(start: Option<u64>) -> Self {
        Self(start.map(|start| {
            let now = host::now_us();
            CREATE_US.fetch_add(now.saturating_sub(start), Relaxed);
            now
        }))
    }

    pub(super) fn queued(&mut self) {
        if let Some(created) = self.0 {
            let now = host::now_us();
            QUEUE_US.fetch_add(now.saturating_sub(created), Relaxed);
            self.0 = Some(now);
        }
    }

    pub(super) fn adopted(&self) {
        if let Some(queued) = self.0 {
            let elapsed = host::now_us().saturating_sub(queued);
            ADOPT_US.fetch_add(elapsed, Relaxed);
            ADOPT_MAX_US.fetch_max(elapsed, Relaxed);
        }
    }
}

pub(super) fn report(report: u64) {
    let on = enabled();
    if !on && !super::opt61::enabled() {
        return;
    }
    let take = |v: &AtomicU64| v.swap(0, Relaxed);
    let reason = |k: u64| take(&DENIED[k as usize]);
    tracing::info!(
        "Opt63 prepare report={report} enabled={} commit_low={} commit_missing={} vram_low={} \
         vram_missing={} ram_low={} growth={} refreshing={} reuse={} oversize={} count_cap={} \
         bytes_cap={} late={} closed={} create_us={} adopt_us={} adopt_max_us={} abandoned={} \
         queue_us={} stale={} timed={} ram_missing={}",
        u8::from(on),
        reason(COMMIT_LOW),
        reason(COMMIT_MISSING),
        reason(VRAM_LOW),
        reason(VRAM_MISSING),
        reason(RAM_LOW),
        reason(GROWTH),
        reason(REFRESHING),
        take(&REUSE),
        take(&LIMITED[0]),
        take(&LIMITED[1]),
        take(&LIMITED[2]),
        take(&LATE),
        take(&CLOSED),
        take(&CREATE_US),
        take(&ADOPT_US),
        take(&ADOPT_MAX_US),
        take(&ABANDONED),
        take(&QUEUE_US),
        reason(STALE),
        u8::from(on && crate::opt56::diagnose()),
        reason(RAM_MISSING)
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt63_classification_preserves_reserves() {
        let reserve = MAX_BYTES + texheap::BLOCK;
        let commit = Some((5, 5 + 512 * MIB + reserve));
        let vram = Some((5, 5 + reserve));
        assert_eq!(classify(commit, vram, Some(true)), OK);
        assert_eq!(classify(None, vram, Some(true)), COMMIT_MISSING);
        assert_eq!(classify(commit, None, Some(true)), VRAM_MISSING);
        assert_eq!(classify(commit, vram, Some(false)), RAM_LOW);
        assert_eq!(classify(commit, vram, None), RAM_MISSING);
        for (budget, reason) in [(Some((6, 5 + 512 * MIB + reserve)), COMMIT_LOW), (None, COMMIT_MISSING)] {
            assert_eq!(classify(budget, vram, Some(true)), reason);
            assert!(!super::super::room(budget, vram, true));
        }
        assert_eq!(classify(commit, Some((6, 5 + reserve)), Some(true)), VRAM_LOW);
    }

    #[test]
    fn opt63_refresh_cannot_extend_old_grant_or_override_denial() {
        let state = AtomicU64::new(0);
        assert_eq!(verdict(&state, || 10, || OK), (OK, false));
        let probe = || {
            assert_eq!(verdict(&state, || 25, || panic!()), (OK, true));
            assert_eq!(verdict(&state, || 26, || panic!()), (REFRESHING, false));
            COMMIT_LOW
        };
        assert_eq!(verdict(&state, || 24, probe), (COMMIT_LOW, false));
        assert_eq!(verdict(&state, || 39, || panic!()), (COMMIT_LOW, false));
        assert_eq!(verdict(&state, || 40, || VRAM_MISSING), (VRAM_MISSING, false));
    }

    #[test]
    fn opt63_slow_probe_gets_no_grant() {
        let state = AtomicU64::new(0);
        let now = std::cell::Cell::new(0);
        let result = verdict(&state, || now.get(), || {
            now.set(TTL);
            OK
        });
        assert_eq!(result, (STALE, false));
        assert_eq!(verdict(&state, || TTL, || RAM_LOW), (RAM_LOW, false));
    }
}
