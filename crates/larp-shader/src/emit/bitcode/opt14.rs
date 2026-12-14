//! Position-independent SSA value placement for the AMD 39f0 compute shader.
//!
//! Backported from conewaffler's Larp PR #6596, based on Cliff Click's
//! "Global code motion / global value numbering" (PLDI 1995).

use super::{Bin, Cast, Const, Effect, FACTS, FOLD, Module, Op, REUSE, Term, V, for_each_operand};

const MIN_MERGED: usize = 3000;
const MIN_SHARE_PERCENT: usize = 20;

impl Module {
    /// Places shared values after ordinary module optimization. The shader
    /// emitter selects the device and compute program to which this applies.
    pub(crate) fn opt14_place(&mut self) -> bool {
        self.opt14_place_with_threshold(MIN_MERGED, MIN_SHARE_PERCENT)
    }

    fn opt14_place_with_threshold(&mut self, min_merged: usize, min_share_percent: usize) -> bool {
        if self.blocks.len() < 2 {
            return false;
        }

        let effects = self.effects();
        let saved = (self.insts.clone(), self.blocks.clone());
        let (type_len, const_len, i1) = (self.types.len(), self.consts.len(), self.ty_i1);

        // Count the instructions kept by DCE before and after moving/reusing
        // values. Compute effects once because this pass does not add calls.
        self.drop_dead_insts(&effects);
        let before = self
            .blocks
            .iter()
            .map(|block| block.body.len())
            .sum::<usize>();
        if self.opt14_move_values(&effects) {
            self.merge(REUSE, &effects);
            self.drop_dead_insts(&effects);
            let after = self
                .blocks
                .iter()
                .map(|block| block.body.len())
                .sum::<usize>();
            let merged = before - after;
            if merged >= min_merged && merged * 100 >= before * min_share_percent {
                self.merge(REUSE | FOLD | FACTS, &effects);
                self.drop_dead_insts(&effects);
                self.drop_unused_functions();
                self.drop_unused_tables();
                return true;
            }
        }

        (self.insts, self.blocks) = saved;
        // REUSE can intern the i1 type and boolean literals even without FOLD.
        if self.consts.len() != const_len {
            self.consts.truncate(const_len);
            self.const_ids
                .retain(|_, index| (*index as usize) < const_len);
        }
        if self.types.len() != type_len {
            self.types.truncate(type_len);
            self.type_ids
                .retain(|_, index| (*index as usize) < type_len);
            self.ty_i1 = i1;
        }
        false
    }

    /// DXIL families share names across opcodes. In particular, unary includes
    /// derivatives. Only the arithmetic opcodes present in this compute shader
    /// can be moved here.
    fn opt14_pure_math(&self, name: &str, args: &[V]) -> bool {
        let Some((_, opcode)) = args.first().and_then(|&v| self.int_k(v)) else {
            return false;
        };
        matches!(
            (name, opcode),
            ("unary.f32", 6 | 7 | 12 | 13 | 21 | 22 | 24..=27 | 29)
                | ("unary.i32", 30)
                | ("binary.f32", 35 | 36)
                | ("binary.i32", 37..=40)
                | ("tertiary.f32", 46)
                | ("legacyF16ToF32", 131)
        )
    }

    fn opt14_shift_is_bounded(&self, source: V, amount: V) -> bool {
        let Some(width) = self.int_bits(self.type_of(source)) else {
            return false;
        };
        let below_width = |v| self.int_k(v).is_some_and(|(_, n)| n < u64::from(width));
        below_width(amount)
            || matches!(amount, V::Inst(i)
                if matches!(self.insts[i as usize].op, Op::Bin(Bin::And, a, b)
                    if below_width(a) || below_width(b)))
    }

    /// Keep memory, resource handles, wave instructions, derivatives,
    /// potentially trapping operations and explicit undef operands in place.
    fn opt14_placeable(&self, effects: &[Effect], index: u32) -> bool {
        let op = &self.insts[index as usize].op;
        let mut has_undef = false;
        for_each_operand(op, |operand| {
            if let V::Const(c) = operand {
                has_undef |= matches!(self.consts[c as usize].1, Const::Undef);
            }
        });
        if has_undef || self.class(effects, index) != Effect::Pure {
            return false;
        }

        match op {
            Op::Bin(Bin::UDiv | Bin::SDiv | Bin::URem, ..) => false,
            Op::Bin(Bin::Shl | Bin::LShr | Bin::AShr, value, amount) => {
                self.opt14_shift_is_bounded(*value, *amount)
            }
            Op::Bin(..) | Op::Cmp(..) | Op::Select(..) | Op::Extract(..) => true,
            Op::Cast(c, _) => !matches!(c, Cast::FpToUi | Cast::FpToSi),
            Op::Call(f, args) => self.funcs[*f as usize]
                .name
                .strip_prefix("dx.op.")
                .is_some_and(|name| self.opt14_pure_math(name, args)),
            _ => false,
        }
    }

    /// A value read by another lane or by an unknown call cannot sink to
    /// the reader's block, which other lanes need not execute.
    fn opt14_reads_own_lane(&self, f: u32, args: &[V]) -> bool {
        let Some(name) = self.funcs[f as usize].name.strip_prefix("dx.op.") else {
            return false;
        };
        self.opt14_pure_math(name, args)
            || matches!(
                name.split('.').next().unwrap_or(name),
                "bufferLoad"
                    | "bufferStore"
                    | "rawBufferLoad"
                    | "rawBufferStore"
                    | "textureLoad"
                    | "textureStore"
                    | "sampleLevel"
                    | "sampleGrad"
                    | "sampleCmpLevelZero"
                    | "sampleCmpLevel"
                    | "getDimensions"
                    | "cbufferLoadLegacy"
                    | "createHandle"
                    | "createHandleFromHeap"
                    | "createHandleFromBinding"
                    | "annotateHandle"
                    | "atomicBinOp"
                    | "atomicCompareExchange"
            )
    }

    /// Places every [`Self::opt14_placeable`] instruction once, between its
    /// operands and its readers. First up, to the block that makes the
    /// last of its operands (never into a loop it was not in): the same
    /// arithmetic made again in sibling branches then stands in one block,
    /// and [`REUSE`] makes it one value. Then down, to the lowest block
    /// that dominates every reader, or the one above that in the fewest
    /// loops (never into a loop the upper place was not in): a value one
    /// branch reads is made in that branch and crosses no other block.
    /// What a call reads does not go down unless the call is known to
    /// read its operands in its own lane alone ([`Self::opt14_reads_own_lane`]):
    /// a read of another lane (`waveReadLaneAt`, the quad reads) and a
    /// call that takes a derivative of its operand (`sample`,
    /// `sampleCmp`, `calculateLOD`, the derivatives) read it in lanes
    /// that may not run the reader's block, and those have the value only
    /// where every lane made it.
    ///
    /// Exact: only moves, of instructions whose value does not depend on
    /// where they run and that cannot trap; each stays below its operands
    /// and above its readers, so every reader gets the value it got.
    /// After C. Click, "Global code motion / global value numbering"
    /// (PLDI 1995). Returns whether anything moved.
    fn opt14_move_values(&mut self, effects: &[Effect]) -> bool {
        let n = self.blocks.len();
        let tree = self.dominator_tree();
        let mut idom = vec![usize::MAX; n];
        idom[0] = 0;
        for &parent in &tree.order {
            for &child in &tree.children[parent] {
                idom[child] = parent;
            }
        }
        let mut depth = vec![0usize; n];
        for &b in tree.order.iter().skip(1) {
            depth[b] = depth[idom[b]] + 1;
        }
        // The lowest block that dominates both (reached blocks).
        let common = |mut a: usize, mut b: usize| {
            while a != b {
                if depth[a] >= depth[b] {
                    a = idom[a];
                } else {
                    b = idom[b];
                }
            }
            a
        };
        // Per block: the natural loops it is in, one bit each.
        let mut loops = vec![0u64; n];
        let mut count = 0u32;
        for &h in &tree.order {
            let mut stack: Vec<usize> = tree.preds[h]
                .iter()
                .copied()
                .filter(|&p| common(h, p) == h)
                .collect();
            if stack.is_empty() {
                continue;
            }
            if count == u64::BITS {
                return false;
            }
            let bit = 1u64 << count;
            count += 1;
            loops[h] |= bit;
            while let Some(b) = stack.pop() {
                if loops[b] & bit == 0 {
                    loops[b] |= bit;
                    stack.extend(&tree.preds[b]);
                }
            }
        }
        let placeable: Vec<bool> = (0..self.insts.len() as u32)
            .map(|i| self.opt14_placeable(effects, i))
            .collect();
        let block_of = |m: &Self| {
            let mut def_block = vec![usize::MAX; m.insts.len()];
            for &b in &tree.order {
                for &i in m.blocks[b].phis.iter().chain(&m.blocks[b].body) {
                    def_block[i as usize] = b;
                }
            }
            def_block
        };
        // Up: to the block of the operand made last.
        let mut def_block = block_of(self);
        let mut changed = false;
        for &b in &tree.order[1..] {
            let body = std::mem::take(&mut self.blocks[b].body);
            let mut keep = Vec::with_capacity(body.len());
            for i in body {
                let mut target = None::<usize>;
                let mut ok = placeable[i as usize];
                if ok {
                    for_each_operand(&self.insts[i as usize].op, |v| {
                        if let V::Inst(d) = v {
                            let db = def_block[d as usize];
                            if db == usize::MAX {
                                ok = false;
                            } else if target.is_none_or(|t| depth[db] > depth[t]) {
                                target = Some(db);
                            }
                        }
                    });
                }
                match target {
                    Some(to) if ok && to != b && loops[to] & !loops[b] == 0 => {
                        def_block[i as usize] = to;
                        // After everything there: its operands, and what
                        // moved up before it.
                        self.blocks[to].body.push(i);
                        changed = true;
                    }
                    _ => keep.push(i),
                }
            }
            self.blocks[b].body = keep;
        }
        // Equal instructions that now stand in one block, or one above the
        // other, are one.
        if changed {
            self.merge(REUSE, effects);
        }
        // Down: per instruction, the instructions that read it, and the
        // blocks that read it at their end (a branch, or a join of a block
        // below).
        let mut def_block = block_of(self);
        let mut readers: Vec<Vec<u32>> = vec![Vec::new(); self.insts.len()];
        let mut ends: Vec<Vec<usize>> = vec![Vec::new(); self.insts.len()];
        let mut stays = vec![false; self.insts.len()];
        for &b in &tree.order {
            for &p in &self.blocks[b].phis {
                if let Op::Phi(incoming) = &self.insts[p as usize].op {
                    for &(v, from) in incoming {
                        if let V::Inst(d) = v {
                            ends[d as usize].push(from);
                        }
                    }
                }
            }
            for &i in &self.blocks[b].body {
                let across = matches!(&self.insts[i as usize].op, Op::Call(f, args)
                    if !self.opt14_reads_own_lane(*f, args));
                for_each_operand(&self.insts[i as usize].op, |v| {
                    if let V::Inst(d) = v {
                        readers[d as usize].push(i);
                        if across {
                            stays[d as usize] = true;
                        }
                    }
                });
            }
            if let Some(Term::CondBr(V::Inst(c), ..)) = self.blocks[b].term {
                ends[c as usize].push(b);
            }
        }
        // Blocks from the bottom, instructions from the end: a reader has
        // its new place before what it reads looks for its own.
        for &b in tree.order.iter().rev() {
            let body = std::mem::take(&mut self.blocks[b].body);
            let mut keep = Vec::with_capacity(body.len());
            for &i in body.iter().rev() {
                let mut low = None::<usize>;
                let mut ok = placeable[i as usize] && !stays[i as usize];
                if ok {
                    let read_in = readers[i as usize].iter().map(|&r| def_block[r as usize]);
                    for u in ends[i as usize].iter().copied().chain(read_in) {
                        if u == usize::MAX || idom[u] == usize::MAX {
                            ok = false;
                            break;
                        }
                        low = Some(low.map_or(u, |l| common(l, u)));
                    }
                }
                let Some(low) = low.filter(|_| ok) else {
                    keep.push(i);
                    continue;
                };
                // From there up to the old place: the lowest block in the
                // fewest loops.
                let (mut best, mut at) = (low, low);
                while at != b {
                    let up = idom[at];
                    if up == at {
                        // The old place is not above the readers: it stays.
                        best = b;
                        break;
                    }
                    at = up;
                    if loops[at].count_ones() < loops[best].count_ones() {
                        best = at;
                    }
                }
                if best == b || loops[best] & !loops[b] != 0 {
                    keep.push(i);
                } else {
                    def_block[i as usize] = best;
                    // That block is done: the value goes first there,
                    // before its readers and before the readers that came
                    // down ahead of it.
                    self.blocks[best].body.insert(0, i);
                    changed = true;
                }
            }
            keep.reverse();
            self.blocks[b].body = keep;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::emit::bitcode::{Attr, pred};

    struct Kit {
        m: Module,
        b: usize,
    }

    fn kit() -> Kit {
        let mut m = Module::default();
        let void = m.void();
        let main_ty = m.func_ty(void, vec![]);
        m.ptr(main_ty);
        m.function("main", main_ty, None, true);
        let b = m.new_block();
        Kit { m, b }
    }

    /// The block whose body holds `v` (`usize::MAX`: none).
    fn values_block_of(m: &Module, v: V) -> usize {
        let V::Inst(id) = v else { return usize::MAX };
        (0..m.blocks.len())
            .find(|&b| m.blocks[b].body.contains(&id))
            .unwrap_or(usize::MAX)
    }

    /// `m` after [`Module::opt14_move_values`] and the [`REUSE`] that follows
    /// it, whatever share of it they make one.
    fn values_placed(mut m: Module) -> Module {
        let effects = m.effects();
        m.opt14_move_values(&effects);
        m.merge(REUSE, &effects);
        m.drop_dead_insts(&effects);
        m
    }

    /// Runs `m` from its entry with every load reading `input`, and gives
    /// what the stores wrote, in order. Integer code only; a value read
    /// before it is made and a division by zero panic.
    fn values_run(m: &Module, input: u32) -> Vec<u32> {
        let mut val: HashMap<u32, u32> = HashMap::new();
        let mut stored = Vec::new();
        let (mut at, mut from) = (0usize, usize::MAX);
        for _ in 0..10_000 {
            let get = |val: &HashMap<u32, u32>, v: V| match v {
                V::Inst(i) => *val
                    .get(&i)
                    .unwrap_or_else(|| panic!("%{i} read before it was made")),
                _ => m.int_value(v).expect("an integer constant") as u32,
            };
            let joined: Vec<(u32, u32)> = m.blocks[at]
                .phis
                .iter()
                .map(|&p| {
                    let Op::Phi(incoming) = &m.insts[p as usize].op else {
                        panic!("a join")
                    };
                    let way = incoming
                        .iter()
                        .find(|x| x.1 == from)
                        .expect("a value for the way in");
                    (p, get(&val, way.0))
                })
                .collect();
            val.extend(joined);
            for &i in &m.blocks[at].body {
                let r = match &m.insts[i as usize].op {
                    Op::Load(_) => input,
                    Op::Store(_, v) => {
                        stored.push(get(&val, *v));
                        continue;
                    }
                    Op::Bin(op, a, b) => {
                        let (a, b) = (get(&val, *a), get(&val, *b));
                        match op {
                            Bin::Add => a.wrapping_add(b),
                            Bin::Mul => a.wrapping_mul(b),
                            Bin::And => a & b,
                            Bin::Or => a | b,
                            Bin::Xor => a ^ b,
                            Bin::UDiv => a.checked_div(b).expect("a division by zero ran"),
                            other => panic!("not evaluated: {other:?}"),
                        }
                    }
                    Op::Cmp(p, a, b) => {
                        let (a, b) = (get(&val, *a), get(&val, *b));
                        u32::from(match *p {
                            pred::NE => a != b,
                            pred::EQ => a == b,
                            pred::IUGT => a > b,
                            pred::IULT => a < b,
                            other => panic!("predicate {other}"),
                        })
                    }
                    other => panic!("not evaluated: {other:?}"),
                };
                val.insert(i, r);
            }
            from = at;
            at = match m.blocks[at].term {
                Some(Term::Br(t)) => t,
                Some(Term::CondBr(c, t, f)) => {
                    if get(&val, c) != 0 {
                        t
                    } else {
                        f
                    }
                }
                _ => return stored,
            };
        }
        panic!("the module did not end");
    }

    struct ValuesTree {
        m: Module,
        /// `x + 1` in the two siblings.
        plus: [V; 2],
        /// The product of the loop's count one sibling alone reads.
        product: V,
        /// The division one sibling guards.
        quotient: V,
        /// What the latch makes of values from before the loop.
        before_loop: V,
        /// What the latch makes of the loop's count.
        in_loop: V,
        blocks: [usize; 7],
    }

    /// A search tree in a loop, as the console code has it. The entry reads
    /// `x`; the header counts `i` to 3; `test` makes a product of `i` that
    /// only `left` reads and branches on `x`'s low bit; `left` and `right`
    /// each make `x + 1` again (and `wide` more times a sum `x + 2`,
    /// `x + 3`, ... and its square, which they store), and `right`
    /// divides by `x` (it runs only where `x`
    /// is odd, so not zero); the latch stores what they joined plus a sum
    /// of `x` made in the loop; the exit stores `i`.
    fn values_tree(wide: u32) -> ValuesTree {
        let mut k = kit();
        let i32t = k.m.int(32);
        let ptr = k.m.global("varying", i32t, 3);
        let entry = k.b;
        let [header, test, left, right, latch, exit] = [(); 6].map(|()| k.m.new_block());
        let (zero, one, three, seven) = (k.m.i32(0), k.m.i32(1), k.m.i32(3), k.m.i32(7));
        let x = k.m.load(entry, ptr);
        k.m.terminate(entry, Term::Br(header));
        let i = k.m.phi(header, i32t);
        let more = k.m.cmp(header, pred::IULT, i, three);
        k.m.terminate(header, Term::CondBr(more, test, exit));
        let product = k.m.bin(test, Bin::Mul, i, seven);
        let low = k.m.bin(test, Bin::And, x, one);
        let odd = k.m.cmp(test, pred::NE, low, zero);
        k.m.terminate(test, Term::CondBr(odd, right, left));
        let side = |k: &mut Kit, b: usize| {
            let plus = k.m.bin(b, Bin::Add, x, one);
            for n in 0..wide {
                let step = k.m.i32(2 + n);
                let more = k.m.bin(b, Bin::Add, x, step);
                let twice = k.m.bin(b, Bin::Mul, more, more);
                k.m.store(b, ptr, twice);
            }
            plus
        };
        let plus_l = side(&mut k, left);
        let sum_l = k.m.bin(left, Bin::Add, plus_l, product);
        k.m.terminate(left, Term::Br(latch));
        let plus_r = side(&mut k, right);
        let quotient = k.m.bin(right, Bin::UDiv, seven, x);
        let sum_r = k.m.bin(right, Bin::Add, plus_r, quotient);
        k.m.terminate(right, Term::Br(latch));
        let joined = k.m.phi(latch, i32t);
        k.m.set_phi(joined, vec![(sum_l, left), (sum_r, right)]);
        let before_loop = k.m.bin(latch, Bin::Xor, x, three);
        let in_loop = k.m.bin(latch, Bin::Add, before_loop, i);
        let out = k.m.bin(latch, Bin::Add, joined, in_loop);
        k.m.store(latch, ptr, out);
        let next = k.m.bin(latch, Bin::Add, i, one);
        k.m.terminate(latch, Term::Br(header));
        k.m.set_phi(i, vec![(zero, entry), (next, latch)]);
        k.m.store(exit, ptr, i);
        k.m.terminate(exit, Term::Ret);
        ValuesTree {
            m: k.m,
            plus: [plus_l, plus_r],
            product,
            quotient,
            before_loop,
            in_loop,
            blocks: [entry, header, test, left, right, latch, exit],
        }
    }

    /// The `x + 1` both siblings make becomes one instruction above the
    /// loop its operand is outside of; the product one sibling reads goes
    /// down into it; a division stays behind its branch; what reads only
    /// values from before the loop is made before the loop and does not go
    /// back into it; what reads the loop's count stays in the loop.
    #[test]
    fn values_are_placed_once_between_their_operands_and_their_readers() {
        let t = values_tree(0);
        let [entry, _header, _test, left, right, latch, _exit] = t.blocks;
        let m = values_placed(t.m);
        let made: Vec<usize> = t
            .plus
            .iter()
            .map(|&v| values_block_of(&m, v))
            .filter(|&b| b != usize::MAX)
            .collect();
        assert_eq!(made, [entry], "one x + 1, above the loop");
        assert_eq!(
            values_block_of(&m, t.product),
            left,
            "read by one sibling: made there"
        );
        assert_eq!(
            values_block_of(&m, t.quotient),
            right,
            "a division stays behind its branch"
        );
        assert_eq!(
            values_block_of(&m, t.before_loop),
            entry,
            "not back into the loop"
        );
        assert_eq!(
            values_block_of(&m, t.in_loop),
            latch,
            "reads the loop's count"
        );
        m.write();
    }

    /// Placement is exact: for every input the stores write what they
    /// wrote without it. The division by `x` never runs where `x` is even
    /// (zero included), and no value is read before it is made.
    #[test]
    fn value_placement_stores_what_the_module_stored() {
        for wide in [0, 6] {
            let plain = values_tree(wide).m;
            let placed = values_placed(values_tree(wide).m);
            for input in (0..64).chain([u32::MAX, u32::MAX - 1, 0x8000_0000, 12345]) {
                let want = values_run(&plain, input);
                assert_eq!(
                    want.len(),
                    4 + 3 * wide as usize,
                    "three rounds and the exit"
                );
                assert_eq!(
                    values_run(&placed, input),
                    want,
                    "input {input}, wide {wide}"
                );
            }
        }
    }

    #[test]
    fn kept_placement_preserves_values_and_rejection_preserves_binary() {
        let before = values_tree(6).m;
        let mut kept = values_tree(6).m;
        let mut rejected = values_tree(6).m;
        assert!(kept.opt14_place_with_threshold(1, 5));
        assert!(!rejected.opt14_place());
        for input in [0, 1, 2, 7, u32::MAX, u32::MAX - 1, 0x8000_0000] {
            assert_eq!(values_run(&before, input), values_run(&kept, input));
        }
        assert_ne!(before.write(), kept.write());
        assert_eq!(before.write(), rejected.write());
    }

    #[test]
    fn undefined_and_lane_sensitive_instructions_cannot_move() {
        let mut k = kit();
        let i32t = k.m.int(32);
        let ptr = k.m.global("varying", i32t, 3);
        let unary_ty = k.m.func_ty(i32t, vec![i32t, i32t]);
        k.m.ptr(unary_ty);
        let derivative =
            k.m.function("dx.op.unary.f32", unary_ty, Some(Attr::ReadNone), false);
        let group_id =
            k.m.function("dx.op.groupId.i32", unary_ty, Some(Attr::ReadNone), false);
        let one = k.m.i32(1);
        let undef = k.m.undef(i32t);
        let x = k.m.load(k.b, ptr);
        let undef_add = k.m.bin(k.b, Bin::Add, x, undef);
        let unsafe_shift = k.m.bin(k.b, Bin::Shl, one, x);
        let bounded = k.m.bin(k.b, Bin::And, x, one);
        let safe_shift = k.m.bin(k.b, Bin::Shl, one, bounded);
        let ddx = k.m.i32(83);
        let deriv = k.m.call(k.b, derivative, vec![ddx, x]);
        let group = k.m.call(k.b, group_id, vec![one, x]);
        let effects = k.m.effects();
        let can_move = |value| {
            let V::Inst(index) = value else {
                panic!("not an instruction")
            };
            k.m.opt14_placeable(&effects, index)
        };
        for v in [x, undef_add, unsafe_shift, deriv, group] {
            assert!(!can_move(v));
        }
        assert!(can_move(safe_shift));
    }

    /// What a read of another lane reads does not go down: the product is
    /// made above a per-lane branch, by every lane, and read below it from
    /// a lane that may not have taken the branch. The same product read by
    /// this lane's own arithmetic goes down to its reader.
    #[test]
    fn value_placement_keeps_what_another_lane_reads_above_the_branch() {
        for across in [true, false] {
            let mut k = kit();
            let i32t = k.m.int(32);
            let ptr = k.m.global("varying", i32t, 3);
            let at_ty = k.m.func_ty(i32t, vec![i32t, i32t, i32t]);
            k.m.ptr(at_ty);
            let read_at = k.m.function(
                "dx.op.waveReadLaneAt.i32",
                at_ty,
                Some(Attr::NoUnwind),
                false,
            );
            let entry = k.b;
            let [then, end] = [(); 2].map(|()| k.m.new_block());
            let (zero, one, seven, code) = (k.m.i32(0), k.m.i32(1), k.m.i32(7), k.m.i32(117));
            let x = k.m.load(entry, ptr);
            let product = k.m.bin(entry, Bin::Mul, x, seven);
            let low = k.m.bin(entry, Bin::And, x, one);
            let c = k.m.cmp(entry, pred::NE, low, zero);
            k.m.terminate(entry, Term::CondBr(c, then, end));
            let read = if across {
                k.m.call(then, read_at, vec![code, product, zero])
            } else {
                k.m.bin(then, Bin::Add, product, one)
            };
            k.m.store(then, ptr, read);
            k.m.terminate(then, Term::Br(end));
            k.m.terminate(end, Term::Ret);
            let m = values_placed(k.m);
            let want = if across { entry } else { then };
            assert_eq!(values_block_of(&m, product), want, "across {across}");
            m.write();
        }
    }
}
