//! RX 7900 XTX profile. The graph pass is restricted to audited programs.
//! The Opt05 half conversion applies to compute shaders on the AMD
//! wave64-capable profile only, without changing any wave size or resource declaration.
use super::{Bin, Cast, Module, Op, V, pred};
use crate::emit;
use std::cell::Cell;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Profile {
    Off,
    Base,
    RawAddresses,
}

thread_local! { static ACTIVE: Cell<Profile> = const { Cell::new(Profile::Off) }; }

/// Included in both disk identities. Never enable for a forced wave32 retry.
pub fn opt03_device() -> bool {
    emit::lower::host_is_amd() && emit::lower::host_runs_wave64() && !emit::host_uses_wave32()
}

fn selected(key: u64) -> bool {
    matches!(
        key,
        0xfd46520032208bed
            | 0x39f0e9aeb156a61c
            | 0x2dc364df5d3278b8
            | 0x915ed81ea580a276
            | 0x34fb51b8a0312e82
            | 0x8bbcbda6008eaa37
            | 0x71883e40620a567a
            | 0x8cb27ccf2d50c606
            | 0xf8425d3c03df62a0
            | 0x940c2635dc1312f4
    )
}

pub(crate) struct Scope(Profile);
impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.set(self.0);
    }
}

pub(crate) fn enter(c: &crate::Container<'_>) -> Scope {
    let profile = if opt03_device() {
        let key = emit::by_hash::hash(c);
        if super::opt09::selected(key)
            && c.part(crate::FourCC::DXIL).is_some_and(|part| super::opt09::compute_header(part.data))
        {
            Profile::RawAddresses
        } else if selected(key) {
            Profile::Base
        } else {
            Profile::Off
        }
    } else {
        Profile::Off
    };
    Scope(ACTIVE.replace(profile))
}

pub(crate) fn enabled() -> bool {
    ACTIVE.get() != Profile::Off
}

impl Module {
    /// Exact round-to-nearest-even. Avoid legacyF32ToF16 (can truncate).
    /// Normals, infinities, signed zeros and NaN payloads use the same bits
    /// as the integer path. No change to round-toward-zero conversions.
    pub(crate) fn opt05_half(&mut self, b: usize, x: V) -> V {
        let k13 = self.i32(13);
        let k16 = self.i32(16);
        let one = self.i32(1);
        let shifted = self.bin(b, Bin::LShr, x, k16);
        let sign_bit = self.i32(0x8000);
        let sign = self.bin(b, Bin::And, shifted, sign_bit);
        let mask = self.i32(0x7fff_ffff);
        let a = self.bin(b, Bin::And, x, mask);
        let hi = self.bin(b, Bin::LShr, a, k13);
        let odd = self.bin(b, Bin::And, hi, one);
        let bias = self.i32(0x3800_0000 - 4095);
        let biased = self.bin(b, Bin::Sub, a, bias);
        let rounded = self.bin(b, Bin::Add, biased, odd);
        let n = self.bin(b, Bin::LShr, rounded, k13);
        let inf = self.i32(0x7c00);
        let overflow = self.cmp(b, pred::IUGE, n, inf);
        let normal = self.select(b, overflow, inf, n);

        // For |x| < 2^-14, 0.5 + |x| has exponent -1. One f32 ULP
        // there is exactly one half subnormal unit (2^-24). One strict
        // fadd thus rounds to that lattice, including ties and a carry
        // to 0x400. The integer subtraction recovers its index. Flushing
        // an f32 subnormal changes nothing: both results round to zero.
        // No fast flags. Bitcasts and the magnitude mask separate the add
        // from the producer. Other inputs never select this result.
        let f32t = self.float();
        let i32t = self.int(32);
        let magnitude = self.cast(b, Cast::Bitcast, a, f32t);
        let base = self.f32(0.5f32.to_bits());
        let aligned = self.bin(b, Bin::Add, magnitude, base);
        let bits = self.cast(b, Cast::Bitcast, aligned, i32t);
        let origin = self.i32(0.5f32.to_bits());
        let den = self.bin(b, Bin::Sub, bits, origin);
        let threshold = self.i32(0x3880_0000);
        let small = self.cmp(b, pred::IULT, a, threshold);
        let finite = self.select(b, small, den, normal);
        let infinity = self.i32(0x7f80_0000);
        let is_nan = self.cmp(b, pred::IUGT, a, infinity);
        let payload = self.i32(0x3ff);
        let quiet = self.i32(0x7e00);
        let payload = self.bin(b, Bin::And, hi, payload);
        let nan = self.bin(b, Bin::Or, payload, quiet);
        let r = self.select(b, is_nan, nan, finite);
        self.bin(b, Bin::Or, r, sign)
    }

    // Bits certainly one after a sequence of integer OR/AND. Proving any
    // magnitude bit set rules out both +0 and -0 in a min/max sign repair.
    fn opt03_ones(&self, v: V, depth: u8) -> u32 {
        if let Some((32, k)) = self.int_k(v) {
            return k as u32;
        }
        if depth == 0 {
            return 0;
        }
        let V::Inst(i) = v else {
            return 0;
        };
        match self.insts[i as usize].op {
            Op::Bin(Bin::Or, a, b) => self.opt03_ones(a, depth - 1) | self.opt03_ones(b, depth - 1),
            Op::Bin(Bin::And, a, b) => {
                self.opt03_ones(a, depth - 1) & self.opt03_ones(b, depth - 1)
            }
            _ => 0,
        }
    }

    fn opt03_product(&self, cond: V, zero: V, mul: V) -> bool {
        if self.float_k(zero).map(f32::to_bits) != Some(0) {
            return false;
        }
        let (V::Inst(i), V::Inst(j)) = (cond, mul) else {
            return false;
        };
        let Op::Cmp(pred::OEQ, v, z) = self.insts[i as usize].op else {
            return false;
        };
        if self.float_k(z).map(f32::to_bits) != Some(0) {
            return false;
        }
        let Op::Bin(Bin::Mul, a, b) = self.insts[j as usize].op else {
            return false;
        };
        let k = if a == v {
            b
        } else if b == v {
            a
        } else {
            return false;
        };
        // The comparison of a square against zero is redundant even for
        // negative zero and denormals. A uint converted to f32 can only
        // compare equal to 0 as +0, and a positive normal scale keeps it +0.
        k == v
            || (self.float_k(k).is_some_and(|x| x.is_normal() && x > 0.0)
                && matches!(v,V::Inst(n) if matches!(self.insts[n as usize].op,Op::Cast(Cast::UiToFp,_))))
    }

    pub(crate) fn opt03_finish(&mut self, passes: u32) {
        let mut fixed = 0;
        let mut products = 0;

        for b in 0..self.blocks.len() {
            for at in 0..self.blocks[b].body.len() {
                let i = self.blocks[b].body[at] as usize;
                match self.insts[i].op {
                    Op::Cmp(pred::EQ | pred::NE, a, z)
                        if self.int_k(z) == Some((32, 0)) && self.opt03_ones(a, 3) != 0 =>
                    {
                        // Retain EQ/NE, substitute a known nonzero vs 0 for the next fold.
                        let k = self.i32(1);
                        if let Op::Cmp(_, x, _) = &mut self.insts[i].op {
                            *x = k;
                        }
                        fixed += 1;
                    }
                    Op::Select(c, t, f) if self.opt03_product(c, t, f) => {
                        self.insts[i].op = Op::Select(c, f, f);
                        products += 1;
                    }
                    _ => {}
                }
            }
        }
        let raw_addresses = if ACTIVE.get() == Profile::RawAddresses { self.opt09_raw_addresses() } else { 0 };
        if fixed + products + raw_addresses != 0 {
            self.optimise(passes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opt05_emitted_half_preserves_ties_carry_sign_and_payload() {
        // Evaluate the actual SSA graph, independent of the HLSL benchmark.
        let mut m = Module::default();
        let b = m.new_block();
        let ty = m.int(32);
        let ft = m.float();
        let input = m.undef(ty);
        let V::Inst(out) = m.opt05_half(b, input) else {
            panic!()
        };
        let mut values = vec![0u32; m.insts.len()];
        let mut eval = |x: u32| {
            for (i, ins) in m.insts.iter().enumerate() {
                let get = |v| match v {
                    V::Inst(k) => values[k as usize],
                    v if v == input => x,
                    v => m.float_k(v).unwrap().to_bits(),
                };
                values[i] = match ins.op {
                    Op::Cast(Cast::Bitcast, v) => get(v),
                    Op::Bin(Bin::Add, a, b) if ins.ty == ft => {
                        (f32::from_bits(get(a)) + f32::from_bits(get(b))).to_bits()
                    }
                    Op::Bin(Bin::Add, a, b) => get(a).wrapping_add(get(b)),
                    Op::Bin(Bin::Sub, a, b) => get(a).wrapping_sub(get(b)),
                    Op::Bin(Bin::And, a, b) => get(a) & get(b),
                    Op::Bin(Bin::Or, a, b) => get(a) | get(b),
                    Op::Bin(Bin::LShr, a, b) => get(a) >> get(b),
                    Op::Cmp(pred::IULT, a, b) => u32::from(get(a) < get(b)),
                    Op::Cmp(pred::IUGT, a, b) => u32::from(get(a) > get(b)),
                    Op::Cmp(pred::IUGE, a, b) => u32::from(get(a) >= get(b)),
                    Op::Select(c, t, f) => {
                        if get(c) != 0 {
                            get(t)
                        } else {
                            get(f)
                        }
                    }
                    _ => panic!("unexpected half conversion operation"),
                };
            }
            values[out as usize]
        };
        for sign in [0u32, 0x8000_0000] {
            let sign16 = sign >> 16;
            for n in 0..1024 {
                let tie = ((n as f32 + 0.5) * 2f32.powi(-24)).to_bits();
                assert_eq!(eval(sign | (tie - 1)), sign16 | n);
                assert_eq!(eval(sign | tie), sign16 | (n + (n & 1)));
                assert_eq!(eval(sign | (tie + 1)), sign16 | (n + 1));
            }
            for (bits, half) in [
                (0, 0),
                (1, 0),
                (0x007f_ffff, 0),
                (0x3880_0000, 0x400),
                (0x3f80_1000, 0x3c00),
                (0x3f80_3000, 0x3c02),
                (0x477f_efff, 0x7bff),
                (0x477f_f000, 0x7c00),
                (0x7f80_0000, 0x7c00),
                (0x7f81_2345, 0x7e09),
                (0x7fff_ffff, 0x7fff),
            ] {
                assert_eq!(eval(sign | bits), sign16 | half);
            }
        }
    }

    #[test]
    fn profile_not_leaked_to_other_workers_or_nested_scopes() {
        assert!(selected(0xfd46520032208bed));
        assert!(!selected(0x191ecaed66eea3b1));
        assert!(!enabled());
        {
            let _a = Scope(ACTIVE.replace(Profile::RawAddresses));
            assert!(!std::thread::spawn(enabled).join().unwrap());
            {
                let _b = Scope(ACTIVE.replace(Profile::Off));
                assert!(!enabled());
            }
            assert!(enabled());
        }
        assert!(!enabled());
    }

    #[test]
    fn preserve_sign_tests_for_unknown_values() {
        let mut m = Module::default();
        let b = m.new_block();
        let i = m.int(32);
        let x = m.undef(i);
        let mask = m.i32(0x7fff_ffff);
        for n in [0, 0x8000_0000, 1, 0x7f80_0000] {
            let k = m.i32(n);
            let either = m.bin(b, Bin::Or, x, k);
            let abs = m.bin(b, Bin::And, either, mask);
            assert_eq!(m.opt03_ones(abs, 3), n & 0x7fff_ffff);
        }
    }

    #[test]
    fn guarded_products_require_the_correct_operand_and_scale() {
        let mut m = Module::default();
        let b = m.new_block();
        let i = m.int(32);
        let f = m.float();
        let x = m.undef(i);
        let v = m.cast(b, Cast::UiToFp, x, f);
        let z = m.f32(0);
        let cond = m.cmp(b, pred::OEQ, v, z);
        let sq = m.bin(b, Bin::Mul, v, v);
        assert!(m.opt03_product(cond, z, sq));
        for k in [
            0.0f32,
            -0.0,
            -2.0,
            0.25,
            f32::INFINITY,
            f32::NAN,
            f32::from_bits(1),
        ] {
            let konst = m.f32(k.to_bits());
            let product = m.bin(b, Bin::Mul, konst, v);
            assert_eq!(m.opt03_product(cond, z, product), k == 0.25);
            let wrong = m.cmp(b, pred::OEQ, konst, z);
            assert!(!m.opt03_product(wrong, z, product));
        }
        let y = m.cast(b, Cast::SiToFp, x, f);
        let test = m.cmp(b, pred::OEQ, y, z);
        let one = m.f32(1.0f32.to_bits());
        let signed = m.bin(b, Bin::Mul, y, one);
        assert!(!m.opt03_product(test, z, signed));
    }
}
