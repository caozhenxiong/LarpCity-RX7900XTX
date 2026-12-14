//! Bounded COPY versions. Only reserved piece buffers have known, disjoint
//! storage for different live resources. The title and arbitrary GPU accesses
//! always retain the original full wait. No CPU map, lease or pointer is kept.
use super::{CopyClass, FastMap, copy_stream::Info};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

const MAX_KEYS: usize = 4096;
const PIECE: usize = CopyClass::Pieces as usize;
static STATS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

#[derive(Default)]
pub(super) struct Versions {
    // The COPY fence itself is the monotonically increasing version number.
    // Address reuse can only add a false dependency. Forgetting an identity
    // raises a mandatory floor covering *all* the entries we discarded.
    fence: u64,
    floor: u64,
    last_piece: u64,
    pending: bool,
    pieces: FastMap<usize, u64>,
    // For general objects the allocation may alias. Observe only.
    uploads: FastMap<usize, u64>,
    upload_floor: u64,
}

impl Versions {
    // Called under submitted, after the relevant ExecuteCommandLists. Include
    // even eliminated ranges: a superset is conservative. No intermediate
    // fence signal is possible in copy_send_prepared.
    pub(super) fn record(&mut self, keys: &[Info]) {
        let version = self.fence + 1;
        let mut prev = None;
        let mut counts = [0; 4];
        for &(dst, _, _, _, _, class) in keys {
            if prev == Some((dst, class)) {
                continue;
            }
            prev = Some((dst, class));
            counts[class] += 1;
            self.pending = true;
            let (map, floor) = if class == PIECE {
                self.last_piece = version;
                (&mut self.pieces, &mut self.floor)
            } else {
                (&mut self.uploads, &mut self.upload_floor)
            };
            if map.len() >= MAX_KEYS {
                map.clear();
                *floor = version;
                STATS[4].fetch_add(1, Relaxed);
            }
            map.insert(dst, version);
        }
        for (s, n) in STATS.iter().zip(counts) {
            if n != 0 {
                s.fetch_add(n, Relaxed);
            }
        }
    }

    pub(super) fn seal(&mut self, value: u64) {
        if !self.pending || self.fence.checked_add(1) != Some(value) {
            // An upload not seen during startup, or any gap in the record.
            self.pieces.clear();
            self.uploads.clear();
            self.floor = value;
            self.upload_floor = value;
            self.last_piece = value;
        }
        self.fence = value;
        self.pending = false;
    }

    pub(super) fn unmap(&self, resources: &[usize], latest_piece: u64) -> Option<u64> {
        if resources.is_empty()
            || self.pending
            || self.last_piece != latest_piece
            || self.fence < latest_piece
        {
            return None;
        }
        // Any live destination written since floor must have a retained
        // entry. A miss can omit only writes at or below that floor,
        // including for a newly allocated non-geometry sparse resource.
        let mut need = self.floor;
        for key in resources {
            if *key == 0 {
                return None;
            }
            need = need.max(self.pieces.get(key).copied().unwrap_or(0));
        }
        (need <= latest_piece).then_some(need)
    }

    pub(super) fn observe(&self, buffers: impl Iterator<Item = usize>) {
        if self.pending {
            return;
        }
        let mut target = self.upload_floor.max(self.floor);
        for key in buffers {
            target = target
                .max(self.uploads.get(&key).copied().unwrap_or(0))
                .max(self.pieces.get(&key).copied().unwrap_or(0));
        }
        STATS[8].fetch_add(1, Relaxed);
        if target < self.fence {
            STATS[9].fetch_add(1, Relaxed);
        }
    }
}

pub(super) fn decision(narrower: bool, applied: bool) {
    STATS[5].fetch_add(1, Relaxed);
    if narrower {
        STATS[6].fetch_add(1, Relaxed);
    }
    if applied {
        STATS[7].fetch_add(1, Relaxed);
    }
}

pub(crate) fn report(report: u64) {
    if !crate::opt47::enabled(44) {
        return;
    }
    let [
        heap,
        object,
        taken,
        pieces,
        resets,
        queries,
        smaller,
        applied,
        card,
        predicted,
    ] = STATS.each_ref().map(|v| v.swap(0, Relaxed));
    tracing::info!(
        "Opt47 ready report={report} heap={heap} object={object} taken={taken} pieces={pieces} resets={resets} queries={queries} smaller={smaller} applied={applied} card={card} predicted={predicted}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    fn piece(dst: usize) -> Info {
        (dst, 9, 0, 0, 32, PIECE)
    }
    #[test]
    fn opt45_versions_only_shorten_for_known_resources() {
        let mut v = Versions::default();
        v.record(&[piece(1), piece(2)]);
        assert_eq!(v.unmap(&[1], 1), None);
        v.seal(1);
        v.record(&[piece(2), piece(2)]);
        v.seal(2);
        assert_eq!(v.unmap(&[1], 2), Some(1));
        assert_eq!(v.unmap(&[777], 2), Some(0));
        assert_eq!(v.unmap(&[1, 2], 2), Some(2));
        assert_eq!(v.unmap(&[1], 3), None);
        assert_eq!(v.unmap(&[], 2), None);
        assert_eq!(v.unmap(&[0], 2), None);
        v.record(&[piece(1)]);
        v.seal(3);
        assert_eq!(v.unmap(&[1], 3), Some(3));
    }
    #[test]
    fn opt45_gaps_evictions_and_unrelated_work_are_conservative() {
        let mut v = Versions::default();
        v.record(&(1..=MAX_KEYS + 1).map(piece).collect::<Vec<_>>());
        v.seal(1);
        assert_eq!(v.unmap(&[1], 1), Some(1));
        v.record(&[(1, 0, 0, 0, 12, CopyClass::Heap as usize)]);
        v.seal(2);
        assert_eq!(v.unmap(&[1], 1), Some(1));
        v.seal(6);
        assert_eq!(v.unmap(&[2], 6), Some(6));
        v.record(&[piece(2)]);
        v.seal(7);
        assert_eq!(v.unmap(&[1], 7), Some(6));
        assert_eq!(v.unmap(&[2], 7), Some(7));
    }
}
