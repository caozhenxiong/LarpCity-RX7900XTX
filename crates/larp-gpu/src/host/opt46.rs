//! Opt46. Two whole-group scheduling opportunities. Never release a guest
//! signal early and never infer independence from the sampled Opt32 graph.
//!
//! * On the two normal DIRECT queues the only movable edge is a graphics
//!   wait requested solely by a copyback layout change on either queue.
//!   Opt53 separately checks for hazards confined to the suffix.
//!   Only shader-free, explicit work crosses it. Keep the full compute
//!   fence ahead of every guest signal and any possible bindless access.
//! * On the native COMPUTE queue the entire private upload/hash group may
//!   overlap a disjoint private copy group under QUEUE_ORDER. Join before
//!   publishing any sends, submitting title commands or releasing the lock.
use super::{
    CardCopy, Deferred, Host, HostList, PreludeNotes, Step, Touch, dependencies::Across,
    furthest_wait, meet,
};
use crate::queues::{GRAPHICS, WHY_SHARED, WHY_UNTOLD};
use crate::shadow::Shadow;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering::Relaxed},
};

static COUNTS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Reason {
    Shape,
    Boundary,
    State,
    Implicit,
    Pipeline,
    Moved,
    Limit,
    NoWait,
    Unproved,
    Peer,
    Texture,
    Buffer,
    Held,
    Other,
    Proved,
    Queued,
    NativeEmpty,
    NativeLimit,
    NativeAlias,
}
static WHY: [AtomicU64; 19] = [const { AtomicU64::new(0) }; 19];
static PROOF_US: AtomicU64 = AtomicU64::new(0);

fn note(reason: Reason) {
    if crate::opt55::enabled(48) {
        WHY[reason as usize].fetch_add(1, Relaxed);
    }
}

pub(super) fn report55() {
    if !crate::opt55::enabled(48) {
        return;
    }
    let [
        shape,
        boundary,
        state,
        implicit,
        pipeline,
        moved,
        limit,
        no_wait,
        unproved,
        peer,
        texture,
        buffer,
        held,
        other,
        proved,
        queued,
        native_empty,
        native_limit,
        native_alias,
    ] = WHY.each_ref().map(|x| x.swap(0, Relaxed));
    let proof_us = PROOF_US.swap(0, Relaxed);
    tracing::info!(
        "Opt53 prefix shape={shape} boundary={boundary} state={state} implicit={implicit} pipeline={pipeline} moved={moved} limit={limit} no_wait={no_wait} unproved={unproved} peer={peer} texture={texture} buffer={buffer} held={held} other={other} proved={proved} queued={queued} proof_us={proof_us} native_empty={native_empty} native_limit={native_limit} native_alias={native_alias}"
    );
}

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
pub(super) struct Prefix<'a> {
    runs: &'a [&'a HostList],
    may_prove: bool,
}

pub(super) fn candidate<'a>(
    shape: bool,
    noted: &PreludeNotes,
    ends: &[usize],
    len: usize,
    runs: &'a [&'a HostList],
) -> Option<Prefix<'a>> {
    if !active() {
        return None;
    }
    if !shape {
        note(Reason::Shape);
        return None;
    }
    if !boundary(ends.first().copied(), len) {
        note(Reason::Boundary);
        return None;
    }
    let moved = &noted.moves;
    tally(0, 1);
    // No layout, draw, barrier, copy or write naming a moved resource
    // is allowed to cross the wait. Unknown reads on the peer are still
    // protected by the very same wait before the layer's layout change.
    // Never use a partially recorded or repeated list for this proof.
    for (i, &list) in runs.iter().take(64).enumerate() {
        let repeat = list.repeat();
        if !list.is_title()
            || repeat.syncs
            || repeat.again
            || list.released()
            || list.pass_state.load(Relaxed)
            || list.queries.has_work()
        {
            note(Reason::State);
            return None;
        }
        // As in HostList::untouched, the first draw/dispatch keeps its
        // pipeline. Reject all such lists: the peer may have a trailing
        // layout transition hidden from us by an indexed texture read.
        // Ray tracing and external features keep additional objects.
        let d = list.deferred();
        if !explicit_only(&d) {
            note(Reason::Implicit);
            return None;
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
            note(Reason::Pipeline);
            return None;
        }
        if !moved.is_empty() {
            let named = list.named.lock().unwrap_or_else(|e| e.into_inner());
            if moved.iter().any(|k| named.contains_key(k)) {
                note(Reason::Moved);
                return None;
            }
        }
        if last {
            return Some(Prefix {
                runs: &runs[..=i],
                may_prove: crate::opt55::enabled(53) && noted.read.is_empty(),
            });
        }
    }
    note(Reason::Limit);
    None
}

#[must_use]
pub(super) struct Join {
    fence: u64,
    found: [u32; 2],
    why: usize,
    narrowed: bool,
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
    Some(Join {
        fence,
        found,
        why: WHY_UNTOLD,
        narrowed: false,
    })
}

// Opt53 only. Work preceding the first signal may run before a shared
// fence solely if the resource causing the wait belongs to the suffix.
// Do not infer that from the whole batch's latest conflict: an older
// peer can still conflict with the prefix. Build the exact prefix outside
// the line lock and recheck *every* peer under it. The submit guard excludes
// new submissions. A changed set of flights fails closed.
impl Prefix<'_> {
    fn describe(&self) -> Result<Touch, Reason> {
        let mut budget = 256usize;
        for &list in self.runs {
            // An unqualified barrier or a texture write could interact
            // with an untracked bindless shader read on the peer.
            if list.has_barrier.load(Relaxed)
                || list.has_away.load(Relaxed)
                || !list
                    .entries
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_empty()
            {
                return Err(Reason::Unproved);
            }
            {
                let d = list.deferred();
                if !d.textures.is_empty()
                    || !d.backs.is_empty()
                    || !d.wrote.is_empty()
                    || !d.texture_backs.is_empty()
                    || !d.readbacks.is_empty()
                    || !d.readback_backs.is_empty()
                {
                    return Err(Reason::Unproved);
                }
                budget = budget.checked_sub(d.copies.len()).ok_or(Reason::Limit)?;
                for step in &d.copies {
                    // A live committed shadow pins the buffer identity
                    // until the flight lands. Require a complete in-bounds
                    // read. Never use a guest VA as an object identity.
                    let (Step::Refresh(s, lo, len, _) | Step::Exact(s, lo, len, _)) = step else {
                        return Err(Reason::Unproved);
                    };
                    if !s.carded()
                        || *len == 0
                        || lo.checked_add(*len).is_none()
                        || s.offset_in(*lo as u64).is_none()
                        || s.left(*lo as u64) < *len as u64
                    {
                        return Err(Reason::Unproved);
                    }
                }
            }
            let named = list.named.lock().unwrap_or_else(|e| e.into_inner());
            budget = budget.checked_sub(named.len()).ok_or(Reason::Limit)?;
            if named.values().any(|n| n.write || n._copy.rest().is_some()) {
                return Err(Reason::Unproved);
            }
        }
        // Touch::of compacts half-open intervals under the live Arc key.
        // No prelude reads, card compare, mixed tail or copy-back is ever
        // part of the prefix. Reject any dynamic buffer declarations too.
        let prefix = Touch::of(self.runs, None, &PreludeNotes::default(), 0);
        if !prefix.writes.is_empty() || !prefix.steps.is_empty() || !prefix.held.is_empty() {
            return Err(Reason::Unproved);
        }
        Ok(prefix)
    }

    pub(super) fn schedule(
        self,
        host: &Host,
        deps: &Across,
        floor: u64,
        completed: Option<u64>,
        peers: usize,
    ) -> Option<Join> {
        if let Some(join) = after_prefix(deps) {
            return Some(join);
        }
        if deps.shared == 0 {
            note(Reason::NoWait);
            return None;
        }
        if !self.may_prove || peers == 0 || peers > 64 {
            note(if peers > 64 {
                Reason::Limit
            } else {
                Reason::Unproved
            });
            return None;
        }
        let start = crate::opt55::diagnose().then(super::now_us);
        let result = self.describe().and_then(|prefix| {
            host.flights(
                crate::queues::COMPUTE,
                super::FlightScope::Dependencies(floor),
                completed,
                |flights, _| Some(prove(&prefix, flights.map(|f| f.touch_ref()), peers, deps)),
            )
            .unwrap_or(Err(Reason::Peer))
        });
        if let Some(start) = start {
            PROOF_US.fetch_add(super::now_us().saturating_sub(start), Relaxed);
        }
        match result {
            Ok(join) => {
                note(Reason::Proved);
                Some(join)
            }
            Err(reason) => {
                note(reason);
                None
            }
        }
    }
}

fn prove<'a>(
    prefix: &Touch,
    peers: impl Iterator<Item = Option<&'a Touch>>,
    expected: usize,
    deps: &Across,
) -> Result<Join, Reason> {
    let mut inspected = 0;
    for other in peers {
        let peer = other.ok_or(Reason::Peer)?;
        let overlap = meet(prefix, peer);
        if overlap.held {
            return Err(Reason::Held);
        }
        if overlap.order {
            return Err(if overlap.textures {
                Reason::Texture
            } else if overlap.ranges {
                Reason::Buffer
            } else {
                Reason::Other
            });
        }
        inspected += 1;
    }
    if inspected == 0 || inspected != expected || deps.shared == 0 {
        return Err(Reason::Peer);
    }
    let (untold, found) = deps.untold.unwrap_or_default();
    let (fence, why) = furthest_wait((deps.shared, WHY_SHARED), (untold, WHY_UNTOLD));
    Ok(Join {
        fence,
        why,
        found,
        narrowed: true,
    })
}

impl Join {
    pub(super) fn install(self, host: &Host, lists: usize) {
        let queued = host.order(GRAPHICS, self.fence, self.why);
        if self.found != [0, 0] {
            crate::queues::untold_textures(GRAPHICS, self.found, queued && self.why == WHY_UNTOLD);
        }
        if self.narrowed && queued && lists != 0 {
            note(Reason::Queued);
        }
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
    if !active() {
        return false;
    }
    if copies.is_empty() || dirty.is_empty() {
        note(Reason::NativeEmpty);
        return false;
    }
    tally(5, 1);
    // Bound proof cost. Reject the whole group on any uncertainty.
    if dirty.len().saturating_mul(copies.len()) > 512 {
        note(Reason::NativeLimit);
        return false;
    }
    let key = |s: &Arc<Shadow>| s.carded().then_some(Arc::as_ptr(s));
    let allowed = independent(
        dirty.iter().map(|(s, _)| key(s)),
        copies.iter().map(|c| [key(&c.src), key(&c.dst)]),
    );
    if !allowed {
        note(Reason::NativeAlias);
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
    use crate::host::{TexUse, dependencies::across, signal_group_boundaries};

    #[test]
    fn opt53_only_the_suffix_may_conflict_keep_the_greatest_fence() {
        let mut prefix = Touch::default();
        prefix.reads.insert(70, vec![(1, 32)]);
        let mut whole = Touch::default();
        whole.reads.insert(70, vec![(1, 64)]);
        let mut older = Touch::default();
        older.writes.insert(70, vec![(32, 64)]);
        let mut newest = Touch::default();
        newest.writes.insert(80, vec![(1, 64)]);
        newest.textures.insert(
            7,
            TexUse {
                write: false,
                bracket: true,
            },
        );
        let peers = [(12, Some(&older)), (17, Some(&newest))];
        let deps = across(&whole, peers.into_iter(), 0, 0).unwrap();
        assert_eq!(deps.shared, 12);
        assert!(after_prefix(&deps).is_none());
        let join = prove(&prefix, peers.into_iter().map(|p| p.1), 2, &deps).unwrap();
        assert_eq!(
            (join.fence, join.why, join.narrowed),
            (17, WHY_UNTOLD, true)
        );
        let no_bracket = Across {
            shared: 12,
            untold: None,
            unordered: [0; 3],
        };
        let join = prove(&prefix, [Some(&older)].into_iter(), 1, &no_bracket).unwrap();
        assert_eq!((join.fence, join.why), (12, WHY_SHARED));

        // A single byte of intersection in an *older* flight is sufficient.
        prefix.reads.get_mut(&70).unwrap()[0].1 += 1;
        assert!(matches!(
            prove(&prefix, peers.into_iter().map(|p| p.1), 2, &deps),
            Err(Reason::Buffer)
        ));
    }

    #[test]
    fn opt53_rejects_unknown_missing_held_and_moved_peers() {
        let mut prefix = Touch::default();
        prefix.reads.insert(4, vec![(1, 8)]);
        prefix.textures.insert(
            1,
            TexUse {
                write: false,
                bracket: false,
            },
        );
        let deps = Across {
            shared: 8,
            untold: None,
            unordered: [0; 3],
        };
        let mut other = Touch::default();
        assert!(matches!(
            prove(&prefix, [None].into_iter(), 1, &deps),
            Err(Reason::Peer)
        ));
        assert!(matches!(
            prove(&prefix, [Some(&other)].into_iter(), 2, &deps),
            Err(Reason::Peer)
        ));
        other.held.insert(4);
        assert!(matches!(
            prove(&prefix, [Some(&other)].into_iter(), 1, &deps),
            Err(Reason::Held)
        ));
        other.held.clear();
        other.textures.insert(
            1,
            TexUse {
                write: false,
                bracket: true,
            },
        );
        assert!(matches!(
            prove(&prefix, [Some(&other)].into_iter(), 1, &deps),
            Err(Reason::Other)
        ));
        other.textures.insert(
            1,
            TexUse {
                write: true,
                bracket: false,
            },
        );
        assert!(matches!(
            prove(&prefix, [Some(&other)].into_iter(), 1, &deps),
            Err(Reason::Texture)
        ));
    }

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
