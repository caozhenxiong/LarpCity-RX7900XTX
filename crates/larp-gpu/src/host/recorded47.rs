//! Preflight *detached* lists. A detached recording belongs to execute_late
//! until it is published, even if the title resets the source list. The
//! recording's Step sequence cannot change. Never read watch state, mapped
//! bytes, flight or card state here.
use super::{Declared, FastMap, HostList, Step, declared_writes, push_declared_range};
use crate::shadow::Shadow;
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Recorded {
    reads: FastMap<usize, (Arc<Shadow>, usize, usize)>,
    writes: Vec<Declared>,
    pub(super) steps: u64,
}

fn widen(current: &mut (usize, usize), lo: usize, hi: usize) {
    current.0 = current.0.min(lo);
    current.1 = current.1.max(hi);
}

impl Recorded {
    pub(super) fn scan(runs: &[&HostList]) -> Self {
        let mut plan = Self::default();
        let mut index = FastMap::default();
        for list in runs {
            let d = list.deferred();
            plan.steps += d.copies.len() as u64;
            for step in &d.copies {
                match step {
                    Step::Refresh(s, addr, len, _) => {
                        let key = Arc::as_ptr(s) as usize;
                        let (_, lo, hi) = plan
                            .reads
                            .entry(key)
                            .or_insert_with(|| (s.clone(), *addr, *addr + *len));
                        *lo = (*lo).min(*addr);
                        *hi = (*hi).max(*addr + *len);
                    }
                    Step::GpuWrite(s, addr, len) => push_declared_range(
                        &mut plan.writes,
                        &mut index,
                        Arc::as_ptr(s) as usize,
                        || s.clone(),
                        (*addr, *addr + *len),
                    ),
                    _ => {}
                }
            }
        }
        plan
    }

    pub(super) fn watch(&self, spans: &mut FastMap<usize, (usize, usize)>) {
        for (&key, (s, lo, hi)) in &self.reads {
            if !s.unwatched() {
                widen(spans.entry(key).or_insert((*lo, *hi)), *lo, *hi);
            }
        }
    }

    pub(super) fn resolve(
        self,
        runs: &[&HostList],
        timeline: &mut crate::opt47::Timeline,
    ) -> Vec<Declared> {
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
            let (_, lo, hi) = recorded.reads.values().next().unwrap();
            assert_eq!((*lo, *hi), (65536, 65568));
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
