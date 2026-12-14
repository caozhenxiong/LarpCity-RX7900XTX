//! Cross-queue dependency scans over the submissions still owned by the line.

use super::{Flight, Late, Touch, bracketed, meet, untold};

#[derive(Clone, Copy)]
pub(super) enum Scope {
    /// The title's own fence order. Diagnostics also count conflicts the host
    /// already ordered, insofar as the title left them unordered.
    Dependencies(u64),
    /// Only work the receiving queue still has to wait for before an upload.
    Sends,
}

impl Scope {
    pub(super) fn title_floor(self) -> u64 {
        match self {
            Self::Dependencies(fence) => fence,
            Self::Sends => 0,
        }
    }

    pub(super) fn scan_floor(self, covered: u64) -> u64 {
        match self {
            Self::Dependencies(fence) if cfg!(feature = "diagnostics") => fence,
            Self::Dependencies(fence) => fence.max(covered),
            Self::Sends => covered,
        }
    }
}

/// The already-required wait covers every graphics flight, so texture and
/// range checks cannot advance the compute queue's dependency. Detailed
/// diagnostics may still compare hazards that the guest left unordered.
pub(super) fn compute_covered(floor: u64, latest: u64, required: u64, diagnostics: bool) -> bool {
    !diagnostics && floor < latest && latest <= required
}

/// An ordered, borrowed view of one queue's unfinished flights. The caller
/// holds the line lock. The iterator does not materialize a flight's `Touch`.
pub(super) struct Flights<'a> {
    line: std::slice::Iter<'a, Late>,
    queue: usize,
    floor: u64,
}

impl<'a> Flights<'a> {
    pub(super) fn new(line: &'a [Late], queue: usize, floor: u64) -> Self {
        Self {
            line: line.iter(),
            queue,
            floor,
        }
    }
}

impl<'a> Iterator for Flights<'a> {
    type Item = &'a Flight;

    fn next(&mut self) -> Option<Self::Item> {
        let (queue, floor) = (self.queue, self.floor);
        self.line.find_map(|item| match item {
            Late::Run(flight) if flight.queue == queue && flight.fence > floor => Some(flight),
            _ => None,
        })
    }
}

impl DoubleEndedIterator for Flights<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        let (queue, floor) = (self.queue, self.floor);
        self.line.by_ref().rev().find_map(|item| match item {
            Late::Run(flight) if flight.queue == queue && flight.fence > floor => Some(flight),
            _ => None,
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Across {
    pub(super) shared: u64,
    pub(super) untold: Option<(u64, [u32; 2])>,
    pub(super) unordered: [u64; 3],
}

/// Find the newest relevant shared and untracked-resource hazards. The
/// newest flight alone is checked for textures the submitting list brackets:
/// an older match does not cover newer flights that can read from the heap.
pub(super) fn across<'a>(
    submission: &Touch,
    flights: impl Iterator<Item = (u64, Option<&'a Touch>)>,
    covered: u64,
    title_floor: u64,
) -> Option<Across> {
    let mut shared = 0;
    let mut unordered = [0u64; 3];
    let (mut latest, mut found) = (0, [0u32; 2]);
    let mut newest = None;
    for (fence, touch) in flights {
        newest = Some((fence, touch));
        let Some(touch) = touch else {
            shared = fence;
            continue;
        };
        let overlap = meet(submission, touch);
        if overlap.order {
            shared = fence;
        }
        for (n, on) in unordered
            .iter_mut()
            .zip([overlap.textures, overlap.ranges, overlap.held])
        {
            *n += u64::from(on);
        }
        if fence > covered {
            let n = bracketed(submission, touch, title_floor);
            if n > 0 {
                latest = fence;
                found[1] += n;
            }
        }
    }
    let (fence, touch) = newest?;
    if let Some(touch) = touch
        && fence > covered
    {
        let n = untold(submission, touch);
        if n > 0 {
            latest = fence;
            found[0] = n;
        }
    }
    Some(Across {
        shared,
        untold: (latest > 0).then_some((latest, found)),
        unordered,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::TexUse;

    #[test]
    fn compute_scan_is_elided_only_when_a_base_wait_covers_every_newer_flight() {
        assert!(compute_covered(1, 5, 5, false));
        assert!(compute_covered(1, 5, 6, false));
        assert!(!compute_covered(1, 6, 5, false));
        assert!(!compute_covered(5, 5, 7, false));
        assert!(!compute_covered(1, 5, 5, true));
    }

    fn make_flight(queue: usize, fence: u64) -> Late {
        Late::Run(Flight {
            number: fence,
            queue,
            fence,
            lists: Vec::new(),
            order: Vec::new(),
            card: None,
            back: Vec::new(),
            closed: Vec::new(),
            backs: Vec::new(),
            touch: None,
            layers: Vec::new(),
            sent_at: crate::cardzones::Sending::default(),
        })
    }

    #[test]
    fn borrows_flights_in_order_without_inspecting_covered_or_other_queue_work() {
        let line = [
            make_flight(0, 1),
            make_flight(1, 3),
            Late::Write(0, crate::queue::Written::Value(1), 4, 3),
            make_flight(0, 7),
            make_flight(1, 5),
            make_flight(0, 9),
        ];
        let fences = |queue, floor| {
            Flights::new(&line, queue, floor)
                .map(|f| f.fence)
                .collect::<Vec<_>>()
        };
        assert_eq!(fences(0, 1), [7, 9]);
        assert_eq!(fences(1, 3), [5]);
        assert!(fences(0, 9).is_empty());
        let reversed = Flights::new(&line, 0, 1).rev().map(|f| f.fence).collect::<Vec<_>>();
        assert_eq!(reversed, [9, 7]);
        assert_eq!(Scope::Sends.scan_floor(7), 7);
        assert_eq!(
            Scope::Dependencies(3).scan_floor(7),
            if cfg!(feature = "diagnostics") { 3 } else { 7 }
        );
    }

    fn reference(
        submission: &Touch,
        flights: &[(u64, Option<&Touch>)],
        covered: u64,
        floor: u64,
    ) -> Option<Across> {
        let mut shared = 0;
        let mut unordered = [0; 3];
        let (mut latest, mut found) = (0, [0; 2]);
        for &(fence, touch) in flights {
            if let Some(touch) = touch {
                let overlap = meet(submission, touch);
                if overlap.order {
                    shared = fence;
                }
                unordered[0] += u64::from(overlap.textures);
                unordered[1] += u64::from(overlap.ranges);
                unordered[2] += u64::from(overlap.held);
                if fence > covered {
                    let n = bracketed(submission, touch, floor);
                    if n > 0 {
                        latest = fence;
                        found[1] += n;
                    }
                }
            } else {
                shared = fence;
            }
        }
        let &(fence, touch) = flights.last()?;
        if fence > covered
            && let Some(touch) = touch
        {
            let n = untold(submission, touch);
            if n > 0 {
                latest = fence;
                found[0] = n;
            }
        }
        Some(Across {
            shared,
            untold: (latest > 0).then_some((latest, found)),
            unordered,
        })
    }

    #[test]
    fn single_pass_preserves_hazards_and_diagnostic_pairs() {
        let mut submission = Touch::default();
        submission.textures.insert(
            1,
            TexUse {
                write: false,
                bracket: true,
            },
        );
        submission.reads.insert(7, vec![(8, 24)]);
        submission.held.insert(8);
        let mut matching = Touch::default();
        matching.textures.insert(
            1,
            TexUse {
                write: true,
                bracket: false,
            },
        );
        matching.writes.insert(7, vec![(12, 36)]);
        matching.steps.insert(8, vec![(0, 32)]);
        let mut copy_back_then_guest_wait = Touch {
            from: 4,
            ..Touch::default()
        };
        copy_back_then_guest_wait.textures.insert(
            2,
            TexUse {
                write: true,
                bracket: true,
            },
        );
        let mut hidden_heap_reader = Touch::default();
        hidden_heap_reader.textures.insert(
            3,
            TexUse {
                write: false,
                bracket: true,
            },
        );
        let flights = [
            (2, Some(&matching)),
            (6, Some(&copy_back_then_guest_wait)),
            (7, None),
            (9, Some(&hidden_heap_reader)),
            (11, Some(&matching)),
            (12, None),
        ];
        for end in 0..=flights.len() {
            for title in 0..=12 {
                for covered in 0..=12 {
                    let visible = |floor| {
                        flights[..end]
                            .iter()
                            .copied()
                            .filter(move |&(fence, _)| fence > floor)
                    };
                    let old = visible(title).collect::<Vec<_>>();
                    let original = reference(&submission, &old, covered, title);
                    assert_eq!(
                        across(&submission, visible(title), covered, title),
                        original
                    );

                    // Outside diagnostics, removing already covered flights
                    // can only remove a dependency the queue has already met.
                    let new = across(&submission, visible(title.max(covered)), covered, title);
                    let required = |result: Option<Across>| {
                        result.map_or((0, None), |a| {
                            (if a.shared > covered { a.shared } else { 0 }, a.untold)
                        })
                    };
                    assert_eq!(required(new), required(original));
                }
            }
        }
    }
}
