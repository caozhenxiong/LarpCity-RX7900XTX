//! Preflight *detached* lists. A detached recording belongs to execute_late
//! until it is published, even if the title resets the source list. The
//! recording's Step sequence cannot change. Never read watch state, mapped
//! bytes, flight or card state here.
use super::{Declared, FastMap, HostList, Reuse, Step, declared_writes, push_declared_range};
use crate::shadow::Shadow;
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Recorded {
    reads: Scratch,
    writes: Vec<Declared>,
    pub(super) steps: u64,
    needs_plan: bool,
    needs_check: bool,
    summarize: bool,
    pub(super) refreshes: u64,
}

// Only scratch capacity survives a call. Never retain a Shadow, a recording
// address or a flight's write ranges across submissions.
#[derive(Default)]
struct Scratch {
    spans: FastMap<usize, (Arc<Shadow>, Bounds)>,
    order: Vec<usize>,
    index: FastMap<usize, usize>,
}

thread_local! {
    static SCRATCH: std::cell::RefCell<Scratch> = std::cell::RefCell::new(Scratch::default());
}

// The write-watch query is for Refresh only. In contrast, stale_under_flights
// includes Exact, even if the first use of this copy was an Exact.
#[derive(Default)]
struct Bounds {
    watch: Option<(usize, usize)>,
    all: Option<(usize, usize)>,
}

impl Bounds {
    fn add(&mut self, lo: usize, hi: usize, refresh: bool, summarize: bool) {
        if refresh {
            widen(self.watch.get_or_insert((lo, hi)), lo, hi);
        }
        if summarize {
            widen(self.all.get_or_insert((lo, hi)), lo, hi);
        }
    }
}

fn widen(current: &mut (usize, usize), lo: usize, hi: usize) {
    current.0 = current.0.min(lo);
    current.1 = current.1.max(hi);
}

impl Recorded {
    pub(super) fn scan(runs: &[&HostList]) -> Self {
        Self::scan_for(runs, crate::opt55::enabled(52))
    }

    fn scan_for(runs: &[&HostList], summarize: bool) -> Self {
        let mut plan = Self {
            summarize,
            ..Self::default()
        };
        if summarize {
            plan.reads = SCRATCH.with(|cell| cell.take());
        }
        for list in runs {
            let d = list.deferred();
            plan.steps += d.copies.len() as u64;
            for step in &d.copies {
                match step {
                    Step::Refresh(s, addr, len, _) | Step::Exact(s, addr, len, _) => {
                        let refresh = matches!(step, Step::Refresh(..));
                        if !summarize && !refresh {
                            continue;
                        }
                        plan.needs_plan |= refresh;
                        plan.needs_check = true;
                        plan.refreshes += 1;
                        let key = Arc::as_ptr(s) as usize;
                        let read = &mut plan.reads;
                        let (_, span) = read.spans.entry(key).or_insert_with(|| {
                            if summarize {
                                read.order.push(key);
                            }
                            (s.clone(), Bounds::default())
                        });
                        span.add(*addr, *addr + *len, refresh, summarize);
                    }
                    Step::GpuWrite(s, addr, len) => push_declared_range(
                        &mut plan.writes,
                        &mut plan.reads.index,
                        Arc::as_ptr(s) as usize,
                        || s.clone(),
                        (*addr, *addr + *len),
                    ),
                    Step::Copy(..) | Step::Fill(..) => {
                        plan.needs_plan = true;
                        plan.needs_check = true;
                    }
                    Step::Run(_) | Step::HostRead(..) => plan.needs_check = true,
                    Step::Host(_) => {}
                }
            }
        }
        plan
    }

    pub(super) fn watch(&self, spans: &mut FastMap<usize, (usize, usize)>) {
        for (&key, (s, span)) in &self.reads.spans {
            if let Some((lo, hi)) = span.watch
                && !s.unwatched()
            {
                widen(spans.entry(key).or_insert((lo, hi)), lo, hi);
            }
        }
    }

    pub(super) fn can_skip_plan(&self) -> bool {
        self.summarize && !self.needs_plan
    }

    pub(super) fn can_skip_blocked(&self) -> bool {
        self.summarize && !self.needs_check
    }

    pub(super) fn unique(&self) -> u64 {
        self.reads.order.len() as u64
    }

    // Test pending writes only now, under the submission guard and after
    // ask_once. merge_under_writes itself checks pending and closed ranges.
    // Keep the original traversal order and the shared 512-run limit.
    pub(super) fn stale(&self) -> Option<bool> {
        if !self.summarize {
            return None;
        }
        let mut left = 512;
        Some(self.reads.order.iter().any(|key| {
            let (s, span) = &self.reads.spans[key];
            let (lo, hi) = span.all.expect("preflight includes every refreshed span");
            s.merge_under_writes(lo, hi - lo, &mut left)
        }))
    }

    pub(super) fn resolve(
        mut self,
        runs: &[&HostList],
        timeline: &mut crate::opt47::Timeline,
    ) -> Vec<Declared> {
        if self.summarize {
            self.reads.spans.reuse();
            self.reads.order.reuse();
            self.reads.index.reuse();
            SCRATCH.with(|cell| cell.replace(self.reads));
        }
        // Card-planned copies interleave with the original declarations.
        // Preserve first-seen order with the exact original implementation.
        if runs.iter().any(|l| {
            !l.card_declared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty()
        }) {
            timeline.fallback = true;
            declared_writes(runs)
        } else {
            self.writes
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opt52_exact_only_widens_stale_coverage() {
        let mut b = Bounds::default();
        b.add(2, 6, false, true);
        assert_eq!((b.all, b.watch), (Some((2, 6)), None));
        b.add(40, 60, true, true);
        b.add(20, 25, true, true);
        b.add(80, 90, false, true);
        assert_eq!(b.all, Some((2, 90)));
        assert_eq!(b.watch, Some((20, 60)));
    }

    #[test]
    fn opt52_disabled_retains_old_scan_and_enabled_empty_skips() {
        for active in [false, true] {
            let plan = Recorded::scan_for(&[], active);
            assert_eq!(plan.can_skip_plan(), active);
            assert_eq!(plan.can_skip_blocked(), active);
            assert_eq!(plan.stale(), active.then_some(false));
        }
    }

    #[test]
    #[ignore = "standalone D3D12 adapter, no game"]
    fn opt52_real_summary_preserves_exact_first_use_and_reuses_no_state() {
        use crate::askwhy::{Ask, Who};
        let host = crate::host::host().unwrap();
        let make = |base| {
            Arc::new(Shadow::pieces(
                host.uav_buffer(crate::hostmem::Pool::Copies, 65536)
                    .unwrap(),
                base,
                65536,
            ))
        };
        let (a, b) = (make(65536), make(131072));
        let l = host.new_list().unwrap();
        let r = host.new_list().unwrap();
        l.defer_exact(&a, 65536, 8, Ask::sized(Who::Fill, 8));
        let exact = Recorded::scan_for(&[&l], true);
        assert!(exact.can_skip_plan() && !exact.can_skip_blocked());
        r.defer_refresh(&b, 131072, 8, Ask::sized(Who::Fill, 8));
        r.defer_refresh(&a, 65568, 16, Ask::sized(Who::Fill, 16));
        r.defer_gpu_write(&a, 65568, 16);
        let runs = [&l, &r, &l];
        let full = Recorded::scan_for(&runs, true);
        assert!(!full.can_skip_plan() && !full.can_skip_blocked());
        let (ka, kb) = (Arc::as_ptr(&a) as usize, Arc::as_ptr(&b) as usize);
        assert_eq!(full.reads.order, [ka, kb]);
        assert_eq!(full.reads.spans[&ka].1.watch, Some((65568, 65584)));
        assert_eq!(full.reads.spans[&ka].1.all, Some((65536, 65584)));
        assert_eq!(full.stale(), Some(crate::host::stale_under_flights(&runs)));
        let mut time = crate::opt47::Timeline::default();
        assert_eq!(full.resolve(&runs, &mut time).len(), 1);
        let next = Recorded::scan_for(&[&l], true);
        assert_eq!(next.reads.order, [ka]);
        assert_eq!(next.reads.spans[&ka].1.watch, None);
        assert!(next.writes.is_empty() && next.reads.index.is_empty());
    }
    #[test]
    fn opt43_detached_refresh_spans_include_every_occurrence() {
        let mut span = (100, 400);
        for (a, b) in [(110, 200), (20, 40), (990, 1000), (100, 400)] {
            widen(&mut span, a, b);
        }
        assert_eq!(span, (20, 1000));
    }

    #[test]
    #[ignore = "standalone D3D12 adapter, no game"]
    fn opt43_real_lists_match_serial_plan_and_dynamic_fallback() {
        use crate::askwhy::{Ask, Who};
        let host = crate::host::host().unwrap();
        let make = |base| {
            Arc::new(Shadow::pieces(
                host.uav_buffer(crate::hostmem::Pool::Copies, 65536)
                    .unwrap(),
                base,
                65536,
            ))
        };
        let (a, b) = (make(65536), make(131072));
        let l = host.new_list().unwrap();
        let r = host.new_list().unwrap();
        l.defer_refresh(&a, 65552, 16, Ask::sized(Who::Fill, 16));
        r.defer_refresh(&a, 65536, 8, Ask::sized(Who::Fill, 8));
        l.defer_gpu_write(&a, 65536, 16);
        r.defer_gpu_write(&b, 131072, 16);
        let runs = [&l, &r, &l];
        let rows = |x: Vec<Declared>| x.into_iter().map(|(s, r)| (s.id(), r)).collect::<Vec<_>>();
        for dynamic in [false, true] {
            let recorded = Recorded::scan(&runs);
            let (_, span) = recorded.reads.spans.values().next().unwrap();
            assert_eq!(span.watch, Some((65536, 65568)));
            let mut spans = FastMap::default();
            recorded.watch(&mut spans);
            assert!(
                spans.is_empty(),
                "GPU-owned pieces must not enter write-watch"
            );
            if dynamic {
                l.card_declared
                    .lock()
                    .unwrap()
                    .push((b.clone(), 131104, 16));
            }
            let mut time = crate::opt47::Timeline::default();
            assert_eq!(
                rows(recorded.resolve(&runs, &mut time)),
                rows(declared_writes(&runs))
            );
            assert_eq!(time.fallback, dynamic);
        }
    }
}
