//! Short title-list times and the existing host queue clock. Never wait
//! for the card or infer exclusive shader times from these stretches.
use super::super::{DRAWS, SUMS, Sum, WorkTicks};
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

// Per-sample command counts. Merged requirements are CPU order checks,
// not necessarily a D3D12 Wait (the fence might already have passed).
pub(crate) enum Saved {
    Vertex,
    Index,
    Constant,
    OrderCheck,
    Signal,
}
static SAVED: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

#[inline(always)]
pub(crate) fn saved(op: Saved) {
    if super::active() && super::paged() {
        SAVED[op as usize].fetch_add(1, Ordering::Relaxed);
    }
}

static PAGES: AtomicU64 = AtomicU64::new(0);
static FAILURES: AtomicU64 = AtomicU64::new(0);
static CLOCK: Mutex<(f64, [f64; 6])> = Mutex::new((0.0, [0.0; 6]));

pub(in crate::cardzones) fn extra_pages(count: usize) {
    PAGES.fetch_add(count as u64, Ordering::Relaxed);
}

pub(in crate::cardzones) fn allocation_failed() {
    FAILURES.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn clock(frames: f64, ms: [f64; 6]) {
    if !super::paged() || frames <= 0.0 {
        return;
    }
    let mut total = CLOCK.lock().unwrap_or_else(|e| e.into_inner());
    total.0 += frames;
    for (dst, value) in total.1.iter_mut().zip(ms) {
        *dst += frames * value;
    }
}

fn stage_key(name: &str) -> Option<(&'static str, &str)> {
    let (kind, label) = if let Some(stages) = name.strip_prefix(DRAWS) {
        ("graphics", stages.rsplit(" + ").next()?)
    } else if name.starts_with("compute ") || (name.ends_with(']') && name.contains(" [compute ")) {
        ("compute", name)
    } else {
        return None;
    };
    let raw = label
        .rsplit_once(" [")
        .map_or(label, |(_, id)| id.trim_end_matches(']'));
    let (_, hash) = raw.split_once(' ')?;
    if hash.is_empty() || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some((kind, raw))
}

fn rank(window: u8, queue: usize, kind: &str, entries: HashMap<&str, Sum>, scale: f64) {
    if entries.is_empty() {
        return;
    }
    let mut items: Vec<_> = entries.into_iter().collect();
    items.sort_unstable_by_key(|(k, s)| (std::cmp::Reverse(s.ticks), *k));
    let tag = super::tag();
    let mut tail = 0u64;
    let mut rows = Vec::new();
    for (index, (key, s)) in items.iter().enumerate() {
        if index >= 32 {
            tail += s.ticks;
            continue;
        }
        let id = key.replace(' ', "/");
        rows.push(format!(
            "{id}:{:.6}:{}",
            s.ticks as f64 * scale,
            s.stretches
        ));
    }
    tracing::info!(
        "{tag} GPU rank window={window} queue={queue} kind={kind} keys={} tail_ms={:.6} top={}",
        items.len(),
        tail as f64 * scale,
        rows.join(",")
    );
}

pub(super) fn emit(window: u8, frames: f64, draws: f64, transition: bool, missed: u64) {
    let tag = super::tag();
    let pages = PAGES.swap(0, Ordering::Relaxed);
    let alloc_failed = FAILURES.swap(0, Ordering::Relaxed);
    let (count, total) = std::mem::take(&mut *CLOCK.lock().unwrap_or_else(|e| e.into_inner()));
    let [idle, behind, stood, both, graphics, compute] =
        total.map(|ms| if count > 0.0 { ms / count } else { f64::NAN });
    let [vb, ib, words, checks, signals] = SAVED.each_ref().map(|n| n.swap(0, Ordering::Relaxed));
    let heavy = u8::from(!transition && draws.is_finite() && draws.round_ties_even() >= 9000.0);
    tracing::info!(
        "{tag} GPU coverage window={window} frames={frames:.0} draws={draws:.0} heavy={heavy} transition={transition} \
         missed={missed} extra_pages={pages} alloc_failed={alloc_failed} clock_frames={count:.0} \
         idle_ms={idle:.4} behind_ms={behind:.4} submit_wait_ms={stood:.4} concurrent_ms={both:.4} \
         graphics_wait_ms={graphics:.4} compute_wait_ms={compute:.4} \
         saved_vb={vb} saved_ib={ib} saved_words={words} merged_checks={checks} saved_signals={signals}"
    );
    let mut reported = false;
    for (queue, slot) in SUMS.iter().enumerate() {
        let Some(sums) = slot.lock().unwrap_or_else(|e| e.into_inner()).take() else {
            continue;
        };
        let Some((_, hz)) =
            crate::host::host_if_initialized().and_then(|host| host.queue_clock(queue))
        else {
            continue;
        };
        let super::super::QueueSums { work: sums, phases } = sums;
        if hz == 0 || frames <= 0.0 || sums.is_empty() {
            continue;
        }
        reported = true;
        let scale = 1e3 / (hz as f64 * frames);
        let ms = |ticks: u64| ticks as f64 * scale;
        let mut work = WorkTicks::default();
        let mut stretches = 0u64;
        let mut draws = HashMap::<&str, Sum>::new();
        let mut dispatches = HashMap::<&str, Sum>::new();
        for (name, sum) in &sums {
            work.record(name, sum.ticks);
            stretches += sum.stretches;
            if let Some((kind, key)) = stage_key(name) {
                let entries = if kind == "graphics" {
                    &mut draws
                } else {
                    &mut dispatches
                };
                let row = entries.entry(key).or_default();
                row.stretches += sum.stretches;
                row.ticks += sum.ticks;
            }
        }
        tracing::info!(
            "{tag} GPU spans window={window} queue={queue} stretches={stretches} \
             graphics_ms={:.6} compute_ms={:.6} upscale_ms={:.6} rt_build_ms={:.6} \
             texture_ms={:.6} layer_ms={:.6} other_ms={:.6}",
            ms(work.draws),
            ms(work.dispatches),
            ms(work.upscale),
            ms(work.rt_build),
            ms(work.texture),
            ms(work.other_layer),
            ms(work.other)
        );
        if let Some(bins) = phases {
            bins.emit(window, queue, scale);
        }
        rank(window, queue, "graphics", draws, scale);
        rank(window, queue, "compute", dispatches, scale);
    }
    if !reported {
        tracing::warn!("{tag} GPU unavailable window={window} no completed title timestamps");
    }
}

#[test]
fn identifies_only_shader_stretches_and_uses_last_graphics_stage() {
    assert_eq!(
        stage_key("compute abcde123"),
        Some(("compute", "compute abcde123"))
    );
    assert_eq!(
        stage_key("Pass [compute 1234]"),
        Some(("compute", "compute 1234"))
    );
    assert_eq!(
        stage_key("draws: mesh 1234 + Foo [pixel abcd]"),
        Some(("graphics", "pixel abcd"))
    );
    assert_eq!(
        stage_key("draws: vertex 5678"),
        Some(("graphics", "vertex 5678"))
    );
    assert_eq!(stage_key("layer: FSR upscaling"), None);
}
