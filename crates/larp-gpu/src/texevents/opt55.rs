//! Opt50: dedicated pages for mip changes. An Arc pin protects a CPU write
//! and follows the upload into the ordered OPS queue. Skips, cancellation
//! and failed detile just drop it. Before sending, mips_send publishes the
//! graphics fence that covers the list. Neither condition alone frees a page.

use super::{ARENA, Arena, Cut, Late, Made, OWN_UPLOAD, PLACEMENT, Want};
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
    mpsc,
};
use std::time::{Duration, Instant};

const MAX_PAGES: usize = 4;
const MIB: u64 = 1 << 20;

// Arc::get_mut is our exclusive generation boundary. This is a private
// lifetime token, independent of COM references retained by other layers.
#[derive(Clone, Default)]
pub(crate) struct PageLease(Arc<AtomicU64>);

impl PageLease {
    pub(crate) fn graphics_use(&self, next: u64) {
        self.0.fetch_max(next, Relaxed);
    }

    fn reusable(&mut self, completed: u64) -> bool {
        Arc::get_mut(&mut self.0).is_some_and(|last| *last.get_mut() <= completed)
    }
}

struct Page {
    arena: Arena,
    pin: PageLease,
    touched: u64,
}

// SAFETY: the mutex serializes cuts and the only external writes are to
// disjoint ranges pinned by PageLease. The mapped D3D resource is free-threaded.
unsafe impl Send for Page {}
static PAGES: Mutex<Vec<Page>> = Mutex::new(Vec::new());

fn cap(headroom: u64, pressure: bool) -> usize {
    // Allow a 128 MiB heap step while keeping 512 MiB commit in reserve.
    // Shrink to two pages under ordinary pressure and none at the floor.
    if headroom < 640 * MIB {
        0
    } else if pressure || headroom < 1024 * MIB {
        2
    } else {
        MAX_PAGES
    }
}

fn completed() -> u64 {
    crate::host::host_if_initialized().map_or(0, |host| host.mip_completed55())
}

fn maintain(requested: bool) {
    let pressure = crate::hostmem::pressure();
    let headroom =
        crate::host::system_commit().map_or(0, |(used, limit)| limit.saturating_sub(used));
    let limit = if crate::host::host_ram_ok() {
        cap(headroom, pressure)
    } else {
        0
    };
    let done = completed();
    let now = crate::host::now_ms();
    let mut retired = Vec::new();
    let make = {
        let mut pages = PAGES.lock().unwrap_or_else(|e| e.into_inner());
        let mut i = 0;
        while i < pages.len() {
            let cold = now.saturating_sub(pages[i].touched) >= if pressure { 1000 } else { 5000 };
            if (cold || pages.len() > limit) && pages[i].pin.reusable(done) {
                retired.push(pages.swap_remove(i));
            } else {
                i += 1;
            }
        }
        requested
            && pages.len() < limit
            && !pages
                .iter_mut()
                .any(|p| p.arena.used <= ARENA - OWN_UPLOAD || p.pin.reusable(done))
    };
    let sample = crate::opt55::enabled(48);
    if sample {
        TRIMS.fetch_add(retired.len() as u64, Relaxed);
        if requested && limit < MAX_PAGES {
            PRESSURE.fetch_add(1, Relaxed);
        }
    }
    drop(retired); // release driver resources outside the pool lock
    if !make {
        return;
    }
    // One background producer. No pool, MIPS, event or submission lock here.
    let began = Instant::now();
    let (made, detail) = measure_make(Want::Arena, sample);
    if sample {
        Source::Page.make(began.elapsed().as_micros() as u64, ARENA, detail);
    }
    if let Some(Made::Arena(arena)) = made {
        let page = Page {
            arena,
            pin: PageLease::default(),
            touched: crate::host::now_ms(),
        };
        PAGES.lock().unwrap_or_else(|e| e.into_inner()).push(page);
    }
}

fn ask(now: u64) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    static REFILL: OnceLock<Option<mpsc::SyncSender<()>>> = OnceLock::new();
    let next = NEXT.load(Relaxed);
    if now < next
        || NEXT
            .compare_exchange(next, now + 32, Relaxed, Relaxed)
            .is_err()
    {
        return;
    }
    let sender = REFILL.get_or_init(|| {
        let (send, receive) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("larp-mip-pages".into())
            .spawn(move || {
                loop {
                    match receive.recv_timeout(Duration::from_secs(1)) {
                        Ok(()) => maintain(true),
                        Err(mpsc::RecvTimeoutError::Timeout) => maintain(false),
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .ok()
            .map(|_| send)
    });
    if let Some(sender) = sender {
        let _ = sender.try_send(());
    }
}

fn fit(pages: &[Page], size: u64) -> Option<usize> {
    pages.iter().position(|p| p.arena.used + size <= ARENA)
}

/// No page available? Use the original upload path while the worker refills.
pub(super) fn cut(len: u64) -> Option<(Cut, Option<PageLease>)> {
    if len == 0 || len > OWN_UPLOAD {
        return None;
    }
    let now = crate::host::now_ms();
    let sample = crate::opt55::enabled(48);
    let size = len.next_multiple_of(PLACEMENT);
    let mut pages = PAGES.lock().unwrap_or_else(|e| e.into_inner());
    let mut index = fit(&pages, size);
    if index.is_none() && !pages.is_empty() {
        drop(pages);
        let done = completed();
        pages = PAGES.lock().unwrap_or_else(|e| e.into_inner());
        index = fit(&pages, size).or_else(|| {
            let i = pages.iter_mut().position(|p| p.pin.reusable(done))?;
            // All writers and pending uploads are gone and the whole page
            // retired on GRAPHICS. Start a new generation under the lock.
            pages[i].arena.used = 0;
            if sample {
                RECYCLED.fetch_add(1, Relaxed);
            }
            Some(i)
        });
    }
    let reserved = index.map(|i| {
        let page = &mut pages[i];
        let at = page.arena.used;
        page.arena.used += size;
        page.touched = now;
        let data = page.arena.data.wrapping_add(at as usize);
        (
            (page.arena.buffer.clone(), at, data),
            Some(page.pin.clone()),
        )
    });
    let refill = pages.len() < MAX_PAGES && fit(&pages, OWN_UPLOAD).is_none();
    drop(pages);
    if refill {
        ask(now);
    }
    if sample {
        if reserved.is_some() {
            CUTS.fetch_add(1, Relaxed);
            BYTES.fetch_add(len, Relaxed);
        } else {
            FALLBACK.fetch_add(1, Relaxed);
        }
    }
    reserved
}

// Opt51: only spill bursts to one extra worker, and never wait to queue work
// while the caller owns the registry lock. Pending still defines event order.
// A failed spawn or full inbox leaves the existing worker/drain responsible.
pub(super) fn help(late: &Arc<Late>) -> bool {
    static HELPER: OnceLock<Option<mpsc::SyncSender<Arc<Late>>>> = OnceLock::new();
    // with_runs retains a per-thread scratch allocation. Keep large
    // layouts on the original reader instead of growing a second one.
    if late.shape.size > OWN_UPLOAD as usize {
        return false;
    }
    let helper = HELPER.get_or_init(|| {
        let (send, receive) = mpsc::sync_channel::<Arc<Late>>(4);
        std::thread::Builder::new()
            .name("larp-texture-help".into())
            .spawn(move || {
                crate::host::frame_thread();
                for item in receive {
                    super::read_late(&item, false, false);
                }
            })
            .ok()
            .map(|_| send)
    });
    let accepted = helper
        .as_ref()
        .is_some_and(|tx| tx.try_send(late.clone()).is_ok());
    if accepted && crate::opt55::enabled(48) {
        HELP.fetch_add(1, Relaxed);
    }
    accepted
}

pub(super) fn waits(us: u64) {
    WAITS.fetch_add(1, Relaxed);
    WAIT_US.fetch_add(us, Relaxed);
    MAX_WAIT.fetch_max(us, Relaxed);
}

pub(super) fn read(drain: bool, total_us: u64, detile_us: u64) {
    let i = usize::from(drain);
    READS[i].fetch_add(1, Relaxed);
    READ_US[i].fetch_add(total_us, Relaxed);
    DETILE_US[i].fetch_add(detile_us, Relaxed);
}

static RECYCLED: AtomicU64 = AtomicU64::new(0);
static CUTS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static TRIMS: AtomicU64 = AtomicU64::new(0);
static FALLBACK: AtomicU64 = AtomicU64::new(0);
static PRESSURE: AtomicU64 = AtomicU64::new(0);
static HELP: AtomicU64 = AtomicU64::new(0);
static WAITS: AtomicU64 = AtomicU64::new(0);
static WAIT_US: AtomicU64 = AtomicU64::new(0);
static MAX_WAIT: AtomicU64 = AtomicU64::new(0);
static READS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static READ_US: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static DETILE_US: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

#[derive(Clone, Copy, Debug)]
pub(super) enum Source {
    Mip,
    OtherMip,
    Worker,
    Drain,
    Video,
    Page,
}
const SOURCES: [Source; 6] = [
    Source::Mip,
    Source::OtherMip,
    Source::Worker,
    Source::Drain,
    Source::Video,
    Source::Page,
];
static MAKE: [[AtomicU64; 4]; SOURCES.len()] =
    [const { [const { AtomicU64::new(0) }; 4] }; SOURCES.len()];

// Detail only in diagnostic captures. Record in TLS so a failed placed
// allocation followed by a committed fallback stays one request; ignore all
// other heap users. Take includes CreateHeap, so report its residual.
pub(crate) enum Api55 {
    Take,
    Heap,
    Placed,
    Committed,
    Map,
}
#[derive(Clone, Copy, Default)]
pub(super) struct Detail {
    calls: [u64; 5],
    ns: [u64; 5],
}
static API_CALLS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
static API_NS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
thread_local! {
    static DETAIL: std::cell::Cell<Option<Detail>> = const { std::cell::Cell::new(None) };
}

#[inline]
#[track_caller]
pub(crate) fn api55<R>(phase: Api55, f: impl FnOnce() -> R) -> R {
    if DETAIL.with(|cell| cell.get().is_none()) {
        return f();
    }
    let before = Instant::now();
    let value = f();
    let ns = before.elapsed().as_nanos() as u64;
    let i = phase as usize;
    DETAIL.with(|cell| {
        if let Some(mut d) = cell.get() {
            d.calls[i] += 1;
            d.ns[i] += ns;
            cell.set(Some(d));
        }
    });
    value
}

fn scoped<R>(f: impl FnOnce() -> R) -> (R, Detail) {
    struct Restore(Option<Detail>);
    impl Drop for Restore {
        fn drop(&mut self) {
            DETAIL.with(|cell| cell.set(self.0));
        }
    }
    let _guard = Restore(DETAIL.with(|cell| cell.replace(Some(Detail::default()))));
    let value = f();
    let mut detail = DETAIL.with(|cell| cell.get().unwrap_or_default());
    detail.ns[0] = detail.ns[0].saturating_sub(detail.ns[1]);
    (value, detail)
}

pub(super) fn measure_make(want: Want, sample: bool) -> (Option<Made>, Option<Detail>) {
    if sample && crate::opt55::diagnose() {
        let (made, detail) = scoped(|| super::make_upload(want));
        (made, Some(detail))
    } else {
        (super::make_upload(want), None)
    }
}

impl Source {
    pub(super) fn make(self, us: u64, size: u64, detail: Option<Detail>) {
        let [calls, bytes, total, peak] = &MAKE[self as usize];
        calls.fetch_add(1, Relaxed);
        bytes.fetch_add(size, Relaxed);
        total.fetch_add(us, Relaxed);
        peak.fetch_max(us, Relaxed);
        let Some(detail) = detail else {
            return;
        };
        for i in 0..5 {
            if detail.calls[i] > 0 {
                API_CALLS[i].fetch_add(detail.calls[i], Relaxed);
                API_NS[i].fetch_add(detail.ns[i], Relaxed);
            }
        }
        if us >= 5_000 {
            let [take, heap, placed, committed, map] = detail.ns.map(|n| n / 1000);
            let end_us = crate::host::now_us();
            let thread = std::thread::current();
            let lane = thread.name().unwrap_or("other").replace(' ', "_");
            tracing::info!(
                "Opt55 slow_make source={self:?} bytes={size} make_us={us} end_us={end_us} lane={lane} take_us={take} heap_us={heap} placed_us={placed} committed_us={committed} map_us={map}"
            );
        }
    }
}

pub(crate) fn report55() {
    if !crate::opt55::enabled(48) {
        return;
    }
    let size = PAGES.lock().unwrap_or_else(|e| e.into_inner()).len();
    let count = |n: &AtomicU64| n.swap(0, Relaxed);
    let [cuts, bytes, reused, trims, fallback, limited] =
        [&CUTS, &BYTES, &RECYCLED, &TRIMS, &FALLBACK, &PRESSURE].map(count);
    tracing::info!(
        "Opt55 pages mapped={size} cuts={cuts} bytes={bytes} recycled={reused} trims={trims} fallback={fallback} limited={limited}"
    );
    let [help, waits, wait_us, peak_us] = [&HELP, &WAITS, &WAIT_US, &MAX_WAIT].map(count);
    let [worker, drain] = READS.each_ref().map(count);
    let [worker_us, drain_us] = READ_US.each_ref().map(count);
    let [worker_detile_us, drain_detile_us] = DETILE_US.each_ref().map(count);
    tracing::info!(
        "Opt55 textures help={help} waits={waits} wait_us={wait_us} peak_us={peak_us} worker={worker} drain={drain} worker_us={worker_us} drain_us={drain_us} worker_detile_us={worker_detile_us} drain_detile_us={drain_detile_us}"
    );
    for source in SOURCES {
        let [calls, bytes, us, peak] = MAKE[source as usize].each_ref().map(count);
        if calls != 0 {
            tracing::info!(
                "Opt55 allocation source={source:?} calls={calls} bytes={bytes} make_us={us} peak_us={peak}"
            );
        }
    }
    if crate::opt55::diagnose() {
        for (i, api) in ["take", "heap", "placed", "committed", "map"]
            .iter()
            .enumerate()
        {
            let calls = count(&API_CALLS[i]);
            let us = count(&API_NS[i]) / 1000;
            if calls != 0 {
                tracing::info!("Opt55 upload_api api={api} calls={calls} us={us}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt48_upload_probes_keep_fallback_and_nested_heap() {
        let (answer, detail) = scoped(|| {
            api55(Api55::Take, || api55(Api55::Heap, || ()));
            api55(Api55::Placed, || ());
            api55(Api55::Map, || ());
            api55(Api55::Committed, || ());
            api55(Api55::Map, || 42)
        });
        assert_eq!(answer, 42);
        assert_eq!(detail.calls, [1, 1, 1, 1, 2]);
        assert!(DETAIL.with(|c| c.get().is_none()));
    }

    #[test]
    fn opt50_pending_writers_and_unsent_ops_block_graphics_reuse() {
        let mut pin = PageLease::default();
        let cancelled = pin.clone();
        let later = pin.clone();
        let early = pin.clone();
        early.graphics_use(17);
        drop(early);
        assert!(!pin.reusable(1000));
        later.graphics_use(30);
        later.graphics_use(19);
        drop(later);
        assert!(!pin.reusable(30));
        drop(cancelled);
        assert!(!pin.reusable(29));
        assert!(pin.reusable(30));
        let next = pin.clone();
        assert!(!pin.reusable(30));
        drop(next); // failed conversion
        assert!(pin.reusable(30));
    }

    #[test]
    fn opt50_budget_reserves_a_heap_step() {
        assert_eq!(cap(639 * MIB, false), 0);
        assert_eq!(cap(640 * MIB, true), 2);
        assert_eq!(cap(1500 * MIB, true), 2);
        assert_eq!(cap(2048 * MIB, false), 4);
    }
}


#[test]
#[ignore = "run alone on RX 7900 XTX with the Opt50 pool enabled"]
fn opt50_mapped_real_page_survives_cancel_and_reuse() {
    let _host = crate::host::host().expect("D3D12 device");
    assert!(crate::opt55::enabled(50));
    maintain(true);
    let (mut addr, mut leases) = (None, Vec::new());
    for i in 0..4 {
        let ((buffer, at, ptr), pin) = cut(OWN_UPLOAD).expect("mapped page");
        assert_eq!(at, i*OWN_UPLOAD);
        if i == 0 {
            addr = Some(ptr);
        }
        assert!(!ptr.is_null());
        // SAFETY: Each cut owns a disjoint writeable range. No commands
        // reference them in this test, so dropping all pins cancels them.
        unsafe { ptr.write_bytes(0x37, 16) }
        leases.push((buffer, pin));
    }
    assert!(!PAGES.lock().unwrap()[0].pin.reusable(completed()));
    drop(leases);
    let mut pages = PAGES.lock().unwrap();
    assert!(pages[0].pin.reusable(completed()));
    assert_eq!(Some(pages[0].arena.data),addr);
}
