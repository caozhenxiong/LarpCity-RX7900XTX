//! Optional title-list compute sample, separate from continuous queue timing.
//! One burst after warm-up, with an upper bound on waiting for a busy scene.
use super::{FULL, SUMS};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

const EARLY: u8 = 10;
const LATEST: u8 = 14;
const SAMPLE: u8 = 4;
static ACTIVE: AtomicBool = AtomicBool::new(false);

fn schedule(value: &str) -> Option<(u8, u8)> {
    let v = value.trim();
    if v.eq_ignore_ascii_case("opt05") {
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
pub(crate) fn after_report(draws: f64, frames: f64) {
    if requested() {
        static RUN: std::sync::Mutex<Run> = std::sync::Mutex::new(Run {
            light: 0,
            started: false,
            sampled: 0,
        });
        RUN.lock()
            .unwrap_or_else(|e| e.into_inner())
            .report(draws, frames);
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
        if !self.started {
            let n = draws.round_ties_even();
            if n.is_finite() && n >= 5_000.0 {
                self.light += 1;
                if self.light >= latest || (self.light >= early && n >= 9_000.0) {
                    self.started = true;
                    return Step::Begin;
                }
            }
            return Step::Idle;
        }
        if self.sampled == SAMPLE {
            return Step::Idle;
        }
        self.sampled += 1;
        if self.sampled == SAMPLE {
            Step::Finish
        } else {
            Step::Read
        }
    }

    fn report(&mut self, draws: f64, frames: f64) {
        let Some(schedule) = mode() else { return };
        let step = self.step(draws, schedule);
        match step {
            Step::Idle => return,
            Step::Begin => {
                tracing::info!(
                    "Opt05 GPU sample begin (after {} gameplay windows, draws={draws:.0}, duration={SAMPLE} reports)",
                    self.light
                );
                ACTIVE.store(true, Ordering::Relaxed);
                return;
            }
            Step::Read => {}
            Step::Finish => ACTIVE.store(false, Ordering::Relaxed),
        }
        // Only title lists. No inter-list gaps, extra copies, queue joins
        // or waits for GPU completion. Windows near a boundary are partial.
        let missed = FULL.swap(0, Ordering::Relaxed);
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
    fn no_menu_trigger_and_no_indefinite_wait_for_busy_scenes() {
        for key in ["opt04", "opt05"] {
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
        after_report(9000.0, 140.0);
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
            SUMS[GRAPHICS].lock().unwrap().as_ref().unwrap()["compute test"].stretches,
            1
        );
        after_report(9000.0, 140.0);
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
