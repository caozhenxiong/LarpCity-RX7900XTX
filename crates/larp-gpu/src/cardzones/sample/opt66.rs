//! Opt66 and Opt67. Keep context creation separate from successful FSR
//! recordings. Finalize one observation per present, even in Play. This
//! is evidence of recording only, not of GPU completion or a shown pixel.
use super::Step;
use std::sync::{Mutex, OnceLock};

pub(super) const LATE: u16 = 30;
const FINAL: u16 = 50;

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_OPT66_LATE").as_deref() == Ok("1"))
        && super::opt60::enabled()
}

fn collecting() -> bool {
    static SIZES: OnceLock<bool> = OnceLock::new();
    *SIZES.get_or_init(|| std::env::var("LARP_OPT67_SIZES").as_deref() == Ok("1")) || enabled()
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
struct Recorded {
    epoch: u64,
    render: [u32; 2],
    output: [u32; 2],
}

#[derive(Default)]
struct Interval {
    recorded: Option<Recorded>,
    success: u64,
    failed: u64,
    skipped: u64,
    mixed: bool,
    switched: bool,
}

impl Interval {
    fn observe(&mut self, size: Recorded) {
        if self.recorded.is_some_and(|old| old != size) {
            self.mixed = true;
        }
        self.recorded = Some(size);
    }
}

#[derive(Default)]
struct Window {
    data: Interval,
    presents: u64,
    covered: u64,
    missing: u64,
    duplicate: u64,
}

#[derive(Default)]
struct Tracker {
    epoch: u64,
    last: Option<Recorded>,
    pending: Interval,
    window: Window,
    snapshot: Option<(u64, Mode)>,
}

impl Tracker {
    fn create(&mut self) -> u64 {
        self.epoch = self.epoch.saturating_add(1);
        self.pending.switched = true;
        self.epoch
    }

    fn record(&mut self, value: Recorded) {
        let i = &mut self.pending;
        // A still-referenced old context can record after a new one exists.
        // Do not relabel old work with the newest context generation.
        i.mixed |= value.epoch == 0
            || value.epoch != self.epoch
            || value.render.contains(&0)
            || value.output.contains(&0);
        i.switched |= self.last.is_some_and(|old| old != value);
        self.last = Some(value);
        i.success += 1;
        i.observe(value);
    }

    fn present(&mut self) {
        let i = std::mem::take(&mut self.pending);
        let w = &mut self.window;
        w.presents += 1;
        w.data.success += i.success;
        w.data.failed += i.failed;
        w.data.skipped += i.skipped;
        w.data.mixed |= i.mixed;
        w.data.switched |= i.switched;
        if let Some(size) = i.recorded {
            w.data.observe(size);
        }
        // Two successful calls in one interval cannot mask an empty
        // interval elsewhere in this report.
        w.duplicate += i.success.saturating_sub(1);
        w.missing += u64::from(i.success == 0);
        w.covered += u64::from(i.success == 1 && i.failed == 0 && i.skipped == 0 && !i.mixed);
    }

    fn finish(&mut self, report: u64, frames: f64) -> (Window, Mode) {
        // A call after the last counted present belongs to the next report.
        // Never drain pending here, even on a transition or a partial report.
        let w = std::mem::take(&mut self.window);
        let size = w.data.recorded.unwrap_or_default();
        let preset = if w.data.mixed {
            "mixed"
        } else if w.data.switched {
            "switch"
        } else if w.data.success == 0 {
            "unknown"
        } else if w.presents as f64 != frames || w.covered != w.presents {
            "incomplete"
        } else {
            match (size.render, size.output) {
                ([2560, 1440], [3840, 2160]) => "quality",
                ([2224, 1248], [3840, 2160]) => "balanced",
                _ => "other",
            }
        };
        let mode = Mode {
            epoch: size.epoch,
            render: size.render,
            output: size.output,
            preset,
        };
        self.snapshot = Some((report, mode));
        (w, mode)
    }
}

fn tracker() -> std::sync::MutexGuard<'static, Tracker> {
    static DATA: OnceLock<Mutex<Tracker>> = OnceLock::new();
    DATA.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn context() -> u64 {
    if collecting() { tracker().create() } else { 0 }
}

pub(crate) fn recorded(epoch: u64, render: [u32; 2], output: [u32; 2]) {
    if collecting() {
        tracker().record(Recorded {
            epoch,
            render,
            output,
        });
    }
}

pub(crate) fn missed(failed: bool) {
    if collecting() {
        let mut t = tracker();
        if failed {
            t.pending.failed += 1;
        } else {
            t.pending.skipped += 1;
        }
    }
}

pub(crate) fn present() {
    if collecting() {
        tracker().present();
    }
}

pub(super) fn report(report: u64, frames: f64, transition: bool) {
    if !collecting() {
        return;
    }
    // "transition" means any >=500 ms present including PSO stalls. It
    // disqualifies a detailed capture, not a measured quality-mode frame.
    let (w, mode) = tracker().finish(report, frames);
    let [rw, rh] = mode.render;
    let [ow, oh] = mode.output;
    tracing::info!(
        "Opt67 sizes report={report} frames={frames:.0} epoch={} render={rw}x{rh} output={ow}x{oh} preset={} target={} \
        success={} failed={} skipped={} covered={} missing={} duplicate={} mixed={} switched={} transition={} source=fsr_record presents={}",
        mode.epoch,
        mode.preset,
        u8::from(mode.target()),
        w.data.success,
        w.data.failed,
        w.data.skipped,
        w.covered,
        w.missing,
        w.duplicate,
        u8::from(w.data.mixed),
        u8::from(w.data.switched),
        u8::from(transition),
        w.presents
    );
}

#[derive(Clone, Copy)]
pub(super) struct Mode {
    pub(super) epoch: u64,
    pub(super) render: [u32; 2],
    pub(super) output: [u32; 2],
    pub(super) preset: &'static str,
}

impl Mode {
    pub(super) fn target(&self) -> bool {
        self.preset == "quality"
    }
}

#[derive(Default)]
pub(super) struct Route {
    pub(super) late: [u8; 2],
    late_attempt: Option<usize>,
    early_attempt: Option<usize>,
    approaching: bool,
}

impl Route {
    pub(super) fn mode(&self, report: u64) -> Option<Mode> {
        enabled().then(|| {
            tracker()
                .snapshot
                .filter(|(id, _)| *id == report)
                .map(|(_, mode)| mode)
                .unwrap_or(Mode {
                    epoch: 0,
                    render: [0; 2],
                    output: [0; 2],
                    preset: "unknown",
                })
        })
    }

    pub(super) fn plan(
        &mut self,
        valid: u16,
        burst: u8,
        draws: f64,
        stream: Option<usize>,
        credits: [u8; 2],
    ) -> (Step, &'static str) {
        // After four minutes of valid play, arm before an isolated quiet
        // heavy window. Following two near-heavy observations is only
        // a prediction. The actual 9,000 threshold is unchanged at landing.
        let near = stream == Some(0) && (8000.0..9000.0).contains(&draws);
        let predict = valid >= FINAL && near && self.approaching;
        self.approaching = near;
        let threshold = match burst {
            0 => 6,
            1 => 12,
            2 => LATE,
            3 => FINAL,
            _ => return (Step::Idle, "exhausted"),
        };
        if valid < threshold {
            return (Step::Idle, "reserve");
        }
        if !(draws >= 9000. || predict) {
            return (Step::Idle, "watch");
        }
        let Some(band) = stream else {
            return (Step::Idle, "middle");
        };
        let reason = if valid < LATE {
            // Prefer the other site after the first burst. A failed capture
            // may retry the same site if a different load has not appeared.
            if credits[band] > 0 || (self.early_attempt == Some(band) && valid < 17) {
                return (Step::Idle, "covered_early");
            }
            self.early_attempt = Some(band);
            "early_band"
        } else {
            let other = 1 - band;
            if self.late[band] > 0 {
                return (Step::Idle, "covered_late");
            }
            // Reserve the last burst for the opposite missing band, even
            // if the third burst had no usable pairs. Permit a retry only
            // after a long route with no other matching opportunity.
            if self.late[other] == 0
                && self.late_attempt == Some(band)
                && burst >= 2
                && valid < FINAL + 18
            {
                return (Step::Idle, "reserve_other");
            }
            self.late_attempt = Some(band);
            if predict {
                "approach_low"
            } else if band == 0 {
                "late_low"
            } else {
                "late_high"
            }
        };
        self.approaching = false;
        (Step::Begin, reason)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const Q: Recorded = Recorded {
        epoch: 1,
        render: [2560, 1440],
        output: [3840, 2160],
    };
    const B: Recorded = Recorded {
        render: [2224, 1248],
        ..Q
    };

    fn stable() -> Tracker {
        let mut t = Tracker::default();
        assert_eq!(t.create(), 1);
        t.record(Q);
        t.present();
        assert_eq!(t.finish(1, 1.).1.preset, "switch");
        t
    }

    #[test]
    fn opt66_successful_recordings_not_maxima_select_actual_mode() {
        let mut t = stable();
        t.record(Q);
        t.present();
        t.record(B); // next frame recording before the preceding report closes
        assert!(t.finish(2, 1.).1.target());
        t.present();
        assert_eq!(t.finish(3, 1.).1.preset, "switch");
        t.record(B);
        t.present();
        assert_eq!(t.finish(4, 1.).1.preset, "balanced");
        t.record(Q);
        t.present();
        t.record(B);
        t.present();
        assert_eq!(t.finish(5, 2.).1.preset, "mixed");
    }

    #[test]
    fn opt66_missed_and_duplicate_frames_cannot_cancel_out() {
        let mut t = stable();
        t.present();
        t.record(Q);
        t.record(Q);
        t.present();
        let (w, mode) = t.finish(2, 2.);
        assert_eq!(
            (w.data.success, w.missing, w.duplicate, w.covered),
            (2, 1, 1, 0)
        );
        assert!(!mode.target());
        t.present();
        assert_eq!(t.finish(3, 1.).1.preset, "unknown");
        t.record(Q);
        t.pending.failed = 1;
        t.present();
        t.pending.skipped = 1;
        t.present();
        let (w, mode) = t.finish(4, 2.);
        assert_eq!((w.data.failed, w.data.skipped, w.covered), (1, 1, 0));
        assert!(!mode.target());
    }

    #[test]
    fn opt66_stale_generation_and_report_mismatch_fail_closed() {
        let mut t = stable();
        let new = Recorded {
            epoch: t.create(),
            ..Q
        };
        t.record(new);
        t.present();
        assert_eq!(t.finish(2, 1.).1.preset, "switch");
        t.record(Q);
        t.present();
        assert_eq!(t.finish(3, 1.).1.preset, "mixed");
        for frames in [1., 2.] {
            t.record(new);
            t.present();
            assert!(!t.finish(4, frames).1.target());
        }
        t.record(new);
        t.present();
        assert!(t.finish(5, 1.).1.target());
    }

    #[test]
    fn opt66_reserves_other_band_even_when_the_first_late_burst_missed() {
        let mut r = Route::default();
        let mut try_band = |valid, burst, b| r.plan(valid, burst, 9700., Some(b), [3, 3]);
        assert_eq!(try_band(29, 2, 1).0, Step::Idle);
        assert_eq!(try_band(30, 2, 1), (Step::Begin, "late_high"));
        assert_eq!(try_band(49, 3, 0).0, Step::Idle);
        assert_eq!(try_band(50, 3, 1), (Step::Idle, "reserve_other"));
        assert_eq!(try_band(51, 3, 0), (Step::Begin, "late_low"));
        assert_eq!(try_band(75, 4, 0), (Step::Idle, "exhausted"));
    }

    #[test]
    fn opt66_predicts_only_after_two_late_quiet_near_heavy_observations() {
        let mut route = Route::default();
        for (n, band) in [(48, Some(0)), (49, Some(0)), (50, None), (51, Some(0))] {
            assert_eq!(route.plan(n, 3, 8300., band, [0, 0]).0, Step::Idle);
        }
        assert_eq!(
            route.plan(52, 3, 8100., Some(0), [0, 0]),
            (Step::Begin, "approach_low")
        );
        assert_eq!(route.late, [0, 0]);
    }

    #[test]
    fn opt66_only_retries_missing_late_coverage() {
        let mut r = Route::default();
        r.late[0] = 1;
        assert_eq!(r.plan(75, 3, 9700., Some(0), [1, 1]).0, Step::Idle);
        assert_eq!(r.plan(75, 3, 7500., Some(1), [1, 1]).0, Step::Idle);
        assert_eq!(r.plan(75, 3, 9700., None, [1, 1]).0, Step::Idle);
        assert_eq!(r.plan(75, 3, 9700., Some(1), [1, 1]).0, Step::Begin);
    }
}
