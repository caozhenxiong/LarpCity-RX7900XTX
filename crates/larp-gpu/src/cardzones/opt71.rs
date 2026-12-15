//! Phase 36. Preserve the exact joins of the landed Opt69 sample. No additional
//! timestamp, address logging, per-frame table or cross-window state.
use crate::host::HostList;

#[derive(Default, Clone, Copy)]
pub(crate) struct Binding {
    pub pso: bool,
    pub heaps: bool,
    pub root: bool,
    pub table: bool,
    pub constants: bool,
    pub planned: bool,
}

// Allocated only on a sampled mark of one of the three compact programs.
#[derive(Default)]
pub(super) struct Detail {
    shapes: [u64; 6],
    binds: u64,
    changes: [u64; 6],
    barriers: [u64; 3],
}

impl Detail {
    pub(super) fn dispatch(&mut self, dims: [u32; 3]) {
        let groups = dims
            .into_iter()
            .fold(1u64, |n, v| n.saturating_mul(u64::from(v)));
        self.shapes[match groups {
            0 => 0,
            1 => 1,
            2..=8 => 2,
            9..=32 => 3,
            33..=128 => 4,
            _ => 5,
        }] += 1;
    }

    pub(super) fn bind(&mut self, b: Binding) {
        self.binds += 1;
        let flags = [b.pso, b.heaps, b.root, b.table, b.constants, b.planned];
        for (n, flag) in self.changes.iter_mut().zip(flags) {
            *n += u64::from(flag);
        }
    }

    pub(super) fn merge(&mut self, other: &Self) {
        self.binds += other.binds;
        for (dst, src) in self
            .shapes
            .iter_mut()
            .zip(other.shapes)
            .chain(self.changes.iter_mut().zip(other.changes))
            .chain(self.barriers.iter_mut().zip(other.barriers))
        {
            *dst += src;
        }
    }
}

impl std::fmt::Display for Detail {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [zero, one, small, mid, large, rest] = self.shapes;
        let [pso, heaps, root, table, constants, planned] = self.changes;
        let [barriers, uav, sync] = self.barriers;
        let binds = self.binds;
        write!(
            out,
            "zero={zero} g1={one} g2_8={small} g9_32={mid} g33_128={large} g129_plus={rest} \
             binds={binds} pso_sets={pso} heap_sets={heaps} root_sets={root} \
             table_sets={table} table_same={} constant_sets={constants} constant_same={} \
             planned73={planned} barriers={barriers} uav={uav} sync={sync}",
            binds - table,
            binds - constants
        )
    }
}

#[inline]
pub(crate) fn active() -> bool {
    super::sample::active() && super::phase_id() == 36 && crate::opt56::probe71()
}

/// Count only title barrier entries actually recorded in the observed
/// interval, after normal compaction. The interval can include work for a
/// later consumer. These are not barrier costs or producer dependency edges.
#[inline]
pub(crate) fn barriers(list: &HostList, entries: usize, sync: bool, uav: impl FnOnce() -> usize) {
    if !active() {
        return;
    }
    let mut marks = list.zones.marks();
    if !marks.on || marks.cut {
        return;
    }
    let Some(last) = marks.marks.last_mut() else {
        return;
    };
    if last.scope != super::SCOPE.get() {
        return;
    }
    if let Some(probe) = &mut last.calls.probe71 {
        probe.barriers[0] += entries as u64;
        probe.barriers[1] += uav() as u64;
        probe.barriers[2] += u64::from(sync);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt71_histogram_boundaries_and_repeated_execution() {
        let mut mark = Detail::default();
        for n in [0, 1, 2, 8, 9, 32, 33, 128, 129] {
            mark.dispatch([n, 1, 1]);
        }
        mark.dispatch([1, 4, 2]);
        mark.dispatch([u32::MAX; 3]);
        mark.bind(Binding {
            table: true,
            planned: true,
            ..Default::default()
        });
        mark.barriers = [4, 2, 1];
        let mut landed = Detail::default();
        landed.merge(&mark);
        landed.merge(&mark);
        assert_eq!(landed.shapes, [2, 2, 6, 4, 4, 4]);
        let log = landed.to_string();
        assert!(log.contains("table_sets=2 table_same=0 constant_sets=0 constant_same=2"));
        assert!(log.contains("planned73=2 barriers=8 uav=4 sync=2"));
    }
}
