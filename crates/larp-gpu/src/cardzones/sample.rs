//! Optional title-list sample, separate from continuous queue timing.
//! One burst after warm-up, with an upper bound on waiting for a busy scene.
use super::{FULL, SUMS};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

const EARLY: u8 = 10;
const LATEST: u8 = 14;
const SAMPLE: u8 = 4;
const OPT06: (u8, u8) = (16, 32);
const OPT19: (u8, u8) = (12, 24);
// Start while the first sustained high-draw stretch is still in view.
// Keep the same bounded sampling cost; do not profile loading transitions.
const OPT25: (u8, u8) = (4, 32);
const MAX_REPORTS: u8 = 8;
const STREAK: u8 = 3;

mod capture;
#[cfg(test)]
mod dual_test;
pub(crate) mod observe;
mod opt60;
pub(crate) mod opt66;
mod timeline;
pub(super) use timeline::interval;

#[inline(always)]
pub(crate) fn opt07() -> bool {
    queue_tag().is_some()
}

#[inline]
pub(super) fn stream_enabled() -> bool {
    matches!(
        queue_tag(),
        Some("Opt13" | "Opt16" | "Opt19" | "Opt25" | "Opt30" | "Opt40")
    )
}

fn queue_tag() -> Option<&'static str> {
    static TAG: OnceLock<Option<&'static str>> = OnceLock::new();
    *TAG.get_or_init(|| {
        let value = std::env::var("LARP_CARD_TIMES").ok()?;
        match value.trim().to_ascii_lowercase().as_str() {
            "opt07" => Some("Opt07"),
            "opt10" => Some("Opt10"),
            "opt13" => Some("Opt13"),
            "opt16" => Some("Opt16"),
            "opt19" => Some("Opt19"),
            "opt25" => Some("Opt25"),
            "opt30" => Some("Opt30"),
            "opt40" | "opt55" => Some("Opt40"),
            _ => None,
        }
    })
}
pub(crate) use capture::{Saved, clock, saved};
pub(super) use capture::{allocation_failed, extra_pages};

#[inline(always)]
pub(crate) fn paged() -> bool {
    matches!(mode(), Some(OPT06 | OPT19 | OPT25))
}

pub(crate) fn tag() -> &'static str {
    if let Some(name) = queue_tag() {
        name
    } else if paged() {
        "Opt06"
    } else {
        "Opt05"
    }
}
static ACTIVE: AtomicBool = AtomicBool::new(false);

fn schedule(value: &str) -> Option<(u8, u8)> {
    let v = value.trim();
    if v.eq_ignore_ascii_case("opt25")
        || v.eq_ignore_ascii_case("opt30")
        || v.eq_ignore_ascii_case("opt40")
        || v.eq_ignore_ascii_case("opt55")
    {
        Some(OPT25)
    } else if v.eq_ignore_ascii_case("opt19") {
        Some(OPT19)
    } else if v.eq_ignore_ascii_case("opt06")
        || v.eq_ignore_ascii_case("opt07")
        || v.eq_ignore_ascii_case("opt10")
        || v.eq_ignore_ascii_case("opt13")
        || v.eq_ignore_ascii_case("opt16")
    {
        Some(OPT06)
    } else if v.eq_ignore_ascii_case("opt05") {
        Some((EARLY, LATEST))
    } else if v.eq_ignore_ascii_case("opt04") {
        Some((46, 46))
    } else {
        None
    }
}

fn mode() -> Option<(u8, u8)> {
    static MODE: OnceLock<Option<(u8, u8)>> = OnceLock::new();
    *MODE.get_or_init(|| {
        std::env::var("LARP_CARD_TIMES")
            .ok()
            .as_deref()
            .and_then(schedule)
    })
}

pub(super) fn selected() -> bool {
    mode().is_some()
}

pub(crate) fn requested() -> bool {
    selected() && !larp_tracy::ON && crate::host::late()
}

#[inline(always)]
pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

#[derive(Default)]
struct Run {
    light: u8,
    started: bool,
    sampled: u8,
    streak: u8,
    heavy: u8,
    done: bool,
    trigger: Trigger,
    sampler60: opt60::Sampler,
    last_report56: Option<std::time::Instant>,
}

// Burst sampling for standalone diagnostics only. A busy region arms
// the detector. A short rolling majority rejects isolated I/O hitches.
// Keep the first (partial) window for diagnosis but flag it as transitional.
#[derive(Default)]
struct Trigger {
    history: u32,
    armed: bool,
    partial: bool,
    remaining: u8,
    bursts: u8,
    cooldown: u8,
    valid: u8,
    requested_bands: u8,
}

impl Trigger {
    fn present(&mut self, us: u32) -> bool {
        if us >= 500_000 {
            self.armed = false;
            self.history = 0;
        }
        if !self.armed || self.remaining != 0 {
            return false;
        }
        self.history = ((self.history << 1) | u32::from(us >= 40_000 && us < 100_000)) & 0xffff;
        if self.history.count_ones() < 12 {
            return false;
        }
        self.begin(true);
        true
    }

    fn begin(&mut self, partial: bool) {
        self.bursts += 1;
        self.partial = partial;
        self.remaining = 2 + u8::from(partial);
        self.armed = false;
        self.history = 0;
    }

    // A single route should have a chance to sample both quiet and busy
    // stretches. Never label the next interval based on this prediction.
    // Share the existing three bursts and two-window cooldown with the
    // slow-frame trigger. Keep an idle interval for CPU-only observations.
    fn step56(&mut self, draws: f64, requests_per_s: f64) -> Step {
        let allowed = self.cooldown == 0 && self.remaining == 0 && self.bursts < 2;
        let step = self.step(draws);
        let band = if requests_per_s >= 3000. {
            2
        } else if requests_per_s > 0. && requests_per_s < 1500. {
            1
        } else {
            0
        };
        if allowed && draws.is_finite() && draws >= 9000. && self.valid >= 3 && band != 0
            && self.requested_bands & band == 0
        {
            self.requested_bands |= band;
            if step == Step::Idle {
                self.begin(false);
                return Step::Begin;
            }
        }
        step
    }

    fn step(&mut self, draws: f64) -> Step {
        if self.remaining != 0 {
            self.remaining -= 1;
            self.partial = false;
            if self.remaining == 0 {
                self.cooldown = 2;
                return Step::Finish;
            }
            return Step::Read;
        }
        self.armed = false;
        if self.cooldown > 0 {
            self.cooldown -= 1;
        } else if self.bursts < 3 && draws.is_finite() && draws >= 5000. {
            self.valid = self.valid.saturating_add(1);
            self.armed = self.valid >= 2;
            // One representative sample on routes with no sustained dips.
            if self.bursts == 0 && self.valid >= 9 && draws >= 9000. {
                self.begin(false);
                return Step::Begin;
            }
        }
        if !self.armed {
            self.history = 0;
        }
        Step::Idle
    }
}

fn run() -> &'static std::sync::Mutex<Run> {
    static RUN: OnceLock<std::sync::Mutex<Run>> = OnceLock::new();
    RUN.get_or_init(Default::default)
}

pub(crate) fn present55(us: u32) {
    if !requested() || (active() && !opt60::enabled()) {
        return;
    }
    let mut state = run().lock().unwrap_or_else(|e| e.into_inner());
    if opt60::enabled() {
        state.sampler60.present(us);
        return;
    }
    if state.trigger.present(us) {
        tracing::info!(
            "{} GPU sample begin after={} reason=sustained_slow partial=1 burst={}",
            tag(),
            state.trigger.valid,
            state.trigger.bursts
        );
        if paged() && opt07() {
            crate::opt62::begin();
        }
        ACTIVE.store(true, Ordering::Relaxed);
    }
}

#[derive(Debug, PartialEq)]
enum Step {
    Idle,
    Begin,
    Read,
    Finish,
}

// A presenter (including its frame meter) may be replaced on a window
// change. Keep a single sampling schedule for the entire process.
pub(crate) fn after_report(draws: f64, frames: f64, transition: bool) {
    if requested() {
        run()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .report(draws, frames, transition);
    }
}

pub(super) fn complete_zones(len: usize, cap: usize) -> usize {
    // The last mark of a full list may include time from dropped marks.
    if len >= cap {
        len.saturating_sub(1)
    } else {
        len
    }
}

impl Run {
    fn step(&mut self, draws: f64, (early, latest): (u8, u8)) -> Step {
        if self.done {
            return Step::Idle;
        }
        let n = draws.round_ties_even();
        let heavy = n.is_finite() && n >= 9_000.0;
        let adaptive = matches!((early, latest), OPT06 | OPT19 | OPT25);
        let streak = if matches!((early, latest), OPT19 | OPT25) {
            2
        } else {
            STREAK
        };
        if !self.started {
            self.streak = if heavy { self.streak + 1 } else { 0 };
            if n.is_finite() && n >= 5_000.0 {
                self.light += 1;
                let ready = if adaptive {
                    self.streak >= streak
                } else {
                    heavy
                };
                if self.light >= latest || (self.light >= early && ready) {
                    self.started = true;
                    return Step::Begin;
                }
            }
            return Step::Idle;
        }
        self.sampled += 1;
        self.heavy += u8::from(heavy);
        self.done = if adaptive {
            self.heavy >= SAMPLE || self.sampled >= MAX_REPORTS
        } else {
            self.sampled >= SAMPLE
        };
        if self.done { Step::Finish } else { Step::Read }
    }

    fn report(&mut self, draws: f64, frames: f64, transition: bool) {
        let Some(schedule) = mode() else { return };
        let rate56 = if crate::opt56::diagnose() && !opt60::enabled() {
            let now = std::time::Instant::now();
            self.last_report56.replace(now).map(|last| {
                let seconds = now.duration_since(last).as_secs_f64();
                if seconds > 0. { super::latency::recent_requests() as f64 / seconds } else { 0. }
            })
        } else {
            None
        };
        if opt07() {
            let (report, requests, pairs) = observe::report(draws, frames, transition);
            opt66::report(report, frames, transition);
            if opt60::enabled() {
                self.sampler60.report(report, draws, frames, transition, requests, pairs);
                return;
            }
        }
        let load = if transition { 0.0 } else { draws };
        static STANDALONE: OnceLock<bool> = OnceLock::new();
        let standalone = *STANDALONE.get_or_init(|| {
            std::env::var("LARP_CARD_TIMES").is_ok_and(|s| s.eq_ignore_ascii_case("opt55"))
        });
        let (step, transition) = if standalone {
            if !crate::opt55::enabled(48) || !crate::opt55::diagnose() {
                // Preserve the queue and present records, never inject timestamps.
                return;
            }
            let partial = self.trigger.partial;
            let step = match rate56 {
                Some(rate) => self.trigger.step56(load, rate),
                None => self.trigger.step(load),
            };
            self.light = self.trigger.valid;
            if matches!(step, Step::Read | Step::Finish) {
                self.sampled += 1;
                self.heavy += u8::from(!partial && load >= 9000.);
            }
            (step, transition || partial)
        } else {
            (self.step(load, schedule), transition)
        };
        match step {
            Step::Idle => return,
            Step::Begin => {
                tracing::info!(
                    "{} GPU sample begin after={} draws={draws:.0} streak={} max_reports={}",
                    tag(),
                    self.light,
                    self.streak,
                    if paged() { MAX_REPORTS } else { SAMPLE }
                );
                if paged() && opt07() {
                    crate::opt62::begin();
                }
                ACTIVE.store(true, Ordering::Relaxed);
                return;
            }
            Step::Read => {}
            Step::Finish => ACTIVE.store(false, Ordering::Relaxed),
        }
        // Only title lists. No inter-list gaps, extra copies, queue joins
        // or waits for GPU completion. Windows near a boundary are partial.
        let missed = FULL.swap(0, Ordering::Relaxed);
        if paged() {
            if opt07() {
                timeline::report(self.sampled, frames);
            }
            capture::emit(self.sampled, frames, draws, transition, missed);
            if step == Step::Finish {
                tracing::info!(
                    "{} GPU sample end windows={} heavy={}",
                    tag(),
                    self.sampled,
                    self.heavy
                );
            }
            return;
        }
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
            if hz == 0 || frames <= 0.0 {
                continue;
            }
            reported = true;
            let scale = 1e3 / (hz as f64 * frames);
            let sums = sums.work;
            let graphics = sums
                .get("Opt05 graphics")
                .map_or(0.0, |s| s.ticks as f64 * scale);
            let mut compute: Vec<_> = sums
                .into_iter()
                .filter(|(k, _)| k.starts_with("compute ") || k.contains("[compute "))
                .collect();
            // These are measured stretches, not total GPU frame time. They
            // exclude the gaps, may overlap across queues and can be clipped.
            let ms: f64 = compute.iter().map(|(_, s)| s.ticks as f64 * scale).sum();
            tracing::info!(
                "Opt05 GPU spans window={} queue={queue} graphics_ms={graphics:.4} compute_ms={ms:.4} compute_keys={} missed={missed}",
                self.sampled,
                compute.len()
            );
            compute.sort_unstable_by_key(|(_, s)| std::cmp::Reverse(s.ticks));
            let line = compute
                .iter()
                .take(40)
                .map(|(name, s)| {
                    let ms = s.ticks as f64 * 1e3 / (hz as f64 * frames);
                    format!("{name} {ms:.4} ms ({} stretches)", s.stretches)
                })
                .collect::<Vec<_>>()
                .join("; ");
            tracing::info!(
                "Opt05 GPU title compute window={} queue={queue} frames={frames} draws={draws:.0} missed={missed} ms_per_frame {line}",
                self.sampled
            );
        }
        if !reported {
            tracing::warn!(
                "Opt05 GPU sample window={} has no completed timestamp data, missed={missed}",
                self.sampled
            );
        }
        if step == Step::Finish {
            tracing::info!("Opt05 GPU sample end (no more timestamp recording)");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opt56_distinct_streaming_samples_share_the_existing_burst_budget() {
        let mut t = Trigger::default();
        for _ in 0..2 {
            assert_eq!(t.step56(9500., 500.), Step::Idle);
        }
        assert_eq!(t.step56(9500., 500.), Step::Begin);
        assert_eq!(t.step56(9500., 500.), Step::Read);
        assert_eq!(t.step56(9500., 500.), Step::Finish);
        for _ in 0..2 {
            assert_eq!(t.step56(9500., 4000.), Step::Idle);
        }
        assert_eq!(t.step56(9500., 500.), Step::Idle);
        assert_eq!(t.step56(9500., 4000.), Step::Begin);
        assert_eq!(t.step56(9500., 4000.), Step::Read);
        assert_eq!(t.step56(9500., 4000.), Step::Finish);
        for _ in 0..15 {
            assert_eq!(t.step56(9500., 4000.), Step::Idle);
        }
        for _ in 0..11 {
            assert!(!t.present(42000));
        }
        assert!(t.present(42000));
        assert_eq!(t.bursts, 3);
    }
    #[test]
    fn opt48_sustained_slow_capture_is_bounded_and_can_rearm() {
        let mut t = Trigger::default();
        for _ in 0..3 {
            for _ in 0..4 {
                assert_eq!(t.step(9200.), Step::Idle);
            }
            assert!(!t.present(110_000));
            for _ in 0..11 {
                assert!(!t.present(43_000));
            }
            assert!(t.present(41_000));
            assert!(t.partial);
            assert_eq!(t.step(9100.), Step::Read);
            assert!(!t.partial);
            assert_eq!(t.step(9100.), Step::Read);
            assert_eq!(t.step(9100.), Step::Finish);
        }
        for _ in 0..100 {
            assert_eq!(t.step(9600.), Step::Idle);
            assert!(!t.present(45_000));
        }
    }

    #[test]
    fn opt48_loading_disarms_and_fallback_captures_full_reports() {
        let mut t = Trigger::default();
        for _ in 0..8 {
            assert_eq!(t.step(9200.), Step::Idle);
        }
        assert!(!t.present(970_000));
        assert!(!(0..40).any(|_| t.present(42_000)));
        assert_eq!(t.step(9500.), Step::Begin);
        assert!(!t.partial);
        assert_eq!(t.step(9500.), Step::Read);
        assert_eq!(t.step(9500.), Step::Finish);
    }

    #[test]
    fn mode_is_distinct_from_continuous_and_disabled_modes() {
        assert_eq!(schedule("  Opt04 "), Some((46, 46)));
        assert_eq!(schedule("  Opt05 "), Some((EARLY, LATEST)));
        for plain in ["", "0", "1", "off", "opt040"] {
            assert!(schedule(plain).is_none());
        }
    }
    #[test]
    fn a_full_list_never_charges_the_tail_to_one_shader() {
        assert_eq!(complete_zones(0, 255), 0);
        assert_eq!(complete_zones(254, 255), 254);
        assert_eq!(complete_zones(255, 255), 254);
    }
    #[test]
    fn short_capture_once_after_gameplay_only() {
        let mut run = Run::default();
        let mode = schedule("opt05").unwrap();
        for _ in 1..EARLY {
            assert_eq!(run.step(4999.0, mode), Step::Idle);
            assert_eq!(run.step(9999.0, mode), Step::Idle);
        }
        assert_eq!(run.step(8999.0, mode), Step::Idle);
        assert_eq!(run.step(0.0, mode), Step::Idle);
        assert_eq!(run.step(9000.0, mode), Step::Begin);
        for _ in 1..SAMPLE {
            assert_eq!(run.step(0.0, mode), Step::Read);
        }
        assert_eq!(run.step(1.0, mode), Step::Finish);
        for _ in 0..100 {
            assert_eq!(run.step(12000.0, mode), Step::Idle);
        }
    }

    #[test]
    fn adaptive_burst_rejects_spikes_and_counts_only_actual_heavy_windows() {
        let mut run = Run::default();
        let mode = schedule("opt06").unwrap();
        for _ in 0..8 {
            assert_eq!(run.step(10_000.0, mode), Step::Idle);
            assert_eq!(run.step(8_000.0, mode), Step::Idle);
        }
        for d in [9_001., 9_002., 0., 9_103., 9_104.] {
            assert_eq!(run.step(d, mode), Step::Idle);
        }
        assert_eq!(run.step(9_105., mode), Step::Begin);
        for d in [9_100., 8_000., 9_100., 0., 10_000.] {
            assert_eq!(run.step(d, mode), Step::Read);
        }
        assert_eq!(run.step(9_100., mode), Step::Finish);
        assert_eq!((run.sampled, run.heavy), (6, 4));
        assert_eq!(run.step(10_000., mode), Step::Idle);
    }

    #[test]
    fn opt25_covers_early_busy_stretch_in_reference_route() {
        let mode = schedule("opt25").unwrap();
        let mut run = Run::default();
        // Report 9 through 18 of the reference run. The trigger window
        // itself is not part of the timed work.
        for n in [11370., 4876., 6897., 10212.] {
            assert_eq!(run.step(n, mode), Step::Idle);
        }
        assert_eq!(run.step(10460., mode), Step::Begin);
        for n in [8118., 9283., 10372., 10279.] {
            assert_eq!(run.step(n, mode), Step::Read);
        }
        assert_eq!(run.step(10513., mode), Step::Finish);
        assert_eq!((run.heavy, run.sampled), (4, 5));
        assert_eq!(run.step(11000., mode), Step::Idle);
    }

    #[test]
    fn opt19_starts_earlier_but_still_requires_two_busy_reports() {
        let mut run = Run::default();
        let mode = schedule("opt19").unwrap();
        for _ in 0..11 {
            assert_eq!(run.step(7_000., mode), Step::Idle);
        }
        assert_eq!(run.step(9_500., mode), Step::Idle);
        assert_eq!(run.step(9_300., mode), Step::Begin);
        for _ in 0..3 {
            assert_eq!(run.step(9_200., mode), Step::Read);
        }
        assert_eq!(run.step(9_200., mode), Step::Finish);
    }

    #[test]
    fn bounded_if_scene_changes() {
        let mut run = Run::default();
        for _ in 0..OPT06.0 {
            run.step(9_000., OPT06);
        }
        assert!(run.started);
        for _ in 1..MAX_REPORTS {
            assert_eq!(run.step(5_000., OPT06), Step::Read);
        }
        assert_eq!(run.step(0., OPT06), Step::Finish);
        assert_eq!(run.heavy, 0);
    }

    #[test]
    fn no_menu_trigger_and_no_indefinite_wait_for_busy_scenes() {
        for key in [
            "opt04", "opt05", "opt06", "opt07", "opt10", "opt13", "opt16", "opt19", "opt25",
            "opt30", "opt40",
        ] {
            let mode = schedule(key).unwrap();
            let mut run = Run::default();
            for _ in 0..100 {
                for draws in [0.0, 4999.4, f64::NAN, f64::INFINITY] {
                    assert_eq!(run.step(draws, mode), Step::Idle);
                }
            }
            for _ in 1..mode.1 {
                assert_eq!(run.step(5000.0, mode), Step::Idle);
            }
            assert_eq!(run.step(5000.0, mode), Step::Begin);
        }
    }
}

#[test]
#[ignore = "run alone with LARP_CARD_TIMES=opt05 and D3D12"]
fn opt05_sample_on_real_list() {
    use super::{Sending, landed, own, times};
    use crate::queues::GRAPHICS;
    use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};
    assert!(requested() && !times() && !active());
    let host = crate::host::host().expect("D3D12 device");
    let quiet = host.new_list().unwrap();
    own(&quiet, "compute quiet");
    assert!(quiet.zones.marks().stamps.is_none());
    quiet.close();
    for _ in 0..EARLY {
        after_report(9000.0, 140.0, false);
    }
    assert!(active() && !times());
    // SAFETY: plain device object creation.
    let fence: ID3D12Fence = unsafe { host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap() };
    for i in 1..=SAMPLE {
        let list = host.new_list().unwrap();
        own(&list, "compute test");
        own(&list, "Opt05 graphics");
        list.close();
        host.run_own(&list.list, &fence, u64::from(i)).unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(15);
        // SAFETY: the fence outlives this loop and is signalled after the list.
        while unsafe { fence.GetCompletedValue() } < u64::from(i) {
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        landed(GRAPHICS, &list, Sending::default());
        assert_eq!(
            SUMS[GRAPHICS].lock().unwrap().as_ref().unwrap().work["compute test"].stretches,
            1
        );
        after_report(9000.0, 140.0, false);
        assert!(SUMS[GRAPHICS].lock().unwrap().is_none());
        assert_eq!(active(), i < SAMPLE);
        list.zones.reset();
        assert!(list.zones.marks().marks.is_empty());
    }
    let done = host.new_list().unwrap();
    own(&done, "compute quiet");
    assert!(done.zones.marks().stamps.is_none());
    done.close();
}

#[test]
#[ignore = "run alone with LARP_CARD_TIMES=opt06 and D3D12"]
fn opt06_sample_on_real_list() {
    use super::{MAX_PAGES, PAGE, Sending, draws_by_pipeline, landed, mark, own, times};
    use crate::queues::GRAPHICS;
    use std::borrow::Cow;
    use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};
    larp_core::logging::init();
    assert!(requested() && paged() && !times() && !active() && !draws_by_pipeline());
    let host = crate::host::host().expect("D3D12 device");
    let quiet = host.new_list().unwrap();
    own(&quiet, "compute quiet");
    assert!(quiet.zones.marks().stamps.is_none());
    quiet.close();
    for _ in 0..OPT06.0 {
        after_report(9100.0, 140.0, false);
    }
    assert!(active() && draws_by_pipeline() && !times());
    // SAFETY: plain device object creation.
    let fence: ID3D12Fence = unsafe { host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap() };
    for (i, n) in [PAGE, PAGE + 1, 12_000, MAX_PAGES * PAGE]
        .into_iter()
        .enumerate()
    {
        let value = i as u64 + 1;
        let list = host.new_list().unwrap();
        for j in 0..n {
            let label = if j % 2 == 0 {
                "compute a1b2c3d4"
            } else {
                "draws: vertex 1234 + pixel abcd"
            };
            mark(&list, 2 + 2 * (j % 2) as u64, || Cow::Borrowed(label));
        }
        {
            let mut m = list.zones.marks();
            assert_eq!(m.marks.len(), n);
            assert_eq!(m.extra.len(), (n - 1) / PAGE);
            assert!(!m.cut);
            if n == MAX_PAGES * PAGE {
                assert!(m.reserve_mark().is_none());
            }
        }
        list.close();
        host.run_own(&list.list, &fence, value).unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(15);
        // SAFETY: the fence outlives this loop and is signalled after the list.
        while unsafe { fence.GetCompletedValue() } < value {
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        landed(GRAPHICS, &list, Sending::default());
        assert_eq!(FULL.load(Ordering::Relaxed), 0);
        {
            let m = list.zones.marks();
            let data = SUMS[GRAPHICS].lock().unwrap();
            let data = &data.as_ref().unwrap().work;
            assert_eq!(data["compute a1b2c3d4"].stretches, n.div_ceil(2) as u64);
            assert_eq!(
                data["draws: vertex 1234 + pixel abcd"].stretches,
                (n / 2) as u64
            );
            // SAFETY: these slots have resolved, the queue fence has passed.
            let first = unsafe { *m.page(0).at };
            let last = unsafe { *m.page((n - 1) / PAGE).at.add((n - 1) % PAGE + 1) };
            let elapsed: u64 = data.values().map(|s| s.ticks).sum();
            assert!(last > first);
            assert_eq!(elapsed, last - first, "no gaps or overlaps across pages");
            println!(
                "Opt06 verified {n} marks, {} pages, {elapsed} ticks",
                m.extra.len() + 1
            );
        }
        saved(Saved::Vertex);
        saved(Saved::Signal);
        clock(140.0, [0.0; 6]);
        after_report(9100.0, 140.0, false);
        assert!(SUMS[GRAPHICS].lock().unwrap().is_none());
        assert_eq!(active(), value < SAMPLE as u64);
        list.zones.reset();
        assert!(list.zones.marks().marks.is_empty());
    }
    assert!(!draws_by_pipeline());
    let done = host.new_list().unwrap();
    own(&done, "compute quiet");
    assert!(done.zones.marks().stamps.is_none());
    done.close();
}
