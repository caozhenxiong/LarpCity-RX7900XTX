//! XTX-specific placement applies only to new allocations. No eviction or
//! rebinding of a live object. Transfer counters are taken at their source.
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};
const MIB: u64 = 1 << 20;
static COUNTS: [AtomicU64; 21] = [const { AtomicU64::new(0) }; 21];
static LIVE: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
static LAST_LIMIT: AtomicU64 = AtomicU64::new(0);
static ARENAS: AtomicU64 = AtomicU64::new(0);
#[derive(Default)]
struct Policy {
    mirror: bool,
    upload: bool,
    order: bool,
    batch: bool,
}
fn policy() -> &'static Policy {
    static POLICY: OnceLock<Policy> = OnceLock::new();
    if let Some(p) = POLICY.get() {
        return p;
    }
    static OFF: Policy = Policy {
        mirror: false,
        upload: false,
        order: false,
        batch: false,
    };
    let Some(host) = crate::host::host_if_initialized() else {
        return &OFF;
    };
    POLICY.get_or_init(|| {
        let on = |key: &str| std::env::var(key).as_deref() == Ok("1");
        let p = Policy {
            mirror: on("LARP_OPT34_RESIDENT"),
            upload: on("LARP_OPT35_UPLOAD"),
            order: on("LARP_OPT37_ORDER"),
            batch: on("LARP_OPT39_BATCH"),
        };
        if (p.mirror || p.upload || p.order || p.batch)
            && !cfg!(feature = "diagnostics")
            && host.opt24_adapter()
        {
            tracing::info!(
                "Opt40 policy mirror={} upload={} order={} batch={}",
                p.mirror,
                p.upload,
                p.order,
                p.batch
            );
            p
        } else {
            Policy::default()
        }
    })
}
pub(crate) fn batch() -> bool {
    policy().batch
}
pub(crate) fn order() -> bool {
    policy().order
}
pub(crate) fn tally(i: usize, n: u64) {
    if n != 0 {
        COUNTS[i].fetch_add(n, Relaxed);
    }
}
fn capacity(used: u64, budget: u64, bytes: u64, pressure: bool) -> u64 {
    let projected = used.saturating_add(bytes.saturating_mul(2));
    if pressure || budget < 16 * 1024 * MIB || projected > budget / 10 * 7 {
        1024 * MIB
    } else if projected <= budget / 10 * 6 {
        2048 * MIB
    } else {
        1536 * MIB
    }
}
pub(crate) fn mirror_limit(bytes: u64, legacy: u64) -> u64 {
    if !policy().mirror {
        return legacy;
    }
    let Some(f) = crate::cardmem::figures() else {
        return legacy;
    };
    let cap = capacity(f.used, f.budget, bytes, crate::hostmem::pressure());
    LAST_LIMIT.store(cap, Relaxed);
    if cap == legacy {
        tally(14, 1);
    }
    cap
}
// Bound the cumulative trials. No one-off or CPU-readable allocations.
pub(crate) fn arena(bytes: u64, own: bool) -> bool {
    if own || !policy().upload || crate::hostmem::pressure() || !crate::host::host_ram_ok() {
        return false;
    }
    let Some(f) = crate::cardmem::figures() else {
        return false;
    };
    if capacity(f.used, f.budget, bytes, false) <= 1024 * MIB {
        return false;
    }
    ARENAS
        .fetch_update(Relaxed, Relaxed, |v| {
            v.checked_add(bytes).filter(|n| *n <= 64 * MIB)
        })
        .is_ok()
}
pub(crate) fn copies(c: &[u64], waits: [u64; 2]) {
    if crate::cardzones::sample::tag() != "Opt40" {
        return;
    }
    for i in 0..4 {
        tally(i, c[2 * i + 1]);
    }
    tally(4, waits[0]);
    tally(5, waits[1]);
}
pub(crate) fn card(c: &[u64; 10]) {
    if crate::cardzones::sample::tag() != "Opt40" {
        return;
    }
    for (i, &v) in c[..7].iter().enumerate() {
        tally(6 + i, v);
    }
    for (a, &v) in LIVE.iter().zip(&c[7..]) {
        a.store(v, Relaxed);
    }
}
pub(crate) fn report(report: u64) {
    let [
        heap,
        object,
        taken,
        pieces,
        orders,
        waits,
        up,
        ranges,
        compared,
        fetched,
        back,
        back_waits,
        back_us,
        promoted,
        guard,
        arena,
        fallback,
        covered,
        folded,
        reverse,
        slots,
    ] = COUNTS.each_ref().map(|v| v.swap(0, Relaxed));
    let [objects, live, before] = LIVE.each_ref().map(|v| v.load(Relaxed));
    let mapped = crate::shadow::MAPPED[0].load(Relaxed);
    let pressure = u8::from(crate::hostmem::pressure());
    let (used, budget) = crate::cardmem::last_figures().map_or((0, 0), |f| (f.used, f.budget));
    let last_limit = LAST_LIMIT.load(Relaxed);
    tracing::info!(
        "Opt40 memory report={report} heap={heap} object={object} taken={taken} pieces={pieces} orders={orders} waits={waits} up={up} ranges={ranges} compared={compared} fetched={fetched} back={back} back_waits={back_waits} back_us={back_us} objects={objects} live={live} before={before} mapped={mapped} promoted={promoted} guard={guard} arena={arena} fallback={fallback} covered={covered} folded={folded} reverse={reverse} slots={slots} pressure={pressure} used={used} budget={budget} last_limit={last_limit}"
    );
}
#[test]
fn opt34_headroom_and_twins_are_required() {
    let gib = 1024 * MIB;
    assert_eq!(capacity(12 * gib, 23 * gib, 8 * MIB, false), 2 * gib);
    assert_eq!(capacity(14 * gib, 23 * gib, 8 * MIB, false), 1536 * MIB);
    assert_eq!(capacity(14 * gib, 23 * gib, 8 * MIB, true), gib);
    assert_eq!(capacity(12 * gib, 15 * gib, 8 * MIB, false), gib);
    assert_eq!(capacity(16 * gib, 23 * gib, 100 * MIB, false), gib);
    assert_eq!(capacity(1, gib, u64::MAX, false), gib);
}
#[cfg(test)]
mod transfer;
