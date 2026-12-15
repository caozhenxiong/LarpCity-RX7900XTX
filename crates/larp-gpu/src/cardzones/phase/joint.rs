//! Opt54. Split the same landed timestamps by phase, pipeline and last
//! shader. No waits, address logging, or inference of indirect group counts.
use std::collections::HashMap;

mod opt69;

const LIMIT: usize = 4096;
const TOP: usize = 96;
const MIXED: [u32; 3] = [u32::MAX; 3];

pub(in crate::cardzones) fn stage_key(name: &str) -> Option<(&'static str, &str)> {
    let (kind, label) = if let Some(stages) = name.strip_prefix(super::super::DRAWS) {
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

pub(crate) enum Call {
    Bind71(crate::cardzones::opt71::Binding),
    Draw,
    Dispatch([u32; 3]),
    Mesh([u32; 3]),
    Indirect,
}

#[derive(Default)]
pub(in crate::cardzones) struct Calls {
    pub(in crate::cardzones) probe71: Option<Box<crate::cardzones::opt71::Detail>>,
    pso: usize,
    draws: u32,
    dispatches: u32,
    mesh: u32,
    indirect: u32,
    shape: [u32; 3],
    groups: u64,
}

impl Calls {
    pub(in crate::cardzones) fn note(&mut self, pso: usize, call: Call) {
        let dims = match call {
            Call::Bind71(binding) => {
                // A setup marker that never issued work must retain pso=0.
                self.probe71.get_or_insert_with(Box::default).bind(binding);
                return;
            }
            Call::Draw => {
                self.pso = pso;
                self.draws += 1;
                return;
            }
            Call::Indirect => {
                self.pso = pso;
                self.indirect += 1;
                return;
            }
            Call::Dispatch(shape) => {
                self.pso = pso;
                self.dispatches += 1;
                if let Some(probe) = &mut self.probe71 {
                    probe.dispatch(shape);
                }
                shape
            }
            Call::Mesh(shape) => {
                self.pso = pso;
                self.mesh += 1;
                shape
            }
        };
        let n = dims
            .into_iter()
            .map(u64::from)
            .fold(1u64, u64::saturating_mul);
        self.groups = self.groups.saturating_add(n);
        self.shape = if self.dispatches + self.mesh == 1 || self.shape == dims {
            dims
        } else {
            MIXED
        };
    }
}

#[derive(Default)]
pub(super) struct Time {
    probe71: Option<Box<crate::cardzones::opt71::Detail>>,
    pub(super) ticks: u64,
    pub(super) stretches: u64,
    pub(super) draws: u64,
    pub(super) dispatches: u64,
    pub(super) mesh: u64,
    pub(super) indirect: u64,
    pub(super) groups: u64,
    shape: Option<[u32; 3]>,
}

impl Time {
    pub(super) fn add(&mut self, ticks: u64, c: &Calls) {
        if let Some(probe) = &c.probe71 {
            self.probe71.get_or_insert_with(Box::default).merge(probe);
        }
        self.ticks += ticks;
        self.stretches += 1;
        self.draws += u64::from(c.draws);
        self.dispatches += u64::from(c.dispatches);
        self.mesh += u64::from(c.mesh);
        self.indirect += u64::from(c.indirect);
        self.groups = self.groups.saturating_add(c.groups);
        if c.dispatches > 0 || c.mesh > 0 {
            let shape = self.shape.get_or_insert(c.shape);
            if *shape != c.shape {
                *shape = MIXED;
            }
        }
    }

    fn shape_label(&self) -> String {
        match self.shape {
            None => "unknown".to_owned(),
            Some(MIXED) => "mixed".to_owned(),
            Some([x, y, z]) => format!("{x}x{y}x{z}"),
        }
    }

    fn fields(&self, scale: f64) -> String {
        let shape = self.shape_label();
        format!(
            "stretches={} ms_per_frame={:.8} draws={} dispatches={} mesh={} indirect={} groups={} shape={shape}",
            self.stretches,
            self.ticks as f64 * scale,
            self.draws,
            self.dispatches,
            self.mesh,
            self.indirect,
            self.groups
        )
    }
}

#[derive(Hash, PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
struct Key {
    phase: u8,
    stage: &'static str,
    hash: u64,
    pso: usize,
}

pub(super) struct Joint {
    rows: HashMap<Key, Time>,
    fixed: HashMap<u64, Time>,
    overflow: Time,
    unparsed: u64,
    coverage: Option<opt69::Coverage>,
}

impl Default for Joint {
    fn default() -> Self {
        let fixed = crate::shader_replace::tracked_hashes()
            .filter_map(|(key, _)| Some((u64::from_str_radix(key, 16).ok()?, Time::default())))
            .collect();
        Self {
            rows: HashMap::new(),
            fixed,
            overflow: Time::default(),
            unparsed: 0,
            coverage: crate::opt56::gpu69().then(opt69::Coverage::default),
        }
    }
}

pub(super) fn parse(program: &str) -> Option<(&'static str, u64)> {
    let (kind, raw) = stage_key(program)?;
    let (stage, key) = raw.split_once(' ')?;
    let stage = match (kind, stage) {
        ("compute", "compute") => "compute",
        ("graphics", "pixel") => "pixel",
        ("graphics", "vertex") => "vertex",
        ("graphics", "mesh") => "mesh",
        _ => return None,
    };
    (key.len() == 16).then(|| u64::from_str_radix(key, 16).ok().map(|id| (stage, id)))?
}

impl Joint {
    pub(super) fn add(&mut self, phase: u8, program: &str, ticks: u64, calls: &Calls) {
        let Some((stage, hash)) = parse(program) else {
            let shader = program.starts_with(super::super::DRAWS)
                || program.starts_with("compute ")
                || program.contains(" [compute ")
                || matches!(program, "draws" | "dispatches");
            if shader {
                self.unparsed += 1;
            }
            if let Some(coverage) = &mut self.coverage {
                coverage.unresolved(phase, shader, ticks);
            }
            return;
        };
        // The fixed set is collected independently of all ranking and capacity limits.
        if stage == "compute"
            && let Some(row) = self.fixed.get_mut(&hash)
        {
            row.add(ticks, calls);
        }
        let key = Key {
            phase,
            stage,
            hash,
            pso: calls.pso,
        };
        if self.rows.len() >= LIMIT && !self.rows.contains_key(&key) {
            self.overflow.add(ticks, calls);
            if let Some(coverage) = &mut self.coverage {
                coverage.overflow(phase, ticks);
            }
        } else {
            self.rows.entry(key).or_default().add(ticks, calls);
        }
    }

    pub(super) fn emit(self, window: u8, queue: usize, scale: f64, bins: &[super::Row]) {
        for (hash, generation) in crate::shader_replace::tracked_hashes() {
            let Some(row) = u64::from_str_radix(hash, 16)
                .ok()
                .and_then(|h| self.fixed.get(&h))
            else {
                continue;
            };
            tracing::info!(
                "Opt55 fixed window={window} queue={queue} generation={generation} shader={hash} unparsed={} {}",
                self.unparsed,
                row.fields(scale)
            );
        }
        let mut rows: Vec<_> = self.rows.into_iter().collect();
        rows.sort_unstable_by_key(|(key, row)| (std::cmp::Reverse(row.ticks), *key));
        let mut phases = [0usize; 256];
        let mut psos = HashMap::new();
        let mut tail = 0;
        let mut emitted = 0;
        // Include the leaders in each phase even if they miss the global cutoff.
        for (i, (key, row)) in rows.iter().enumerate() {
            let per_phase = &mut phases[usize::from(key.phase)];
            *per_phase += 1;
            if i >= TOP && *per_phase > 2 {
                tail += row.ticks;
                continue;
            }
            // Window-local ordinal only. COM addresses can be reused across windows.
            let next = psos.len() + 1;
            let pso = if key.pso == 0 {
                0
            } else {
                *psos.entry(key.pso).or_insert(next)
            };
            emitted += 1;
            tracing::info!(
                "Opt55 joint window={window} queue={queue} id={} pso={pso} stage={} shader={:016x} {}",
                key.phase,
                key.stage,
                key.hash,
                row.fields(scale)
            );
        }
        tracing::info!(
            "Opt55 coverage window={window} queue={queue} keys={} emitted={emitted} tail_ms={:.8} overflow={} overflow_ms={:.8} unparsed={}",
            rows.len(),
            tail as f64 * scale,
            self.overflow.stretches,
            self.overflow.ticks as f64 * scale,
            self.unparsed
        );
        if let Some(coverage) = self.coverage {
            coverage.emit(window, queue, scale, bins, &rows, psos);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt54_counts_calls_not_just_stretches_and_keeps_stages_distinct() {
        let mut data = Joint::default();
        let mut calls = Calls::default();
        calls.note(1, Call::Dispatch([4, 5, 2]));
        calls.note(1, Call::Dispatch([3, 2, 1]));
        calls.note(1, Call::Indirect);
        let (name, _) = crate::shader_replace::tracked_hashes().next().unwrap();
        data.add(67, &format!("lighting [compute {name}]"), 3, &calls);
        data.add(
            71,
            &format!("draws: mesh 1234 + pixel {name}"),
            11,
            &Calls::default(),
        );
        assert_eq!(data.rows.len(), 2);
        let row = &data.fixed[&u64::from_str_radix(name, 16).unwrap()];
        assert_eq!(
            (row.ticks, row.dispatches, row.groups, row.indirect),
            (3, 2, 46, 1)
        );
        assert_eq!(row.shape, Some(MIXED));
    }

    #[test]
    fn opt54_fixed_keys_survive_rank_overflow() {
        let mut data = Joint::default();
        for i in 0..LIMIT {
            data.add(1, &format!("compute {i:016x}"), 140, &Calls::default());
        }
        for (name, _) in crate::shader_replace::tracked_hashes() {
            data.add(0, &format!("compute {name}"), 1, &Calls::default());
        }
        assert_eq!(data.rows.len(), LIMIT);
        assert_eq!(data.overflow.stretches, data.fixed.len() as u64);
        assert!(data.fixed.values().all(|row| row.ticks == 1));
    }
}
