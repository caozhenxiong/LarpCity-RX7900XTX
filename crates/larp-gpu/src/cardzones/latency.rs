//! Opt13. Observe work completed between presents, including long frames
//! outside the short GPU sample. Counts are concurrent observations, not a
//! causal attribution of a stall to an individual request.
use crate::submitzones::peaks::NAMES;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

#[inline]
pub fn enabled() -> bool {
    super::sample::stream_enabled()
}

// The path comes from the store identity, normalized once at file open.
// Only bounded class labels are emitted. No per-read allocation, file query
// or lock. Aggregates from workers can straddle a presentation boundary.
pub fn asset_timing() -> bool {
    matches!(super::sample::tag(), "Opt25" | "Opt30" | "Opt40")
}

const GROUPS: [&str; 15] = [
    "unknown",
    "terrain",
    "maps",
    "props",
    "peds",
    "interiors",
    "vehicles",
    "other_texture",
    "levels",
    "story",
    "audio",
    "geometry_bvh",
    "other_pack",
    "memory",
    "failed",
];

fn group(path: &str) -> usize {
    let mut parts = path.rsplit(['/', '\\']);
    let name = parts.next().unwrap_or_default();
    if name.ends_with(".ttpf") {
        return match parts.next() {
            Some("terrain") => 1,
            Some("maps") => 2,
            Some("props") => 3,
            Some("peds") => 4,
            Some("interiors") => 5,
            Some("vehicles") => 6,
            _ => 7,
        };
    }
    match name {
        "levels.rpf" => 8,
        "story000.rpf" => 9,
        "audio.rpf" => 10,
        s if s.ends_with("_bvh4.rpf") => 11,
        s if s.ends_with(".rpf") => 12,
        ":memory" => 13,
        ":failed" => 14,
        _ => 0,
    }
}

static ASSETS: [[AtomicU64; 9]; GROUPS.len()] =
    [const { [const { AtomicU64::new(0) }; 9] }; GROUPS.len()];
static READ_PEAK: AtomicU64 = AtomicU64::new(0);
static STAGE_PEAK: AtomicU64 = AtomicU64::new(0);
static FINISH_PEAK: AtomicU64 = AtomicU64::new(0);

pub fn asset(
    path: &str,
    bytes: u64,
    cached: bool,
    queue_us: u64,
    execute_us: u64,
    finish_us: u64,
    stages: [u64; 3],
) {
    let id = group(path);
    let [
        count,
        volume,
        hits,
        queued,
        executed,
        finished,
        reads,
        decodes,
        stores,
    ] = &ASSETS[id];
    for (i, (counter, elapsed)) in [reads, decodes, stores].into_iter().zip(stages).enumerate() {
        if elapsed != 0 {
            peak(counter, elapsed);
            peak(
                &STAGE_PEAK,
                (elapsed.min(u64::MAX >> 16) << 16) | (((i + 1) as u64) << 8) | id as u64,
            );
        }
    }
    count.fetch_add(1, Relaxed);
    volume.fetch_add(bytes, Relaxed);
    if cached {
        hits.fetch_add(1, Relaxed);
    }
    peak(queued, queue_us);
    peak(executed, execute_us);
    peak(finished, finish_us);
    // Pack duration with class so a concurrent update can't tear the pair.
    peak(&READ_PEAK, (execute_us.min(u64::MAX >> 8) << 8) | id as u64);
    peak(
        &FINISH_PEAK,
        (finish_us.min(u64::MAX >> 8) << 8) | id as u64,
    );
}

fn asset_peak(value: u64) -> (&'static str, u64) {
    (GROUPS[(value & 255) as usize], value >> 8)
}

static PHASE: AtomicU64 = AtomicU64::new(0);
static REQUESTS: AtomicU64 = AtomicU64::new(0);
static FILE_BYTES: AtomicU64 = AtomicU64::new(0);
static CACHED: AtomicU64 = AtomicU64::new(0);
static WORK_US: AtomicU64 = AtomicU64::new(0);
static QUEUE_US: AtomicU64 = AtomicU64::new(0);
static THROTTLED: AtomicU64 = AtomicU64::new(0);
static SAVED: AtomicU64 = AtomicU64::new(0);
static SPILL: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Counts successful scratch checkouts and their capacity, per report.
pub fn spill_read(bytes: u64, reused: bool) {
    if enabled() {
        let slot = usize::from(reused);
        SPILL[slot].fetch_add(1, Relaxed);
        SPILL[slot + 2].fetch_add(bytes, Relaxed);
    }
}

pub(super) fn take_spill() -> [u64; 4] {
    SPILL.each_ref().map(|v| v.swap(0, Relaxed))
}

static LONG: AtomicU64 = AtomicU64::new(0);
static TOTAL: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

// Read before report() takes the counters. This is a trigger hint only.
pub(super) fn recent_requests() -> u64 {
    TOTAL[0].load(Relaxed)
}

#[inline]
fn peak(counter: &AtomicU64, value: u64) {
    if value > counter.load(Relaxed) {
        counter.fetch_max(value, Relaxed);
    }
}

pub(crate) fn phase(stage: usize, us: u64) {
    // Duration and phase sampled together even if workers overlap.
    peak(&PHASE, (us.min(u64::MAX >> 8) << 8) | stage as u64);
}

fn unpack(value: u64) -> (&'static str, u64) {
    if value == 0 {
        return ("none", 0);
    }
    (NAMES[(value & 255) as usize], value >> 8)
}

/// One finished storage request. Source bytes exclude memory-only operations.
/// A cache hit charges the decoded payload, not its original compressed size.
pub fn storage(file_bytes: u64, cached: bool, queue_us: u64, work_us: u64) {
    REQUESTS.fetch_add(1, Relaxed);
    FILE_BYTES.fetch_add(file_bytes, Relaxed);
    if cached {
        CACHED.fetch_add(1, Relaxed);
    }
    peak(&WORK_US, work_us);
    peak(&QUEUE_US, queue_us);
}

/// Optional disk-cache writes not enqueued under memory pressure.
pub fn deferred(bytes: u64) {
    if enabled() {
        THROTTLED.fetch_add(bytes, Relaxed);
    }
}

/// Scratch capacity not retained after returning a large read buffer.
pub fn released(bytes: u64) {
    if enabled() {
        SAVED.fetch_add(bytes, Relaxed);
    }
}

pub(crate) fn present(index: usize, us: u32) {
    let (stage, peak_us) = unpack(PHASE.swap(0, Relaxed));
    let work = WORK_US.swap(0, Relaxed);
    let queue = QUEUE_US.swap(0, Relaxed);
    let [requests, bytes, cached] = [&REQUESTS, &FILE_BYTES, &CACHED].map(|c| c.swap(0, Relaxed));
    for (c, n) in TOTAL.iter().zip([requests, bytes, cached]) {
        if n != 0 {
            c.fetch_add(n, Relaxed);
        }
    }
    if asset_timing() {
        let stage = STAGE_PEAK.swap(0, Relaxed);
        let (source, execute_us) = asset_peak(READ_PEAK.swap(0, Relaxed));
        let (tail, finish_us) = asset_peak(FINISH_PEAK.swap(0, Relaxed));
        if us >= 50_000 {
            let part = ["none", "read", "decode", "store"][((stage >> 8) & 255) as usize];
            let resource = GROUPS[(stage & 255) as usize];
            let part_us = stage >> 16;
            let tag = super::sample::tag();
            tracing::info!(
                "{tag} asset_hitch idx={index} frame_us={us} source={source} execute_us={execute_us} tail={tail} finish_us={finish_us} part={part} resource={resource} part_us={part_us}"
            );
        }
    }
    // Never synchronously query the adapter, disk or system memory here.
    if us >= 50_000 {
        LONG.fetch_add(1, Relaxed);
        let sampling = u8::from(super::sample::active());
        let pressure = u8::from(crate::hostmem::pressure());
        let tag = super::sample::tag();
        tracing::info!(
            "{tag} hitch idx={index} frame_us={us} sampling={sampling} phase={stage} phase_us={peak_us} \
             requests={requests} file_bytes={bytes} cached={cached} queue_us={queue} work_us={work} pressure={pressure}"
        );
    }
}

static MERGES: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

pub fn opt30_join(ok: bool, levels: bool) {
    if !ok {
        MERGES[6].fetch_add(1, Relaxed);
    } else if levels {
        MERGES[5].fetch_add(1, Relaxed);
    }
}

pub fn opt30_stream(joins: u64, extra: u64, levels: u64, decoded: u64, trimmed: u64) {
    for (v, delta) in MERGES.iter().zip([joins, extra, levels, decoded, trimmed]) {
        if delta != 0 { v.fetch_add(delta, Relaxed); }
    }
}

static PREFETCH: [AtomicU64; 5] = [const {AtomicU64::new(0)}; 5];
pub fn opt36_stream(queued: u64, warmed_bytes: u64, reused_bytes: u64, skipped: u64, errors: u64) {
    for (v, delta) in PREFETCH.iter().zip([queued, warmed_bytes, reused_bytes, skipped, errors]) {
        if delta != 0 { v.fetch_add(delta, Relaxed); }
    }
}

pub(super) fn report(seq: u64) -> u64 {
    if super::sample::tag() == "Opt40" {
        let [queued, warmed, reused, skipped, errors] = PREFETCH.each_ref().map(|v| v.swap(0, Relaxed));
        tracing::info!("Opt40 read_ahead report={seq} queued={queued} warmed={warmed} reused={reused} skipped={skipped} errors={errors}");
    }
    let tag = super::sample::tag();
    if matches!(tag, "Opt30" | "Opt40") {
        let [joins, extra, levels, decoded, trimmed, level_joins, retries] = MERGES.each_ref().map(|v| v.swap(0, Relaxed));
        tracing::info!("{tag} io_merges report={seq} joins={joins} extra={extra} levels={levels} decoded={decoded} trimmed={trimmed} level_joins={level_joins} retries={retries}");
    }
    let [requests, bytes, cached] = TOTAL.each_ref().map(|v| v.swap(0, Relaxed));
    if asset_timing() {
        for (name, counters) in GROUPS.into_iter().zip(&ASSETS) {
            let [
                count,
                bytes,
                hits,
                queued,
                executed,
                finished,
                reads,
                decodes,
                stores,
            ] = counters.each_ref().map(|c| c.swap(0, Relaxed));
            if count | bytes | hits | queued | executed | finished | reads | decodes | stores != 0 {
                tracing::info!(
                    "{tag} asset report={seq} class={name} requests={count} bytes={bytes} cached={hits} queue_us={queued} execute_us={executed} finish_us={finished} read_us={reads} decode_us={decodes} store_us={stores}"
                );
            }
        }
    }
    let long = LONG.swap(0, Relaxed);
    let skipped = THROTTLED.swap(0, Relaxed);
    let released = SAVED.swap(0, Relaxed);
    let tag = super::sample::tag();
    tracing::info!(
        "{tag} stream report={seq} slow_frames={long} requests={requests} file_bytes={bytes} cached={cached} \
         skipped_cache_bytes={skipped} released_scratch_bytes={released}"
    );
    requests
}

#[test]
fn opt13_phase_and_duration_are_never_torn() {
    let c = AtomicU64::new(0);
    assert_eq!(unpack(c.load(Relaxed)), ("none", 0));
    for (n, us) in [(2, 300), (10, 98_000), (0, 5000)] {
        peak(&c, (us << 8) | n);
    }
    assert_eq!(unpack(c.swap(0, Relaxed)), ("texture", 98_000));
    assert_eq!(unpack(c.load(Relaxed)), ("none", 0));
}

#[test]
fn opt25_asset_categories_are_bounded_and_do_not_record_paths() {
    for (name, class) in [
        (r"g:\data\ttdb\terrain\ttdb_terrain_5_7.ttpf", "terrain"),
        ("pack/story000/data/ttdb/maps/ttdb_maps.ttpf", "maps"),
        ("maps.rpf", "other_pack"),
        ("levels.rpf", "levels"),
        ("pack/core_bvh4/core_bvh4.rpf", "geometry_bvh"),
        (":memory", "memory"),
        (":failed", "failed"),
        ("", "unknown"),
    ] {
        assert_eq!(
            asset_peak((917_u64 << 8) | group(name) as u64),
            (class, 917)
        );
    }
}
