//! Opt26/28. A small, isolated native queue for audited title dispatches.
//! All original barriers, uploads and state tracking stay in the DIRECT
//! prefix. The following DIRECT list replays state. Both directions of
//! the handoff are GPU-side and remain inside the original fence group.
use super::{Host, HostList};
use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Result;

static LANE: OnceLock<Option<Mutex<Lane>>> = OnceLock::new();
static COUNTS: [AtomicU64; 15] = [const { AtomicU64::new(0) }; 15];
static POOL: Mutex<Vec<Pair>> = Mutex::new(Vec::new());

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        !cfg!(feature = "diagnostics")
            && std::env::var("LARP_OPT28_TITLE").as_deref() == Ok("1")
            && !super::on_wine()
            && super::late()
    })
}

pub(crate) fn count(i: usize) {
    COUNTS[i].fetch_add(1, Relaxed);
}

pub(crate) fn report(report: u64) {
    let [
        seen,
        listed,
        denied,
        state,
        measurement,
        failed,
        recorded,
        submitted,
        graphics,
        compute,
        limit,
        fresh,
        indirect_hits,
        blocked_boundary,
        incomplete_roots,
    ] = COUNTS.each_ref().map(|v| v.swap(0, Relaxed));
    let available = u8::from(matches!(LANE.get(), Some(Some(_))));
    let tag = crate::cardzones::sample::tag();
    tracing::info!(
        "{tag} title report={report} seen={seen} listed={listed} denied={denied} state={state} measurement={measurement} failed={failed} recorded={recorded} submitted={submitted} from_graphics={graphics} from_compute={compute} limited={limit} fresh={fresh} available={available} indirect_hits={indirect_hits} blocked_boundary={blocked_boundary} incomplete_roots={incomplete_roots}"
    );
}

struct Lane {
    queue: ID3D12CommandQueue,
    enter: [ID3D12Fence; 2],
    first: Option<ID3D12CommandQueue>,
    exit: ID3D12Fence,
    sent: u64,
}

impl Lane {
    fn new(device: &ID3D12Device) -> Result<Self> {
        // SAFETY: descriptor valid through the call and fences belong to this device.
        unsafe {
            Ok(Self {
                queue: device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_COMPUTE,
                    ..Default::default()
                })?,
                enter: [
                    device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                    device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                ],
                first: None,
                exit: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                sent: 0,
            })
        }
    }

    // One inbound fence per original queue is needed when producers differ:
    // an early signal from another queue must never satisfy our wait. The
    // caller provides ordering per producer. The exit has only one signaler.
    fn run(
        &mut self,
        producer: &ID3D12CommandQueue,
        batch: &[Option<ID3D12CommandList>],
    ) -> Result<()> {
        let n = self
            .sent
            .checked_add(1)
            .ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
        // The singleton Host has exactly two possible DIRECT producers.
        let index = usize::from(&*self.first.get_or_insert_with(|| producer.clone()) != producer);
        // SAFETY: the closed COMPUTE commands and allocator remain attached to
        // the originating flight through its downstream completion fence.
        unsafe {
            producer.Signal(&self.enter[index], n)?;
            self.queue.Wait(&self.enter[index], n)?;
            self.queue.ExecuteCommandLists(batch);
            self.queue.Signal(&self.exit, n)?;
            producer.Wait(&self.exit, n)?;
        }
        self.sent = n;
        Ok(())
    }
}

type Pair = (ID3D12CommandAllocator, ID3D12GraphicsCommandList);

pub(crate) struct Job {
    pair: Option<Pair>,
    cmd: ID3D12CommandList,
}

impl Drop for Job {
    fn drop(&mut self) {
        // HostList::clear only runs after completion (or before submission).
        if let Some(pair) = self.pair.take() {
            let mut free = POOL.lock().unwrap_or_else(|e| e.into_inner());
            if free.len() < 32 {
                free.push(pair);
            }
        }
    }
}

fn pair(device: &ID3D12Device) -> Result<Pair> {
    let free = POOL.lock().unwrap_or_else(|e| e.into_inner()).pop();
    // SAFETY: a retired pair or a new allocator and list of matching type.
    unsafe {
        if let Some((a, list)) = free {
            a.Reset()?;
            list.Reset(&a, None)?;
            return Ok((a, list));
        }
        let a: ID3D12CommandAllocator =
            device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COMPUTE)?;
        let list = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COMPUTE, &a, None)?;
        count(11);
        Ok((a, list))
    }
}

pub(crate) fn build(record: impl FnOnce(&ID3D12GraphicsCommandList)) -> Option<Job> {
    let host = super::host_if_initialized()?;
    let lane = LANE.get_or_init(|| {
        if !host.opt24_adapter() {
            return None;
        }
        match Lane::new(&host.device) {
            Ok(lane) => {
                tracing::info!("Opt28 title COMPUTE initialized");
                Some(Mutex::new(lane))
            }
            Err(e) => {
                tracing::warn!(error=%e, "Opt28 keeping DIRECT");
                None
            }
        }
    });
    lane.as_ref()?;
    let (a, list) = pair(&host.device).ok()?;
    record(&list);
    // SAFETY: end the only recording before exposing the list to submission.
    unsafe {
        list.Close().ok()?;
    }
    let cmd = list.clone().into();
    Some(Job {
        pair: Some((a, list)),
        cmd,
    })
}

#[derive(Default)]
pub(super) struct Slot(OnceLock<Mutex<Option<Job>>>);

impl Slot {
    pub(super) fn clear(&self) {
        if let Some(j) = self.0.get() {
            j.lock().unwrap_or_else(|e| e.into_inner()).take();
        }
    }
    pub(super) fn command(&self) -> Option<ID3D12CommandList> {
        self.0
            .get()?
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|j| j.cmd.clone())
    }
}

impl HostList {
    pub(crate) fn opt28_safe_boundary(&self) -> bool {
        if self.queries.open()
            || self.queries.has_work()
            || self.has_away.load(Relaxed)
            || self.pix_depth.load(Relaxed) != 0
            || self.untouched()
        {
            return false;
        }
        let d = self.deferred();
        !d.budget_zeroed && d.at_close.is_empty() && d.writes.is_empty()
    }

    pub(crate) fn opt28_attach(&self, job: Job) {
        let m = self.opt28.0.get_or_init(Mutex::default);
        let mut slot = m.lock().unwrap_or_else(|e| e.into_inner());
        assert!(slot.is_none());
        *slot = Some(job);
        count(6);
    }
}

impl Host {
    pub(super) fn send_mixed(&self, q: usize, lists: &[Option<ID3D12CommandList>]) -> Result<()> {
        let direct = &self.queues[q];
        let mut start = 0;
        for (i, cmd) in lists.iter().enumerate() {
            // SAFETY: these are the submission's closed, live command lists.
            if !cmd
                .as_ref()
                .is_some_and(|l| unsafe { l.GetType() } == D3D12_COMMAND_LIST_TYPE_COMPUTE)
            {
                continue;
            }
            if start < i {
                unsafe {
                    direct.ExecuteCommandLists(&lists[start..i]);
                }
            }
            let lane = LANE
                .get()
                .and_then(Option::as_ref)
                .expect("native list requires initialized queue");
            lane.lock()
                .unwrap_or_else(|e| e.into_inner())
                .run(direct, &lists[i..i + 1])?;
            count(7);
            count(if q == crate::queues::GRAPHICS { 8 } else { 9 });
            start = i + 1;
        }
        if start < lists.len() {
            // SAFETY: only DIRECT entries remain.
            unsafe {
                direct.ExecuteCommandLists(&lists[start..]);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
