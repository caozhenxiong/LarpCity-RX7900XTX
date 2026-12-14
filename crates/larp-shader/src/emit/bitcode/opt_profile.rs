//! Opt14--16. Only profiles whose native code was evaluated on gfx1100.
//! Decisions are part of the hashed translator sources. No runtime switch
//! can turn on the offline experiments or invalidate a cache anonymously.
use super::{Module, opt03, opt09};
use crate::emit;
use std::cell::Cell;

const SHARED: u8 = 1;
const LEGACY: u8 = 2;
const PRESSURE: u8 = 4;
thread_local! { static ACTIVE: Cell<u8> = const { Cell::new(0) }; }

pub(crate) struct Scope(u8);
impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.set(self.0);
    }
}

fn selected(key: u64, compute: bool) -> u8 {
    match (key, compute) {
        (0x39f0e9aeb156a61c, true) => SHARED | LEGACY | PRESSURE,
        (0x2dc364df5d3278b8, true) => LEGACY | PRESSURE,
        // Scheduling increased ISA size on 60aa and 8bbc. Leave 8bbc and
        // 6318 entirely unchanged. See rx7900xtx/opt16 for native A/B data.
        (0x60aa3af524b8e3d4 | 0x59b1ba494f18c894 | 0x43e24028d4a1faef, false) => LEGACY,
        _ => 0,
    }
}

#[cfg(test)]
thread_local! { static EXPERIMENT: Cell<Option<u8>> = const { Cell::new(None) }; }

pub(crate) fn enter(c: &crate::Container<'_>) -> Scope {
    let mut plan = 0;
    if opt03::opt03_device() && (opt03::enabled() || super::opt10::enabled()) {
        let key = emit::by_hash::hash(c);
        let compute = c
            .part(crate::FourCC::DXIL)
            .is_some_and(|part| opt09::compute_header(part.data));
        plan = selected(key, compute);
        #[cfg(test)]
        if let Some(flags) = EXPERIMENT.get() {
            plan = flags
                & if compute && key == 0x39f0e9aeb156a61c {
                    SHARED | LEGACY | PRESSURE
                } else {
                    LEGACY | PRESSURE
                };
        }
    }
    Scope(ACTIVE.replace(plan))
}

pub(crate) fn finish(m: &mut Module, passes: u32) {
    let plan = ACTIVE.get();
    if plan == 0 || passes != super::opt::MODULE {
        return;
    }
    let placed = plan & SHARED != 0 && m.opt14_place();
    let legacy = if plan & LEGACY != 0 {
        m.opt15_legacy()
    } else {
        0
    };
    if legacy > 0 {
        m.optimise(passes);
    }
    let scheduled = if plan & PRESSURE != 0 {
        m.opt16_pressure()
    } else {
        0
    };
    #[cfg(test)]
    if EXPERIMENT.get().is_some() {
        print!(" shared={placed} legacy={legacy} moved={scheduled}");
    }
    let _ = (placed, scheduled);
}

#[test]
fn opt16_scope_keeps_shared_placement_off_other_stages() {
    assert_eq!(selected(0x39f0e9aeb156a61c, false), 0);
    assert_eq!(selected(0x39f0e9aeb156a61c, true) & SHARED, SHARED);
    assert_eq!(selected(0x6318f669e4f17d65, false), 0);
    assert_eq!(selected(0x8bbcbda6008eaa37, true), 0);
    assert_eq!(selected(0x60aa3af524b8e3d4, false), LEGACY);
    assert_eq!(selected(0x2dc364df5d3278b8, true), LEGACY | PRESSURE);
    assert_eq!(selected(0x2dc364df5d3278b8, false), 0);
    assert_eq!(selected(u64::MAX, true), 0);
    assert_eq!(selected(u64::MAX, false), 0);
}

// A private offline fixture. The variant mask exists only in this ignored
// test. Translate directly, bypassing both runtime caches, in its own process.
#[test]
#[ignore = "requires a copied local catalog and a private output directory"]
fn opt16_export_variants() {
    use std::{collections::HashSet, fs, path::PathBuf};
    let out = PathBuf::from(std::env::var_os("RX_VARIANT_OUT").unwrap());
    let src = PathBuf::from(std::env::var_os("RX_VARIANT_CATALOG").unwrap());
    let catalog = fs::read(src).unwrap();
    let mut records = &catalog[8..];
    let mut targets = HashSet::from([
        "39f0e9aeb156a61c",
        "2dc364df5d3278b8",
        "8bbcbda6008eaa37",
        "60aa3af524b8e3d4",
        "6318f669e4f17d65",
        "59b1ba494f18c894",
        "43e24028d4a1faef",
    ]);
    let other = std::env::var_os("RX_VARIANT_OTHER").is_some();
    emit::set_host_amd(!other);
    emit::set_host_max_wave(if other { 32 } else { 64 });
    emit::set_view_heap_limit(999_999);
    emit::set_view_title_limit(606_782);
    while !records.is_empty() && !targets.is_empty() {
        let size = u32::from_le_bytes(records[..4].try_into().unwrap()) as usize;
        let blob = &records[4..4 + size];
        let hex = blake3::hash(blob).to_hex();
        let hash = &hex[..16];
        records = &records[4 + size..];
        if !targets.remove(hash) {
            continue;
        }
        let mut interface = None;
        let mut before = None;
        for (variant, flags) in [
            ("before", Some(0)),
            ("placed", Some(SHARED)),
            ("legacy", Some(LEGACY)),
            ("pressure", Some(PRESSURE)),
            ("dual", Some(LEGACY | PRESSURE)),
            ("ordered", Some(SHARED | PRESSURE)),
            ("all", Some(SHARED | LEGACY | PRESSURE)),
            ("shipping", None),
        ] {
            if (other && !matches!(variant, "before" | "shipping"))
                || (hash != "39f0e9aeb156a61c" && matches!(variant, "placed" | "ordered" | "all"))
            {
                continue;
            }
            EXPERIMENT.set(flags);
            print!("{variant} {hash}");
            let mut shader = emit::translate(blob).unwrap();
            EXPERIMENT.set(None);
            let code = std::mem::take(&mut shader.dxil);
            let signature = format!("{shader:?}");
            let code_hash = blake3::hash(&code);
            println!(" {:?} {} {code_hash}", shader.stage, code.len());
            assert_eq!(
                interface.get_or_insert_with(|| signature.clone()),
                &signature
            );
            if other {
                assert_eq!(*before.get_or_insert(code_hash), code_hash);
            }
            let dir = out.join(variant);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(format!("{hash}.{:?}.dxil", shader.stage)), code).unwrap();
        }
    }
    assert!(targets.is_empty(), "{targets:?}");
}
