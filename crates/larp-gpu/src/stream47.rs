//! A metadata-only replay of the observed idle texture lifetimes. The three
//! capacities see identical release and lookup events, including releases of
//! textures later evicted by the real card budget. These are reuse candidates,
//! not measured savings or a physical residency guarantee.
use super::Name;
use std::collections::{BTreeMap, HashMap};
use std::ops::Bound::{Excluded, Unbounded};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use std::time::Instant;

/// Per-drain accelerator only. The caller keeps strong references in its
/// Seen vector in the original order. No address can be recycled mid-drain.
pub(crate) struct BurstIndex(Option<HashMap<usize, usize>>);
impl BurstIndex {
    pub(crate) fn new(len: usize, enabled: bool) -> Self {
        // In a synthetic half-repeated drain the map crossed the linear
        // scan near 128 operations. Keep smaller bursts allocation-free.
        let active = enabled && len >= 192;
        if active {
            INDEXED.fetch_add(1, Relaxed);
        }
        Self(active.then(|| HashMap::with_capacity(len.min(4096))))
    }
    pub(crate) fn lookup<T>(
        &self,
        key: &Arc<T>,
        scan: impl FnOnce() -> Option<usize>,
    ) -> Option<usize> {
        match &self.0 {
            Some(map) => map.get(&(Arc::as_ptr(key) as usize)).copied(),
            None => scan(),
        }
    }
    pub(crate) fn inserted<T>(&mut self, key: &Arc<T>, i: usize) {
        if let Some(map) = &mut self.0 {
            map.insert(Arc::as_ptr(key) as usize, i);
        }
    }
}
static INDEXED: AtomicU64 = AtomicU64::new(0);

// Bound both the worker log and submission hand-off. Only an already slow
// read claims a ticket. No formatting or waiting inside the submit path.
const MAX_TAILS: u64 = 16;
static TAILS: AtomicU64 = AtomicU64::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);
static SENT: Mutex<Vec<(SlowUpload, u64, u64)>> = Mutex::new(Vec::new());
pub fn claim_tail() -> bool {
    TAILS.fetch_add(1, Relaxed) < MAX_TAILS
}

#[derive(Clone, Copy)]
pub(crate) struct SlowUpload {
    seq: u64,
    handle: u64,
    change: u64,
    queued: u64,
}
impl SlowUpload {
    pub(crate) fn submitted(self, number: u64, sent: u64) {
        if let Ok(mut rows) = SENT.try_lock()
            && rows.len() < MAX_TAILS as usize
        {
            rows.push((self, number, sent));
        } else {
            SKIPPED.fetch_add(1, Relaxed);
        }
    }
}
pub(super) fn report() {
    let count = TAILS.swap(0, Relaxed);
    let skipped = SKIPPED.swap(0, Relaxed);
    let indexed = INDEXED.swap(0, Relaxed);
    tracing::info!(
        "Opt47 mip_drains indexed={indexed} tails={count} omitted={} dropped={skipped}",
        count.saturating_sub(MAX_TAILS)
    );
    let entries = SENT
        .try_lock()
        .ok()
        .map(|mut rows| std::mem::take(&mut *rows));
    for (s, submission, sent) in entries.into_iter().flatten() {
        tracing::info!(
            "Opt47 mip_sent seq={} handle={} change={} submission={submission} queued_us={} sent_us={sent} enqueue_to_send_us={}",
            s.seq,
            s.handle,
            s.change,
            s.queued,
            sent.saturating_sub(s.queued)
        );
    }
}

const CAPS: [u64; 3] = [512 << 20, 1024 << 20, 2048 << 20];
const MAX_NAMES: usize = 32768;

struct Ghost {
    tick: u64,
    key: [u32; 14],
    bytes: u64,
}

#[derive(Default, Clone, Copy)]
struct Tier {
    evicted_through: u64,
    retained: u64,
    hits: u64,
    extra: u64,
    extra_bytes: u64,
}

#[derive(Default, Clone, Copy)]
pub(super) struct Counts {
    tiers: [Tier; 3],
    asked: u64,
    live_hits: u64,
    kept_hits: u64,
    clipped: u64,
}

impl Counts {
    pub(super) fn report(self) {
        let Self {
            tiers,
            asked,
            live_hits,
            kept_hits,
            clipped,
        } = self;
        for (cap, tier) in CAPS.into_iter().zip(tiers) {
            tracing::info!(
                "Opt47 mip_cache cap_mib={} asked={asked} live_hits={live_hits} kept_hits={kept_hits} \
                 sim_hits={} extra={} extra_bytes={} retained={} clipped={clipped}",
                cap >> 20,
                tier.hits,
                tier.extra,
                tier.extra_bytes,
                tier.retained
            );
        }
    }
}

// A single release order, with a low-water mark for each capacity. An
// eviction in a smaller model never resurrects when a newer entry is used.
#[derive(Default)]
pub(super) struct Replay {
    idle: HashMap<Name, Ghost>,
    order: BTreeMap<u64, (Name, u64)>,
    pub(super) counts: Counts,
}

impl Replay {
    pub(super) fn remove(&mut self, name: Name) {
        if let Some(g) = self.idle.remove(&name) {
            self.order.remove(&g.tick);
            for tier in &mut self.counts.tiers {
                if g.tick > tier.evicted_through {
                    tier.retained -= g.bytes;
                }
            }
        }
    }

    pub(super) fn release(&mut self, name: Name, key: [u32; 14], bytes: u64, tick: u64) {
        self.remove(name);
        self.idle.insert(name, Ghost { tick, key, bytes });
        self.order.insert(tick, (name, bytes));
        for (tier, cap) in self.counts.tiers.iter_mut().zip(CAPS) {
            tier.retained += bytes;
            while tier.retained > cap {
                let mut range = self
                    .order
                    .range((Excluded(tier.evicted_through), Unbounded));
                let Some((&id, &(_, size))) = range.next() else {
                    break;
                };
                tier.evicted_through = id;
                tier.retained -= size;
            }
        }
        while let Some((&id, &(old, _))) = self.order.first_key_value() {
            if id > self.counts.tiers[2].evicted_through {
                if self.order.len() <= MAX_NAMES {
                    break;
                }
                self.counts.clipped += 1;
            }
            self.remove(old);
        }
    }

    // None means a real miss, Some(true) means an idle hit, and Some(false)
    // means shared with a live handle already. Reject mismatched descriptions.
    pub(super) fn lookup(&mut self, name: Name, key: &[u32; 14], found: Option<bool>) {
        self.counts.asked += 1;
        match found {
            Some(false) => {
                self.counts.live_hits += 1;
                return;
            }
            Some(true) => self.counts.kept_hits += 1,
            None => {}
        }
        let Some(g) = self.idle.get(&name).filter(|g| g.key == *key) else {
            return;
        };
        for tier in &mut self.counts.tiers {
            if g.tick > tier.evicted_through {
                tier.hits += 1;
                if found.is_none() {
                    tier.extra += 1;
                    tier.extra_bytes += g.bytes;
                }
            }
        }
        self.remove(name);
    }
}

/// One worker's synchronous mip completion. Wall times in microseconds.
/// Upload allocation is subtracted from detiling. The two lock intervals
/// include all work performed under MIPS, including any nested OPS lock.
#[derive(Default)]
pub struct Landing {
    pub(super) clock: Option<Instant>,
    pub(super) seq: u64,
    pub(super) pre_us: u64,
    pub tracked: bool,
    pub handle: u64,
    pub change: u64,
    pub bytes: u64,
    pub first_wait_us: u64,
    pub first_hold_us: u64,
    pub detile_us: u64,
    pub upload_us: u64,
    /// Subsets of upload_us, not additional stages.
    pub refill_wait_us: u64,
    pub make_us: u64,
    pub second_wait_us: u64,
    pub second_hold_us: u64,
}

impl Landing {
    pub(super) fn tag(&mut self) -> Option<Box<SlowUpload>> {
        if self.clock.is_none() || self.pre_us + self.elapsed() < 10_000 || !claim_tail() {
            return None;
        }
        self.tracked = true;
        Some(Box::new(SlowUpload {
            seq: self.seq,
            handle: self.handle,
            change: self.change,
            queued: crate::host::now_us(),
        }))
    }
    pub(super) fn elapsed(&self) -> u64 {
        self.clock.map_or(0, |t| t.elapsed().as_micros() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt47_burst_retries_failures_and_keeps_order() {
        let a = Arc::new(1);
        let b = Arc::new(1);
        for len in [191, 192, 512] {
            let mut idx = BurstIndex::new(len, true);
            assert_eq!(idx.0.is_some(), len >= 192);
            let mut seen = Vec::new();
            let mut sequence = Vec::new();
            for (key, success) in [(&a, false), (&b, true), (&a, true), (&b, true), (&a, true)] {
                let i = idx
                    .lookup(key, || seen.iter().position(|v| Arc::ptr_eq(key, v)))
                    .or_else(|| {
                        if !success {
                            return None;
                        }
                        idx.inserted(key, seen.len());
                        seen.push(key.clone());
                        Some(seen.len() - 1)
                    });
                sequence.push(i);
            }
            assert_eq!(sequence, [None, Some(0), Some(1), Some(0), Some(1)]);
        }
    }

    fn name(index: u32) -> Name {
        Name {
            path: 1,
            index,
            first: 2,
        }
    }

    #[test]
    fn opt47_idle_replay_respects_capacity_lifetime_and_descriptor() {
        let mut r = Replay::default();
        for i in 1..=3 {
            r.release(name(i), [1; 14], 512 << 20, i.into());
        }
        r.lookup(name(1), &[9; 14], None);
        r.lookup(name(3), &[1; 14], Some(true));
        r.lookup(name(2), &[1; 14], None);
        r.lookup(name(1), &[1; 14], None);
        r.lookup(name(1), &[1; 14], None);
        r.lookup(name(3), &[1; 14], Some(false));
        assert_eq!(r.counts.tiers.map(|t| t.hits), [1, 2, 3]);
        assert_eq!(
            r.counts.tiers.map(|t| t.extra_bytes),
            [0, 512 << 20, 1024 << 20]
        );
        assert_eq!(r.counts.tiers.map(|t| t.retained), [0; 3]);
        assert_eq!((r.counts.live_hits, r.counts.kept_hits), (1, 1));
        assert!(r.order.is_empty());
    }

    #[test]
    fn opt47_idle_superseded_and_oversize_entries_do_not_reappear() {
        let mut r = Replay::default();
        r.release(name(1), [2; 14], 63, 1);
        r.release(name(1), [3; 14], 64, 2);
        assert_eq!(r.counts.tiers.map(|t| t.retained), [64; 3]);
        r.release(name(2), [4; 14], CAPS[2] + 1, 3);
        assert!(r.idle.is_empty());
        assert_eq!(r.counts.tiers.map(|t| t.retained), [0; 3]);
    }
}
