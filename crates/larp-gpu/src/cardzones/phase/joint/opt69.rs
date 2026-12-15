//! Opt69 consumes the *same* landed marks and 4096-key map as Opt55.
//! No new query pages or recording-thread lookups. A mark includes setup
//! work and may cover many calls; its ticks are not shader-exclusive time.
use super::super::{Row, token};
use super::{Key, Time};
use std::collections::HashMap;
use std::fmt::Write;

#[derive(Default)]
struct Missing {
    count: u64,
    ticks: u64,
}

impl Missing {
    fn add(&mut self, ticks: u64) {
        self.count += 1;
        self.ticks += ticks;
    }
}

#[derive(Default)]
struct Remainder {
    unparsed: Missing,
    overflow: Missing,
    unattributed: Missing,
}

pub(super) struct Coverage(Vec<Remainder>);

impl Default for Coverage {
    fn default() -> Self {
        Self((0..256).map(|_| Remainder::default()).collect())
    }
}

fn focus(id: usize, name: &str) -> bool {
    (id == 36 && crate::opt56::probe71())
        || id == 67
        || matches!(
            name,
            "lighting" | "scene_water" | "water_surface" | "scene_post_effects"
        )
        || name.starts_with("g_buffer_")
        || name.contains("shadow")
}

impl Coverage {
    pub(super) fn unresolved(&mut self, phase: u8, shader: bool, ticks: u64) {
        let tail = &mut self.0[usize::from(phase)];
        if shader {
            tail.unparsed.add(ticks);
        } else {
            // Includes FSR, layer work and setup. Never charge it to a shader.
            tail.unattributed.add(ticks);
        }
    }

    pub(super) fn overflow(&mut self, phase: u8, ticks: u64) {
        self.0[usize::from(phase)].overflow.add(ticks);
    }

    pub(super) fn emit(
        self,
        window: u8,
        queue: usize,
        scale: f64,
        phases: &[Row],
        sorted: &[(Key, Time)],
        mut psos: HashMap<usize, usize>,
    ) {
        let ms = |t: u64| t as f64 * scale;
        let mut rows = vec![Vec::new(); phases.len()];
        for entry in sorted {
            rows[usize::from(entry.0.phase)].push(entry);
        }
        for (phase, row) in phases.iter().enumerate() {
            if row.count == 0 {
                continue;
            }
            let name = row.label.map(token).unwrap_or_else(|| "unnamed".to_owned());
            if !focus(phase, &name) {
                continue;
            }
            let Remainder {
                unparsed,
                overflow,
                unattributed,
            } = &self.0[phase];
            let entries = &rows[phase];
            let listed: u64 = entries.iter().map(|(_, time)| time.ticks).sum();
            debug_assert_eq!(
                listed + unparsed.ticks + overflow.ticks + unattributed.ticks,
                row.ticks
            );
            // Bounded multiline events avoid a separate stderr write for
            // every key. Preserve an independently parseable line per PSO.
            let head = format!("window={window} queue={queue} phase={phase} name={name}");
            for chunk in entries.chunks(32) {
                let block = program_lines(chunk, &head, scale, &mut psos);
                tracing::info!("{block}");
            }
            tracing::info!(
                "Opt69 phase {head} total_ms={:.8} compute_ms={:.8} graphics_ms={:.8} \
                 listed_ms={:.8} unparsed_ms={:.8} overflow_ms={:.8} unattributed_ms={:.8} \
                 total_ticks={} listed_ticks={listed} unparsed_ticks={} overflow_ticks={} \
                 unattributed_ticks={} keys={} unparsed={} overflow={} unattributed={}",
                ms(row.ticks),
                ms(row.work.dispatches),
                ms(row.work.draws),
                ms(listed),
                ms(unparsed.ticks),
                ms(overflow.ticks),
                ms(unattributed.ticks),
                row.ticks,
                unparsed.ticks,
                overflow.ticks,
                unattributed.ticks,
                entries.len(),
                unparsed.count,
                overflow.count,
                unattributed.count,
            );
        }
    }
}

fn program_lines(
    entries: &[&(Key, Time)],
    head: &str,
    scale: f64,
    psos: &mut HashMap<usize, usize>,
) -> String {
    let mut lines = String::with_capacity(entries.len() * 220);
    for (key, time) in entries {
        // Continue the Opt55 window-local ordinals, including zero for no
        // issued host call. Do not expose or compare addresses across windows.
        let next = psos.len() + 1;
        let pso = if key.pso == 0 {
            0
        } else {
            *psos.entry(key.pso).or_insert(next)
        };
        if !lines.is_empty() {
            lines.push_str("\n  ");
        }
        let _ = write!(
            lines,
            "Opt69 program {head} pso={pso} stage={} shader={:016x} ticks={} ms_frame={:.8} \
             draws={} direct={} direct_groups={} indirect={} stretches={} direct_shape={}",
            key.stage,
            key.hash,
            time.ticks,
            time.ticks as f64 * scale,
            time.draws,
            time.dispatches + time.mesh,
            time.groups,
            time.indirect,
            time.stretches,
            time.shape_label(),
        );
        if key.phase == 36
            && let Some(probe) = &time.probe71
        {
            let _ = write!(
                lines,
                "\n  Opt71 dispatch {head} pso={pso} shader={:016x} direct={} groups={} {probe}",
                key.hash, time.dispatches, time.groups,
            );
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::super::{Call, Calls, Joint, LIMIT};
    use super::*;

    #[test]
    fn opt69_selected_phases_include_nameless_67_but_not_ambient_work() {
        for (id, name) in [
            (1, "lighting"),
            (11, "scene_water"),
            (15, "scene_post_effects"),
            (23, "cascade_shadows_0"),
            (67, "unnamed"),
            (74, "g_buffer_decals"),
            (76, "g_buffer_trees"),
        ] {
            assert!(focus(id, name));
        }
        assert!(!focus(0, "unattributed"));
        assert!(!focus(13, "unnamed"));
    }

    #[test]
    fn opt69_keeps_the_long_tail_and_closes_each_phase_in_ticks() {
        let mut j = Joint {
            coverage: Some(Coverage::default()),
            ..Joint::default()
        };
        let none = Calls::default();
        for i in 0..LIMIT {
            j.add(1, &format!("compute {i:016x}"), 1, &none);
        }
        j.add(1, "compute 0000000000000000", 7, &none);
        j.add(1, "compute ffffffffffffffff", 11, &none);
        j.add(1, "draws: pixel bad", 13, &none);
        j.add(1, "setup", 17, &none);
        j.add(15, "layer: FSR upscaling", 19, &none);
        let tables = j.coverage.unwrap().0;
        let t = &tables[1];
        assert_eq!(j.rows.len(), LIMIT);
        assert_eq!(
            j.rows.values().map(|t| t.ticks).sum::<u64>(),
            LIMIT as u64 + 7
        );
        assert_eq!(
            (t.overflow.ticks, t.unparsed.ticks, t.unattributed.ticks),
            (11, 13, 17)
        );
        assert_eq!(tables[15].unattributed.ticks, 19);
        assert_eq!(tables[15].overflow.count + tables[15].unparsed.count, 0);
    }

    #[test]
    fn opt71_phase36_joins_landed_pso_without_exposing_address_or_counting_untaken_calls() {
        let mut j = Joint::default();
        let mut c = Calls::default();
        let bind = crate::cardzones::opt71::Binding { planned: true, ..Default::default() };
        c.note(91083, Call::Bind71(bind));
        assert_eq!(c.pso, 0);
        c.note(91083, Call::Dispatch([3, 2, 1]));
        c.note(91083, Call::Dispatch([2, 0, 1]));
        c.note(91083, Call::Indirect);
        for _ in 0..2 {
            j.add(36, "compute f8425d3c03df62a0", 8, &c);
        }
        let rows = j.rows.into_iter().collect::<Vec<_>>();
        let block = program_lines(
            &rows.iter().collect::<Vec<_>>(),
            "window=3 queue=0 phase=36 name=unnamed",
            1.0,
            &mut HashMap::new(),
        );
        assert_eq!(block.lines().count(), 2);
        assert!(block.contains("direct=4 direct_groups=12 indirect=2"));
        assert!(block.contains("Opt71 dispatch window=3 queue=0 phase=36 name=unnamed pso=1"));
        assert!(block.contains("direct=4 groups=12 zero=2 g1=0 g2_8=2"));
        assert!(block.contains("planned73=2"));
        assert!(!block.contains("91083"));
    }

    #[test]
    fn opt69_split_by_pso_and_preserve_zero_and_prior_ordinals() {
        let mut j = Joint::default();
        let program = "compute 0000000000000001";
        j.add(11, program, 17, &Calls::default());
        for (pso, call) in [(40001, Call::Indirect), (40002, Call::Dispatch([3, 1, 2]))] {
            let mut calls = Calls::default();
            calls.note(pso, call);
            j.add(11, program, 3, &calls);
        }
        let rows = j.rows.into_iter().collect::<Vec<_>>();
        let mut psos = HashMap::from([(40002, 1)]);
        let block = program_lines(
            &rows.iter().collect::<Vec<_>>(),
            "phase=11",
            0.25,
            &mut psos,
        );
        assert_eq!(block.lines().count(), 3);
        assert!(block.contains("direct_shape=3x1x2"));
        assert_eq!(block.matches("direct_shape=unknown").count(), 2);
        assert!(
            block
                .lines()
                .all(|l| l.trim_start().starts_with("Opt69 program phase=11 "))
        );
        assert!(
            block
                .lines()
                .any(|l| l.contains(" pso=0 ") && l.contains(" ticks=17 "))
        );
        assert!(
            block
                .lines()
                .any(|l| l.contains(" pso=1 ") && l.contains("direct_groups=6 indirect=0"))
        );
        assert!(
            block
                .lines()
                .any(|l| l.contains(" pso=2 ") && l.contains("direct_groups=0 indirect=1"))
        );
        assert!(!block.contains("40001") && !block.contains("40002"));
    }
}
