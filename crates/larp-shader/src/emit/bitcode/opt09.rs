//! Remove redundant raw-load address clamps from three hot AMD compute programs.
//!
//! The translator emits a 2 GiB guard before a raw read. Descriptor-table
//! offsets commonly have the form `(bits >> 5) << 2`, which is at most
//! `0x1fff_fffc`. Other offsets come from masked or bounded indices. Use the unclamped
//! SSA value only when its unsigned upper bound proves the same byte address.
//! This leaves each read's type, extent, alignment, and order intact.

use super::{Bin, Const, Module, Op, TypeDef, V};

const MAX_RAW_ADDRESS: u32 = 0x7fff_ffc0;

pub(crate) fn selected(key: u64) -> bool {
    matches!(key, 0x39f0e9aeb156a61c | 0x8bbcbda6008eaa37 | 0x2dc364df5d3278b8)
}

pub(crate) fn compute_header(dxil: &[u8]) -> bool {
    // The console program header carries the same kind word even when its
    // XDAT payload is not a PC LLVM bitcode stream.
    const COMPUTE_KIND: u32 = 5;
    crate::dxbc::u32_at(dxil, 0).is_ok_and(|version| version >> 16 == COMPUTE_KIND)
}

impl Module {
    fn opt09_constant(&self, v: V) -> Option<u32> {
        let (32, bits) = self.int_k(v)? else {
            return None;
        };
        Some(bits as u32)
    }

    fn opt09_umin_limit(&self, v: V) -> Option<(V, u32)> {
        let V::Inst(i) = v else { return None };
        let Op::Call(f, args) = &self.insts[i as usize].op else { return None };
        let &[opcode, value, limit] = args.as_slice() else { return None };
        if self.funcs[*f as usize].name != "dx.op.binary.i32" || self.opt09_constant(opcode) != Some(40) {
            return None;
        }
        Some((value, self.opt09_constant(limit)?))
    }

    fn opt09_bounded_shift(&self, v: V) -> Option<u64> {
        let V::Inst(i) = v else { return None };
        if self.types[self.insts[i as usize].ty.0 as usize] != TypeDef::Int(32) {
            return None;
        }
        let Op::Bin(Bin::Shl, V::Inst(base), shift) = self.insts[i as usize].op else {
            return None;
        };
        let shift = self.opt09_constant(shift)?;
        if shift >= 32 {
            return None;
        }
        let ceiling = match self.insts[base as usize].op {
            Op::Bin(Bin::LShr, _, count) => u32::MAX.checked_shr(self.opt09_constant(count)?)?,
            Op::Bin(Bin::And, a, b) => self.opt09_constant(a).or_else(|| self.opt09_constant(b))?,
            _ => self.opt09_umin_limit(V::Inst(base))?.1,
        };
        // Widen before shifting. Wrapping a maximum in u32 would not bound
        // the smaller input values that reach this instruction.
        Some(u64::from(ceiling) << shift)
    }

    fn opt09_raw_offset(&self, i: u32) -> Option<V> {
        let Op::Call(f, args) = &self.insts[i as usize].op else { return None };
        if !matches!(self.funcs[*f as usize].name.as_str(), "dx.op.rawBufferLoad.f32" | "dx.op.rawBufferLoad.i32") {
            return None;
        }
        let &[opcode, _, clamped, V::Const(element), _, _] = args.as_slice() else {
            return None;
        };
        if self.opt09_constant(opcode) != Some(139) || self.consts[element as usize].1 != Const::Undef {
            return None;
        }
        let (address, limit) = self.opt09_umin_limit(clamped)?;
        (limit == MAX_RAW_ADDRESS && self.opt09_bounded_shift(address)? <= u64::from(limit)).then_some(address)
    }

    /// Rewrite only the raw load's byte-address operand. Ordinary DCE can
    /// remove the guard if no other operation needs it.
    pub(crate) fn opt09_raw_addresses(&mut self) -> usize {
        let mut changed = 0;
        for block in &self.blocks {
            for &i in &block.body {
                if let Some(address) = self.opt09_raw_offset(i) {
                    let Op::Call(_, args) = &mut self.insts[i as usize].op else { unreachable!() };
                    args[2] = address;
                    changed += 1;
                }
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::bitcode::Attr;

    #[test]
    fn opt09_gate_accepts_the_console_compute_header() {
        assert!(compute_header(&[0x66, 0, 5, 0]));
        assert!(!compute_header(&[0x66, 0, 1, 0]));
        assert!(!compute_header(&[0x66, 0, 5]));
        assert!(selected(0x39f0e9aeb156a61c));
        assert!(!selected(0x915ed81ea580a276));
    }

    #[test]
    fn opt09_rewrites_only_proven_raw_address_operands() {
        let mut m = Module::default();
        let block = m.new_block();
        let word = m.int(32);
        let byte = m.int(8);
        let binary_ty = m.ty(TypeDef::Func(word, vec![word; 3]));
        let binary = m.function("dx.op.binary.i32", binary_ty, Some(Attr::ReadNone), false);
        let raw_ty = m.ty(TypeDef::Func(word, vec![word, word, word, word, byte, word]));
        let raw = m.function("dx.op.rawBufferLoad.i32", raw_ty, Some(Attr::ReadOnly), false);
        let input_ty = m.ty(TypeDef::Func(word, vec![]));
        let input = m.function("test_input", input_ty, Some(Attr::ReadNone), false);
        let x = m.call(block, input, vec![]);
        let min = m.i32(40);
        let raw_opcode = m.i32(139);
        let aligned = m.i32(4);
        let handle = m.i32(123);
        let mask = m.i8(1);
        let undef = m.undef(word);
        let zero = m.i32(0);
        let cap = m.i32(MAX_RAW_ADDRESS);
        let c2 = m.i32(2);
        let c1 = m.i32(1);
        let c5 = m.i32(5);
        let c32 = m.i32(32);
        let small_mask = m.i32(0x001f_ffff);
        let wide_mask = m.i32(0x7fff_ffff);
        let near_limit = m.i32(0x1fff_fff1);
        let edge_mask = m.i32(MAX_RAW_ADDRESS >> 2);

        let shr = m.bin(block, Bin::LShr, x, c5);
        let measured_address = m.bin(block, Bin::Shl, shr, c2);
        let masked = m.bin(block, Bin::And, small_mask, x);
        let masked_address = m.bin(block, Bin::Shl, masked, c2);
        let limited = m.call(block, binary, vec![min, x, small_mask]);
        let limited_address = m.bin(block, Bin::Shl, limited, c2);
        let edge = m.bin(block, Bin::And, x, edge_mask);
        let edge_address = m.bin(block, Bin::Shl, edge, c2);
        let above_limit = m.bin(block, Bin::And, x, near_limit);
        let above_address = m.bin(block, Bin::Shl, above_limit, c2);
        let shr = m.bin(block, Bin::LShr, x, c1);
        let wide_address = m.bin(block, Bin::Shl, shr, c2);
        let wide = m.bin(block, Bin::And, x, wide_mask);
        let wrapping_address = m.bin(block, Bin::Shl, wide, c2);
        let poison_address = m.bin(block, Bin::Shl, masked, c32);

        let mut cases = Vec::new();
        for (address, elem, change) in [
            (measured_address, undef, true),
            (masked_address, undef, true),
            (limited_address, undef, true),
            (edge_address, undef, true),
            (above_address, undef, false),
            (wide_address, undef, false),
            (wrapping_address, undef, false),
            (poison_address, undef, false),
            (measured_address, zero, false),
            (x, undef, false),
        ] {
            let clamped = m.call(block, binary, vec![min, address, cap]);
            let V::Inst(call) = m.call(block, raw, vec![raw_opcode, handle, clamped, elem, mask, aligned]) else { panic!() };
            cases.push((call, if change { address } else { clamped }, elem));
        }
        assert_eq!(m.opt09_raw_addresses(), 4);
        for (call, expected, elem) in cases {
            let Op::Call(_, args) = &m.insts[call as usize].op else { panic!() };
            assert_eq!(args, &[raw_opcode, handle, expected, elem, mask, aligned]);
        }
        assert_eq!(m.opt09_raw_addresses(), 0);
    }
}
