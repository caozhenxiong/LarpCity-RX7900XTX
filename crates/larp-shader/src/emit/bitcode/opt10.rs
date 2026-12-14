//! Integer simplifications for profiled graphics shaders on the RDNA profile.
//! Known zero/one bits prove when a bounds check, clamp, or mask is redundant.
//! No memory operation, floating-point value or wave participation is changed.
use super::{Bin, Cast, Module, Op, Term, TypeDef, V, for_each_operand, pred};
use crate::emit;
use std::cell::Cell;

thread_local! { static ACTIVE: Cell<bool> = const { Cell::new(false) }; }

fn selected(hash: u64) -> bool {
    matches!(
        hash,
        0x59b1ba494f18c894
            | 0x6318f669e4f17d65
            | 0x43e24028d4a1faef
            | 0x60aa3af524b8e3d4
            | 0x30332cf87c4e0eae
            | 0x45f081396c2c59ba
            | 0xb7a81f5b96f4ca93
            | 0xc89489afd89ee7f0
    )
}

pub(crate) struct Scope(bool);

impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.set(self.0);
    }
}

pub(crate) fn enter(c: &crate::Container<'_>) -> Scope {
    Scope(ACTIVE.replace(super::opt03::opt03_device() && selected(emit::by_hash::hash(c))))
}

pub(crate) fn enabled() -> bool {
    ACTIVE.get()
}

#[derive(Clone, Copy, Default)]
struct Known {
    zero: u32,
    one: u32,
}

impl Known {
    fn constant(n: u32) -> Self {
        Self { zero: !n, one: n }
    }

    fn max(self) -> u32 {
        !self.zero
    }

    fn below(max: u32) -> Self {
        let zero = u32::MAX
            .checked_shl(u32::BITS - max.leading_zeros())
            .unwrap_or(0);
        Self { zero, one: 0 }
    }

    fn compare(self, p: u8, b: Self) -> Option<bool> {
        let distinct = (self.one & b.zero) | (self.zero & b.one) != 0;
        match p {
            pred::EQ if distinct => Some(false),
            pred::NE if distinct => Some(true),
            pred::IULT if self.max() < b.one => Some(true),
            pred::IULT if self.one >= b.max() => Some(false),
            pred::IULE if self.max() <= b.one => Some(true),
            pred::IULE if self.one > b.max() => Some(false),
            pred::IUGT => b.compare(pred::IULT, self),
            pred::IUGE => b.compare(pred::IULE, self),
            _ => None,
        }
    }
}

impl Module {
    fn opt10_descriptor_dependencies(&self) -> Vec<bool> {
        let mut pending = Vec::new();
        let mut uniform = false;
        let mut nonuniform = false;
        for block in &self.blocks {
            for &i in &block.body {
                let Op::Call(f, args) = &self.insts[i as usize].op else {
                    continue;
                };
                if self.funcs[*f as usize].name != "dx.op.createHandleFromHeap" {
                    continue;
                }
                if let [_, index, _, flag] = args.as_slice() {
                    pending.push(*index);
                    if self.int_k(*flag) == Some((1, 0)) {
                        uniform = true;
                    } else {
                        nonuniform = true;
                    }
                }
            }
        }
        // The AMD compiler can crash if uniform and nonuniform descriptor
        // handles share their index. Leave indices and their scalarization
        // intact. In a mixed module also leave branch conditions intact so
        // CFG cleanup cannot combine their indices at a join.
        if uniform && nonuniform {
            pending.extend(self.blocks.iter().filter_map(|b| match b.term {
                Some(Term::CondBr(cond, ..)) => Some(cond),
                _ => None,
            }));
        }
        let mut protected = vec![false; self.insts.len()];
        while let Some(v) = pending.pop() {
            if let V::Inst(i) = v
                && !std::mem::replace(&mut protected[i as usize], true)
            {
                for_each_operand(&self.insts[i as usize].op, |a| pending.push(a));
            }
        }
        protected
    }

    fn opt10_is_word(&self, v: V) -> bool {
        matches!(self.types[self.type_of(v).0 as usize], TypeDef::Int(32))
    }

    fn opt10_constant(&self, v: V) -> Option<u32> {
        let (n, bits) = self.int_k(v)?;
        (n == 32).then_some(bits as u32)
    }

    fn opt10_bits(&self, v: V, depth: u8) -> Known {
        if let Some(n) = self.opt10_constant(v) {
            return Known::constant(n);
        }
        let V::Inst(i) = v else {
            return Known::default();
        };
        if depth == 0 || !self.opt10_is_word(v) {
            return Known::default();
        }
        let bits = |x| self.opt10_bits(x, depth - 1);
        match self.insts[i as usize].op {
            Op::Bin(op @ (Bin::And | Bin::Or | Bin::Xor | Bin::Add), a, b) => {
                let (a, b) = (bits(a), bits(b));
                match op {
                    Bin::And => Known {
                        zero: a.zero | b.zero,
                        one: a.one & b.one,
                    },
                    Bin::Or => Known {
                        zero: a.zero & b.zero,
                        one: a.one | b.one,
                    },
                    Bin::Xor => Known {
                        zero: (a.one & b.one) | (a.zero & b.zero),
                        one: (a.one & b.zero) | (a.zero & b.one),
                    },
                    // Only an upper bound proved not to overflow survives an add.
                    _ => a
                        .max()
                        .checked_add(b.max())
                        .map_or_else(Known::default, Known::below),
                }
            }
            Op::Bin(op @ (Bin::Shl | Bin::LShr), a, b) => {
                let Some(n) = self.opt10_constant(b).filter(|&n| n < 32) else {
                    return Known::default();
                };
                let a = bits(a);
                if op == Bin::Shl {
                    Known {
                        zero: (a.zero << n) | !(u32::MAX << n),
                        one: a.one << n,
                    }
                } else {
                    Known {
                        zero: (a.zero >> n) | !(u32::MAX >> n),
                        one: a.one >> n,
                    }
                }
            }
            Op::Cast(Cast::ZExt, a) => match self.types[self.type_of(a).0 as usize] {
                TypeDef::Int(n @ 1..=31) => Known {
                    zero: u32::MAX << n,
                    one: 0,
                },
                _ => Known::default(),
            },
            Op::Select(_, a, b) => {
                let (a, b) = (bits(a), bits(b));
                Known {
                    zero: a.zero & b.zero,
                    one: a.one & b.one,
                }
            }
            _ => Known::default(),
        }
    }

    pub(crate) fn opt10_finish(&mut self, passes: u32) -> usize {
        const NEEDED: u32 = super::opt::FOLD | super::opt::DEAD;
        if passes & NEEDED != NEEDED {
            return 0;
        }
        let protected = self.opt10_descriptor_dependencies();
        let mut changed = 0;
        for b in 0..self.blocks.len() {
            for at in 0..self.blocks[b].body.len() {
                let i = self.blocks[b].body[at] as usize;
                if protected[i] {
                    continue;
                }
                if let Some(v) = self.opt10_replacement(i) {
                    let yes = self.bool(true);
                    self.insts[i].op = Op::Select(yes, v, v);
                    changed += 1;
                }
            }
        }
        if changed != 0 {
            self.optimise(passes);
        }
        changed
    }

    fn opt10_replacement(&mut self, i: usize) -> Option<V> {
        let bits = |x| self.opt10_bits(x, 8);
        match self.insts[i].op {
            Op::Bin(op @ (Bin::And | Bin::Or), a, b) if self.opt10_is_word(a) => {
                let (m, x) = if let Some(m) = self.opt10_constant(a) {
                    (m, b)
                } else {
                    (self.opt10_constant(b)?, a)
                };
                let known = bits(x);
                let redundant = if op == Bin::And {
                    known.max() & !m == 0
                } else {
                    m & !known.one == 0
                };
                redundant.then_some(x)
            }
            Op::Cmp(p, a, b) if matches!(p, pred::EQ..=pred::IULE) && self.opt10_is_word(a) => {
                let result = bits(a).compare(p, bits(b))?;
                Some(self.bool(result))
            }
            Op::Call(f, ref args) if self.funcs[f as usize].name == "dx.op.binary.i32" => {
                let &[op, a, b] = args.as_slice() else {
                    return None;
                };
                let op = self.opt10_constant(op)?;
                let max = match op {
                    39 => true,  // DXIL UMax
                    40 => false, // DXIL UMin
                    _ => return None,
                };
                let (left, right) = (bits(a), bits(b));
                let (smaller, larger) = if left.max() <= right.one {
                    (a, b)
                } else if right.max() <= left.one {
                    (b, a)
                } else {
                    return None;
                };
                Some(if max { larger } else { smaller })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{super::Attr, *};

    fn binary(m: &mut Module, block: usize, opcode: u32, a: V, b: V) -> V {
        let ty = m.int(32);
        let signature = m.func_ty(ty, vec![ty; 3]);
        let f = m.function("dx.op.binary.i32", signature, Some(Attr::ReadNone), false);
        let op = m.i32(opcode);
        m.call(block, f, vec![op, a, b])
    }

    fn replacement(m: &mut Module, v: V) -> Option<V> {
        let V::Inst(i) = v else {
            panic!("expected an instruction")
        };
        m.opt10_replacement(i as usize)
    }

    #[test]
    fn opt10_removes_proved_clamps_and_preserves_wrap_guards() {
        let mut m = Module::default();
        let b = m.new_block();
        let word = m.int(32);
        let pointer = m.global("word", word, 0);
        let input = m.load(b, pointer);
        let two = m.i32(2);
        let five = m.i32(5);
        let cap = m.i32(0x7fff_ffc0);
        let shifted = m.bin(b, Bin::LShr, input, five);
        let aligned = m.bin(b, Bin::Shl, shifted, two);
        let weak = m.bin(b, Bin::Shl, input, two);
        let good = binary(&mut m, b, 40, aligned, cap);
        let bad = binary(&mut m, b, 40, weak, cap);
        assert_eq!(replacement(&mut m, good), Some(aligned));
        assert_eq!(replacement(&mut m, bad), None);

        let four = m.i32(4);
        let good_add = m.bin(b, Bin::Add, aligned, four);
        let bad_add = m.bin(b, Bin::Add, weak, cap);
        let bounded = m.cmp(b, pred::IULT, good_add, cap);
        let maybe_wrapped = m.cmp(b, pred::IULT, bad_add, cap);
        let yes = m.bool(true);
        assert_eq!(replacement(&mut m, bounded), Some(yes));
        assert_eq!(replacement(&mut m, maybe_wrapped), None);

        // Keep the optimized values live so the actual post-fold graph can
        // be compared against the original, with no driver optimization.
        let void = m.void();
        let bit = m.int(1);
        let signature = m.func_ty(void, vec![word, word, bit, bit]);
        let f = m.function("observe", signature, None, false);
        let sink = m.call(b, f, vec![good, bad, bounded, maybe_wrapped]);
        m.blocks[b].term = Some(super::super::Term::Ret);
        assert_eq!(m.opt10_finish(super::super::opt::MODULE), 2);
        let V::Inst(sink) = sink else { unreachable!() };
        let Op::Call(_, args) = &m.insts[sink as usize].op else {
            unreachable!()
        };
        assert_eq!(args, &[aligned, bad, yes, maybe_wrapped]);
        assert_eq!(m.opt10_finish(super::super::opt::MODULE), 0);
    }

    #[test]
    fn opt10_masks_and_comparisons_require_known_bits() {
        let mut m = Module::default();
        let b = m.new_block();
        let word = m.int(32);
        let x = m.undef(word);
        let lo = m.i32(0x7ff);
        let hi = m.i32(0x8000_0000);
        let low_only = m.bin(b, Bin::And, x, lo);
        let high_set = m.bin(b, Bin::Or, x, hi);
        let redundant_and = m.bin(b, Bin::And, low_only, lo);
        let redundant_or = m.bin(b, Bin::Or, hi, high_set);
        let not_redundant = m.bin(b, Bin::And, high_set, lo);
        let different = m.cmp(b, pred::NE, low_only, high_set);
        let signed = m.cmp(b, pred::SLT, high_set, low_only);
        let yes = m.bool(true);
        assert_eq!(replacement(&mut m, redundant_and), Some(low_only));
        assert_eq!(replacement(&mut m, redundant_or), Some(high_set));
        assert_eq!(replacement(&mut m, not_redundant), None);
        assert_eq!(replacement(&mut m, different), Some(yes));
        assert_eq!(replacement(&mut m, signed), None);
    }

    #[test]
    fn opt10_min_and_max_select_the_right_operand_in_either_order() {
        let mut m = Module::default();
        let b = m.new_block();
        let word = m.int(32);
        let x = m.undef(word);
        let low_mask = m.i32(0x7fff_ffff);
        let high_bit = m.i32(0x8000_0000);
        let low = m.bin(b, Bin::And, x, low_mask);
        let high = m.bin(b, Bin::Or, x, high_bit);
        for (a, b_arg) in [(low, high), (high, low)] {
            let min = binary(&mut m, b, 40, a, b_arg);
            let max = binary(&mut m, b, 39, a, b_arg);
            assert_eq!(replacement(&mut m, min), Some(low));
            assert_eq!(replacement(&mut m, max), Some(high));
        }
        let unknown_order = binary(&mut m, b, 39, x, low);
        assert_eq!(replacement(&mut m, unknown_order), None);
    }

    #[test]
    fn opt10_preserves_heap_index_paths_and_mixed_handle_control_flow() {
        let mut m = Module::default();
        let b = m.new_block();
        let then = m.new_block();
        let else_ = m.new_block();
        let word = m.int(32);
        let bit = m.int(1);
        let x = m.undef(word);
        let lo = m.i32(0xffff);
        let cap = m.i32(0x7fff_ffff);
        let masked = m.bin(b, Bin::And, x, lo);
        let unrelated = m.bin(b, Bin::And, masked, cap);
        let uniform_index = binary(&mut m, b, 40, cap, masked);
        let nonuniform_index = binary(&mut m, b, 40, masked, cap);
        let condition = m.cmp(b, pred::IULT, masked, cap);
        m.blocks[b].term = Some(Term::CondBr(condition, then, else_));
        let sig = m.func_ty(word, vec![word, word, bit, bit]);
        let heap = m.function(
            "dx.op.createHandleFromHeap",
            sig,
            Some(Attr::ReadNone),
            false,
        );
        let opcode = m.i32(218);
        let no = m.bool(false);
        let yes = m.bool(true);
        m.call(then, heap, vec![opcode, uniform_index, no, no]);
        m.call(else_, heap, vec![opcode, nonuniform_index, no, yes]);

        let protected = m.opt10_descriptor_dependencies();
        let is_protected = |v| match v {
            V::Inst(i) => protected[i as usize],
            _ => false,
        };
        assert!(is_protected(masked));
        assert!(is_protected(uniform_index));
        assert!(is_protected(nonuniform_index));
        assert!(is_protected(condition));
        assert!(!is_protected(unrelated));
        assert_eq!(m.opt10_finish(super::super::opt::MODULE), 1);
    }
}
