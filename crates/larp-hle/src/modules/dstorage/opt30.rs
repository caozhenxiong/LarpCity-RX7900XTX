//! Bound the extra work per scheduling decision. Only two already-submitted
//! requests may share an I/O. Neither request waits for another to arrive.
use super::{Destination, Job, Lanes, Request, Served, ZLIB, file_id, read_into, scratch, store};
use std::ops::Range;
use std::sync::OnceLock;

const GAP: u64 = 4096;
const SPAN: usize = 512 << 10;
const TRIM_EVERY: u16 = 512;

pub(super) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_OPT30_STREAM").as_deref() == Ok("1"))
}

#[derive(Debug, PartialEq)]
pub(super) struct Span {
    at: u64,
    len: usize,
    gap: u64,
    pub(super) first: Range<usize>,
    pub(super) second: Range<usize>,
}

// No memory sources, page destinations, BCPack (may already have a
// decoded-store hit), mip landings, overlapping destinations or giant
// requests. Do not serialize two expensive inflates on one worker.
fn eligible(r: &Request, into: Option<&Destination>) -> bool {
    matches!(into, Some(Destination::Title))
        && matches!(r.options, 0 | ZLIB)
        && r.file_source().is_some()
        && !r.destination.is_null()
        && r.source_size != 0
        && r.destination_size != 0
        && (r.options != 0 || r.source_size <= r.destination_size)
        && r.source_size as usize <= SPAN
        && r.destination_size <= 256 << 10
}

fn span(a: &Request, b: &Request) -> Option<Span> {
    if a.source != b.source {
        return None;
    }
    let (x, nx) = a.address_destination()?;
    let (y, ny) = b.address_destination()?;
    let (xe, ye) = (x.checked_add(nx)?, y.checked_add(ny)?);
    if xe > y && ye > x {
        return None;
    }
    let a_end = a.offset.checked_add(u64::from(a.source_size))?;
    let b_end = b.offset.checked_add(u64::from(b.source_size))?;
    let at = a.offset.min(b.offset);
    let gap = a.offset.max(b.offset).checked_sub(a_end.min(b_end))?;
    let len = a_end.max(b_end) - at;
    if gap > GAP || len > SPAN as u64 {
        return None;
    }
    Some(Span {
        at,
        len: len as usize,
        gap,
        first: (a.offset - at) as usize..(a_end - at) as usize,
        second: (b.offset - at) as usize..(b_end - at) as usize,
    })
}

// Called under the scheduler lock. Check the same winner as start() and
// invoke start() itself for accounting. No I/O, allocation of staging
// memory, or wait while the lock is held. Consecutive sequence numbers
// exclude a status marker or another submitted lane in between.
pub(super) fn claim(lanes: &mut Lanes, first: &mut Job) -> Option<(Job, Span)> {
    if lanes.blocked.is_some() || !eligible(&first.request, first.into.as_ref()) {
        return None;
    }
    let (seq, next, _, into) = lanes.lanes.get(&first.lane)?.reads.front()?;
    if *seq != first.seq.checked_add(1)? || !eligible(next, into.as_ref()) {
        return None;
    }
    let range = span(&first.request, next)?;
    let needed = u64::from(next.source_size) + range.gap;
    if lanes.staged.checked_add(needed)? > lanes.staging || lanes.winner()?.0 != first.lane {
        return None;
    }
    let second = lanes.start()?;
    debug_assert_eq!((second.lane, second.seq), (first.lane, first.seq + 1));
    lanes.staged += range.gap;
    first.staging += range.gap;
    Some((second, range))
}

// Only a complete joint read may be used. If the file ends in the gap,
// an I/O fails or the reusable staging limit ever changes, the two
// original reads still run independently with their own error statuses.
pub(super) fn load(r: &Request, pair: &Span, cache: &mut Vec<u8>) -> bool {
    let scratch::Buffer::Reused(out) = scratch::Buffer::new(cache, pair.len) else {
        return false;
    };
    let both = Request {
        offset: pair.at,
        source_size: pair.len as u32,
        ..*r
    };
    if read_into(&both, out).is_err() {
        larp_gpu::cardzones::latency::opt30_join(false, is_levels(r));
        return false;
    }
    larp_gpu::cardzones::latency::opt30_join(true, is_levels(r));
    larp_gpu::cardzones::latency::opt30_stream(1, pair.gap, 0, 0, 0);
    true
}

fn is_levels(request: &Request) -> bool {
    file_id(request)
        .is_some_and(|f| f.asset_path().rsplit(['/', '\\']).next() == Some("levels.rpf"))
}

pub(super) fn levels(request: &Request, decoded: usize) {
    if enabled() && request.options == ZLIB && is_levels(request) {
        larp_gpu::cardzones::latency::opt30_stream(0, 0, 1, decoded as u64, 0);
    }
}

// Release only cold, optional retained buffers. The source block can hold
// the second job and is never trimmed. Two-stage decode scratch and the
// cache reader are independent and can be dropped after sustained disuse.
#[derive(Default)]
pub(super) struct Cold {
    age: u16,
    inflated: bool,
    reader: bool,
}

impl Cold {
    pub(super) fn observe(&mut self, job: &Job, served: Served, scratch: &mut scratch::Scratch) {
        self.inflated |=
            job.request.options & super::BCPACK != 0 && job.request.options & ZLIB != 0;
        self.reader |= matches!(served, Served::Stored);
        self.age += 1;
        if self.age < TRIM_EVERY {
            return;
        }
        if larp_gpu::stream_pressure() {
            let bytes = self.trim(scratch);
            if bytes != 0 {
                larp_gpu::cardzones::latency::opt30_stream(0, 0, 0, 0, bytes);
            }
        }
        *self = Self::default();
    }

    fn trim(&self, scratch: &mut scratch::Scratch) -> u64 {
        let mut bytes = 0;
        if !self.inflated && scratch.inflated.capacity() > 128 << 10 {
            bytes += std::mem::take(&mut scratch.inflated).capacity() as u64;
        }
        if !self.reader {
            bytes += store::trim_idle_reader();
        }
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::super::queue_tests::{
        open_file_for_test, status_array_for_test, test_lanes, test_req, test_status,
    };
    use super::super::{
        BCPACK, Command, E_PENDING, Lane, MEMORY_SOURCE, QueuedRequest, S_OK, execute_inner,
        release, status_result,
    };
    use super::*;

    #[test]
    fn opt30_ranges_are_bounded_disjoint_and_reversible() {
        // Span calculation only: these synthetic addresses are never dereferenced.
        let a = Request {
            source: std::ptr::dangling::<u8>().cast(),
            destination: std::ptr::without_provenance_mut(1024),
            ..test_req(16, 0)
        };
        let b = Request {
            destination: std::ptr::without_provenance_mut(1040),
            offset: 16 + GAP,
            ..a
        };
        let title = Some(&Destination::Title);
        assert!(eligible(&b, title));
        assert!(!eligible(&b, None));
        for options in [ZLIB | BCPACK, MEMORY_SOURCE, super::super::PAGE_DESTINATION] {
            assert!(!eligible(&Request { options, ..b }, title));
        }
        let forward = span(&a, &b).unwrap();
        let backward = span(&b, &a).unwrap();
        assert_eq!(forward.len, 32 + GAP as usize);
        assert_eq!(forward.first, backward.second);
        assert_eq!(forward.second, backward.first);
        for offset in [0, 15, 17 + GAP, u64::MAX] {
            assert!(span(&a, &Request { offset, ..b }).is_none());
        }
        assert!(
            span(
                &a,
                &Request {
                    destination: a.destination,
                    ..b
                }
            )
            .is_none()
        );
        assert!(
            span(
                &a,
                &Request {
                    source: std::ptr::null(),
                    ..b
                }
            )
            .is_none()
        );
        assert!(
            span(
                &a,
                &Request {
                    source_size: SPAN as u32,
                    ..b
                }
            )
            .is_none()
        );
    }

    #[test]
    fn opt30_reads_once_with_gap_and_retries_short_files_independently() {
        let path = std::env::temp_dir().join(format!("larp-dstorage-opt30-{}", std::process::id()));
        // "raw" + a two-byte gap + zlib("small").
        let contents = [
            114u8, 97, 119, 0, 0, 120, 156, 43, 206, 77, 204, 201, 1, 0, 6, 95, 2, 26,
        ];
        for complete in [true, false] {
            std::fs::write(
                &path,
                if complete {
                    &contents[..]
                } else {
                    &contents[..7]
                },
            )
            .unwrap();
            let file = open_file_for_test(&path);
            let mut plain = [0xCCu8; 4];
            let mut decoded = [0xCCu8; 8];
            let a = Request {
                source: file.cast(),
                destination: plain.as_mut_ptr().cast(),
                destination_size: 4,
                ..test_req(3, 0)
            };
            let b = Request {
                source: file.cast(),
                destination: decoded.as_mut_ptr().cast(),
                offset: 5,
                destination_size: 8,
                ..test_req(13, ZLIB)
            };
            let statuses = status_array_for_test(1);
            let mut lanes = test_lanes(17);
            let mut lane = Lane::new(0, 8);
            for r in [a, b] {
                lane.unsubmitted.push(Command::Read(
                    QueuedRequest::new(r),
                    Some(Destination::Title),
                ));
            }
            lane.unsubmitted.push(test_status(statuses, 0));
            lanes.lanes.insert(1, lane);
            lanes.submit(1);
            release(file);
            let mut first = lanes.start().unwrap();
            assert!(claim(&mut lanes, &mut first).is_none()); // the gap also costs staging
            assert_eq!(lanes.staged, 3);
            lanes.staging = 18;
            let (mut second, pair) = claim(&mut lanes, &mut first).unwrap();
            assert_eq!(lanes.staged, 18);
            let mut scratch = scratch::Scratch::default();
            let ok = load(&first.request, &pair, &mut scratch.source);
            assert_eq!(ok, complete);
            let result = execute_inner(
                &first.request,
                first.into.as_ref(),
                &mut scratch,
                ok.then_some(pair.first),
            );
            assert!(matches!(result, Ok(Served::Plain)));
            first.request.release_file();
            lanes.finish(&first, result.map(drop));
            assert_eq!(lanes.staged, 13);
            assert_eq!(status_result(statuses, 0), E_PENDING);
            assert_eq!(&plain, b"raw\xCC");
            let result = execute_inner(
                &second.request,
                second.into.as_ref(),
                &mut scratch,
                ok.then_some(pair.second),
            );
            assert_eq!(result.is_ok(), complete);
            second.request.release_file();
            lanes.finish(&second, result.map(drop));
            assert_eq!(lanes.staged, 0);
            assert_eq!(
                status_result(statuses, 0),
                result.map_or_else(|e| e, |_| S_OK)
            );
            if complete {
                assert_eq!(&decoded, b"small\xCC\xCC\xCC");
            } else {
                assert_eq!(decoded, [0xCC; 8]);
            }
            release(statuses);
            std::fs::remove_file(&path).unwrap();
        }
    }

    #[test]
    fn opt30_respects_an_intervening_status_or_a_different_winning_lane() {
        let path =
            std::env::temp_dir().join(format!("larp-dstorage-opt30-order-{}", std::process::id()));
        std::fs::write(&path, b"abcdef").unwrap();
        let file = open_file_for_test(&path);
        let mut output = [0u8; 6];
        let mut read = |at: usize| {
            Command::Read(
                QueuedRequest::new(Request {
                    source: file.cast(),
                    destination: output.as_mut_ptr().wrapping_add(at).cast(),
                    offset: at as u64,
                    ..test_req(2, 0)
                }),
                Some(Destination::Title),
            )
        };
        for competing in [false, true] {
            let statuses = status_array_for_test(1);
            let mut lanes = test_lanes(64);
            let mut lane = Lane::new(0, 8);
            lane.unsubmitted.push(read(0));
            if !competing {
                lane.unsubmitted.push(test_status(statuses, 0));
            }
            lane.unsubmitted.push(read(2));
            lanes.lanes.insert(1, lane);
            lanes.submit(1);
            if competing {
                let mut other = Lane::new(0, 8);
                other.unsubmitted.push(read(4));
                lanes.lanes.insert(2, other);
                lanes.submit(2);
            }
            let mut first = lanes.start().unwrap();
            assert_eq!(first.lane, 1);
            assert!(claim(&mut lanes, &mut first).is_none());
            assert_eq!(lanes.staged, 2);
            lanes.finish(&first, Ok(()));
            if !competing {
                assert_eq!(status_result(statuses, 0), S_OK);
            }
            assert_eq!(lanes.start().unwrap().lane, if competing { 2 } else { 1 });
            release(statuses);
        }
        release(file);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn opt30_cold_trim_keeps_live_source_and_hot_decode_buffer() {
        let mut scratch = scratch::Scratch {
            source: vec![123; 128],
            inflated: vec![0; 256 << 10],
        };
        let mut state = Cold {
            inflated: true,
            reader: true,
            ..Cold::default()
        };
        assert_eq!(state.trim(&mut scratch), 0);
        let cap = scratch.inflated.capacity();
        assert!(cap > 0);
        state.inflated = false;
        assert_eq!(state.trim(&mut scratch), cap as u64);
        assert_eq!(scratch.inflated.capacity(), 0);
        assert_eq!(scratch.source, [123; 128]);
        assert_eq!(state.trim(&mut scratch), 0);
    }
    // Only reads the requested local archive. Pair by physical adjacency;
    // this exercises production I/O and zlib, not the live request order.
    #[test]
    #[ignore = "requires a local archive and Probe-Levels.py index"]
    fn opt30_real_levels_pairs() {
        let path = std::path::PathBuf::from(std::env::var_os("OPT30_LEVELS_FILE").unwrap());
        let index =
            std::fs::read_to_string(std::env::var_os("OPT30_LEVELS_INDEX").unwrap()).unwrap();
        let blocks: Vec<[u64; 4]> = index
            .lines()
            .map(|s| {
                s.split_whitespace()
                    .map(|v| v.parse().unwrap())
                    .collect::<Vec<_>>()
                    .try_into()
                    .unwrap()
            })
            .collect();
        let file = open_file_for_test(&path);
        let mut scratch = scratch::Scratch::default();
        let mut pairs = 0;
        let mut bytes = 0;
        let mut gaps = 0;
        for pair in blocks.windows(2) {
            let make = |block: [u64; 4], dest: &mut Vec<u8>| {
                let [offset, n, k, _] = block;
                assert!(n > 0 && n <= 524288 && k > 0 && k <= 262144);
                dest.resize(k as usize, 0xCC);
                Request {
                    source: file.cast(),
                    destination: dest.as_mut_ptr().cast(),
                    destination_size: k as u32,
                    offset,
                    ..test_req(n as u32, ZLIB)
                }
            };
            let (mut left, mut right) = (Vec::new(), Vec::new());
            let (a, b) = (make(pair[0], &mut left), make(pair[1], &mut right));
            let Some(join) = span(&a, &b) else {
                continue;
            };
            let title = Some(Destination::Title);
            assert!(eligible(&a, title.as_ref()) && eligible(&b, title.as_ref()));
            execute_inner(&a, title.as_ref(), &mut scratch, None).unwrap();
            execute_inner(&b, title.as_ref(), &mut scratch, None).unwrap();
            let (l, r) = (left.clone(), right.clone());
            left.fill(0xAA);
            right.fill(0xAA);
            assert!(load(&a, &join, &mut scratch.source));
            execute_inner(&a, title.as_ref(), &mut scratch, Some(join.first)).unwrap();
            execute_inner(&b, title.as_ref(), &mut scratch, Some(join.second)).unwrap();
            assert!(left == l && right == r);
            pairs += 1;
            bytes += l.len() + r.len();
            gaps += join.gap;
        }
        release(file);
        assert!(pairs > 0);
        eprintln!(
            "Opt30 verified local levels pairs={pairs} decoded_bytes_with_repetition={bytes} extra_bytes={gaps}"
        );
    }
}
