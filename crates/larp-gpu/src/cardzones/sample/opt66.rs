//! Opt66. Follow actual FSR context generations, not the launcher's
//! requested profile. Spend at most four two-report bursts. Prediction
//! arms a burst, but only the work *inside* a completed capture can count.
use super::Step;
use std::sync::{Mutex, OnceLock};

pub(super) const LATE: u16 = 30;
const FINAL: u16 = 50;

fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_OPT66_LATE").as_deref() == Ok("1"))
        && super::opt60::enabled()
}

#[derive(Default, Clone, Copy)]
struct Context {
    epoch: u64,
    render: [u32; 2],
    output: [u32; 2],
}

// Separate from run(): no lock ordering between presenter and FSR creation.
static FSR: Mutex<Context> = Mutex::new(Context {
    epoch: 0,
    render: [0; 2],
    output: [0; 2],
});

pub(crate) fn context(render: [u32; 2], output: [u32; 2]) {
    if enabled() {
        let mut guard = FSR.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Context {
            epoch: guard.epoch.saturating_add(1),
            render,
            output,
        };
    }
}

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
    epoch: u64,
    pub(super) late: [u8; 2],
    late_attempt: Option<usize>,
    early_attempt: Option<usize>,
    approaching: bool,
}

impl Route {
    pub(super) fn mode(&mut self) -> Option<Mode> {
        enabled().then(|| self.classify(*FSR.lock().unwrap_or_else(|e| e.into_inner())))
    }

    fn classify(&mut self, ctx: Context) -> Mode {
        // Two reconfigurations in a single report may leave sizes identical.
        // Conservatively drop even the first report in a new context.
        let preset = match (ctx.epoch, ctx.render, ctx.output) {
            (0, _, _) => "unknown",
            (epoch, _, _) if self.epoch != epoch => "switch",
            (_, [2560, 1440], [3840, 2160]) => "quality",
            (_, [2224, 1248], [3840, 2160]) => "balanced",
            _ => "other",
        };
        self.epoch = ctx.epoch;
        Mode {
            epoch: ctx.epoch,
            render: ctx.render,
            output: ctx.output,
            preset,
        }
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

    #[test]
    fn opt66_rejects_unknown_mixed_and_recreated_contexts() {
        let mut r = Route::default();
        assert_eq!(r.classify(Context::default()).preset, "unknown");
        let q = Context {
            epoch: 1,
            render: [2560, 1440],
            output: [3840, 2160],
        };
        assert_eq!(r.classify(q).preset, "switch");
        assert!(r.classify(q).target());
        let back = Context { epoch: 3, ..q };
        assert!(!r.classify(back).target());
        assert!(r.classify(back).target());
        let b = Context {
            epoch: 4,
            render: [2224, 1248],
            ..q
        };
        assert!(!r.classify(b).target());
        assert_eq!(r.classify(b).preset, "balanced");
        let smaller = Context {
            epoch: 5,
            output: [2560, 1440],
            ..q
        };
        assert!(!r.classify(smaller).target());
        assert_eq!(r.classify(smaller).preset, "other");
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
