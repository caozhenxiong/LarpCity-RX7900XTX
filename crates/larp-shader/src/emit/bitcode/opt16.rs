//! Shorten lifetimes of single-use integer values within effect-free regions.

use super::{Bin, MdDef, Module, Op, Term, TypeDef, V, for_each_operand, pred};

#[derive(Clone, Copy)]
enum Use {
    None,
    At(usize, usize),
    Pinned,
}

impl Module {
    fn opt16_can_sink(&self, op: &Op) -> bool {
        let (a, b, shift) = match *op {
            Op::Cmp(p, a, b) if (pred::EQ..=pred::SLE).contains(&p) => (a, b, false),
            Op::Bin(Bin::And | Bin::Or | Bin::Xor, a, b) => (a, b, false),
            Op::Bin(Bin::Shl | Bin::LShr | Bin::AShr, a, b) => (a, b, true),
            _ => return false,
        };
        let ty = self.type_of(a);
        let TypeDef::Int(width) = self.types[ty.0 as usize] else {
            return false;
        };
        ty == self.type_of(b)
            && (!shift
                || self
                    .int_value(b)
                    .is_some_and(|n| (0..i64::from(width)).contains(&n)))
    }

    /// Move definitions without changing SSA IDs. Every register operand must
    /// already be live through the new position independently of this use.
    pub(crate) fn opt16_pressure(&mut self) -> usize {
        let mut uses = vec![Use::None; self.insts.len()];
        let mut note = |value, site| {
            if let V::Inst(i) = value {
                let slot = &mut uses[i as usize];
                *slot = if matches!(slot, Use::None) {
                    site
                } else {
                    Use::Pinned
                };
            }
        };
        for (b, block) in self.blocks.iter().enumerate() {
            for &i in &block.phis {
                for_each_operand(&self.insts[i as usize].op, |v| note(v, Use::Pinned));
            }
            for (pos, &i) in block.body.iter().enumerate() {
                for_each_operand(&self.insts[i as usize].op, |v| note(v, Use::At(b, pos)));
            }
            if let Some(Term::CondBr(v, _, _)) = block.term {
                note(v, Use::At(b, block.body.len()));
            }
        }
        for md in &self.mds {
            if let MdDef::Value(_, v) = *md {
                note(v, Use::Pinned);
            }
        }

        let mut anchors = vec![0; self.insts.len()];
        let mut last = vec![(usize::MAX, 0); self.insts.len()];
        let mut moved = 0;
        for b in 0..self.blocks.len() {
            let body = &self.blocks[b].body;
            let end = body.len();
            let mut boundary = end;
            let mut changed = false;
            if let Some(Term::CondBr(V::Inst(i), _, _)) = self.blocks[b].term {
                last[i as usize] = (b, end);
            }
            for (pos, &i) in body.iter().enumerate().rev() {
                let op = &self.insts[i as usize].op;
                let mut anchor = pos;
                if let Use::At(block, user) = uses[i as usize]
                    && block == b
                    && user > pos
                    && self.opt16_can_sink(op)
                {
                    let target = body.get(user).map_or(end, |&j| anchors[j as usize]);
                    if target > pos + 1 && target <= boundary {
                        let mut live = true;
                        for_each_operand(op, |v| {
                            if let V::Inst(src) = v {
                                let (block, last_use) = last[src as usize];
                                live &= block == b && last_use >= target;
                            }
                        });
                        if live {
                            anchor = target;
                            moved += 1;
                            changed = true;
                        }
                    }
                }
                anchors[i as usize] = anchor;
                for_each_operand(op, |v| {
                    if let V::Inst(src) = v {
                        let site = &mut last[src as usize];
                        if site.0 != b || site.1 < anchor {
                            *site = (b, anchor);
                        }
                    }
                });
                if matches!(
                    op,
                    Op::Call(..)
                        | Op::Phi(..)
                        | Op::Gep(..)
                        | Op::Load(..)
                        | Op::Store(..)
                        | Op::AtomicRmw(..)
                        | Op::CmpXchg(..)
                ) {
                    boundary = pos;
                }
            }
            if changed {
                // Stable at equal anchors: a sunk input precedes its user.
                self.blocks[b].body.sort_by_key(|&i| anchors[i as usize]);
            }
        }
        moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::bitcode::Attr;

    fn id(value: V) -> u32 {
        let V::Inst(i) = value else {
            panic!("expected an SSA instruction")
        };
        i
    }

    fn local_live_peak(m: &Module, b: usize) -> usize {
        let body = &m.blocks[b].body;
        let mut ends = vec![0; m.insts.len()];
        for (pos, &i) in body.iter().enumerate() {
            for_each_operand(&m.insts[i as usize].op, |v| {
                if let V::Inst(i) = v {
                    ends[i as usize] = pos;
                }
            });
        }
        (0..body.len())
            .map(|pos| {
                body[..=pos]
                    .iter()
                    .filter(|&&i| ends[i as usize] > pos)
                    .count()
            })
            .max()
            .unwrap_or(0)
    }

    #[test]
    fn early_compare_no_longer_contributes_to_peak_pressure() {
        let mut m = Module::default();
        let b = m.new_block();
        let a = m.i32(1);
        let two = m.i32(2);
        let x = m.bin(b, Bin::Add, a, two);
        let cond = m.cmp(b, pred::NE, x, a);
        let s = m.bin(b, Bin::Sub, a, two);
        let t = m.bin(b, Bin::Mul, a, two);
        let sum = m.bin(b, Bin::Add, s, t);
        let output = m.select(b, cond, x, sum);
        assert_eq!(local_live_peak(&m, b), 4);
        assert_eq!(m.opt16_pressure(), 1);
        assert_eq!(m.blocks[b].body, [x, s, t, sum, cond, output].map(id));
        assert_eq!(local_live_peak(&m, b), 3);
    }

    #[test]
    fn sinks_single_use_integer_values_without_extending_their_operands() {
        let mut m = Module::default();
        let b = m.new_block();
        let a = m.i32(1);
        let two = m.i32(2);
        let x = m.bin(b, Bin::Add, a, two);
        let mask = m.bin(b, Bin::And, x, two);
        let cond = m.cmp(b, pred::NE, mask, a);
        let f = m.f32(0x3f80_0000);
        let f1 = m.bin(b, Bin::Add, f, f);
        let f2 = m.bin(b, Bin::Mul, f1, f);
        let sink = m.select(b, cond, x, two);

        assert_eq!(
            m.opt16_pressure(),
            0,
            "sinking the compare keeps its mask live longer"
        );
        assert_eq!(m.blocks[b].body, [x, mask, cond, f1, f2, sink].map(id));

        let after = m.bin(b, Bin::Add, mask, x);
        assert_eq!(
            m.opt16_pressure(),
            1,
            "the mask now outlives the compare's target"
        );
        assert_eq!(
            m.blocks[b].body,
            [x, mask, f1, f2, cond, sink, after].map(id)
        );
    }

    #[test]
    fn sinks_near_use_and_respects_calls_floating_point_and_other_blocks() {
        let mut m = Module::default();
        let b = m.new_block();
        let next = m.new_block();
        let one = m.i32(1);
        let two = m.i32(2);
        let x = m.bin(b, Bin::Add, one, two);
        let earlier = m.cmp(b, pred::EQ, x, one);
        let ty = m.type_of(one);
        let signature = m.func_ty(ty, vec![ty]);
        let effect = m.function(
            "dx.op.waveReadLaneFirst.i32",
            signature,
            Some(Attr::ReadNone),
            false,
        );
        let call = m.call(b, effect, vec![x]);
        let late = m.cmp(b, pred::NE, x, two);
        let f = m.f32(0x3f80_0000);
        let fp = m.cmp(b, pred::OGE, f, f);
        let cross = m.bin(b, Bin::LShr, x, one);
        let keep = m.select(b, earlier, x, two);
        let sink = m.select(b, late, x, two);
        let _ = m.bin(next, Bin::Add, cross, x);
        let _ = m.select(next, fp, one, two);

        assert_eq!(m.opt16_pressure(), 1);
        assert_eq!(
            m.blocks[b].body,
            [x, earlier, call, fp, cross, keep, late, sink].map(id)
        );
        assert_eq!(m.opt16_pressure(), 0);
    }

    #[test]
    fn leaves_invalid_shift_ranges_phi_edges_and_memory_boundaries_alone() {
        let mut m = Module::default();
        let b = m.new_block();
        let next = m.new_block();
        let one = m.i32(1);
        let two = m.i32(2);
        let width = m.i32(32);
        let ty = m.type_of(one);
        let ptr = m.global("scratch", ty, 3);
        let x = m.bin(b, Bin::Add, one, two);
        let shift = m.bin(b, Bin::Shl, x, width);
        let phi_input = m.bin(b, Bin::And, x, width);
        let before_load = m.bin(b, Bin::LShr, x, one);
        let load = m.load(b, ptr);
        let _ = m.bin(b, Bin::Add, x, shift);
        let _ = m.bin(b, Bin::Add, x, before_load);
        let _ = m.bin(b, Bin::Add, x, load);
        let phi = m.phi(next, ty);
        m.set_phi(phi, vec![(phi_input, b)]);
        let old = m.blocks[b].body.clone();

        assert_eq!(m.opt16_pressure(), 0);
        assert_eq!(m.blocks[b].body, old);
    }
}
