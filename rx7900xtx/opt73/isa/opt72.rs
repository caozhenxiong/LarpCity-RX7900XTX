//! Opt72 private compiler fixture. Only the isolated test build loads this module.
use super::{Bin, Const, Module, Op, V};
use crate::emit;
use std::cell::Cell;
use std::fs;
use std::path::PathBuf;

thread_local! { static MODE: Cell<u8> = const {Cell::new(0)}; }

const GUEST: &str = "919bafe017d595121b7f69aae7e8d855a1b74ad5b4ab3383c99fb5aa107572fe";
const CANDIDATE: &str = "7b2597ead04731e61e5038a86f79ec6f2f26e0265e9d30f7c63692580f5529d2";
const BASE: &str = "d62e550f32252606afd2ff5d44948065b5465cf2b83182c9c98c4a358902f4a4";

// The clamp's operands, including the opcode, are part of the equality key.
// Only the integer byte address is shared. Handles, reads and branch masks
// remain in the original blocks, even for the host's private t252 table.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Address {
    base: V,
    offset: V,
    clamp: u32,
    opcode: V,
    limit: V,
}

fn address(m: &Module, idx: u32) -> Option<Address> {
    let call = |i: u32| match &m.insts[i as usize].op {
        Op::Call(f, args) => Some((*f, args.as_slice())),
        _ => None,
    };
    let (load, [op, _, V::Inst(c), V::Const(undef), _, _]) = call(idx)? else {
        return None;
    };
    if !matches!(
        m.funcs[load as usize].name.as_str(),
        "dx.op.rawBufferLoad.f32" | "dx.op.rawBufferLoad.i32"
    ) || m.int_k(*op) != Some((32, 139))
        || m.consts[*undef as usize].1 != Const::Undef
    {
        return None;
    }
    let (clamp, [opcode, V::Inst(id), limit]) = call(*c)? else {
        return None;
    };
    if m.funcs[clamp as usize].name != "dx.op.binary.i32"
        || m.int_k(*opcode) != Some((32, 40))
        || m.int_k(*limit) != Some((32, 0x7fff_ffc0))
    {
        return None;
    }
    let Op::Bin(Bin::Add, base @ V::Inst(_), offset) = m.insts[*id as usize].op else {
        return None;
    };
    let (32, _) = m.int_k(offset)? else {
        return None;
    };
    Some(Address {
        base,
        offset,
        clamp,
        opcode: *opcode,
        limit: *limit,
    })
}

// Every chosen address is UMin(wrapping_add(ssa, literal), 0x7fff_ffc0).
// Put the exact expression at the closest common dominator, above the
// original reads, below its already-computed SSA input. No speculative read,
// lane operation, division, undefined shift or floating-point reassociation.
fn reuse(m: &mut Module, threshold: usize) -> usize {
    use std::collections::BTreeMap;
    let tree = m.dominator_tree();
    let mut parent = vec![0; m.blocks.len()];
    let mut depth = vec![0; m.blocks.len()];
    let mut by_key = BTreeMap::<Address, Vec<(usize, u32)>>::new();
    let mut owner = vec![usize::MAX; m.insts.len()];
    for &b in &tree.order {
        for &child in &tree.children[b] {
            parent[child] = b;
            depth[child] = depth[b] + 1;
        }
        for &i in m.blocks[b].phis.iter().chain(&m.blocks[b].body) {
            owner[i as usize] = b;
            if let Some(k) = address(m, i) {
                by_key.entry(k).or_default().push((b, i));
            }
        }
    }
    let common = |mut a: usize, mut b: usize| {
        while a != b {
            if depth[a] >= depth[b] {
                a = parent[a];
            } else {
                b = parent[b];
            }
        }
        a
    };
    let mut saved = 0;
    for (k, uses) in by_key {
        if uses.len() < threshold {
            continue;
        }
        let b = uses.iter().map(|&(b, _)| b).reduce(common).unwrap();
        let V::Inst(source) = k.base else {
            continue;
        };
        let at = owner[source as usize];
        if at == usize::MAX || common(at, b) != at || uses.iter().any(|&(u, _)| u == b) {
            continue;
        }
        let sum = m.bin(b, Bin::Add, k.base, k.offset);
        let address = m.call(b, V::Func(k.clamp), vec![k.opcode, sum, k.limit]);
        saved += uses.len() - 1;
        for (_, i) in uses {
            let Op::Call(_, args) = &mut m.insts[i as usize].op else {
                unreachable!()
            };
            args[2] = address;
        }
    }
    saved
}

pub(crate) fn finish(m: &mut Module, passes: u32) {
    let mode = MODE.get();
    if mode == 0 || passes != super::MODULE || !emit::opt03_device() {
        return;
    }
    let reused = match mode {
        4 => 0, // control: existing Opt09 address bounds only
        6 => reuse(m, 2),
        14 => reuse(m, 3),
        22 => reuse(m, 4),
        _ => unreachable!(),
    };
    let unclamped = m.opt09_raw_addresses();
    if mode == 22 {
        assert_eq!((reused, unclamped), (10, 77));
    }
    if reused + unclamped > 0 {
        m.optimise(super::DEAD);
    }
    println!("reused={reused} unclamped={unclamped}");
}

#[test]
#[ignore = "private Opt70 catalog required"]
fn opt72_export() {
    let directory = PathBuf::from(std::env::var_os("RX_OUTPUT").unwrap());
    let catalog = fs::read(std::env::var_os("RX_CATALOG").unwrap()).unwrap();
    let mut records = &catalog[8..];
    let mut selected = None;
    while !records.is_empty() {
        let size = u32::from_le_bytes(records[..4].try_into().unwrap()) as usize;
        let blob = &records[4..4 + size];
        records = &records[4 + size..];
        let id = blake3::hash(blob).to_hex();
        if id.as_str() == GUEST {
            println!("guest={id}");
            assert!(selected.replace(blob).is_none());
        }
    }
    let blob = selected.unwrap();
    emit::set_view_heap_limit(999_999);
    emit::set_view_title_limit(606_782);
    for amd in [true, false] {
        emit::set_host_amd(amd);
        emit::set_host_max_wave(if amd { 64 } else { 32 });
        let mut signature = None;
        let mut before = None;
        for mode in [0, 4, 6, 14, 22] {
            MODE.set(mode);
            let mut shader = emit::translate(blob).unwrap();
            MODE.set(0);
            let dxil = std::mem::take(&mut shader.dxil);
            let metadata = format!("{shader:?}");
            assert_eq!(signature.get_or_insert_with(|| metadata.clone()), &metadata);
            let digest = blake3::hash(&dxil);
            println!("amd={amd} mode={mode} bytes={} dxil={digest}", dxil.len());
            if amd {
                if mode == 0 {
                    assert_eq!(digest.to_hex().as_str(), BASE);
                } else if mode == 22 {
                    assert_eq!(digest.to_hex().as_str(), CANDIDATE);
                }
                fs::write(directory.join(format!("mode-{mode}.dxil")), dxil).unwrap();
            } else {
                assert_eq!(*before.get_or_insert(digest), digest);
            }
        }
    }
}
