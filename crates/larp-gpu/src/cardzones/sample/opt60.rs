//! Opt60. Four short captures at report boundaries. Reserve the later two
//! for missing coverage and for a sustained slowdown after warmup.
use super::{ACTIVE, FULL, MAX_REPORTS, Step, capture, tag, timeline};
use super::opt66;
use std::sync::{OnceLock, atomic::Ordering::Relaxed};

const BURST: u8 = 2;
const TARGET: u8 = 2;
const MID: u16 = 24; // About two minutes of gameplay.
const LATE: u16 = 42; // About three and a half minutes.

pub(super) fn enabled() -> bool {
    static SELECTED: OnceLock<bool> = OnceLock::new();
    *SELECTED.get_or_init(|| {
        std::env::var("LARP_OPT60_SAMPLE").as_deref() == Ok("1")
            && std::env::var("LARP_CARD_TIMES").is_ok_and(|v| v.eq_ignore_ascii_case("opt55"))
    }) && crate::opt56::diagnose()
}

#[derive(Default)]
struct Pace {
    frames: u32,
    us: u64,
    normal_frames: u32,
    normal_us: u64,
    recent: u16,
    sustained: bool,
}

impl Pace {
    fn present(&mut self, us: u32) {
        self.frames += 1;
        self.us += u64::from(us);
        // Exclude isolated hitches from both tests, but retain them in the
        // duration used for stream classification.
        if !(1..100_000).contains(&us) {
            self.recent = 0;
            return;
        }
        self.normal_frames += 1;
        self.normal_us += u64::from(us);
        self.recent = (self.recent << 1) | u16::from(us * 27 > 1_000_000);
        self.sustained |= self.recent.count_ones() >= 12;
    }

    fn slow(&self) -> bool {
        self.sustained
            && self.normal_frames >= 16
            && self.normal_us * 27 > u64::from(self.normal_frames) * 1_000_000
    }
}

#[derive(Default)]
pub(super) struct Sampler {
    pace: Pace,
    valid: u16,
    used: u8,
    heavy: u8,
    left: u8,
    cooldown: u8,
    // Last attempt controls spacing only. Coverage requires a complete
    // capture with the actual load and the three comparable sample sets.
    last: Option<usize>,
    credits: [u8; 2],
    prev_slow_heavy: bool,
    route: opt66::Route,
}

fn band(requests_s: f64) -> Option<usize> {
    if !requests_s.is_finite() || requests_s < 0. {
        None
    } else if requests_s < 1500. {
        Some(0)
    } else if requests_s >= 3000. {
        Some(1)
    } else {
        None
    }
}

impl Sampler {
    pub(super) fn present(&mut self, us: u32) {
        self.pace.present(us);
    }

    fn step(&mut self, draws: f64, stream: Option<usize>, slow: bool) -> (Step, &'static str) {
        let valid = draws.is_finite() && draws >= 5000.;
        let heavy = valid && draws >= 9000.;
        self.valid = self.valid.saturating_add(u16::from(valid));
        let repeated = self.prev_slow_heavy && valid && slow;
        self.prev_slow_heavy = heavy && slow;
        if self.left != 0 {
            self.left -= 1;
            self.used += 1;
            self.heavy += u8::from(heavy);
            if self.left == 0 {
                self.cooldown = 2;
                return (Step::Finish, "complete");
            }
            return (Step::Read, "continue");
        }
        if self.cooldown > 0 {
            self.cooldown -= 1;
            return (Step::Idle, "cooldown");
        }
        if self.used + BURST > MAX_REPORTS {
            return (Step::Idle, "exhausted");
        }
        let late = self.used + BURST == MAX_REPORTS;
        let threshold = if late {
            LATE
        } else if self.used >= 2 * BURST {
            MID
        } else {
            3
        };
        if self.valid < threshold {
            return (Step::Idle, "reserve");
        }
        let needs = stream.is_some_and(|b| self.credits[b] < TARGET);
        // Do not burn the second early probe at the same site. Later
        // retries depend on actual credits, not the predicted stream.
        let retry = self.used != BURST || self.last != stream || self.valid >= 15;
        let reason = if late && repeated {
            // The previous heavy window and the present slow window can
            // straddle a change in draw count. Reclassify the sampled windows.
            "late_sustained"
        } else if late && self.valid < LATE + 12 {
            return (Step::Idle, "reserve_slow");
        } else if heavy && needs && retry {
            "coverage"
        } else if heavy && slow && retry {
            "sustained"
        } else if heavy && self.used == 0 && self.valid >= 9 {
            "representative"
        } else {
            return (Step::Idle, "watch");
        };
        self.left = BURST;
        self.last = stream;
        (Step::Begin, reason)
    }

    fn step66(&mut self, draws: f64, stream: Option<usize>, slow: bool) -> (Step, &'static str) {
        // An armed burst must always reach the same drain, even if the context changed.
        if self.left != 0 || self.cooldown > 0 || self.used + BURST > MAX_REPORTS {
            return self.step(draws, stream, slow);
        }
        let valid = draws.is_finite() && draws >= 5000.;
        self.valid = self.valid.saturating_add(u16::from(valid));
        let (step, reason) = self.route.plan(self.valid, self.used / BURST,
            draws, stream, self.credits);
        if step == Step::Begin {
            self.left = BURST;
        }
        (step, reason)
    }

    fn credit(&mut self, stream: Option<usize>, heavy: bool, full: bool, enough: bool) -> bool {
        if let Some(b) = stream
            && heavy
            && full
            && enough
        {
            self.credits[b] += 1;
            return true;
        }
        false
    }

    pub(super) fn report(
        &mut self,
        report: u64,
        draws: f64,
        frames: f64,
        transition: bool,
        requests: u64,
        pairs: [u16; 3],
    ) {
        let pace = std::mem::take(&mut self.pace);
        let mode = self.route.mode(report);
        let aligned = pace.us > 0 && f64::from(pace.frames) == frames && !transition
            && mode.as_ref().is_none_or(|m| m.target());
        let load = if aligned { draws.round_ties_even() } else { 0. };
        let rate = if aligned {
            requests as f64 * 1e6 / pace.us as f64
        } else {
            -1.
        };
        let stream = band(rate);
        let name = match stream {
            Some(0) => "low",
            Some(1) => "high",
            _ if aligned => "middle",
            _ => "unknown",
        };
        let slow = aligned && pace.slow();
        let (step, reason) = if mode.is_some() {
            self.step66(load, stream, slow)
        } else {
            self.step(load, stream, slow)
        };
        let mut window = 0;
        let mut full = false;
        let action = match step {
            Step::Idle => "idle",
            Step::Begin => {
                tracing::info!(
                    "{} GPU sample begin after={} draws={draws:.0} streak=0 max_reports={MAX_REPORTS} reason={reason}",
                    tag(),
                    self.valid
                );
                crate::opt62::begin();
                ACTIVE.store(true, Relaxed);
                "begin"
            }
            Step::Read | Step::Finish => {
                let finish = step == Step::Finish;
                if finish {
                    ACTIVE.store(false, Relaxed);
                }
                window = self.used;
                let missed = FULL.swap(0, Relaxed);
                let calibrated = timeline::report(window, frames);
                // Always drain the same counters and timestamps, even when
                // calibration failed or a window crossed a transition.
                full = capture::emit(window, frames, draws, !aligned, missed) && calibrated;
                if finish {
                    tracing::info!(
                        "{} GPU sample end windows={} heavy={}",
                        tag(),
                        window,
                        self.heavy
                    );
                    "finish"
                } else {
                    "read"
                }
            }
        };
        let paired = pairs.iter().all(|&n| n >= 3);
        let readback = crate::opt56::capture();
        let enough = if mode.is_some() { paired && readback } else { paired || !readback };
        let credit = self.credit(stream, load >= 9000., full, enough);
        if let Some(mode) = mode {
            if credit && self.valid > opt66::LATE {
                self.route.late[stream.unwrap()] += 1;
            }
            let [late_low, late_high] = self.route.late;
            let [rw, rh] = mode.render;
            let [ow, oh] = mode.output;
            tracing::info!(
                "Opt66 sampling report={report} window={window} epoch={} render={rw}x{rh} output={ow}x{oh} preset={} target={} \
                 aligned={} step={action} reason={reason} band={name} heavy={} full={} paired={} credit={} used={} budget={MAX_REPORTS} \
                 late_low={late_low} late_high={late_high}",
                mode.epoch, mode.preset, u8::from(mode.target()), u8::from(aligned), u8::from(load >= 9000.),
                u8::from(full), u8::from(paired), u8::from(credit), self.used
            );
        }
        let [low, high] = self.credits;
        let [pairs0, pairs1, pairs2] = pairs;
        tracing::info!(
            "Opt60 sampling report={report} step={action} reason={reason} window={window} valid={} frames={frames:.0} draws={draws:.0} \
             requests_s={rate:.3} band={name} slow={} full={} paired={} pairs0={pairs0} pairs1={pairs1} pairs2={pairs2} \
             low={low} high={high} credit={} bursts={} used={} budget={MAX_REPORTS} readback={}",
            self.valid,
            u8::from(slow),
            u8::from(full),
            u8::from(paired),
            u8::from(credit),
            (self.used + self.left) / BURST,
            self.used,
            u8::from(readback)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt60_slow_needs_recent_majority_and_window_duration_without_stalls() {
        let mut p = Pace::default();
        for _ in 0..40 {
            p.present(33_300);
        }
        p.present(760_000);
        assert!(!p.slow());
        for _ in 0..12 {
            p.present(38_000);
        }
        assert!(!p.slow());
        for _ in 0..100 {
            p.present(39_000);
        }
        assert!(p.slow());
        assert_eq!(p.us, 6_448_000);
        let mut p = Pace::default();
        for _ in 0..20 {
            p.present(37_037);
        }
        assert!(!p.slow());
        for _ in 0..16 {
            p.present(37_038);
        }
        assert!(p.slow());
    }

    #[test]
    fn opt60_actual_band_and_quality_gate_each_credit() {
        let mut p = Sampler::default();
        assert_eq!(band(-1.), None);
        assert_eq!(band(f64::NAN), None);
        assert_eq!(band(0.), Some(0));
        assert_eq!(band(1500.), None);
        assert_eq!(band(3000.), Some(1));
        for _ in 0..3 {
            p.step(9400., Some(0), false);
        }
        assert_eq!(p.left, 2);
        assert_eq!(p.step(9400., Some(1), false).0, Step::Read);
        assert!(!p.credit(Some(1), true, false, true));
        assert!(!p.credit(Some(1), true, true, false));
        assert!(!p.credit(Some(1), false, true, true));
        assert!(!p.credit(None, true, true, true));
        assert!(p.credit(Some(1), true, true, true));
        assert_eq!(p.credits, [0, 1]);
        assert_eq!(p.step(8100., Some(0), false).0, Step::Finish);
        for _ in 0..2 {
            assert_eq!(p.step(9400., Some(1), true), (Step::Idle, "cooldown"));
        }
        assert_eq!(p.step(9400., Some(1), false).0, Step::Begin);
    }

    #[test]
    fn opt60_keeps_late_sample_even_after_both_bands_complete() {
        let mut p = Sampler::default();
        for i in 1..=200 {
            let band = Some(usize::from(i > 5));
            let step = p.step(9700., band, true).0;
            if matches!(step, Step::Read | Step::Finish) {
                p.credit(band, true, true, true);
            }
            if i == 10 {
                assert_eq!(p.credits, [2, 2]);
            }
            if i < MID {
                assert!(p.used <= 4);
            } else if i < LATE {
                assert!(p.used <= 6);
            } else if i == LATE {
                assert_eq!(step, Step::Begin);
            } else if i > LATE + 2 {
                assert_eq!(step, Step::Idle);
            }
        }
        assert_eq!(p.used, MAX_REPORTS);
    }

    #[test]
    fn opt66_spacing_caps_bursts_and_preserves_a_late_quiet_opportunity() {
        let mut p = Sampler::default();
        let mut active = Vec::new();
        for n in 1..=130 {
            let stream = Some(usize::from((10..=55).contains(&n)));
            let step = p.step66(9800., stream, true).0;
            if matches!(step, Step::Read | Step::Finish) {
                active.push(n);
                assert!(p.credit(stream, true, true, true));
                if n > opt66::LATE {
                    p.route.late[stream.unwrap()] += 1;
                }
            }
        }
        assert_eq!(active, [7, 8, 13, 14, 31, 32, 57, 58]);
        assert_eq!(p.route.late, [2, 2]);
        assert_eq!(p.used, MAX_REPORTS);
    }

    #[test]
    fn opt60_route_retries_actual_deficits_and_spends_no_partial_windows() {
        // Heavy bursts that each fall back to medium load on their second
        // report, followed by sustained high streaming and a later quiet dip.
        let mut p = Sampler::default();
        let mut selected = Vec::new();
        for i in 1..=80 {
            let stream = match i {
                1..=4 | 45..=51 => Some(0),
                9..=10 | 28..=32 => Some(1),
                _ => None,
            };
            let heavy = stream.is_some() && i != 48;
            let draws = if heavy { 9800. } else { 8100. };
            let slow = matches!(i, 28..=32 | 47..=51);
            let step = p.step(draws, stream, slow).0;
            if matches!(step, Step::Read | Step::Finish) {
                selected.push(i);
                p.credit(stream, heavy, true, true);
            }
        }
        assert_eq!(selected, [4, 5, 10, 11, 29, 30, 49, 50]);
        assert_eq!(p.credits, [3, 3]);
    }
}
