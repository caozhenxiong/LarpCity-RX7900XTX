//! Remove zero checks when the observable result bits are preserved.
use super::{Bin, Cast, Const, Module, Op, V, pred};

impl Module {
    pub(crate) fn opt15_legacy(&mut self) -> usize {
        let mut changed = 0;
        for block in 0..self.blocks.len() {
            for at in 0..self.blocks[block].body.len() {
                let i = self.blocks[block].body[at] as usize;
                if let Some(op) = self.opt15_truncated(i) {
                    self.insts[i].op = op;
                    changed += 1;
                }
            }
        }
        changed
    }

    fn opt15_inst(&self, v: V) -> Option<&Op> {
        let V::Inst(i) = v else { return None };
        Some(&self.insts[i as usize].op)
    }

    fn opt15_zero_test(&self, test: V) -> Option<V> {
        let &Op::Cmp(pred::OEQ, a, b) = self.opt15_inst(test)? else {
            return None;
        };
        let is_zero = |v| {
            self.float_k(v)
                .is_some_and(|x| x.to_bits() & 0x7fff_ffff == 0)
        };
        if is_zero(b) {
            Some(a)
        } else if is_zero(a) {
            Some(b)
        } else {
            None
        }
    }

    // Bypass a single OEQ guard only for the integer consumer. This keeps
    // the signed zero visible to all floating-point consumers. Even if the
    // compare flushes but the multiply preserves a subnormal x, |x * k|
    // is < 2^-110 for the constants below. Both signs truncate to 0.
    fn opt15_truncated(&self, i: usize) -> Option<Op> {
        let Op::Cast(kind @ (Cast::FpToUi | Cast::FpToSi), input) = self.insts[i].op else {
            return None;
        };
        let &Op::Select(test, zero, product) = self.opt15_inst(input)? else {
            return None;
        };
        if self.float_k(zero)?.to_bits() != 0 {
            return None;
        }
        let x = self.opt15_zero_test(test)?;
        let &Op::Bin(Bin::Mul, a, b) = self.opt15_inst(product)? else {
            return None;
        };
        let k = if a == x {
            b
        } else if b == x {
            a
        } else {
            return None;
        };
        let V::Const(c) = k else { return None };
        let Const::Float(bits) = self.consts[c as usize].1 else {
            return None;
        };
        let scale = f32::from_bits(bits);
        if !scale.is_normal() || scale.abs() > 65535.0 {
            return None;
        }
        Some(Op::Cast(kind, product))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt15_shortcuts_integer_consumers_only() {
        for scale in [255.0_f32, 65535.0, f32::MAX, f32::INFINITY, f32::NAN] {
            let mut m = Module::default();
            let block = m.new_block();
            let ty = m.float();
            let x = m.f32(0x8000_0001);
            let k = m.f32(scale.to_bits());
            let prod = m.bin(block, Bin::Mul, k, x);
            let z = m.f32(0);
            let test = m.cmp(block, pred::OEQ, x, z);
            let input = m.select(block, test, z, prod);
            let to = m.int(32);
            let cast = m.cast(block, Cast::FpToUi, input, to);
            let bits = m.cast(block, Cast::Bitcast, input, to);
            assert_eq!(m.type_of(input), ty);
            let safe = scale <= 65535.0;
            assert_eq!(m.opt15_legacy(), usize::from(safe));
            assert!(
                matches!(m.opt15_inst(cast), Some(Op::Cast(Cast::FpToUi, v)) if *v == if safe { prod } else { input })
            );
            assert!(matches!(m.opt15_inst(bits), Some(Op::Cast(Cast::Bitcast, v)) if *v == input));
        }
    }

    #[test]
    fn opt15_preserves_other_predicates_and_dynamic_products() {
        let mut m = Module::default();
        let b = m.new_block();
        let ty = m.float();
        let addr = m.global("value", ty, 0);
        let x = m.load(b, addr);
        let y = m.f32(255f32.to_bits());
        let z = m.f32(0);
        let to = m.int(32);
        let test = m.cmp(b, pred::OEQ, x, z);
        let wrong = m.cmp(b, pred::OEQ, y, z);
        let negative = m.cmp(b, pred::OLT, x, z);
        let mul = m.bin(b, Bin::Mul, y, x);
        let dynamic = m.bin(b, Bin::Mul, x, x);
        for (cond, fallback, product) in [
            (wrong, z, mul),
            (negative, z, mul),
            (test, y, mul),
            (test, z, dynamic),
        ] {
            let input = m.select(b, cond, fallback, product);
            m.cast(b, Cast::FpToSi, input, to);
        }
        assert_eq!(m.opt15_legacy(), 0);
    }

    #[test]
    fn opt15_both_zero_signs_and_extreme_denormals_truncate_to_zero() {
        for bits in [0, 1, 0x007f_ffff, 0x8000_0000, 0x8000_0001, 0x807f_ffff] {
            for scale in [-65535.0f32, -255.0, 255.0, 65535.0] {
                let product = f32::from_bits(bits) * scale;
                assert!(product.abs() < 1.);
                assert_eq!(product as i32, 0);
                assert_eq!(product as u32, 0);
            }
        }
    }
}
