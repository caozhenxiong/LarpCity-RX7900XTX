//! Opt46. Two whole-group scheduling opportunities. Never release a guest
//! signal early and never infer independence from the sampled Opt32 graph.
//!
//! * On the two normal DIRECT queues the only movable edge is a graphics
//!   wait requested solely by a copyback layout change on either queue.
//!   Only shader-free, explicit work crosses it. Keep the full compute
//!   fence ahead of every guest signal and any possible bindless access.
//! * On the native COMPUTE queue the entire private upload/hash group may
//!   overlap a disjoint private copy group under QUEUE_ORDER. Join before
//!   publishing any sends, submitting title commands or releasing the lock.
use super::{CardCopy, Deferred, Host, HostList, dependencies::Across};
use crate::queues::{GRAPHICS, WHY_UNTOLD};
use crate::shadow::Shadow;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering::Relaxed},
};

static COUNTS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

fn tally(i: usize, n: u64) {
    COUNTS[i].fetch_add(n, Relaxed);
}

fn active() -> bool {
    crate::opt47::enabled(46)
        && crate::queues::for_kind(2) == crate::queues::COMPUTE
        && !cfg!(feature = "diagnostics")
        && !crate::pix::capturing()
}

pub(super) fn boundary(end: Option<usize>, len: usize) -> bool {
    end.is_some_and(|i| i != 0 && i < len)
}

fn explicit_only(d: &Deferred) -> bool {
    d.kept.is_empty()
        && d.kept_ids.is_empty()
        && d.held.is_empty()
        && d.copies_held.is_empty()
        && d.indirect_used == 0
        && !d.budget_zeroed
}

// 'ends' is the list index at a bottom-of-pipe write. The caller has
// verified zero or one copyback list after the title, no native title tail,
// no setup wait, and no card plan. A boundary at zero would publish a
// signal before the graphics prefix. Do not change that case.
pub(super) fn can_delay(moved: &[usize], ends: &[usize], len: usize, runs: &[&HostList]) -> bool {
    if !boundary(ends.first().copied(), len) || !active() {
        return false;
    }
    tally(0, 1);
    // No layout, draw, barrier, copy or write naming a moved resource
    // is allowed to cross the wait. Unknown reads on the peer are still
    // protected by the very same wait before the layer's layout change.
    // Never use a partially recorded or repeated list for this proof.
    for &list in runs.iter().take(64) {
        let repeat = list.repeat();
        if !list.is_title()
            || repeat.syncs
            || repeat.again
            || list.released()
            || list.pass_state.load(Relaxed)
            || list.queries.has_work()
        {
            return false;
        }
        // As in HostList::untouched, the first draw/dispatch keeps its
        // pipeline. Reject all such lists: the peer may have a trailing
        // layout transition hidden from us by an indexed texture read.
        // Ray tracing and external features keep additional objects.
        let d = list.deferred();
        if !explicit_only(&d) {
            return false;
        }
        let last = d.ends_at_write;
        drop(d);
        if !list
            .twins
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
            || !list
                .pipelines
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty()
        {
            return false;
        }
        if !moved.is_empty() {
            let named = list.named.lock().unwrap_or_else(|e| e.into_inner());
            if moved.iter().any(|k| named.contains_key(k)) {
                return false;
            }
        }
        if last {
            return true;
        }
    }
    false
}

#[must_use]
pub(super) struct Join {
    fence: u64,
    found: [u32; 2],
}

// Across MUST be the exhaustive scan, never a scan that stopped after
// finding the greatest wait. A shared hazard (including an unknown peer)
// can require even the first graphics command to wait. An untracked
// bracket only protects a potential shader read on the other queue. The
// prefix is shader-free; both the earliest possible shader and any
// graphics copyback layout change remain after the original fence.
pub(super) fn after_prefix(deps: &Across) -> Option<Join> {
    tally(1, 1);
    let (fence, found) = deps.untold?;
    if deps.shared != 0 || fence == 0 || found == [0, 0] {
        return None;
    }
    Some(Join { fence, found })
}

impl Join {
    pub(super) fn install(self, host: &Host, lists: usize) {
        let queued = host.order(GRAPHICS, self.fence, WHY_UNTOLD);
        crate::queues::untold_textures(GRAPHICS, self.found, queued);
        if lists != 0 {
            tally(2, 1);
            tally(3, lists as u64);
            tally(4, u64::from(queued));
        }
    }
}

// Only shadow.card buffers qualify. Each is a standalone committed UAV
// (shadow::card_for -> Host::uav_buffer), never an alias, sparse or placed
// object. Their staging, 'before' and global hash results are distinct
// private allocations and cannot be a CardCopy endpoint. Keep both
// directions of every copy, even for disjoint subranges of one buffer.
fn independent<K: Eq>(
    hashes: impl Iterator<Item = Option<K>> + Clone,
    copies: impl Iterator<Item = [Option<K>; 2]>,
) -> bool {
    copies
        .flatten()
        .all(|buffer| buffer.is_some() && hashes.clone().all(|key| key.is_some() && key != buffer))
}

pub(super) fn parallel_copies(
    dirty: &[(Arc<Shadow>, Vec<(usize, usize)>)],
    copies: &[CardCopy],
) -> bool {
    if copies.is_empty() || dirty.is_empty() || !active() {
        return false;
    }
    tally(5, 1);
    // Bound proof cost. Reject the whole group on any uncertainty.
    if dirty.len().saturating_mul(copies.len()) > 512 {
        return false;
    }
    let key = |s: &Arc<Shadow>| s.carded().then_some(Arc::as_ptr(s));
    let allowed = independent(
        dirty.iter().map(|(s, _)| key(s)),
        copies.iter().map(|c| [key(&c.src), key(&c.dst)]),
    );
    if !allowed {
        tally(6, 1);
    }
    allowed
}

pub(super) fn joined(copies: usize) {
    tally(7, 1);
    tally(8, copies as u64);
}

pub(super) fn report(report: u64) {
    if !crate::opt47::enabled(46) {
        return;
    }
    let [
        moves,
        checked,
        delayed,
        lists,
        waits,
        pairs,
        rejected,
        native,
        copies,
    ] = COUNTS.each_ref().map(|v| v.swap(0, Relaxed));
    tracing::info!(
        "Opt46 overlap report={report} moves={moves} checked={checked} delayed={delayed} lists={lists} waits={waits} pairs={pairs} rejected={rejected} native={native} copies={copies}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{TexUse, Touch, dependencies::across, signal_group_boundaries};

    #[test]
    fn opt46_rejects_indirect_external_and_unresolved_pipeline_access() {
        let mut d = Deferred::default();
        assert!(explicit_only(&d));
        d.budget_zeroed = true;
        assert!(!explicit_only(&d));
        d.budget_zeroed = false;
        d.indirect_used = 1;
        assert!(!explicit_only(&d));
        d.indirect_used = 0;
        d.held.push(Box::new(0u8));
        assert!(!explicit_only(&d));
        d.held.clear();
        // A failed QueryInterface still leaves evidence of a pipeline.
        d.kept_ids.insert(17);
        assert!(!explicit_only(&d));
    }

    #[test]
    fn opt46_all_copy_endpoints_must_be_distinct_from_every_hash_buffer() {
        let keys = [Some(4), Some(7)].into_iter();
        let ab = [Some(1), Some(2)];
        assert!(independent(
            keys.clone(),
            [ab, [Some(9), Some(3)]].into_iter()
        ));
        for hazard in [Some(4), Some(7), None] {
            assert!(!independent(
                keys.clone(),
                [ab, [Some(9), hazard]].into_iter()
            ));
            assert!(!independent(
                keys.clone(),
                [[hazard, Some(3)], ab].into_iter()
            ));
        }
        assert!(!independent([None].into_iter(), [ab].into_iter()));
    }

    #[test]
    fn opt46_late_wait_stays_before_every_guest_signal() {
        for (end, len) in [(None, 3), (Some(0), 3), (Some(3), 3), (Some(4), 3)] {
            assert!(!boundary(end, len));
        }
        assert!(boundary(Some(2), 6));
        let mut wait = Some(17);
        let mut events = Vec::new();
        let (marks, _) = signal_group_boundaries(&[2, 2, 4], |_, end| {
            events.push(end);
            if let Some(value) = wait.take() {
                events.push(value);
            }
            events.push(100 + end);
            Ok::<_, ()>(end as u64)
        })
        .unwrap();
        assert_eq!(events, [2, 17, 102, 4, 104]);
        assert_eq!(marks, [2, 2, 4]);
    }

    #[test]
    fn opt46_shader_free_prefix_only_allows_copyback_hazards() {
        let mut g = Touch::default();
        let mut reverse = Touch::default();
        let mut written = Touch::default();
        let mut range = Touch::default();
        let clean = Touch::default();
        let moved = TexUse {
            write: false,
            bracket: true,
        };
        g.textures.insert(1, moved);
        g.textures.insert(
            2,
            TexUse {
                write: false,
                bracket: false,
            },
        );
        g.reads.insert(8, vec![(0, 64)]);
        reverse.textures.insert(3, moved);
        written.textures.insert(
            2,
            TexUse {
                write: true,
                bracket: false,
            },
        );
        range.writes.insert(8, vec![(32, 64)]);
        let join = |older: Option<&Touch>| {
            let peers = [(8, older), (11, Some(&clean))];
            let deps = across(&g, peers.into_iter(), 0, 0).unwrap();
            assert_eq!(deps.untold.unwrap().0, 11);
            after_prefix(&deps)
        };
        assert_eq!(join(Some(&clean)).unwrap().fence, 11);
        assert_eq!(join(Some(&reverse)).unwrap().found, [1, 1]);
        for hazard in [None, Some(&written), Some(&range)] {
            assert!(join(hazard).is_none());
        }
        let g = Touch::default();
        let peers = [(8, Some(&reverse)), (11, Some(&clean))];
        let deps = across(&g, peers.into_iter(), 0, 0).unwrap();
        let join = after_prefix(&deps).unwrap();
        assert_eq!((join.fence, join.found), (8, [0, 1]));
    }
}
