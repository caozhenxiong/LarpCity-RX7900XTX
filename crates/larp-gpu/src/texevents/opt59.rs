//! Opt59 trial. A storage worker may create a private COPY_DEST resource
//! for a real mip upload. Only the upload carries it and only the original
//! first-use path publishes it. The producer never owns Hosted::made.
//! Keep the switch only while testing paired frame time and memory cost.

use super::{Hosted, ID3D12Resource};
use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

mod opt61;
mod opt63;
pub use opt61::{begin_opt61, drain_opt61, finish_opt61};
pub(crate) use opt61::Publisher;

const MIB: u64 = 1 << 20;
const MAX_TEXTURE: u64 = 4 * MIB;
const MAX_BYTES: u64 = 64 * MIB;
pub(crate) const MAX_COUNT: u64 = 128;
const ONE: u64 = 1 << 32;
const MASK: u64 = ONE - 1;
static LIVE: AtomicU64 = AtomicU64::new(0);

fn enabled() -> bool {
    static ACTIVE: OnceLock<bool> = OnceLock::new();
    if let Some(&on) = ACTIVE.get() {
        return on;
    }
    let Some(host) = crate::host::host_if_initialized() else {
        return false;
    };
    *ACTIVE.get_or_init(|| {
        cfg!(windows)
            && !cfg!(feature = "diagnostics")
            && std::env::var("LARP_OPT59_PREPARE").as_deref() == Ok("1")
            && host.opt24_adapter()
    })
}

// Count and bytes are a single admission decision across all storage lanes.
// Charge the default alignment, even when D3D12MA succeeds at 4 KiB.
fn reserve(live: &AtomicU64, bytes: u64) -> bool {
    if !(1..=MAX_TEXTURE).contains(&bytes) {
        opt63::limited(opt63::Limit::Size);
        return false;
    }
    let result = live.fetch_update(Relaxed, Relaxed, |old| {
        if old >> 32 >= MAX_COUNT || (old & MASK) + bytes > MAX_BYTES {
            return None;
        }
        Some(old + ONE + bytes)
    });
    match result {
        Ok(_) => true,
        Err(old) => {
            opt63::limited(if old >> 32 >= MAX_COUNT { opt63::Limit::Count } else { opt63::Limit::Bytes });
            false
        }
    }
}

fn room(commit: Option<(u64, u64)>, vram: Option<(u64, u64)>, ram_ok: bool) -> bool {
    // Preserve 512 MiB of system headroom plus the staging cap and one
    // allocator block. Respect cardmem's existing safety margin as well.
    let reserve = MAX_BYTES + crate::texheap::BLOCK;
    ram_ok
        && commit.is_some_and(|(used, limit)| limit.saturating_sub(used) >= 512 * MIB + reserve)
        && vram.is_some_and(|(used, target)| target.saturating_sub(used) >= reserve)
}

fn headroom() -> bool {
    // A bounded-age budget sample, never a wait for another storage lane.
    // A stale or missing sample, or a refresh in progress, declines admission.
    static CHECK: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms();
    let old = CHECK.load(Relaxed);
    if old == u64::MAX {
        return false;
    }
    if now < old >> 1 {
        return old & 1 != 0;
    }
    if CHECK
        .compare_exchange(old, u64::MAX, Relaxed, Relaxed)
        .is_err()
    {
        return false;
    }
    let ok = room(
        crate::host::system_commit(),
        crate::cardmem::figures().map(|f| (f.used, f.target())),
        crate::host::host_ram_ok(),
    ) && crate::cardmem::may_grow(MAX_BYTES + crate::texheap::BLOCK);
    CHECK.store(((now + 16) << 1) | u64::from(ok), Relaxed);
    ok
}

struct Claim {
    owner: Arc<Hosted>,
    bytes: u64,
}
impl Drop for Claim {
    fn drop(&mut self) {
        if self.bytes != 0 {
            LIVE.fetch_sub(ONE + self.bytes, Relaxed);
        }
        self.owner.preparing.store(false, Relaxed);
    }
}

/// The queued upload has sole ownership. Cell permits a one-time move
/// through the recording loop's shared borrow. No COM AddRef on adoption.
pub(crate) struct Prepared {
    texture: Cell<Option<(ID3D12Resource, u64)>>,
    claim: Claim,
    timing: opt63::Timing,
}

fn take_for<T, R>(owner: &T, requesting: &T, resource: &Cell<Option<R>>) -> Option<R> {
    if std::ptr::eq(owner, requesting) {
        resource.take()
    } else {
        None
    }
}

impl Prepared {
    pub(crate) fn queued(&mut self) {
        self.timing.queued();
    }

    pub(super) fn take(&self, requesting: &Hosted) -> Option<(ID3D12Resource, u64)> {
        let pair = take_for(&*self.claim.owner, requesting, &self.texture)?;
        self.timing.adopted();
        HITS.fetch_add(1, Relaxed);
        Some(pair)
    }
}

impl Drop for Prepared {
    fn drop(&mut self) {
        if self.texture.get_mut().is_some() {
            // Never published or referenced on a list. The normal resource,
            // if any, is still retired by Hosted after its last GPU use.
            DISCARDED.fetch_add(1, Relaxed);
            opt63::discard(self.claim.owner.made.get().is_some());
        }
    }
}

pub(crate) fn prepare_upload(into: &Arc<Hosted>, output: &mut Option<Box<Prepared>>) -> Option<Publisher<'static>> {
    if !enabled() {
        return None;
    }
    CANDIDATES.fetch_add(1, Relaxed);
    let publisher = if opt61::enabled() {
        let Some(permit) = opt61::publisher() else {
            opt63::closed();
            return None;
        };
        Some(permit)
    } else {
        None
    };
    *output = prepare(into);
    if output.is_some() { publisher } else { None }
}

fn prepare(into: &Arc<Hosted>) -> Option<Box<Prepared>> {
    if into.made.get().is_some() {
        READY.fetch_add(1, Relaxed);
        return None;
    }
    if into.preparing.swap(true, Relaxed) {
        BUSY.fetch_add(1, Relaxed);
        return None;
    }
    let start = crate::host::now_us();
    let result = stage(Claim {
        owner: into.clone(),
        bytes: 0,
    });
    PRODUCER_US.fetch_add(crate::host::now_us().saturating_sub(start), Relaxed);
    result
}

fn stage(mut claim: Claim) -> Option<Box<Prepared>> {
    let allowed = if opt63::enabled() { opt63::headroom() } else { headroom() };
    if !allowed {
        PRESSURE.fetch_add(1, Relaxed);
        return None;
    }
    let host = crate::host::host_if_initialized()?;
    let owner = &claim.owner;
    // SAFETY: the same immutable description used to compute the footprints,
    // on the actual device, before the allocator tries a smaller alignment.
    let bytes = unsafe {
        host.device
            .GetResourceAllocationInfo(0, &[owner.desc])
            .SizeInBytes
    };
    if !reserve(&LIVE, bytes) {
        LIMITED.fetch_add(1, Relaxed);
        return None;
    }
    claim.bytes = bytes;
    if owner.made.get().is_some() {
        READY.fetch_add(1, Relaxed);
        return None;
    }
    ATTEMPTED.fetch_add(1, Relaxed);
    let mut query = 0;
    let start = opt63::start();
    let pair = owner.allocate_texture(crate::opt56::diagnose(), &mut query);
    let timing = opt63::Timing::created(start);
    PRODUCER_QUERY_US.fetch_add(query, Relaxed);
    let Some(pair) = pair.filter(|(_, actual)| (1..=bytes).contains(actual)) else {
        // Do not negative-cache speculative failures. First use retries.
        FAILED.fetch_add(1, Relaxed);
        return None;
    };
    STAGED.fetch_add(1, Relaxed);
    STAGED_BYTES.fetch_add(pair.1, Relaxed);
    let result = Prepared {
        texture: Cell::new(Some(pair)),
        claim,
        timing,
    };
    // A real request may have raced us. Drop immediately on the worker
    // if already known. Otherwise OnceLock arbitrates at normal first use.
    if result.claim.owner.made.get().is_some() {
        return None;
    }
    Some(Box::new(result))
}

macro_rules! counters {
    ($($name:ident),+ $(,)?) => { $(static $name: AtomicU64 = AtomicU64::new(0);)+ };
}

counters!(
    CANDIDATES,
    READY,
    BUSY,
    PRESSURE,
    LIMITED,
    ATTEMPTED,
    FAILED,
    STAGED,
    STAGED_BYTES,
    HITS,
    DISCARDED,
    PRODUCER_US,
    PRODUCER_QUERY_US,
    MIP_INIT,
    MIP_US,
    MIP_QUERY_US,
    MIP_RACES,
    MIP_RACE_US,
    OTHER_INIT,
    OTHER_US,
    OTHER_QUERY_US,
    OTHER_RACES,
    OTHER_RACE_US,
    MIP_FAILED,
    OTHER_FAILED,
);

pub(super) fn initialized(mip: bool, us: u64, query: u64, failed: bool) {
    let (count, elapsed, queries, failures) = if mip {
        (&MIP_INIT, &MIP_US, &MIP_QUERY_US, &MIP_FAILED)
    } else {
        (&OTHER_INIT, &OTHER_US, &OTHER_QUERY_US, &OTHER_FAILED)
    };
    count.fetch_add(1, Relaxed);
    elapsed.fetch_add(us, Relaxed);
    queries.fetch_add(query, Relaxed);
    if failed {
        failures.fetch_add(1, Relaxed);
    }
}

pub(super) fn raced(mip: bool, us: u64) {
    let (count, elapsed) = if mip {
        (&MIP_RACES, &MIP_RACE_US)
    } else {
        (&OTHER_RACES, &OTHER_RACE_US)
    };
    count.fetch_add(1, Relaxed);
    elapsed.fetch_add(us, Relaxed);
}

/// Worker and submission counters cross windows. Hits and discards refer to
/// consumption of a staged resource, possibly created in an earlier window.
pub(crate) fn report(report: u64) {
    opt61::report(report);
    opt63::report(report);
    let live = LIVE.load(Relaxed);
    let take = |v: &AtomicU64| v.swap(0, Relaxed);
    tracing::info!(
        "Opt59 prepare report={report} enabled={} candidates={} ready={} busy={} pressure={} limited={} \
         attempted={} failed={} staged={} staged_bytes={} hits={} discarded={} live={} live_bytes={} \
         producer_us={} producer_query_us={} mip_init={} mip_us={} mip_query_us={} mip_races={} mip_race_us={} \
         other_init={} other_us={} other_query_us={} other_races={} other_race_us={} mip_failed={} other_failed={} sampled={}",
        u8::from(enabled()),
        take(&CANDIDATES),
        take(&READY),
        take(&BUSY),
        take(&PRESSURE),
        take(&LIMITED),
        take(&ATTEMPTED),
        take(&FAILED),
        take(&STAGED),
        take(&STAGED_BYTES),
        take(&HITS),
        take(&DISCARDED),
        live >> 32,
        live & MASK,
        take(&PRODUCER_US),
        take(&PRODUCER_QUERY_US),
        take(&MIP_INIT),
        take(&MIP_US),
        take(&MIP_QUERY_US),
        take(&MIP_RACES),
        take(&MIP_RACE_US),
        take(&OTHER_INIT),
        take(&OTHER_US),
        take(&OTHER_QUERY_US),
        take(&OTHER_RACES),
        take(&OTHER_RACE_US),
        take(&MIP_FAILED),
        take(&OTHER_FAILED),
        u8::from(crate::opt56::diagnose())
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt59_combined_limits_and_refunds() {
        let live = AtomicU64::new(0);
        for bad in [0, u64::MAX, MAX_TEXTURE + 1] {
            assert!(!reserve(&live, bad));
        }
        for _ in 0..MAX_BYTES / MAX_TEXTURE {
            assert!(reserve(&live, MAX_TEXTURE));
        }
        assert!(!reserve(&live, 1));
        live.fetch_sub(ONE + MAX_TEXTURE, Relaxed);
        assert!(reserve(&live, MAX_TEXTURE));
        live.store(0, Relaxed);
        for _ in 0..MAX_COUNT {
            assert!(reserve(&live, 4096));
        }
        assert!(!reserve(&live, 1));
    }

    #[test]
    fn opt59_unknown_or_low_budget_falls_back() {
        let normal = Some((0, 1024 * MIB));
        assert!(room(normal, normal, true));
        assert!(!room(Some((0, 351 * MIB)), normal, true));
        assert!(!room(normal, Some((0, MAX_BYTES)), true));
        assert!(!room(None, normal, true));
        assert!(!room(normal, None, true));
        assert!(!room(normal, normal, false));
    }

    #[test]
    fn opt59_only_matching_first_consumer_can_adopt() {
        let a = Arc::new(5u8);
        let b = Arc::new(5u8);
        let private = Cell::new(Some(47));
        assert_eq!(take_for(&*a, &*b, &private), None);
        let made = OnceLock::new();
        assert_eq!(*made.get_or_init(|| take_for(&*a, &*a, &private)), Some(47));
        assert_eq!(take_for(&*a, &*a, &private), None);

        // An earlier demand wins. The staged resource remains private.
        private.set(Some(53));
        assert_eq!(*made.get_or_init(|| take_for(&*a, &*a, &private)), Some(47));
        assert_eq!(private.get(), Some(53));
    }

    #[test]
    #[ignore = "run alone on RX 7900 XTX with LARP_OPT59_PREPARE=1"]
    fn opt59_real_texture_adoption_cancel_and_first_use() {
        use super::super::{Maker, handle_shape};
        larp_core::logging::init();
        let _host = crate::host::host().expect("D3D12");
        assert!(enabled());
        for width in [64, 256] {
            // One slice and one level of synthetic RGBA8. Exercise small
            // and ordinary texture alignments without any title resources.
            let key = [3, 0, 0, 0, width, 0, width, 0x10001, 28, 1, 0, 0, 0, 0];
            let shape = handle_shape(&key, 0).expect("shape");
            let into = Hosted::for_handle(&shape).expect("host description");
            let canceled = prepare(&into).expect("admitted");
            assert!(into.made.get().is_none());
            assert!(prepare(&into).is_none());
            drop(canceled);
            assert_eq!(LIVE.load(Relaxed), 0);
            assert!(!into.preparing.load(Relaxed));
            let mut pending = prepare(&into).expect("retry after cancellation");
            let (resource, bytes) = pending.texture.get_mut().as_ref().unwrap().clone();
            assert_eq!(into.mip_texture(Some(&pending)), Some(&resource));
            assert_eq!(into.bytes(), Some(bytes));
            assert!(!into.ready());
            drop(pending);
            assert_eq!(LIVE.load(Relaxed), 0);
            assert_eq!(into.texture(Maker::Slot), Some(&resource));
            assert!(prepare(&into).is_none());

            let early = Hosted::for_handle(&shape).unwrap();
            let private = prepare(&early).expect("race candidate");
            let actual = early.texture(Maker::Slot).expect("earlier demand");
            assert_eq!(early.mip_texture(Some(&private)), Some(actual));
            drop(private);
            assert_eq!(LIVE.load(Relaxed), 0);
        }
        assert_eq!(HITS.load(Relaxed), 2);
        assert_eq!(DISCARDED.load(Relaxed), 4);
        report(1);
    }
}
