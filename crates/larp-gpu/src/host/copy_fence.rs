//! Fence coverage for all COPY work and for writes to streamed geometry.

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};

const PENDING: u8 = 1;
const PIECES: u8 = 2;

/// All users hold the host submission lock. Atomics let the host retain
/// interior mutability without taking an additional lock on submission.
#[derive(Default)]
pub(super) struct CopyFence {
    pending: AtomicU8,
    all: AtomicU64,
    pieces: AtomicU64,
}

impl CopyFence {
    pub(super) fn last_sealed_piece(&self) -> Option<u64> {
        (self.pending.load(Relaxed) == 0).then(|| self.pieces.load(Relaxed))
    }

    /// All pending pieces must have been signalled. A later upload to
    /// non-reserved storage is irrelevant to unmapping reserved geometry.
    /// The ordinary list path still orders every upload before execution.
    pub(super) fn unmap_piece_target(&self, ordered: u64) -> Option<u64> {
        let pieces = self.pieces.load(Relaxed);
        (self.pending.load(Relaxed) & PIECES == 0
            && ordered < pieces
            && pieces < self.all.load(Relaxed))
            .then_some(pieces)
    }

    pub(super) fn sent(&self, pieces: bool) {
        let flags = PENDING | if pieces { PIECES } else { 0 };
        let pending = self.pending.load(Relaxed);
        if pending & flags != flags {
            self.pending.store(pending | flags, Relaxed);
        }
    }

    pub(super) fn signal(&self, send: impl FnOnce(u64)) -> u64 {
        let previous = self.all.load(Relaxed);
        let pending = self.pending.load(Relaxed);
        if pending == 0 {
            return previous;
        }
        let next = previous + 1;
        send(next);
        self.all.store(next, Relaxed);
        if pending & PIECES != 0 {
            self.pieces.store(next, Relaxed);
        }
        self.pending.store(0, Relaxed);
        next
    }

    /// An unmap only touches reserved buffers. On COPY, the only uploads
    /// targeting one are streamed pieces. Bypass unrelated trailing uploads
    /// only once the graphics queue already covers every piece upload.
    /// Otherwise the caller must still order at least the piece prefix.
    pub(super) fn unmap_is_covered(&self, ordered: u64) -> bool {
        let pending = self.pending.load(Relaxed);
        pending & PIECES == 0
            && self.pieces.load(Relaxed) <= ordered
            && (self.all.load(Relaxed) > ordered || pending != 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unmap_can_split_only_a_signalled_piece_prefix() {
        let copy = CopyFence::default();
        copy.sent(true);
        assert_eq!(copy.unmap_piece_target(0), None);
        copy.signal(|_| {});
        assert_eq!(copy.unmap_piece_target(0), None);
        copy.sent(false);
        copy.signal(|_| {});
        assert_eq!(copy.unmap_piece_target(0), Some(1));
        assert_eq!(copy.unmap_piece_target(1), None);
        copy.sent(true);
        assert_eq!(copy.unmap_piece_target(0), None);
        copy.signal(|_| {});
        assert_eq!(copy.unmap_piece_target(0), None);
    }

    #[test]
    fn tile_unmaps_keep_piece_writes_and_omit_unrelated_fence_targets() {
        let copy = CopyFence::default();
        let mut signals = Vec::new();
        assert!(!copy.unmap_is_covered(0));
        copy.sent(false);
        assert!(copy.unmap_is_covered(0));
        assert_eq!(copy.signal(|n| signals.push(n)), 1);
        assert!(copy.unmap_is_covered(0));
        assert!(!copy.unmap_is_covered(1));

        copy.sent(true);
        copy.sent(false);
        assert!(!copy.unmap_is_covered(1));
        assert_eq!(copy.signal(|n| signals.push(n)), 2);
        assert_eq!(copy.signal(|_| unreachable!()), 2);
        assert!(!copy.unmap_is_covered(1));

        copy.sent(false);
        assert!(!copy.unmap_is_covered(1));
        assert!(copy.unmap_is_covered(2));
        assert_eq!(copy.signal(|n| signals.push(n)), 3);
        assert!(!copy.unmap_is_covered(1));
        assert!(copy.unmap_is_covered(2));
        assert!(!copy.unmap_is_covered(3));

        copy.sent(true);
        assert!(!copy.unmap_is_covered(3));
        assert_eq!(copy.signal(|n| signals.push(n)), 4);
        assert!(!copy.unmap_is_covered(3));
        assert_eq!(signals, [1, 2, 3, 4]);
    }
}
