//! Opt27 reduces the number of unfinished peers we have to describe.
//! Opt29 uses a real GRAPHICS signal only for a proven value-only tail.
//! None of these paths changes guest signals, retirement or list ownership.

use super::{
    FlightTouch, Flights, HostList, Shared, Touch, bracketed,
    dependencies::{Across, across},
    meet, untold,
};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static SCANS: AtomicU64 = AtomicU64::new(0);
static INSPECTED: AtomicU64 = AtomicU64::new(0);
static ELIDED: AtomicU64 = AtomicU64::new(0);
static MARKED: AtomicU64 = AtomicU64::new(0);
static PROVEN: AtomicU64 = AtomicU64::new(0);
static NARROWED: AtomicU64 = AtomicU64::new(0);
pub(super) static UNMAP: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Default)]
pub(super) struct Policy {
    deps: bool,
    pub(super) overlap: bool,
}

impl Policy {
    pub(super) fn current() -> Self {
        let deps = std::env::var("LARP_OPT27_DEPS").as_deref() == Ok("1");
        let overlap = std::env::var("LARP_OPT29_OVERLAP").as_deref() == Ok("1");
        if deps || overlap {
            ACTIVE.store(true, Relaxed);
            tracing::info!("AMD dependency policy opt27={deps} opt29={overlap}");
        }
        Self { deps, overlap }
    }

    pub(super) fn scan(
        self,
        submission: &Touch,
        flights: Flights<'_>,
        covered: u64,
        floor: u64,
        required: u64,
    ) -> Option<Across> {
        if !self.deps && !self.overlap {
            return across(
                submission,
                flights.map(|f| (f.fence, f.touch_ref())),
                covered,
                floor,
            );
        }
        let mut stats = Stats::default();
        let result = self.reverse(
            submission,
            flights.rev().map(|f| (f.fence, move || f.touch_ref())),
            covered,
            floor,
            required,
            &mut stats,
        );
        SCANS.fetch_add(1, Relaxed);
        INSPECTED.fetch_add(stats.inspected, Relaxed);
        if stats.elided != 0 {
            ELIDED.fetch_add(stats.elided, Relaxed);
        }
        if stats.narrowed {
            NARROWED.fetch_add(1, Relaxed);
        }
        result
    }

    // Under the submission and line locks, peer fence values decrease in
    // this view. Never build a lazy Touch if the caller must already order
    // this peer or a later one. Only inspected pairs feed the pair counters.
    fn reverse<'a, F: FnOnce() -> Option<&'a Touch>>(
        self,
        submission: &Touch,
        mut peers: impl Iterator<Item = (u64, F)>,
        covered: u64,
        floor: u64,
        required: u64,
        stats: &mut Stats,
    ) -> Option<Across> {
        let mut shared = 0u64;
        let mut latest = 0u64;
        let mut found = [0u32; 2];
        let mut unordered = [0u64; 3];
        let mut full = 0u64;
        while let Some((fence, resolve)) = peers.next() {
            if self.deps && fence <= required.max(shared).max(latest) {
                // Count without resolving or locking any remaining list.
                stats.elided += 1 + peers.count() as u64;
                break;
            }
            let newest = stats.inspected == 0;
            stats.inspected += 1;
            let Some(touch) = resolve() else {
                shared = shared.max(fence);
                continue;
            };
            let overlap = meet(submission, touch);
            if overlap.order {
                let target =
                    if self.overlap && can_narrow(submission, touch, &overlap, fence, floor) {
                        full = full.max(fence);
                        touch.texture_done
                    } else {
                        fence
                    };
                shared = shared.max(target);
            }
            for (n, on) in
                unordered
                    .iter_mut()
                    .zip([overlap.textures, overlap.ranges, overlap.held])
            {
                *n += u64::from(on);
            }
            if fence > covered {
                let n = bracketed(submission, touch, floor);
                if n > 0 {
                    latest = latest.max(fence);
                    found[1] += n;
                }
                if newest {
                    let n = untold(submission, touch);
                    if n > 0 {
                        latest = fence;
                        found[0] = n;
                    }
                }
            }
        }
        stats.narrowed = full > shared.max(latest).max(required).max(covered).max(floor);
        (stats.inspected != 0).then_some(Across {
            shared,
            untold: (latest != 0).then_some((latest, found)),
            unordered,
        })
    }
}

#[derive(Default)]
struct Stats {
    inspected: u64,
    elided: u64,
    narrowed: bool,
}

// A texture write hazard alone can use this proof. In particular meet()
// can order a write against steps, a card compare or a fill without
// setting ranges. Explicitly rule out each of those, in both directions.
fn can_narrow(a: &Touch, b: &Touch, hazard: &Shared, fence: u64, floor: u64) -> bool {
    b.texture_done > b.from
        && b.texture_done < fence
        && floor >= b.texture_done
        && hazard.textures
        && !hazard.ranges
        && !hazard.held
        && [a, b].into_iter().all(|t| {
            !t.textures.has_moves() && t.card.is_empty() && t.fills.is_empty() && t.steps.is_empty()
        })
}

// The first draw or dispatch keeps its pipeline. Reject any such list,
// even when its only texture reads could be via a computed heap index.
// Also reject barriers, preludes, queries and any GPU-backed operation.
// Deferred bottom-of-pipe value writes remain attached to the original
// final signal, with their guest wait and CPU publication order unchanged.
fn value_only(list: &HostList) -> bool {
    let repeat = list.repeat();
    if !list.is_title()
        || repeat.syncs
        || repeat.again
        || list.released()
        || list.pass_state.load(Relaxed)
        || !list.skippable_after_steps()
    {
        return false;
    }
    let d = list.deferred();
    d.copies.is_empty()
        && d.uploads.is_empty()
        && d.kept.is_empty()
        && d.copies_held.is_empty()
        && d.held.is_empty()
        && d.textures.is_empty()
        && d.backs.is_empty()
        && d.wrote.is_empty()
        && d.texture_backs.is_empty()
        && d.readbacks.is_empty()
        && d.readback_backs.is_empty()
        && d.at_close.is_empty()
        && d.indirect_used == 0
        && !d.budget_zeroed
}

fn trailing_runs(groups: &[usize], marks: &[u64], fence: u64) -> Option<(usize, u64)> {
    let last = *marks.last()?;
    if last == 0 || last >= fence {
        return None;
    }
    // Every run after the last *retained* group must be harmless.
    // Duplicate boundaries have one mark per guest group. Removed final
    // boundaries all map to the final fence, just as in Host::submit.
    let start = groups.partition_point(|&g| g < marks.len());
    (start > 0 && start < groups.len()).then_some((start, last))
}

pub(super) fn mark(
    touch: &mut FlightTouch,
    runs: &[&HostList],
    groups: &[usize],
    marks: &[u64],
    fence: u64,
) {
    MARKED.fetch_add(1, Relaxed);
    let Some((start, last)) = trailing_runs(groups, marks, fence) else {
        return;
    };
    if runs.len() != groups.len() || !runs[start..].iter().all(|&list| value_only(list)) {
        return;
    }
    match touch {
        FlightTouch::Ready(t) if last > t.from && t.fills.is_empty() && !t.textures.has_moves() => {
            t.texture_done = last
        }
        FlightTouch::Pending { noted, from, built }
            if last > *from
                && noted.read.is_empty()
                && noted.moves.is_empty()
                && built.get().is_none() =>
        {
            noted.texture_done = last
        }
        _ => return,
    }
    PROVEN.fetch_add(1, Relaxed);
}

pub(super) fn report(report: u64) {
    if !ACTIVE.load(Relaxed) {
        return;
    }
    let [scans, inspected, elided, marked, proven, narrowed, unmap] = [
        &SCANS, &INSPECTED, &ELIDED, &MARKED, &PROVEN, &NARROWED, &UNMAP,
    ]
    .map(|v| v.swap(0, Relaxed));
    let tag = crate::cardzones::sample::tag();
    tracing::info!(
        "{tag} dependency report={report} scans={scans} inspected={inspected} elided={elided} marked={marked} proven={proven} narrowed={narrowed} unmap={unmap}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::TexUse;
    use std::cell::Cell;

    fn texture(key: usize, write: bool, bracket: bool) -> Touch {
        let mut t = Touch::default();
        t.textures.insert(key, TexUse { write, bracket });
        t
    }

    fn target(deps: Option<Across>, required: u64) -> u64 {
        let Some(deps) = deps else { return required };
        required
            .max(deps.shared)
            .max(deps.untold.map_or(0, |v| v.0))
    }

    #[test]
    fn opt27_matches_full_scan_for_tracked_unknown_and_bindless_hazards() {
        let clear = Touch::default();
        let read = texture(7, false, false);
        let write = texture(7, true, false);
        let moved = texture(8, false, true);
        let mut rebound = texture(7, true, true);
        rebound.from = 2;
        let options = [
            None,
            Some(&clear),
            Some(&read),
            Some(&write),
            Some(&moved),
            Some(&rebound),
        ];
        let policy = Policy {
            deps: true,
            overlap: false,
        };
        for submission in options.into_iter().flatten() {
            for a in options {
                for b in options {
                    for c in options {
                        let peers = [(4, a), (5, b), (6, c)];
                        for required in [0, 4, 5, 6] {
                            for floor in [0, 3] {
                                let expected = across(submission, peers.iter().copied(), 0, floor);
                                let mut stats = Stats::default();
                                let calls = Cell::new(0);
                                let count = &calls;
                                let got = policy.reverse(
                                    submission,
                                    peers.into_iter().rev().map(|(f, t)| {
                                        (f, move || {
                                            count.set(count.get() + 1);
                                            t
                                        })
                                    }),
                                    0,
                                    floor,
                                    required,
                                    &mut stats,
                                );
                                assert_eq!(target(got, required), target(expected, required));
                                assert_eq!(stats.inspected, calls.get());
                                assert_eq!(stats.inspected + stats.elided, 3);
                                if required == 6 {
                                    assert_eq!(stats.inspected, 0);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn opt29_duplicate_signals_and_removed_boundaries_preserve_the_whole_tail() {
        let groups = [0, 0, 1, 2, 3, 3];
        assert_eq!(trailing_runs(&groups, &[], 8), None);
        assert_eq!(trailing_runs(&groups, &[5, 5], 8), Some((3, 5)));
        assert_eq!(trailing_runs(&groups, &[5, 5, 6], 8), Some((4, 6)));
        assert_eq!(trailing_runs(&groups, &[5, 5, 6, 7], 8), None);
        assert_eq!(trailing_runs(&groups, &[5, 5, 8], 8), None);
        assert_eq!(trailing_runs(&groups, &[0], 8), None);
    }

    #[test]
    fn opt29_requires_an_ordered_intermediate_graphics_signal() {
        let a = texture(7, false, false);
        let mut b = texture(7, true, false);
        let policy = Policy {
            deps: true,
            overlap: true,
        };
        for (from, mark, floor, required, expected, narrowed) in [
            (1, 0, 3, 3, 6, false),
            (1, 3, 2, 2, 6, false),
            (3, 3, 3, 3, 6, false),
            (1, 3, 3, 3, 3, true),
            (1, 3, 3, 5, 5, true),
            (1, 3, 3, 6, 6, false),
        ] {
            b.from = from;
            b.texture_done = mark;
            let mut stats = Stats::default();
            let result = policy.reverse(
                &a,
                std::iter::once((6, || Some(&b))),
                0,
                floor,
                required,
                &mut stats,
            );
            assert_eq!(target(result, required), expected);
            assert_eq!(stats.narrowed, narrowed);
        }
    }

    #[test]
    fn opt29_keeps_full_fences_for_reads_against_implicit_writes_and_copybacks() {
        let mut a = texture(7, false, false);
        let mut b = texture(7, true, false);
        b.texture_done = 3;
        let eligible = |a: &Touch, b: &Touch| can_narrow(a, b, &meet(a, b), 5, 3);
        assert!(eligible(&a, &b));
        b.writes.insert(2, vec![(4, 16)]);
        a.steps.insert(2, vec![(8, 24)]);
        assert!(!meet(&a, &b).ranges);
        assert!(!eligible(&a, &b));
        a.steps.clear();
        a.fills.insert(2);
        assert!(!eligible(&a, &b));
        a.fills.clear();
        a.card.insert(2);
        assert!(!eligible(&a, &b));
        a.card.clear();
        a.reads.insert(2, vec![(8, 24)]);
        assert!(!eligible(&a, &b));
        a.reads.clear();
        a.held.insert(2);
        assert!(!eligible(&a, &b));
        a.held.clear();
        assert!(eligible(&a, &b));
        a.textures.insert(
            42,
            TexUse {
                write: false,
                bracket: true,
            },
        );
        assert!(!eligible(&a, &b));
    }
}
