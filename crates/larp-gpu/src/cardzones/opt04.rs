//! Optional title-list compute sample, separate from continuous queue timing.
//! No timestamps until a full Opt03-length comparison has been logged.
use super::{FULL, SUMS};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

const LIGHT: u8 = 46;
const SAMPLE: u8 = 4;
static ACTIVE: AtomicBool = AtomicBool::new(false);

fn is_mode(value: &str) -> bool {
    value.trim().eq_ignore_ascii_case("opt04")
}

pub(super) fn selected() -> bool {
    static MODE: OnceLock<bool> = OnceLock::new();
    *MODE.get_or_init(|| std::env::var("LARP_CARD_TIMES").is_ok_and(|s| is_mode(&s)))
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
    fn step(&mut self, draws: f64) -> Step {
        if self.light < LIGHT {
            if draws.round_ties_even() >= 5_000.0 {
                self.light += 1;
                if self.light == LIGHT {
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
        let step = self.step(draws);
        match step {
            Step::Idle => return,
            Step::Begin => {
                tracing::info!(
                    "Opt04 GPU sample begin (after {LIGHT} gameplay windows; exclude the tail from FPS comparisons)"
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
            let mut compute: Vec<_> = sums
                .into_iter()
                .filter(|(k, _)| k.starts_with("compute ") || k.contains("[compute "))
                .collect();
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
                "Opt04 GPU title compute window={} queue={queue} frames={frames} draws={draws:.0} missed={missed} ms_per_frame {line}",
                self.sampled
            );
        }
        if step == Step::Finish {
            tracing::info!("Opt04 GPU sample end (no more timestamp recording)");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mode_is_distinct_from_continuous_and_disabled_modes() {
        assert!(is_mode("  Opt04 "));
        for plain in ["", "0", "1", "off", "opt040"] {
            assert!(!is_mode(plain));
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
        for _ in 1..LIGHT {
            assert_eq!(run.step(4999.0), Step::Idle);
            assert_eq!(run.step(5000.0), Step::Idle);
        }
        assert_eq!(run.step(9000.0), Step::Begin);
        for _ in 1..SAMPLE {
            assert_eq!(run.step(0.0), Step::Read);
        }
        assert_eq!(run.step(1.0), Step::Finish);
        for _ in 0..100 {
            assert_eq!(run.step(12000.0), Step::Idle);
        }
    }
}

#[test]
#[ignore = "run alone with LARP_CARD_TIMES=opt04 and D3D12"]
fn opt04_sample_on_real_list() {
    use super::{Sending, landed, own, times};
    use crate::queues::GRAPHICS;
    use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};
    assert!(requested() && !times() && !active());
    let host = crate::host::host().expect("D3D12 device");
    let quiet = host.new_list().unwrap();
    own(&quiet, "compute quiet");
    assert!(quiet.zones.marks().stamps.is_none());
    quiet.close();
    for _ in 0..LIGHT {
        after_report(9000.0, 140.0);
    }
    assert!(active() && !times());
    // SAFETY: plain device object creation.
    let fence: ID3D12Fence = unsafe { host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap() };
    for i in 1..=SAMPLE {
        let list = host.new_list().unwrap();
        own(&list, "compute test");
        own(&list, "Opt04 graphics");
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
