//! Stream a single run directly when the input already proves its order and disjointness.

/// Destination and source identity, byte offsets, length and accounting class.
pub(super) type Info = (usize, usize, u64, u64, u64, usize);

/// Cache only the planner's numeric fields. Keep room for ordinary batches
/// across submissions and give a large one-off batch back on exit.
pub(super) fn with_info<T>(n: usize, get: impl Fn(usize) -> Info, use_info: impl FnOnce(&[Info]) -> T) -> T {
    const KEEP_COPIES: usize = 4096;
    thread_local! {
        static INFO: std::cell::RefCell<Vec<Info>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let mut info = INFO.take();
    info.extend((0..n).map(get));
    let result = use_info(&info);
    if info.capacity() <= KEEP_COPIES {
        info.clear();
        INFO.set(info);
    }
    result
}

pub(super) enum BatchIndex {
    Piece(usize),
    Upload(usize),
    Heap(usize),
}

/// The three drains keep their original submission order without copying their descriptors.
pub(super) fn batch_index(index: usize, pieces: usize, uploads: usize) -> BatchIndex {
    if index < pieces {
        BatchIndex::Piece(index)
    } else if index - pieces < uploads {
        BatchIndex::Upload(index - pieces)
    } else {
        BatchIndex::Heap(index - pieces - uploads)
    }
}

pub(super) enum Runs {
    Direct(usize),
    Indexed(Vec<Vec<usize>>),
}

// If already in emission order and disjoint, the input itself is the sole run.
// The destination offset must still increase across source changes.
fn linear(n: usize, info: &impl Fn(usize) -> Info) -> bool {
    let mut prev = None;
    for i in 0..n {
        let (dst, src, at, _, len, _) = info(i);
        let Some(end) = at.checked_add(len) else {
            return false;
        };
        if len == 0 || prev.is_some_and(|(d, s, e)| dst < d || (dst == d && (src < s || at < e))) {
            return false;
        }
        prev = Some((dst, src, end));
    }
    n != 0
}

pub(super) fn prepare(
    n: usize,
    info: impl Fn(usize) -> Info,
    fallback: impl FnOnce() -> Vec<Vec<usize>>,
) -> Runs {
    if linear(n, &info) {
        Runs::Direct(n)
    } else {
        Runs::Indexed(fallback())
    }
}

impl Runs {
    pub(super) fn len(&self) -> usize {
        match self {
            Self::Direct(_) => 1,
            Self::Indexed(r) => r.len(),
        }
    }
    pub(super) fn emit(
        &mut self,
        k: usize,
        info: impl Fn(usize) -> Info,
        batch: bool,
        copy: impl FnMut(usize, u64),
    ) {
        match self {
            Self::Direct(n) => send(0..*n, info, batch, copy),
            Self::Indexed(r) => emit(&mut r[k], info, batch, copy),
        }
    }
}

fn emit(
    run: &mut [usize],
    info: impl Fn(usize) -> Info,
    batch: bool,
    copy: impl FnMut(usize, u64),
) {
    if batch && run.len() > 2 {
        // Preordered runs already carry the offset order. A stable sort by
        // the two buffer IDs keeps that order within each pair, including
        // uploads split across arena boundaries. Require strict ordering
        // here so degenerate or overlapping writes keep the original path.
        let ordered = run.len() >= 128 && run.iter().map(|&i| {
            let (dst, _, at, ..) = info(i);
            (dst, at)
        }).is_sorted_by(|a, b| a < b);
        if ordered {
            run.sort_by_key(|&i| {
                let c = info(i);
                (c.0, c.1)
            });
        } else {
            run.sort_unstable_by_key(|&i| {
                let c = info(i);
                (c.0, c.1, c.2)
            });
        }
    }
    send(run.iter().copied(), info, batch, copy);
}

// Fold adjacent source and destination spans only within the same barrier
// interval and accounting class. Never read the next descriptor twice.
fn send(
    indices: impl Iterator<Item = usize>,
    info: impl Fn(usize) -> Info,
    batch: bool,
    mut copy: impl FnMut(usize, u64),
) {
    if !batch {
        for i in indices {
            copy(i, info(i).4)
        }
        return;
    }
    let mut it = indices;
    let Some(mut first) = it.next() else { return };
    let mut current = info(first);
    for i in it {
        let next = info(i);
        let (dst, src, at, off, len, class) = current;
        if (dst, src, class) == (next.0, next.1, next.5)
            && at.checked_add(len) == Some(next.2)
            && off.checked_add(len) == Some(next.3)
            && let Some(total) = len.checked_add(next.4)
        {
            current.4 = total;
        } else {
            copy(first, len);
            first = i;
            current = next;
        }
    }
    copy(first, current.4);
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{CopyRef, Spans, plan_copy_runs};

    fn project_batch(index: usize, pieces: &[Info], uploads: &[Info], heap: &[Info]) -> Info {
        match batch_index(index, pieces.len(), uploads.len()) {
            BatchIndex::Piece(i) => pieces[i],
            BatchIndex::Upload(i) => uploads[i],
            BatchIndex::Heap(i) => heap[i],
        }
    }

    fn sent_batches(count: usize, info: impl Fn(usize) -> Info + Copy) -> Vec<Vec<(usize, u64)>> {
        let mut plan = prepare(count, info, || {
            plan_copy_runs(count, true, |i| {
                let item = info(i);
                (item.0, item.2, item.4)
            })
        });
        (0..plan.len())
            .map(|k| {
                let mut batch = Vec::new();
                plan.emit(k, info, true, |index, len| batch.push((index, len)));
                batch
            })
            .collect()
    }

    #[test]
    fn borrowed_drains_match_materialized_copies_through_planning_and_emission() {
        let pieces = [(1, 11, 0, 0, 12, 3), (1, 11, 12, 12, 8, 3)];
        let uploads = [(2, 21, 0, 8, 16, 1), (2, 22, 0, 16, 16, 2)];
        let heap = [(3, 31, 40, 0, 16, 0), (3, 32, 36, 4, 8, 0), (3, 31, 56, 16, 8, 0)];
        for p in [&[][..], &pieces] {
            for u in [&[][..], &uploads] {
                for h in [&[][..], &heap] {
                    let materialized = [p, u, h].concat();
                    let project = |i| project_batch(i, p, u, h);
                    for (index, item) in materialized.iter().enumerate() {
                        assert_eq!(project(index), *item);
                    }
                    let lookups = std::cell::Cell::new(0);
                    let get = |i| {
                        lookups.set(lookups.get() + 1);
                        project(i)
                    };
                    with_info(materialized.len(), get, |keys| {
                        assert_eq!(keys, materialized.as_slice());
                        assert_eq!(
                            sent_batches(keys.len(), |i| keys[i]),
                            sent_batches(materialized.len(), |i| materialized[i]),
                        );
                    });
                    assert_eq!(lookups.get(), materialized.len());
                }
            }
        }
    }

    #[test]
    fn copy_span_append_and_out_of_order_merging_match_byte_coverage() {
        let mut spans = Spans::default();
        let mut scratch = Vec::new();
        let mut bytes = [false; 64];
        let ranges = [(4, 8), (16, 20), (20, 24), (22, 28), (4, 7), (8, 16), (1, 2), (2, 32), (63, 64)];
        for (start, end) in ranges {
            spans.add(start, end, &mut scratch);
            bytes[start as usize..end as usize].fill(true);
            for a in 0..bytes.len() {
                for b in a + 1..=bytes.len() {
                    assert_eq!(spans.covers(a as u64, b as u64), bytes[a..b].iter().all(|&v| v));
                    assert_eq!(spans.meets(a as u64, b as u64), bytes[a..b].iter().any(|&v| v));
                }
            }
        }
    }

    #[test]
    #[ignore = "optimized CPU-only copy planning comparison"]
    fn benchmark_borrowed_copy_drains() {
        use std::hint::black_box;
        use std::time::{Duration, Instant};

        let pieces: Vec<_> = (0..9).map(|i| (i + 10, 1, 0, 4096 * i as u64, 4096, 3)).collect();
        let uploads: Vec<_> = (0..10).map(|i| (i + 20, 2, 0, 8192 * i as u64, 8192, 1)).collect();
        let heap: Vec<_> = (0..790)
            .map(|i| {
                // Mostly disjoint destinations with short gaps and some
                // duplicate/partly overlapping writes, across two arenas.
                let at = if i % 11 == 0 && i > 0 { (i - 1) * 224 + (i % 2) * 32 } else { i * 224 };
                (100, 40 + (i / 430) as usize, at, i * 160, 160, 0)
            })
            .collect();
        let build = || [pieces.as_slice(), uploads.as_slice(), heap.as_slice()].concat();
        let n = pieces.len() + uploads.len() + heap.len();
        let borrowed = |i| project_batch(i, &pieces, &uploads, &heap);
        let flat = build();
        assert_eq!(sent_batches(n, borrowed), sent_batches(n, |i| flat[i]));

        let one = |materialize: bool| {
            let start = Instant::now();
            for _ in 0..500 {
                if materialize {
                    let flat = black_box(build());
                    for (index, _) in sent_batches(flat.len(), |i| flat[i]).into_iter().flatten() {
                        black_box(flat[index]);
                    }
                } else {
                    with_info(black_box(n), borrowed, |info| {
                        for (index, _) in sent_batches(info.len(), |i| info[i]).into_iter().flatten() {
                            black_box(borrowed(index));
                        }
                    });
                }
            }
            start.elapsed()
        };
        let mut before = [Duration::ZERO; 5];
        let mut after = [Duration::ZERO; 5];
        for k in 0..before.len() {
            if k % 2 == 0 {
                before[k] = one(true);
                after[k] = one(false);
            } else {
                after[k] = one(false);
                before[k] = one(true);
            }
        }
        before.sort_unstable();
        after.sort_unstable();
        eprintln!(
            "{n} copies/batch, {} bytes of reusable numeric keys; 500 batches: {:?} materialized, {:?} reused",
            n * std::mem::size_of::<CopyRef<'_>>(), before[2], after[2]
        );
    }

    fn sequence(v: &[Info], fast: bool, batch: bool) -> Vec<Vec<(usize, u64)>> {
        let fallback = || super::super::plan_copy_runs(v.len(), fast && batch, |i| (v[i].0, v[i].2, v[i].4));
        if !fast {
            // Keep the reference emitter independent from the optimized sort.
            return fallback().into_iter().map(|mut run| {
                if batch && run.len() > 2 {
                    run.sort_unstable_by_key(|&i| (v[i].0, v[i].1, v[i].2));
                }
                let mut out = Vec::new();
                send(run.into_iter(), |i| v[i], batch, |i, n| out.push((i, n)));
                out
            }).collect();
        }
        let mut p = prepare(v.len(), |i| v[i], fallback);
        (0..p.len())
            .map(|k| {
                let mut ops = vec![];
                p.emit(k, |i| v[i], batch, |i, n| ops.push((i, n)));
                ops
            })
            .collect()
    }

    #[test]
    fn early_heap_drain_preserves_overlapping_writes_and_untouched_bytes() {
        let pieces = [(1, 10, 2, 4, 12, 3), (1, 10, 20, 40, 8, 3)];
        let uploads = [(2, 20, 3, 0, 8, 1), (2, 21, 6, 0, 9, 1), (3, 22, 12, 0, 6, 2)];
        let mut heap: Vec<_> = (0..145u64)
            .map(|i| (0, 30 + (i % 5) as usize, i % 17, i * 32, 3 + i % 4, 0))
            .collect();
        heap.extend([(0, 40, 2, 0, 6, 0), (0, 41, 4, 0, 12, 0), (0, 42, 28, 0, 4, 0)]);

        let mut baseline = [[None; 40]; 4];
        let mut record = |dst: usize, src: usize, at: u64, off: u64, len: u64| {
            for k in 0..len {
                baseline[dst][(at + k) as usize] = Some((src, off + k));
            }
        };
        for &(dst, src, at, off, len, _) in pieces.iter().chain(&uploads).chain(&heap) {
            record(dst, src, at, off, len);
        }
        for split in 0..=heap.len() {
            let late = [pieces.as_slice(), uploads.as_slice(), &heap[split..]].concat();
            let mut actual = [[None; 40]; 4];
            for batch in [&heap[..split], &late] {
                for (i, len) in sequence(batch, true, true).into_iter().flatten() {
                    let (dst, src, at, off, _, _) = batch[i];
                    for k in 0..len {
                        actual[dst][(at + k) as usize] = Some((src, off + k));
                    }
                }
            }
            assert_eq!(actual, baseline, "fed-heap split after {split} requests");
        }
    }

    #[test]
    fn direct_only_for_disjoint_writes_in_emission_order() {
        let mut v = vec![
            (1, 1, 0, 0, 4, 0),
            (1, 1, 4, 4, 4, 0),
            (1, 1, 8, 8, 4, 1),
            (2, 1, 0, 0, 4, 0),
        ];
        assert!(linear(v.len(), &|i| v[i]));
        assert_eq!(sequence(&v, true, true), [vec![(0, 8), (2, 4), (3, 4)]]);
        assert_eq!(sequence(&v, true, false), sequence(&v, false, false));
        for bad in [
            (1, 1, 3, 4, 4, 0),
            (1, 0, 4, 4, 4, 0),
            (0, 1, 4, 4, 4, 0),
            (1, 1, 4, 4, 0, 0),
            (1, 1, u64::MAX, 4, 4, 0),
        ] {
            v[1] = bad;
            assert!(!linear(v.len(), &|i| v[i]));
        }
        assert_eq!(prepare(0, |_| unreachable!(), Vec::new).len(), 0);
    }

    #[test]
    fn direct_and_indexed_emission_agree() {
        let mut seed = 391u64;
        for trial in 0..1200 {
            let mut v = vec![];
            for i in 0..trial % 97 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let d = (seed >> 60) as usize % 3;
                let pos = match trial % 4 {
                    0 => i * 8,
                    1 => ((seed >> 30) % 4) * 7,
                    2 => 0,
                    _ => (seed >> 31) % 48,
                };
                let len = if trial % 4 == 3 { 1 + seed % 20 } else { 7 };
                v.push((d, 2, pos, i * 32, len, i as usize % 2));
            }
            for batch in [false, true] {
                assert_eq!(sequence(&v, true, batch), sequence(&v, false, batch));
            }
        }
    }

    #[test]
    fn batched_uploads_preserve_exact_copy_sequence() {
        for n in [127, 128, 129, 1024, 4096] {
            for sources in [1, 2, 17] {
                let mut v = Vec::new();
                for i in 0..n {
                    let pos = (i * 337 % n) as u64 * 32;
                    let entry = (i % 3, i % sources, pos, i as u64 * 32, 32, i % 4);
                    v.push(entry);
                    if i % 5 == 0 {
                        // An earlier write fully overwritten by the next one.
                        v.push((entry.0, 8, pos, entry.3 + 128, 32, 1));
                    }
                }
                for batch in [false, true] {
                    for extra in [None, Some((0, 3, 16, 0, 32, 0)), Some((1, 2, 0, 0, 0, 0))] {
                        let mut sample = v.clone();
                        sample.extend(extra);
                        assert_eq!(sequence(&sample, true, batch), sequence(&sample, false, batch));
                    }
                }
            }
        }
    }

    #[test]
    #[ignore = "local CPU benchmark, run in release mode"]
    fn benchmark_batched_upload_planning() {
        use std::hint::black_box;
        use std::time::Instant;
        // A synthetic 1,024-entry heap batch. Include fully overwritten
        // descriptors and exercise both one and several upload sources.
        for sources in [1usize, 4] {
            let mut batches = Vec::new();
            for seed in 0..12usize {
                let mut v = Vec::new();
                for i in 0..1024usize {
                    let pos = ((i * (337 + 2 * seed) + seed) % 1024) as u64 * 64;
                    let off = (v.len() * 32) as u64;
                    v.push((1, i * sources / 1024, pos, off, 32, 0));
                    if i % 5 == 0 {
                        v.push((1, i * sources / 1024, pos, off + 32, 32, 0));
                    }
                }
                assert_eq!(sequence(&v, true, true), sequence(&v, false, true));
                batches.push(v);
            }
            let measure = |fast| {
                let t = Instant::now();
                for _ in 0..20 {
                    for v in &batches {
                        black_box(sequence(black_box(v), fast, true));
                    }
                }
                t.elapsed().as_secs_f64() * 1e6 / (batches.len() * 20) as f64
            };
            let mut timings = [Vec::new(), Vec::new()];
            for r in 0..13 {
                for j in [r % 2, (r + 1) % 2] {
                    timings[j].push(measure(j == 1));
                }
            }
            for t in &mut timings {
                t.sort_by(f64::total_cmp);
            }
            eprintln!("synthetic upload planning (sources={sources}), median us/batch: original {:.3}, perf2 {:.3}",
                timings[0][6], timings[1][6]);
        }
    }

    #[test]
    fn direct_emission_preserves_order_and_source_gaps() {
        let mut v = Vec::new();
        for i in 0..512u64 {
            v.push((
                (i / 128) as usize,
                (i / 32) as usize,
                i * 4,
                i * 4 + i / 7,
                4,
                (i / 9) as usize % 2,
            ));
        }
        assert!(linear(v.len(), &|i| v[i]));
        for batch in [false, true] {
            assert_eq!(sequence(&v, true, batch), sequence(&v, false, batch));
        }
        // A source change does not allow overlap in the same destination.
        v[32].2 = v[31].2;
        assert!(!linear(v.len(), &|i| v[i]));
    }
}
