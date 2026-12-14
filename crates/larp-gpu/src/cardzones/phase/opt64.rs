//! Opt64: retain per-program attribution in selected phases separately
//! from global PSO ranking. Fold PSO variants of a program only within
//! one phase/queue. All stretches reuse the original landed timestamps.
use super::joint::{Calls, Time, parse};
use std::collections::HashMap;

const MAX_PROGRAMS: usize = 256;
const TOP: usize = 12;

pub(super) fn focus(label: &str) -> bool {
    label == "lighting" || label.contains("shadow") || label.contains("decal")
}

#[derive(Default)]
pub(super) struct Programs {
    rows: HashMap<(&'static str, u64), Time>,
    overflow: u64,
}

impl Programs {
    pub(super) fn add(&mut self, program: &str, ticks: u64, calls: &Calls) {
        let Some(key) = parse(program) else { return };
        if self.rows.len() == MAX_PROGRAMS && !self.rows.contains_key(&key) {
            self.overflow += 1;
        } else {
            self.rows.entry(key).or_default().add(ticks, calls);
        }
    }

    pub(super) fn emit(
        self,
        window: u8,
        queue: usize,
        phase: usize,
        name: &str,
        scale: f64,
        row: &super::Row,
    ) {
        let ms = |ticks: u64| ticks as f64 * scale;
        let mut programs: Vec<_> = self.rows.into_iter().collect();
        programs.sort_unstable_by_key(|(key, sum)| (std::cmp::Reverse(sum.ticks), *key));
        let mut listed = 0;
        for ((stage, shader), sum) in programs.iter().take(TOP) {
            listed += sum.ticks;
            // Indirect commands are counts only. Only Opt58 snapshots
            // provide real XYZ and dedicated GPU intervals for those.
            tracing::info!(
                "Opt64 program window={window} queue={queue} phase={phase} name={name} stage={stage} shader={shader:016x} \
                 ms_frame={:.8} draws={} direct={} direct_groups={} indirect={} stretches={}",
                ms(sum.ticks),
                sum.draws,
                sum.dispatches + sum.mesh,
                sum.groups,
                sum.indirect,
                sum.stretches
            );
        }
        // The tail includes layer work and unparsed stretches: the whole
        // phase is the denominator, not only parsed/retained programs.
        tracing::info!(
            "Opt64 phase window={window} queue={queue} phase={phase} name={name} total_ms={:.8} compute_ms={:.8} \
             graphics_ms={:.8} listed_ms={:.8} other_ms={:.8} keys={} overflow={}",
            ms(row.ticks),
            ms(row.work.dispatches),
            ms(row.work.draws),
            ms(listed),
            ms(row.ticks.saturating_sub(listed)),
            programs.len(),
            self.overflow
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::Call;
    use super::*;

    #[test]
    fn opt64_focus_covers_full_lighting_decals_and_shadow_cascades() {
        for phase in [
            "lighting",
            "g_buffer_decals",
            "paraboloid_shadows",
            "cascade_shadows_3",
        ] {
            assert!(focus(phase));
        }
        assert!(!focus("unattributed"));
    }

    #[test]
    fn opt64_programs_fold_psos_but_not_stages_or_indirect_argument_counts() {
        let mut data = Programs::default();
        let mut indirect = Calls::default();
        indirect.note(1, Call::Indirect);
        let mut direct = Calls::default();
        direct.note(2, Call::Dispatch([12, 5, 2]));
        data.add("compute 0123456789abcdef", 4, &indirect);
        data.add("label [compute 0123456789abcdef]", 6, &direct);
        data.add("draws: pixel 0123456789abcdef", 7, &Calls::default());
        assert_eq!(data.rows.len(), 2);
        let sum = &data.rows[&("compute", 0x0123456789abcdef)];
        assert_eq!((sum.ticks, sum.indirect, sum.groups), (10, 1, 120));
        for i in 0..MAX_PROGRAMS {
            data.add(&format!("compute {i:016x}"), 1, &direct);
        }
        data.add("compute 0123456789abcdef", 5, &indirect);
        assert_eq!(data.rows.len(), MAX_PROGRAMS);
        assert_eq!(data.overflow, 2);
        assert_eq!(data.rows[&("compute", 0x0123456789abcdef)].ticks, 15);
    }
}
