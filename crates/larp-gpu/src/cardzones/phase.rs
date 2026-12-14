//! Opt31, a second partition of the ordinary short sample. The recording
//! threads already mark the phase at which a timestamp was recorded.
//! Never read the recording thread's TLS from the landing thread, project
//! a previous command's phase into an unknown range, or add GPU waits.

use super::WorkTicks;
use std::cell::Cell;
use std::sync::OnceLock;

mod joint;
mod opt64;

pub(crate) fn phases64() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_OPT64_PHASES").as_deref() == Ok("1"))
        && crate::opt56::diagnose()
        && crate::opt55::enabled(54)
        && phases_requested()
}
pub(crate) use joint::Call;
pub(super) use joint::{Calls, stage_key};

/// This opt-in can be retired once the first traces establish stage coverage.
pub fn phases_requested() -> bool {
    static REQUESTED: OnceLock<bool> = OnceLock::new();
    *REQUESTED.get_or_init(|| {
        super::sample::tag() == "Opt40" && std::env::var("LARP_OPT31_PHASES").as_deref() == Ok("1")
    })
}

/// The release hook need only examine the title's phase while sampling.
#[inline]
pub fn phase_sampling() -> bool {
    super::sample::active()
}

thread_local! {
    static CURRENT: Cell<u8> = const { Cell::new(0) };
}

/// Phase on this title recording thread. Zero means no known ID.
#[inline]
pub fn phase_id() -> u32 {
    u32::from(CURRENT.get())
}

pub(super) fn set_id(scope: Option<&str>) {
    CURRENT.set(decode(scope).0);
}

// Labels are the static strings constructed by the existing phase hook.
// An ID without a display name is useful and kept distinct from no ID.
fn decode(scope: Option<&str>) -> (u8, Option<&str>) {
    let Some(raw) = scope.and_then(|s| s.strip_prefix("phase ")) else {
        return (0, None);
    };
    let (number, name) = raw
        .split_once(": ")
        .map_or((raw, None), |(n, s)| (n, Some(s)));
    match number.parse::<u8>() {
        Ok(n) if n != 0 => (n, name.filter(|s| !s.is_empty())),
        _ => (0, None),
    }
}

#[derive(Default)]
struct Row {
    label: Option<&'static str>,
    count: u64,
    ticks: u64,
    work: WorkTicks,
    programs: Option<Box<opt64::Programs>>,
}

fn token(label: &str) -> String {
    label
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("_")
        .to_ascii_lowercase()
}

/// Fixed name table with an optional bounded diagnostic breakdown.
pub(super) struct Bins {
    rows: Vec<Row>,
    previous: Option<&'static str>,
    index: usize,
    joint: Option<joint::Joint>,
}

impl Default for Bins {
    fn default() -> Self {
        Self {
            rows: (0..256).map(|_| Row::default()).collect(),
            previous: None,
            index: 0,
            joint: crate::opt55::enabled(54).then(joint::Joint::default),
        }
    }
}

impl Bins {
    #[cfg(test)]
    pub(super) fn add(&mut self, scope: Option<&'static str>, program: &str, ticks: u64) {
        self.add_mark(scope, program, ticks, &Calls::default());
    }

    #[inline]
    pub(super) fn add_mark(
        &mut self,
        scope: Option<&'static str>,
        program: &str,
        ticks: u64,
        calls: &Calls,
    ) {
        let key = |s: &'static str| (s.as_ptr(), s.len());
        if self.previous.map(key) != scope.map(key) {
            self.previous = scope;
            let (id, label) = decode(scope);
            self.index = usize::from(id);
            let current = &mut self.rows[self.index];
            if current.label != label && phases64() {
                current.programs = label.filter(|name| opt64::focus(&token(name))).map(|_| Box::default());
            }
            current.label = label;
        }
        let row = &mut self.rows[self.index];
        row.count += 1;
        row.ticks += ticks;
        row.work.record(program, ticks);
        if let Some(programs) = &mut row.programs {
            programs.add(program, ticks, calls);
        }
        if let Some(joint) = &mut self.joint {
            joint.add(self.index as u8, program, ticks, calls);
        }
    }

    pub(super) fn emit(self, window: u8, queue: usize, scale: f64) {
        let ms = |ticks: u64| ticks as f64 * scale;
        if let Some(joint) = self.joint {
            joint.emit(window, queue, scale, &self.rows);
        }
        for (id, mut row) in self.rows.into_iter().enumerate() {
            if row.count == 0 {
                continue;
            }
            let known = u8::from(row.label.is_some());
            let name = match row.label {
                Some(label) => token(label),
                None if id == 0 => "unattributed".to_owned(),
                None => "unnamed".to_owned(),
            };
            if let Some(programs) = row.programs.take() {
                programs.emit(window, queue, id, &name, scale, &row);
            }
            let w = row.work;
            tracing::info!(
                "Opt40 phase window={window} queue={queue} id={id} name={name} known={known} stretches={} total_ms={:.6} \
                 graphics_ms={:.6} compute_ms={:.6} upscale_ms={:.6} rt_build_ms={:.6} texture_ms={:.6} \
                 layer_ms={:.6} other_ms={:.6}",
                row.count,
                ms(row.ticks),
                ms(w.draws),
                ms(w.dispatches),
                ms(w.upscale),
                ms(w.rt_build),
                ms(w.texture),
                ms(w.other_layer),
                ms(w.other),
            );
        }
    }

    #[cfg(test)]
    pub(in crate::cardzones) fn sample(&self, id: u8) -> (u64, u64) {
        let row = &self.rows[usize::from(id)];
        (row.count, row.ticks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt31_unnamed_ids_and_unattributed_time_are_separate() {
        let mut bins = Bins::default();
        bins.add(None, "setup", 5);
        bins.add(Some("phase 19: indirect lighting"), "compute 0123", 17);
        bins.add(Some("phase 19: indirect lighting"), "draws: pixel 4567", 23);
        bins.add(Some("phase 255"), "layer: FSR upscaling", 29);
        bins.add(Some("phase 257: outside range"), "setup", 31);
        bins.add(Some("phase 19: indirect lighting"), "compute 0123", 1);
        bins.add(None, "setup", 3);
        assert_eq!(bins.sample(0), (3, 39));
        assert_eq!(bins.sample(19), (3, 41));
        assert_eq!(bins.sample(255), (1, 29));
        assert_eq!(bins.rows[19].work.draws, 23);
        assert_eq!(bins.rows[19].work.dispatches, 18);
        assert_eq!(bins.rows[255].work.upscale, 29);
        assert_eq!(token("G-buffer, depth prepass"), "g_buffer_depth_prepass");
    }

    #[test]
    fn opt31_nested_phase_is_thread_local_and_restored() {
        use super::super::title_records;
        let initial = title_records(Some("phase 10: scene"));
        assert_eq!(phase_id(), 10);
        let outer = title_records(Some("phase 22: cascade shadows"));
        assert_eq!(phase_id(), 22);
        assert_eq!(std::thread::spawn(phase_id).join().unwrap(), 0);
        title_records(outer);
        assert_eq!(phase_id(), 10);
        title_records(initial);
    }
}
