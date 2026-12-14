//! Initialized staging buffers owned by one storage worker.

use std::borrow::Cow;

// Covers over 98% of the recorded BCPack source requests. Large requests
// use their original one-shot allocation. The normal 12-worker pool adds
// at most 12 MiB of retained capacity, and memory sources borrow their bytes.
const RETAIN: usize = 512 << 10;

#[derive(Default)]
pub(super) struct Scratch {
    pub(super) source: Vec<u8>,
    pub(super) inflated: Vec<u8>,
}

pub(super) enum Buffer<'a> {
    Reused(&'a mut [u8]),
    Temporary(Vec<u8>),
}

impl<'a> Buffer<'a> {
    pub(super) fn new(cache: &'a mut Vec<u8>, size: usize) -> Self {
        if size > RETAIN {
            return Self::Temporary(vec![0; size]);
        }
        if cache.len() < size {
            let rounded = size.next_power_of_two();
            cache.reserve_exact(rounded - cache.len());
            cache.resize(rounded, 0);
        }
        Self::Reused(&mut cache[..size])
    }

    pub(super) fn bytes(&mut self) -> &mut [u8] {
        match self {
            Self::Reused(buf) => buf,
            Self::Temporary(buf) => buf,
        }
    }

    /// Only expose the bytes the file or decoder actually filled.
    pub(super) fn filled(self, len: usize) -> Cow<'a, [u8]> {
        match self {
            Self::Reused(buf) => Cow::Borrowed(&buf[..len]),
            Self::Temporary(mut buf) => {
                buf.truncate(len);
                Cow::Owned(buf)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reused_storage_keeps_its_allocation_and_exposes_only_the_written_prefix() {
        let mut cache = Vec::new();
        let mut first = Buffer::new(&mut cache, 90);
        first.bytes().fill(0xAB);
        let address = first.bytes().as_ptr();
        assert_eq!(&*first.filled(90), &[0xAB; 90]);
        let mut next = Buffer::new(&mut cache, 27);
        assert_eq!(next.bytes().as_ptr(), address);
        next.bytes()[..3].copy_from_slice(b"new");
        assert_eq!(&*next.filled(3), b"new");
        assert_eq!(cache.capacity(), 128);
    }

    #[test]
    fn an_outlier_leaves_the_bounded_worker_buffer_in_place() {
        let mut cache = Vec::new();
        for size in [0, 1, 63, 197_815, 307_201, RETAIN] {
            let mut buf = Buffer::new(&mut cache, size);
            assert_eq!(buf.bytes().len(), size);
            assert!(matches!(buf.filled(size), Cow::Borrowed(_)));
            assert!(cache.capacity() <= RETAIN);
        }
        let address = cache.as_ptr();
        let mut large = Buffer::new(&mut cache, RETAIN + 1);
        large.bytes()[..3].copy_from_slice(b"new");
        assert!(matches!(large.filled(3), Cow::Owned(buf) if buf == b"new"));
        assert_eq!(cache.as_ptr(), address);
        assert_eq!(cache.capacity(), RETAIN);
    }

    #[test]
    #[ignore = "run standalone with rustc --test -O; isolates staging allocations from disk and decode"]
    fn measure_staging_allocations() {
        use std::hint::black_box;
        use std::time::Instant;

        let sizes = [
            4096,
            16 << 10,
            23_946,
            64 << 10,
            128 << 10,
            256 << 10,
            424 << 10,
            512 << 10,
        ];
        let mut cache = Vec::new();
        let mut before = Vec::new();
        let mut after = Vec::new();
        let src = vec![0xA7; RETAIN];
        let run = |reused: bool, cache: &mut Vec<u8>| {
            let start = Instant::now();
            for size in sizes.into_iter().cycle().take(4096) {
                let size = black_box(size);
                if reused {
                    let mut buf = Buffer::new(cache, size);
                    buf.bytes().copy_from_slice(black_box(&src[..size]));
                    black_box(buf.filled(size));
                } else {
                    let mut buf = vec![0; size];
                    black_box(&mut buf);
                    buf.copy_from_slice(black_box(&src[..size]));
                    black_box(buf);
                }
            }
            start.elapsed().as_secs_f64() * 1e3
        };
        run(true, &mut cache);
        for pair in 0..9 {
            if pair % 2 == 0 {
                before.push(run(false, &mut cache));
                after.push(run(true, &mut cache));
            } else {
                after.push(run(true, &mut cache));
                before.push(run(false, &mut cache));
            }
        }
        before.sort_by(f64::total_cmp);
        after.sort_by(f64::total_cmp);
        println!(
            "4096 staged reads, median fresh zeroed {:.2} ms vs bounded and reused {:.2} ms",
            before[4], after[4]
        );
    }
}
