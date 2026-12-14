//! Standalone release-mode local microbenchmark, no payload output.
use std::{
    env, fs,
    hint::black_box,
    io::{Read, Seek, SeekFrom},
    time::Instant,
};
use zlib_rs::{Inflate, InflateFlush, ReturnCode, Status};
fn main() {
    let mut args = env::args().skip(1);
    let mut r = fs::File::open(args.next().unwrap()).unwrap();
    let text = fs::read_to_string(args.next().unwrap()).unwrap();
    let mut items = Vec::new();
    for line in text.lines() {
        let [at, n, k, adler]: [u64; 4] = line
            .split_whitespace()
            .map(|s| s.parse().unwrap())
            .collect::<Vec<_>>()
            .try_into()
            .unwrap();
        assert!(n <= 524288 && k <= 262144);
        r.seek(SeekFrom::Start(at)).unwrap();
        let mut bytes = vec![0; n as usize];
        r.read_exact(&mut bytes).unwrap();
        items.push((bytes, k as usize, adler));
    }
    assert!(!items.is_empty());
    let mut states = [Inflate::new(true, 15), Inflate::new(true, 15)];
    let mut buf = vec![0; 262144];
    let mut run = |mode: usize, source: &[u8], dest: &mut [u8]| {
        let size = dest.len();
        if mode == 2 {
            let (out, status) = zlib_rs::decompress_slice(dest, source, Default::default());
            assert!(matches!(status, ReturnCode::StreamEnd | ReturnCode::Ok));
            assert_eq!(out.len(), size);
        } else {
            let state = &mut states[mode];
            state.reset(true);
            let status = state.decompress(
                source,
                dest,
                if mode == 0 {
                    InflateFlush::NoFlush
                } else {
                    InflateFlush::Finish
                },
            );
            assert_eq!(status, Ok(Status::StreamEnd));
            assert_eq!(state.total_out(), size as u64);
        }
        black_box(dest);
    };
    for (src, n, adler) in &items {
        let mut expected = vec![0; *n];
        run(0, src, &mut expected);
        let (mut a, mut b) = (1u64, 0u64);
        for byte in &expected {
            a = (a + *byte as u64) % 65521;
            b = (b + a) % 65521;
        }
        assert_eq!((b << 16) | a, *adler);
        for mode in 1..3 {
            buf[..*n].fill(0x55);
            run(mode, src, &mut buf[..*n]);
            assert_eq!(buf[..*n], expected);
        }
    }
    println!("round,streams,baseline_us,finish_us,slice_us");
    for i in 0..19 {
        let mut elapsed = [0; 3];
        for m in 0..3 {
            let mode = (m + i) % 3;
            let now = Instant::now();
            for (src, n, _) in &items {
                run(mode, src, &mut buf[..*n]);
            }
            elapsed[mode] = now.elapsed().as_micros();
        }
        println!(
            "{i},{},{},{},{}",
            items.len(),
            elapsed[0],
            elapsed[1],
            elapsed[2]
        );
    }
}
