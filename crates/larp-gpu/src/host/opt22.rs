//! AMD trial: reduce dependency work using only observed queue order. A
//! cached proof can be stale (a missed opportunity), never speculative.
use std::sync::atomic::{
    AtomicU64,
    Ordering::{Acquire, Relaxed, Release},
};

#[derive(Default)]
pub(super) struct Coverage {
    /// Receiver index -> highest peer fence already waited or completed.
    peer: [AtomicU64; 2],
    /// Producer index -> COPY fence already waited or completed.
    copy: [AtomicU64; 2],
    /// First successful producer signal after each new COPY dependency.
    /// One atomic pair, so a concurrent observer cannot tear the edge.
    edge: [AtomicU64; 2],
    history: [[AtomicU64; 8]; 2],
    next: [AtomicU64; 2],
}

impl Coverage {
    pub(super) fn ordered(&self, receiver: usize, value: u64) {
        // Only called inside Host::waited, after successful ordering.
        self.peer[receiver].store(value, Release);
    }

    pub(super) fn ordered_copy(&self, producer: usize, value: u64) {
        // Only called inside Host::copy_waited after successful ordering.
        self.copy[producer].store(value, Release);
    }

    pub(super) fn before_signal(&self, producer: usize) -> u64 {
        self.copy[producer].load(Acquire)
    }

    pub(super) fn signalled(&self, producer: usize, fence: u64, copy_before: u64) {
        // Never truncate or wrap a fence. Stop adding edges on overflow.
        let entry = &self.edge[producer];
        if copy_before > u64::from(u32::MAX)
            || fence > u64::from(u32::MAX)
            || copy_before <= (entry.load(Relaxed) & u64::from(u32::MAX))
        {
            return;
        }
        let pair = (fence << 32) | copy_before;
        if crate::opt40::order() {
            self.remember(
                producer,
                entry.swap(pair, std::sync::atomic::Ordering::AcqRel),
            );
        } else {
            entry.store(pair, Release);
        }
    }

    fn remember(&self, producer: usize, pair: u64) {
        if pair != 0 {
            let i = self.next[producer].fetch_add(1, Relaxed) as usize % 8;
            self.history[producer][i].store(pair, Release);
        }
    }

    // Each atomic pair is a completed queue ordering proof, even if a more
    // recent signal on the same queue is not yet covered by the receiver.
    fn recent(&self, receiver: usize, value: u64) -> bool {
        let covered = self.peer[receiver].load(Acquire);
        covered != 0
            && self.history[1 - receiver].iter().any(|entry| {
                let pair = entry.load(Acquire);
                let fence = pair >> 32;
                fence != 0 && fence <= covered && (pair & u64::from(u32::MAX)) >= value
            })
    }

    pub(super) fn covers_copy(&self, receiver: usize, value: u64) -> bool {
        let edge = self.edge[1 - receiver].load(Acquire);
        let (fence, copy) = (edge >> 32, edge & u64::from(u32::MAX));
        if fence == 0 || value > copy {
            return false;
        }
        if self.peer[receiver].load(Acquire) >= fence {
            return true;
        }
        let hit = crate::opt40::order() && self.recent(receiver, value);
        if hit {
            crate::opt40::tally(17, 1);
        }
        hit
    }

    pub(super) fn covers_scan(&self, producer: usize, latest: u64) -> bool {
        !cfg!(feature = "diagnostics") && self.peer[1 - producer].load(Acquire) >= latest
    }
}

pub(super) static SCANS: AtomicU64 = AtomicU64::new(0);
pub(super) static COPIES: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt22_copy_requires_both_edges_and_the_correct_queues() {
        for src in 0..=1 {
            let dst = 1 - src;
            let c = Coverage::default();
            c.ordered_copy(src, 9);
            let snapshot = c.before_signal(src);
            c.ordered_copy(src, 10);
            c.signalled(src, 32, snapshot);
            c.ordered(dst, 31);
            assert!(!c.covers_copy(dst, 9));
            c.ordered(dst, 32);
            assert!(c.covers_copy(dst, 9));
            assert!(!c.covers_copy(src, 9));
            assert!(!c.covers_copy(dst, 10));
            assert!(!c.covers_scan(src, 33));
            assert_eq!(c.covers_scan(src, 32), !cfg!(feature = "diagnostics"));
            c.signalled(src, 33, c.before_signal(src));
            assert!(!c.covers_copy(dst, 10));
            c.ordered(dst, 33);
            assert!(c.covers_copy(dst, 10));
            c.signalled(src, 34, 10);
            assert!(c.covers_copy(dst, 10)); // first signal still proves it
        }
    }

    #[test]
    fn opt37_requires_both_real_edges() {
        for src in 0..2 {
            let c = Coverage::default();
            let dst = 1 - src;
            c.remember(src, (41 << 32) | 8);
            c.remember(src, (42 << 32) | 11);
            c.ordered(dst, 40);
            assert!(!c.recent(dst, 8));
            c.ordered(dst, 41);
            assert!(c.recent(dst, 8));
            assert!(!c.recent(src, 8));
            assert!(!c.recent(dst, 9));
            assert!(!c.recent(dst, 1 << 32));
            for i in 0..8 {
                c.remember(src, ((43 + i) << 32) | 12);
            }
            assert!(!c.recent(dst, 8));
        }
    }

    #[test]
    fn opt22_never_truncates_a_64_bit_fence() {
        let c = Coverage::default();
        c.ordered(1, 3);
        c.signalled(0, (1 << 32) + 2, 3);
        assert!(!c.covers_copy(1, 3));
        c.signalled(0, 2, (1 << 32) + 3);
        assert!(!c.covers_copy(1, 3));
    }
}
