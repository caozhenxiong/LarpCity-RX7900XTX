//! Native COMPUTE for the layer's known buffer-copy + hash workload only.
//! Title lists and mixed-state preludes remain DIRECT. This first version
//! preserves both edges of the old graphics ordering and does not claim
//! graphics overlap. Retire the trial switch after measuring on AMD.
use super::{Host, Prelude};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::{Interface, Result};

static SUBMITS: AtomicU64 = AtomicU64::new(0);
static FALLBACKS: AtomicU64 = AtomicU64::new(0);
static GROUPS: AtomicU64 = AtomicU64::new(0);

/// Signal behind a complete upload+hash list. A single-use token keeps
/// the deferred join attached to exactly the lane that produced it.
#[must_use]
pub(super) struct Completion(ID3D12Fence, u64);

pub(super) struct Lane {
    queue: ID3D12CommandQueue,
    enter: ID3D12Fence,
    exit: ID3D12Fence,
    sent: u64,
    spare: Vec<Prelude>,
    unavailable: bool,
}

pub(super) fn requested() -> bool {
    std::env::var("LARP_OPT21_NATIVE").as_deref() == Ok("1")
}

impl Lane {
    pub(super) fn for_host(host: &Host) -> Option<Self> {
        if !requested() || super::on_wine() || !host.is_amd() || crate::queues::for_kind(2) == 0 {
            return None;
        }
        match Self::new(&host.device) {
            Ok(lane) => {
                tracing::info!(
                    "Opt21 AMD COMPUTE ready for buffer uploads with hash dispatch only"
                );
                Some(lane)
            }
            Err(e) => {
                FALLBACKS.fetch_add(1, Relaxed);
                tracing::warn!(error = %e, "Opt21 initialization failed, retaining DIRECT");
                None
            }
        }
    }

    fn new(device: &ID3D12Device) -> Result<Self> {
        // SAFETY: device and queue descriptors live through creation.
        unsafe {
            let queue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_COMPUTE,
                ..Default::default()
            })?;
            Ok(Self {
                queue,
                enter: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                exit: device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?,
                sent: 0,
                spare: Vec::new(),
                unavailable: false,
            })
        }
    }

    fn make_pair(device: &ID3D12Device) -> Result<Prelude> {
        // SAFETY: command list and allocator are both COMPUTE and used as a pair.
        unsafe {
            let alloc: ID3D12CommandAllocator =
                device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COMPUTE)?;
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COMPUTE, &alloc, None)?;
            list.Close()?;
            Ok((alloc, list))
        }
    }

    pub(super) fn take(&mut self, device: &ID3D12Device) -> Option<Prelude> {
        if self.unavailable || self.sent == u64::MAX {
            return None;
        }
        if let Some(pair) = self.spare.pop() {
            return Some(pair);
        }
        match Self::make_pair(device) {
            Ok(pair) => Some(pair),
            Err(e) => {
                self.disable(e);
                None
            }
        }
    }

    pub(super) fn disable(&mut self, e: windows::core::Error) {
        self.unavailable = true;
        FALLBACKS.fetch_add(1, Relaxed);
        tracing::warn!(error = %e, "Opt21 setup failed before submission, retaining DIRECT");
    }

    pub(super) fn recycle(&mut self, pair: Prelude) {
        self.spare.push(pair);
    }

    /// Called under CARD_WORK; only the known closed hash list is accepted.
    /// A failure once queue operations begin must not replay the submission.
    pub(super) fn submit(
        &mut self,
        graphics: &ID3D12CommandQueue,
        list: &ID3D12GraphicsCommandList,
        groups: u64,
    ) -> Result<()> {
        let token = self.begin_group(graphics, list, groups)?;
        self.join_group(graphics, token)
    }

    pub(super) fn begin_group(
        &mut self,
        graphics: &ID3D12CommandQueue,
        list: &ID3D12GraphicsCommandList,
        groups: u64,
    ) -> Result<Completion> {
        let value = self.sent + 1;
        let lists = [Some(list.cast::<ID3D12CommandList>()?)];
        // SAFETY: same device. Every wait has a preceding successful signal.
        // The following graphics fence covers exit, so CardPlan retains
        // allocator, list and buffers until the normal retirement point.
        unsafe {
            debug_assert_eq!(list.GetType(), D3D12_COMMAND_LIST_TYPE_COMPUTE);
            graphics.Signal(&self.enter, value)?;
            if self.enter.GetCompletedValue() < value {
                self.queue.Wait(&self.enter, value)?;
            }
            self.queue.ExecuteCommandLists(&lists);
            self.queue.Signal(&self.exit, value)?;
        }
        self.sent = value;
        SUBMITS.fetch_add(1, Relaxed);
        GROUPS.fetch_add(groups, Relaxed);
        Ok(Completion(self.exit.clone(), value))
    }

    pub(super) fn join_group(
        &self,
        graphics: &ID3D12CommandQueue,
        Completion(fence, value): Completion,
    ) -> Result<()> {
        debug_assert!(fence == self.exit && value == self.sent);
        // SAFETY: begin_group has already issued the corresponding Signal.
        unsafe { graphics.Wait(&fence, value) }
    }
}

pub(super) fn report(report: u64) {
    let submissions = SUBMITS.swap(0, Relaxed);
    let groups = GROUPS.swap(0, Relaxed);
    let fallback = FALLBACKS.swap(0, Relaxed);
    let scans = super::opt22::SCANS.swap(0, Relaxed);
    let copies = super::opt22::COPIES.swap(0, Relaxed);
    let tag = crate::cardzones::sample::tag();
    tracing::info!(
        "{tag} scheduling report={report} native_lists={submissions} hash_groups={groups} setup_fallback={fallback} covered_scans={scans} transitive_copy={copies}"
    );
}

#[cfg(test)]
mod tests;
