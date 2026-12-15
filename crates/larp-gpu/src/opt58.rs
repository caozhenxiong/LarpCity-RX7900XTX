//! Opt58. A bounded diagnostic watch list independent of shader replacement.
//! One private pair per sampled command-list generation; no frame-thread wait.
//! Only the relay, after the owning queue's flight fence, can read the pair.
use crate::barriers::{self, Wait};
use crate::host::HostList;
use crate::indirect::{PART, PART_BYTES, SPLIT};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

const WATCH: [&str; 3] = ["a53a7977fe762268", "2dc364df5d3278b8", "71883e40620a567a"];
const WATER: [&str; 2] = ["915ed81ea580a276", "8bbcbda6008eaa37"];
const TARGETS: usize = WATCH.len() + WATER.len();
const LIMIT: usize = 12;
const LIGHT_RESERVE: usize = 8;
const MAX_ROWS: usize = 128;
const EVERY: u64 = 17;
const OFFSET: u64 = 16;
const BYTES: u64 = OFFSET + PART_BYTES * SPLIT as u64;
static NEXT: AtomicU64 = AtomicU64::new(1);
static LIST_ID: AtomicU64 = AtomicU64::new(1);
static WINDOW: AtomicU64 = AtomicU64::new(1);
static ELIGIBLE: [AtomicU64; TARGETS] = [const { AtomicU64::new(0) }; TARGETS];
static PENDING: [AtomicU64; TARGETS] = [const { AtomicU64::new(0) }; TARGETS];
static ISSUED: [AtomicU64; TARGETS] = [const { AtomicU64::new(0) }; TARGETS];

/// Probe controls live inside the Opt69 diagnostics profile. No additional
/// samples or barriers are inserted into Play or existing captures.
pub(crate) fn probe70() -> bool {
    static REQUEST: OnceLock<bool> = OnceLock::new();
    *REQUEST.get_or_init(|| std::env::var("LARP_OPT70_PROBE").as_deref() == Ok("1"))
        && crate::opt56::gpu69()
}

fn label(target: usize) -> (&'static str, &'static str) {
    if target < WATCH.len() {
        ("Opt58", WATCH[target])
    } else {
        ("Opt69", WATER[target - WATCH.len()])
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Layout {
    pub split: bool,
    pub stride: u32,
    pub max: u32,
    pub counted: bool,
    pub fallback: bool,
}

impl Layout {
    fn calls(self) -> u32 {
        if self.split { SPLIT } else { 1 }
    }

    fn bytes(self, at: u64) -> Option<u64> {
        if self.max != 1 || self.counted || self.fallback || self.stride < 12 || self.stride % 4 != 0 || at % 4 != 0 {
            return None;
        }
        // The split signature is packed even if the source signature was padded.
        Some(u64::from(self.calls()) * PART_BYTES)
    }
}

// The pool cannot outgrow LIMIT. Lease one slot exclusively through landing.
// If discarded or released through a non-flight path, the lease remains on
// the host list until clear, just like its upload buffers and query pages.
struct Slot {
    heap: ID3D12QueryHeap,
    back: ID3D12Resource,
}

#[derive(Default)]
struct Pool {
    created: usize,
    free: Vec<Slot>,
}

fn pool() -> &'static Mutex<Pool> {
    static P: OnceLock<Mutex<Pool>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(Pool::default()))
}

impl Slot {
    fn create() -> Option<Self> {
        let device = &crate::host::host_if_initialized()?.device;
        let props = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_READBACK,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: BYTES,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut heap: Option<ID3D12QueryHeap> = None;
        let mut back: Option<ID3D12Resource> = None;
        // SAFETY: ordinary timestamp heap and readback buffer creation.
        unsafe {
            device
                .CreateQueryHeap(
                    &D3D12_QUERY_HEAP_DESC {
                        Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                        Count: 2,
                        NodeMask: 0,
                    },
                    &mut heap,
                )
                .ok()?;
            device
                .CreateCommittedResource(
                    &props,
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut back,
                )
                .ok()?;
        }
        let back = back?;
        crate::hostmem::committed(crate::hostmem::Pool::Diagnostics, &props, &back);
        Some(Self { heap: heap?, back })
    }

    fn acquire(target: usize) -> Option<Self> {
        let mut p = pool().try_lock().ok()?;
        // Maintain the original 12-slot ceiling, including quarantined
        // slots. Water samples must yield under readback pressure.
        if target >= WATCH.len() && LIMIT - p.created + p.free.len() <= LIGHT_RESERVE {
            return None;
        }
        if let Some(slot) = p.free.pop() {
            return Some(slot);
        }
        if p.created >= LIMIT {
            return None;
        }
        p.created += 1;
        drop(p);
        let slot = Self::create();
        if slot.is_none() {
            pool().lock().unwrap_or_else(|e| e.into_inner()).created -= 1;
        }
        slot
    }

    fn snapshot(&self, list: &HostList, source: &ID3D12Resource, offset: u64, bytes: u64) -> Pair {
        // Both inputs are host buffers in COMMON or GENERIC_READ. The
        // incoming indirect barrier alone would not order our COPY access.
        // Capture the actual argument bytes immediately before consumption,
        // before any following dispatch could change a non-split input.
        barriers::wait(list, Wait::CopyBefore);
        // SAFETY: the caller checked the exact source range, the list keeps
        // the source alive, and this private readback has room for 4 records.
        unsafe { list.list.CopyBufferRegion(&self.back, OFFSET, source, offset, bytes) };
        barriers::wait(list, Wait::CopyAfter);
        self.start(list)
    }

    fn start(&self, list: &HostList) -> Pair {
        // SAFETY: an open title list, two private timestamp slots.
        unsafe { list.list.EndQuery(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, 0) };
        Pair {
            heap: self.heap.clone(),
            back: self.back.clone(),
        }
    }

    fn read(&self, layout: Layout, timing_only: bool) -> Option<([[u32; 3]; 4], u64)> {
        let mut xyz = [[0u32; 3]; 4];
        // A reused slot may still contain arguments from another list.
        let bytes = if timing_only { 0 } else { layout.calls() as usize * PART_BYTES as usize };
        let range = D3D12_RANGE {
            Begin: 0,
            End: OFFSET as usize + bytes,
        };
        let empty = D3D12_RANGE { Begin: 0, End: 0 };
        let mut mapped = std::ptr::null_mut();
        // SAFETY: called only after verified, single execution and completion.
        // Read only the two resolved timestamps and the records copied this run.
        let times = unsafe {
            self.back.Map(0, Some(&range), Some(&mut mapped)).ok()?;
            if mapped.is_null() {
                self.back.Unmap(0, Some(&empty));
                return None;
            }
            let times = mapped.cast::<[u64; 2]>().read_unaligned();
            if bytes != 0 {
                std::ptr::copy_nonoverlapping(mapped.cast::<u8>().add(OFFSET as usize), xyz.as_mut_ptr().cast(), bytes);
            }
            self.back.Unmap(0, Some(&empty));
            times
        };
        Some((xyz, times[1].checked_sub(times[0])?))
    }
}

pub(crate) struct Pair {
    heap: ID3D12QueryHeap,
    back: ID3D12Resource,
}

impl Pair {
    pub(crate) fn finish(self, list: &HostList) {
        // SAFETY: both EndQuery calls are on this list. The resolve is
        // outside the pair, into two u64s disjoint from the argument bytes.
        unsafe {
            list.list.EndQuery(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, 1);
            list.list
                .ResolveQueryData(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &self.back, 0);
        }
        // list::detach / detach_parts move a recording into exactly one
        // flight on one queue. Repeated entries of that order execute this
        // same command list again on the same queue. Complete the resolve
        // and private writes before any later reuse. Never score a replay.
        barriers::sync_wait(list);
    }
}

#[derive(Clone, Copy, Default)]
struct Counts {
    recorded: u64,
    host: u64,
    split: u64,
    fallback: u64,
    unsupported: u64,
    eligible: u64,
    selected: u64,
    full: u64,
    logical: u64,
    replay: u64,
    skipped: u64,
    paired: u64,
    zero: u64,
    invalid: u64,
    overflow: u64,
}

#[derive(Clone, Copy, Default)]
struct Execution {
    submit: u64,
    queue: usize,
    run: usize,
    executions: usize,
    frame: u64,
    report: u64,
}

#[derive(Clone, Copy, Default)]
struct Sample {
    id: u64,
    list: u64,
    target: usize,
    timing_only: bool,
    ordinal: u64,
    phase: u32,
    layout: Layout,
    recorded_frame: u64,
    recorded_report: u64,
}

#[derive(Default)]
struct Recording {
    generation: u64,
    calls: [Counts; TARGETS],
    execution: Execution,
    capture: Option<(Sample, Slot)>,
}

#[derive(Default)]
pub(crate) struct OnList {
    active: AtomicBool,
    // Opaque identifier of the host list, independent of HostList::id,
    // which changes at each reset. No pointers leave the process.
    serial: AtomicU64,
    record: Mutex<Option<Box<Recording>>>,
}

#[derive(Clone, Copy)]
struct Row {
    sample: Sample,
    generation: u64,
    execution: Execution,
    fence: u64,
    status: &'static str,
    args: [[u32; 3]; 4],
    nonempty: u32,
    groups: u64,
    ticks: u64,
    hz: u64,
}

#[derive(Default)]
struct Window {
    counts: [Counts; TARGETS],
    rows: Vec<Row>,
    water: Vec<Row>,
}

fn window() -> &'static Mutex<Window> {
    static W: OnceLock<Mutex<Window>> = OnceLock::new();
    W.get_or_init(|| Mutex::new(Window::default()))
}

fn selected(target: usize, index: u64) -> bool {
    // Stagger phases: programs with identical frequency may share one
    // recording, which can own only one private readback slot.
    let offset = if target < WATCH.len() {
        target as u64 * EVERY / WATCH.len() as u64
    } else {
        [2, 8][target - WATCH.len()]
    };
    index % EVERY == offset
}

// Alternate snapshot / timing / timing / snapshot on the pre-existing
// sparse schedule of each water shader. Never redirect a lighting sample.
fn timing70(target: usize, index: u64, enabled: bool) -> bool {
    enabled && (WATCH.len()..TARGETS).contains(&target) && matches!((index / EVERY) % 4, 1 | 2)
}

pub(crate) fn begin(list: &HostList, hash: &str, source: &ID3D12Resource, at: u64, layout: Layout) -> Option<Pair> {
    let target = WATCH.iter().position(|&h| h == hash).or_else(|| {
        let i = WATER.iter().position(|&h| h == hash)?;
        crate::opt56::gpu69().then_some(WATCH.len() + i)
    })?;
    if !list.is_title() {
        return None;
    }
    let light = &list.light58;
    let mut owner = light.record.lock().unwrap_or_else(|e| e.into_inner());
    let rec = owner.get_or_insert_with(|| {
        Box::new(Recording {
            generation: list.id(),
            ..Default::default()
        })
    });
    light.active.store(true, Relaxed);
    let count = &mut rec.calls[target];
    count.recorded += 1;
    count.host += u64::from(layout.calls());
    count.split += u64::from(layout.split);
    count.fallback += u64::from(layout.fallback);
    let Some(bytes) = layout.bytes(at).filter(|_| {
        target < WATCH.len() || (crate::cardzones::phase_id() == 11 && !layout.split && layout.stride == 12)
    }) else {
        count.unsupported += 1;
        return None;
    };
    count.eligible += 1;
    if !crate::opt56::capture() {
        return None;
    }
    let index = ELIGIBLE[target].fetch_add(1, Relaxed);
    if !selected(target, index) {
        return None;
    }
    count.selected += 1;
    // Only host argument/shadow or dedicated scratch buffers, never an
    // arbitrary title virtual address, and no speculative count-buffer reads.
    // SAFETY: the live buffer was selected by execute_indirect itself.
    let desc = unsafe { source.GetDesc() };
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_BUFFER || at.checked_add(bytes).is_none_or(|end| end > desc.Width) {
        count.invalid += 1;
        return None;
    }
    if rec.capture.is_some() {
        count.full += 1;
        return None;
    }
    let Some(slot) = Slot::acquire(target) else {
        count.full += 1;
        return None;
    };
    if light.serial.load(Relaxed) == 0 {
        light.serial.store(LIST_ID.fetch_add(1, Relaxed), Relaxed);
    }
    let sample = Sample {
        id: NEXT.fetch_add(1, Relaxed),
        list: light.serial.load(Relaxed),
        target,
        timing_only: timing70(target, index, probe70()),
        ordinal: count.recorded,
        phase: crate::cardzones::phase_id(),
        layout,
        recorded_frame: crate::frame::current(),
        recorded_report: WINDOW.load(Relaxed),
    };
    // Same timestamp pair, resolution, flight fence and private lease.
    // The control never reads the indirect buffer, so it needs neither
    // the optional argument copy nor its COPY-specific ordering.
    let pair = if sample.timing_only {
        slot.start(list)
    } else {
        slot.snapshot(list, source, at, bytes)
    };
    rec.capture = Some((sample, slot));
    PENDING[target].fetch_add(1, Relaxed);
    Some(pair)
}

fn totals(args: &[[u32; 3]; 4], layout: Layout) -> Option<(u32, u64)> {
    let (mut nonempty, mut groups) = (0, 0);
    for &[x, y, z] in &args[..layout.calls() as usize] {
        if x > PART || y > PART || z > PART {
            return None;
        }
        let n = u64::from(x) * u64::from(y) * u64::from(z);
        nonempty += u32::from(n != 0);
        groups += n;
    }
    Some((nonempty, groups))
}

fn verify(
    ex: Execution,
    generation: u64,
    list: u64,
    queue: usize,
    submit: u64,
    fence: u64,
    completed: u64,
) -> Result<(), &'static str> {
    if ex.executions == 0 {
        Err("skipped")
    } else if ex.executions != 1 {
        Err("replay")
    } else if generation != list || ex.queue != queue || ex.submit != submit {
        Err("identity")
    } else if fence == 0 || completed == u64::MAX || completed < fence {
        Err("incomplete")
    } else {
        Ok(())
    }
}

impl OnList {
    #[inline]
    pub(crate) fn active(&self) -> bool {
        self.active.load(Relaxed)
    }

    // This hook is at the actual append, not at the creation of order:
    // released and optimized-away lists have no execution.
    pub(crate) fn submitted(&self, submit: u64, queue: usize, run: usize) {
        let mut owned = self.record.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rec) = owned.as_mut() {
            let ex = &mut rec.execution;
            if ex.executions == 0 {
                ex.submit = submit;
                ex.queue = queue;
                ex.run = run;
                ex.frame = crate::frame::current();
                ex.report = WINDOW.load(Relaxed);
            }
            ex.executions += 1;
            if let Some((s, _)) = &rec.capture && !s.timing_only {
                ISSUED[s.target].fetch_add(1, Relaxed);
            }
        }
    }

    pub(crate) fn clear(&self) {
        if self.active() {
            // No recorded flight landed. Do not map unsent or synchronous work.
            self.landed(0, 0, 0, 0, || (0, 0));
        }
    }

    pub(crate) fn landed(
        &self,
        list: u64,
        queue: usize,
        submit: u64,
        fence: u64,
        completion: impl FnOnce() -> (u64, u64),
    ) {
        if !self.active.swap(false, Relaxed) {
            return;
        }
        let Some(rec) = self.record.lock().unwrap_or_else(|e| e.into_inner()).take() else {
            return;
        };
        let Recording {
            generation,
            calls,
            execution,
            capture,
        } = *rec;
        let row = capture.map(|(sample, slot)| {
            let mut r = Row {
                sample,
                generation,
                execution,
                fence,
                status: "invalid",
                args: [[0; 3]; 4],
                nonempty: 0,
                groups: 0,
                ticks: 0,
                hz: 0,
            };
            let (completed, hz) = completion();
            let check = verify(execution, generation, list, queue, submit, fence, completed);
            if let Err(status) = check {
                r.status = status;
            } else if hz > 0
                && let Some((args, ticks)) = slot.read(sample.layout, sample.timing_only)
            {
                if sample.timing_only {
                    r.hz = hz;
                    r.ticks = ticks;
                    r.status = "timing";
                } else if let Some((nonempty, groups)) = totals(&args, sample.layout) {
                    r.args = args;
                    r.groups = groups;
                    r.nonempty = nonempty;
                    r.hz = hz;
                    r.ticks = ticks;
                    r.status = if groups == 0 { "zero" } else { "paired" };
                }
            }
            // Reading is finished. Flights reach relay_land after completion;
            // clear only runs after release or if no submission was made.
            // Never return uncertain GPU ownership to the free list.
            if execution.executions == 0
                || (fence != 0
                    && completed >= fence
                    && completed != u64::MAX
                    && execution.submit == submit
                    && execution.queue == queue
                    && generation == list)
            {
                pool().lock().unwrap_or_else(|e| e.into_inner()).free.push(slot);
            } else {
                // Keep the private resources alive if the device or identity
                // was lost. This consumes one of the bounded pool reservations.
                quarantine(slot);
            }
            PENDING[sample.target].fetch_sub(1, Relaxed);
            r
        });
        let mut w = window().lock().unwrap_or_else(|e| e.into_inner());
        for (dst, src) in w.counts.iter_mut().zip(calls) {
            dst.merge(src, execution.executions as u64);
        }
        if let Some(r) = row {
            let water = r.sample.target >= WATCH.len();
            let used = if water { w.water.len() } else { w.rows.len() };
            if used == MAX_ROWS {
                w.counts[r.sample.target].overflow += 1;
            } else {
                match r.status {
                    "paired" => w.counts[r.sample.target].paired += 1,
                    "zero" => w.counts[r.sample.target].zero += 1,
                    "replay" | "skipped" | "timing" => {}
                    _ => w.counts[r.sample.target].invalid += 1,
                }
                // Water cannot displace Opt58 records or earn Opt60/66 credit.
                if water {
                    w.water.push(r);
                } else {
                    w.rows.push(r);
                }
            }
        }
    }
}

fn quarantine(slot: Slot) {
    static QUARANTINE: Mutex<Vec<Slot>> = Mutex::new(Vec::new());
    QUARANTINE.lock().unwrap_or_else(|e| e.into_inner()).push(slot);
}

impl Drop for OnList {
    fn drop(&mut self) {
        self.clear();
    }
}

impl Counts {
    fn merge(&mut self, src: Self, n: u64) {
        self.recorded += src.recorded;
        self.logical += n * src.recorded;
        self.host += n * src.host;
        self.split += n * src.split;
        self.fallback += n * src.fallback;
        self.unsupported += src.unsupported;
        self.eligible += src.eligible;
        self.selected += src.selected;
        self.full += src.full;
        self.invalid += src.invalid;
        if n == 0 {
            self.skipped += src.recorded;
        } else if n > 1 {
            self.replay += src.recorded;
        }
    }
}

fn same_flight(w: &Window, report: u64, row: &Row) -> bool {
    let sample = row.sample;
    let ex = row.execution;
    let layout = sample.layout;
    let target = sample.target;
    row.ticks > 0 && row.hz > 0 && row.fence > 0
        && sample.recorded_report == report && ex.report == report
        && ex.executions == 1 && ex.queue == crate::queues::GRAPHICS
        && sample.ordinal == 1 && layout.stride == 12
        && layout.bytes(0).is_some() && w.counts[target].overflow == 0
}

// Never pool other ordinals, timing controls, zero work or cross-window flights.
fn same_window(w: &Window, report: u64, row: &Row) -> bool {
    !row.sample.timing_only && row.status == "paired" && row.groups > 0 && same_flight(w, report, row)
}

// Opt60 scheduling feedback uses only the original three Opt56 lighting
// targets, graphics queue, original split and packed layout.
fn comparable(w: &Window, report: u64, row: &Row) -> bool {
    let s = row.sample;
    s.target < WATCH.len() && s.phase == 1 && s.layout.split == (s.target != 0)
        && same_window(w, report, row)
}

fn matched(w: &Window, report: u64) -> [u16; 3] {
    let mut pairs = [0; 3];
    for row in &w.rows {
        if comparable(w, report, row) {
            pairs[row.sample.target] += 1;
        }
    }
    pairs
}

// The dedicated timestamps enclose all parts of one logical dispatch.
// Stratify by its number of nonempty parts; never divide phase time by
// sampled groups or claim a separate duration for each of the four calls.
#[derive(Clone, Copy, Default)]
struct Paired64 {
    samples: u16,
    groups: u64,
    gpu_us: f64,
}

fn paired64(w: &Window, report: u64) -> [[Paired64; 4]; 3] {
    let mut strata = [[Paired64::default(); 4]; 3];
    for row in &w.rows {
        if !comparable(w, report, row) || row.nonempty == 0 || row.nonempty > row.sample.layout.calls() {
            continue;
        }
        let bin = &mut strata[row.sample.target][row.nonempty as usize - 1];
        bin.samples += 1;
        bin.groups += row.groups;
        bin.gpu_us += row.ticks as f64 * 1e6 / row.hz as f64;
    }
    strata
}

fn emit64(w: &Window, report: u64) {
    let queue = crate::queues::GRAPHICS;
    for (shader, bins) in WATCH.into_iter().zip(paired64(w, report)) {
        for (i, bin) in bins.into_iter().enumerate() {
            if bin.samples > 0 {
                tracing::info!(
                    "Opt64 pairs report={report} queue={queue} phase=1 shader={shader} nonempty={} samples={} groups={} gpu_us={:.8} ns_group={:.8}",
                    i + 1, bin.samples, bin.groups, bin.gpu_us, bin.gpu_us * 1e3 / bin.groups as f64
                );
            }
        }
    }
}

// Dedicated XYZ and timestamp pairs only. The enclosing phase and PSO
// stretches also include setup, copies and barriers; never divide their
// durations by the group count from this sparse sample.
fn paired69(w: &Window, report: u64) -> [Paired64; WATER.len()] {
    let mut bins = [Paired64::default(); WATER.len()];
    for row in &w.water {
        let s = row.sample;
        if !(WATCH.len()..TARGETS).contains(&s.target) || s.phase != 11 || s.layout.split
            || row.nonempty != 1 || !same_window(w, report, row)
        {
            continue;
        }
        let bin = &mut bins[s.target - WATCH.len()];
        bin.samples += 1;
        bin.groups += row.groups;
        bin.gpu_us += row.ticks as f64 * 1e6 / row.hz as f64;
    }
    bins
}

#[derive(Clone, Copy, Default)]
struct Probe70 {
    samples: u16,
    rejected: u16,
    gpu_us: f64,
}

// The control cannot tell whether there were zero groups. Keep valid
// zero-work snapshots for this timing comparison only. Neither arm measures
// the preceding copy duration directly: timestamps bracket ExecuteIndirect.
fn water70(w: &Window, report: u64) -> [[Probe70; 2]; WATER.len()] {
    let mut bins = [[Probe70::default(); 2]; WATER.len()];
    for row in &w.water {
        let s = row.sample;
        if !(WATCH.len()..TARGETS).contains(&s.target) {
            continue;
        }
        let bin = &mut bins[s.target - WATCH.len()][usize::from(s.timing_only)];
        let valid = match (s.timing_only, row.status) {
            (true, "timing") => true,
            (false, "zero") => row.groups == 0 && row.nonempty == 0,
            (false, "paired") => row.groups > 0 && row.nonempty == 1,
            _ => false,
        };
        if !valid || s.phase != 11 || s.layout.split || !same_flight(w, report, row) {
            bin.rejected += 1;
            continue;
        }
        bin.samples += 1;
        bin.gpu_us += row.ticks as f64 * 1e6 / row.hz as f64;
    }
    bins
}

fn emit70(w: &Window, report: u64) {
    let queue = crate::queues::GRAPHICS;
    for (shader, bins) in WATER.into_iter().zip(water70(w, report)) {
        if bins.iter().all(|b| b.samples == 0 && b.rejected == 0) {
            continue;
        }
        for (mode, bin) in ["snapshot", "timing"].into_iter().zip(bins) {
            let mean = if bin.samples == 0 { f64::NAN } else { bin.gpu_us / f64::from(bin.samples) };
            tracing::info!(
                "Opt70 water report={report} queue={queue} phase=11 shader={shader} mode={mode} samples={} gpu_us={:.8} mean_us={mean:.8} rejected={}",
                bin.samples, bin.gpu_us, bin.rejected
            );
        }
    }
}

pub(crate) fn report(report: u64) -> [u16; 3] {
    WINDOW.store(report + 1, Relaxed);
    let w = std::mem::take(&mut *window().lock().unwrap_or_else(|e| e.into_inner()));
    let pairs = matched(&w, report);
    if crate::cardzones::phases64() {
        emit64(&w, report);
    }
    if crate::opt56::gpu69() {
        if probe70() {
            emit70(&w, report);
        }
        let queue = crate::queues::GRAPHICS;
        for (shader, bin) in WATER.into_iter().zip(paired69(&w, report)) {
            if bin.samples > 0 {
                tracing::info!(
                    "Opt69 pairs report={report} queue={queue} phase=11 shader={shader} ordinal=1 nonempty=1 samples={} groups={} gpu_us={:.8} ns_group={:.8}",
                    bin.samples, bin.groups, bin.gpu_us, bin.gpu_us * 1e3 / bin.groups as f64
                );
            }
        }
    }
    for (i, c) in w.counts.iter().enumerate() {
        let (tag, shader) = label(i);
        let pending = PENDING[i].load(Relaxed);
        let captured = ISSUED[i].swap(0, Relaxed);
        if c.recorded == 0 && pending == 0 && captured == 0 {
            continue;
        }
        tracing::info!(
            "{tag} indirect report={report} shader={shader} recorded={} logical={} host={} split={} fallback={} unsupported={} eligible={} selected={} captured={captured} paired={} zero={} replay={} skipped={} full={} invalid={} overflow={} pending={pending}",
            c.recorded,
            c.logical,
            c.host,
            c.split,
            c.fallback,
            c.unsupported,
            c.eligible,
            c.selected,
            c.paired,
            c.zero,
            c.replay,
            c.skipped,
            c.full,
            c.invalid,
            c.overflow,
        );
    }
    for r in w.rows.into_iter().chain(w.water) {
        let s = r.sample;
        let (tag, shader) = label(s.target);
        let tag = if s.timing_only { "Opt70" } else { tag };
        let ex = r.execution;
        let l = s.layout;
        let mut data = String::new();
        if s.timing_only && r.hz != 0 {
            data = format!(
                " ticks={} hz={} gpu_us={:.6}",
                r.ticks, r.hz, r.ticks as f64 * 1e6 / r.hz as f64
            );
        } else if r.hz != 0 {
            use std::fmt::Write;
            for (part, [x, y, z]) in r.args.iter().take(l.calls() as usize).enumerate() {
                let base = part as u32 * PART;
                let _ = write!(data, " x{part}={x} y{part}={y} z{part}={z} base{part}={base}");
            }
            let gpu_us = r.ticks as f64 * 1e6 / r.hz as f64;
            let _ = write!(
                data,
                " nonempty={} groups={} ticks={} hz={} gpu_us={gpu_us:.6}",
                r.nonempty, r.groups, r.ticks, r.hz
            );
        }
        tracing::info!(
            "{tag} dispatch report={report} shader={} status={} sample={} frame={} queue={} submit={} list={} generation={} run={} executions={} ordinal={} phase={} split={} host={} stride={} max={} counted={} fallback={} recorded_frame={} recorded_report={} submit_report={} fence={}{}",
            shader,
            r.status,
            s.id,
            ex.frame,
            ex.queue,
            ex.submit,
            s.list,
            r.generation,
            ex.run,
            ex.executions,
            s.ordinal,
            s.phase,
            u8::from(l.split),
            l.calls(),
            l.stride,
            l.max,
            u8::from(l.counted),
            u8::from(l.fallback),
            s.recorded_frame,
            s.recorded_report,
            ex.report,
            r.fence,
            data,
        );
    }
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packed(split: bool) -> Layout {
        Layout {
            max: 1,
            stride: 12,
            split,
            ..Default::default()
        }
    }

    #[test]
    fn opt60_credits_only_comparable_same_window_lighting_pairs() {
        let mut w = Window::default();
        let hit = Row {
            sample: Sample {
                id: 1, list: 1, target: 0, ordinal: 1, phase: 1, timing_only: false,
                layout: packed(false), recorded_frame: 9, recorded_report: 3,
            },
            generation: 10,
            execution: Execution { submit: 1, report: 3, executions: 1, ..Default::default() },
            fence: 6, status: "paired", args: [[1; 3]; 4], nonempty: 1, groups: 1, ticks: 1, hz: 100,
        };
        w.rows.extend([
            hit,
            Row { status: "zero", ..hit },
            Row { ticks: 0, ..hit },
            Row { execution: Execution { report: 4, ..hit.execution }, ..hit },
            Row { execution: Execution { executions: 2, ..hit.execution }, ..hit },
            Row { execution: Execution { queue: 1, ..hit.execution }, ..hit },
            Row { sample: Sample { recorded_report: 2, ..hit.sample }, ..hit },
            Row { sample: Sample { phase: 11, ..hit.sample }, ..hit },
            Row { sample: Sample { ordinal: 2, ..hit.sample }, ..hit },
            Row { sample: Sample { target: 1, ..hit.sample }, ..hit },
            Row { sample: Sample { target: 2, layout: packed(true), ..hit.sample }, ..hit },
        ]);
        assert_eq!(matched(&w, 3), [1, 0, 1]);
        w.counts[0].overflow = 1;
        assert_eq!(matched(&w, 3), [0, 0, 1]);
        assert_eq!(matched(&w, 4), [0; 3]);
    }

    #[test]
    fn opt64_normalizes_only_matched_samples_in_the_same_nonempty_stratum() {
        let hit = Row {
            sample: Sample { target: 1, ordinal: 1, phase: 1, layout: packed(true),
                recorded_report: 42, ..Default::default() },
            generation: 6, execution: Execution { report: 42, executions: 1, ..Default::default() },
            fence: 1, status: "paired", args: [[0; 3]; 4], nonempty: 2, groups: 100, ticks: 4, hz: 1_000_000,
        };
        let mut w = Window::default();
        w.rows.extend([
            hit,
            Row { groups: 500, ticks: 12, hz: 2_000_000, ..hit },
            Row { nonempty: 1, ..hit },
            Row { status: "replay", ..hit },
            Row { nonempty: 0, ..hit },
            Row { nonempty: 5, ..hit },
            Row { execution: Execution { report: 43, ..hit.execution }, ..hit },
        ]);
        let results = paired64(&w, 42);
        assert_eq!(results[1][0].samples, 1);
        assert_eq!(results[1][1].samples, 2);
        assert_eq!(results[1][1].groups, 600);
        assert_eq!(results[1][1].gpu_us, 10.);
        assert_eq!(results[1][2].samples, 0);
        w.counts[1].overflow = 1;
        assert_eq!(paired64(&w, 42)[1][1].samples, 0);
        assert_eq!(paired64(&w, 43)[1][1].samples, 0);
    }

    #[test]
    fn opt58_zero_boundary_split_and_multidimensional() {
        for x in [0, 1, PART, PART + 1, 115_200, SPLIT * PART] {
            let args = std::array::from_fn(|i| [x.saturating_sub(i as u32 * PART).min(PART), 1, 1]);
            assert_eq!(totals(&args, packed(true)), Some((x.div_ceil(PART), u64::from(x))));
            if x == 115_200 {
                assert_eq!(args.map(|a| a[0]), [65_535, 49_665, 0, 0]);
            }
        }
        let mut args = [[0; 3]; 4];
        args[0] = [12, 6, 2];
        args[1] = [PART + 1, 1, 1];
        assert_eq!(totals(&args, packed(false)), Some((1, 144)));
        assert_eq!(totals(&args, packed(true)), None);
    }

    #[test]
    fn opt58_unknown_and_fallback_are_not_sampled() {
        let l = packed(true);
        assert_eq!(l.bytes(4), Some(48));
        assert_eq!(packed(false).bytes(4), Some(12));
        assert_eq!(l.bytes(2), None);
        for bad in [
            Layout { max: 2, ..l },
            Layout { stride: 10, ..l },
            Layout { counted: true, ..l },
            Layout { fallback: true, ..l },
        ] {
            assert_eq!(bad.bytes(0), None);
        }
    }

    #[test]
    fn opt58_one_slot_per_list_does_not_starve_equal_frequency_shaders() {
        let mut counts = [0; 3];
        for index in 0..EVERY {
            if let Some(i) = (0..3).find(|&i| selected(i, index)) {
                counts[i] += 1;
            }
        }
        assert_eq!(counts, [1, 1, 1]);
    }

    #[test]
    fn opt58_replay_and_fence_fail_closed() {
        let ex = Execution {
            submit: 2,
            queue: 1,
            executions: 1,
            ..Default::default()
        };
        let valid = |e, list, q, id, done| verify(e, 7, list, q, id, 9, done);
        assert_eq!(valid(ex, 7, 1, 2, 9), Ok(()));
        assert_eq!(valid(ex, 7, 1, 2, 8), Err("incomplete"));
        assert_eq!(valid(ex, 7, 1, 2, u64::MAX), Err("incomplete"));
        assert_eq!(valid(ex, 6, 1, 2, 9), Err("identity"));
        assert_eq!(valid(ex, 7, 0, 2, 9), Err("identity"));
        assert_eq!(valid(ex, 7, 1, 3, 9), Err("identity"));
        assert_eq!(valid(Execution { executions: 2, ..ex }, 7, 1, 2, 9), Err("replay"));
        assert_eq!(valid(Execution::default(), 7, 1, 2, 9), Err("skipped"));
        let src = Counts {
            recorded: 1,
            host: 4,
            split: 1,
            ..Default::default()
        };
        let mut c = Counts::default();
        for n in [0, 1, 2] {
            c.merge(src, n);
        }
        assert_eq!((c.recorded, c.logical, c.host, c.replay, c.skipped), (3, 3, 12, 1, 1));
    }

    #[test]
    fn opt69_preserves_the_original_light_schedule_and_has_disjoint_water_offsets() {
        let mut seen = [0; TARGETS];
        for index in 0..EVERY {
            let targets = (0..TARGETS).filter(|&i| selected(i, index)).collect::<Vec<_>>();
            assert!(targets.len() <= 1);
            for i in targets {
                seen[i] += 1;
                assert_eq!(index, [0, 5, 11, 2, 8][i]);
                assert_eq!(label(i).0, if i < WATCH.len() { "Opt58" } else { "Opt69" });
            }
        }
        assert_eq!(seen, [1; TARGETS]);
    }

    #[test]
    fn opt69_no_water_credit_or_cross_window_and_replay_contamination() {
        let hit = Row {
            sample: Sample { target: WATCH.len(), ordinal: 1, phase: 11, layout: packed(false),
                recorded_report: 42, ..Default::default() },
            generation: 6, execution: Execution { report: 42, executions: 1, ..Default::default() },
            fence: 1, status: "paired", args: [[0; 3]; 4], nonempty: 1, groups: 100, ticks: 4, hz: 1_000_000,
        };
        let mut w = Window::default();
        w.water.extend([
            hit,
            Row { groups: 200, ticks: 12, hz: 2_000_000, ..hit },
            Row { sample: Sample { target: WATCH.len() + 1, ..hit.sample }, ..hit },
            Row { sample: Sample { target: 0, ..hit.sample }, ..hit },
            Row { sample: Sample { phase: 1, ..hit.sample }, ..hit },
            Row { sample: Sample { ordinal: 2, ..hit.sample }, ..hit },
            Row { sample: Sample { layout: packed(true), ..hit.sample }, ..hit },
            Row { sample: Sample { recorded_report: 41, ..hit.sample }, ..hit },
            Row { execution: Execution { report: 43, ..hit.execution }, ..hit },
            Row { execution: Execution { executions: 2, ..hit.execution }, ..hit },
            Row { execution: Execution { queue: 1, ..hit.execution }, ..hit },
            Row { status: "replay", ..hit },
            Row { nonempty: 0, ..hit },
            Row { ticks: 0, ..hit },
            Row { groups: 0, ..hit },
            Row { hz: 0, ..hit },
        ]);
        let [a, b] = paired69(&w, 42);
        assert_eq!((a.samples, a.groups, a.gpu_us), (2, 300, 10.));
        assert_eq!((b.samples, b.groups, b.gpu_us), (1, 100, 4.));
        assert_eq!(matched(&w, 42), [0; 3]);
        assert_eq!(paired69(&w, 43).map(|b| b.samples), [0, 0]);
        w.counts[WATCH.len()].overflow = 1;
        assert_eq!(paired69(&w, 42).map(|b| b.samples), [0, 1]);
    }

    #[test]
    fn opt70_staggers_water_without_rescheduling_lighting() {
        for target in 0..TARGETS {
            let mut arms = Vec::new();
            for index in (0..4 * EVERY).filter(|&i| selected(target, i)) {
                assert!(!timing70(target, index, false));
                arms.push(timing70(target, index, true));
            }
            if target < WATCH.len() {
                assert_eq!(arms, [false; 4]);
            } else {
                assert_eq!(arms, [false, true, true, false]);
            }
        }
    }

    #[test]
    fn opt70_water_timing_has_no_pair_credit_or_cross_window_data() {
        let hit = Row {
            sample: Sample { target: WATCH.len(), ordinal: 1, phase: 11, layout: packed(false),
                recorded_report: 42, ..Default::default() },
            generation: 6, execution: Execution { report: 42, executions: 1, ..Default::default() },
            fence: 1, status: "paired", args: [[1; 3]; 4], nonempty: 1, groups: 1, ticks: 4, hz: 1_000_000,
        };
        let zero = Row { status: "zero", args: [[0; 3]; 4], nonempty: 0, groups: 0, ticks: 2, ..hit };
        let timing = Row {
            sample: Sample { timing_only: true, ..zero.sample },
            status: "timing", ticks: 9, ..zero
        };
        let mut w = Window::default();
        w.water.extend([
            hit, zero, timing,
            Row { execution: Execution { executions: 2, ..timing.execution }, ..timing },
            Row { execution: Execution { queue: 1, ..timing.execution }, ..timing },
            Row { sample: Sample { ordinal: 2, ..timing.sample }, ..timing },
            Row { sample: Sample { recorded_report: 41, ..timing.sample }, ..timing },
            Row { execution: Execution { report: 43, ..timing.execution }, ..timing },
            Row { fence: 0, ..timing },
            Row { ticks: 0, ..timing },
            Row { status: "identity", ..timing },
            // A timing row can never become a pair even with stale metadata.
            Row { sample: timing.sample, ..hit },
        ]);
        let [snapshot, control] = water70(&w, 42)[0];
        assert_eq!((snapshot.samples, snapshot.gpu_us, snapshot.rejected), (2, 6., 0));
        assert_eq!((control.samples, control.gpu_us, control.rejected), (1, 9., 9));
        assert_eq!(paired69(&w, 42).map(|p| p.samples), [1, 0]);
        assert_eq!(matched(&w, 42), [0; 3]);
        w.counts[WATCH.len()].overflow = 1;
        assert_eq!(water70(&w, 42)[0].map(|p| p.samples), [0, 0]);
    }

    #[test]
    #[ignore = "run alone with RX 7900 XTX, diagnostic capture profile and LARP_OPT69_GPU=1"]
    fn opt69_gpu_water_snapshot_survives_overwrite() {
        water_device_test(1);
    }

    #[test]
    #[ignore = "run alone with RX 7900 XTX, capture, LARP_OPT69_GPU=1 and LARP_OPT70_PROBE=1"]
    fn opt70_gpu_water_probes_survive_reuse() {
        water_device_test(4);
    }

    fn water_device_test(steps: usize) {
        use crate::queues::GRAPHICS;
        use std::time::{Duration, Instant};
        let host = crate::host::host().expect("D3D12 device");
        assert!(crate::opt56::gpu69() && crate::opt56::capture());
        assert_eq!(probe70(), steps == 4);
        let (_, hz) = host.queue_clock(GRAPHICS).unwrap();
        // SAFETY: private test fence, signalled only on the graphics queue.
        let fence: ID3D12Fence = unsafe { host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap() };
        let (src, ptr) = host.upload_buffer(crate::hostmem::Pool::Upload, PART_BYTES).unwrap();
        // SAFETY: exactly one initialized upload record.
        unsafe { ptr.cast::<[u32; 3]>().write_unaligned([115_200, 1, 1]) };
        for i in 0..steps * WATER.len() {
            let mut list = host.new_list().unwrap();
            list.mark_title();
            let step = i / WATER.len();
            let shader = i % WATER.len();
            let hash = WATER[shader];
            let target = WATCH.len() + shader;
            let index = (0..EVERY).find(|&n| selected(target, n)).unwrap() + step as u64 * EVERY;
            ELIGIBLE[target].store(index, Relaxed);
            // Use the first GPU-produced tuple as an ordinary unsplit
            // argument, then overwrite it. No title shader or game launch.
            let (dst, at) = crate::indirect::bound_split(&list, (&src, 0)).unwrap();
            let old = crate::cardzones::title_records(Some("phase 11: scene water"));
            let pair = begin(&list, hash, &dst, at, packed(false)).expect("water sample");
            crate::cardzones::title_records(old);
            pair.finish(&list);
            barriers::wait(&list, Wait::CopyBefore);
            // SAFETY: one 12-byte record, offsets and resources from bound_split.
            unsafe { list.list.CopyBufferRegion(&dst, at, &src, 0, PART_BYTES) };
            barriers::wait(&list, Wait::CopyAfter);
            list.close();
            let value = i as u64 + 1;
            list.light58.submitted(value, GRAPHICS, 0);
            host.run_own_on_queue_for_test(GRAPHICS, &list.list, &fence, value).unwrap();
            let until = Instant::now() + Duration::from_secs(15);
            let done = loop {
                // SAFETY: the test owns this fence through completion.
                let done = unsafe { fence.GetCompletedValue() };
                assert_ne!(done, u64::MAX);
                if done >= value { break done; }
                assert!(Instant::now() < until, "test queue timed out");
                std::thread::sleep(Duration::from_millis(1));
            };
            list.light58.landed(list.id(), GRAPHICS, value, value, || (done, hz));
            let row = window().lock().unwrap().water[i];
            assert_eq!((row.sample.target, row.sample.phase, row.hz), (target, 11, hz));
            if matches!(step, 1 | 2) {
                assert!(row.sample.timing_only);
                assert_eq!((row.status, row.nonempty, row.groups), ("timing", 0, 0));
                assert_eq!(row.args, [[0; 3]; 4]);
            } else {
                assert!(!row.sample.timing_only);
                assert_eq!(row.status, "paired");
                assert_eq!(row.args, [[65_535, 1, 1], [0; 3], [0; 3], [0; 3]]);
                assert_eq!(row.groups, 65_535);
            }
            assert_eq!(PENDING[target].load(Relaxed), 0);
            list.release();
        }
        assert!(window().lock().unwrap().rows.is_empty());
    }

    #[test]
    #[ignore = "requires D3D12: validates the private timestamp/argument readback on a GPU"]
    fn opt58_gpu_private_snapshot_survives_overwrite() {
        let host = crate::host::host().expect("D3D12 device");
        let slot = Slot::create().expect("timestamp pair and argument buffer");
        let (src, ptr) = host.upload_buffer(crate::hostmem::Pool::Upload, PART_BYTES).unwrap();
        // SAFETY: the host upload holds this one 12-byte record.
        unsafe { ptr.cast::<[u32; 3]>().write_unaligned([115_200, 1, 1]) };
        let list = host.new_list().unwrap();
        let (dst, at) = crate::indirect::bound_split(&list, (&src, 0)).unwrap();
        let p = slot.snapshot(&list, &dst, at, 48);
        p.finish(&list);
        // Deliberately overwrite the first scratch tuple after the snapshot.
        barriers::wait(&list, Wait::CopyBefore);
        // SAFETY: same two live buffers, both containing at least one record.
        unsafe { list.list.CopyBufferRegion(&dst, at, &src, 0, PART_BYTES) };
        barriers::wait(&list, Wait::CopyAfter);
        list.close();
        host.execute(&[&list]);
        let (args, _) = slot.read(packed(true), false).expect("finished readback");
        assert_eq!(args.map(|xyz| xyz[0]), [65_535, 49_665, 0, 0]);
        assert_eq!(totals(&args, packed(true)), Some((2, 115_200)));
        list.release();
    }
}
