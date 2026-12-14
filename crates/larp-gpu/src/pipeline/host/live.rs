//! Reuse identical live D3D12 pipeline states without retaining unused objects.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};

use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12PipelineState};
use windows::core::Interface;

// Weak entries left by disk-only warmup are removed periodically.
const PRUNE_INTERVAL: u32 = 512;
pub(super) static RELEASED: AtomicU64 = AtomicU64::new(0);

struct Live<T> {
    by_device: HashMap<usize, HashMap<String, Weak<T>>>,
    new_entries: u32,
}

impl<T> Default for Live<T> {
    fn default() -> Self {
        Self {
            by_device: HashMap::new(),
            new_entries: 0,
        }
    }
}

impl<T: Clone> Live<T> {
    fn intern(&mut self, device: usize, name: String, made: &T) -> Arc<T> {
        let entries = self.by_device.entry(device).or_default();
        if let Some(existing) = entries.get(&name).and_then(Weak::upgrade) {
            return existing;
        }
        let kept = Arc::new(made.clone());
        entries.insert(name, Arc::downgrade(&kept));
        self.new_entries += 1;
        if self.new_entries == PRUNE_INTERVAL {
            self.by_device.retain(|_, entries| {
                entries.retain(|_, value| value.strong_count() != 0);
                !entries.is_empty()
            });
            self.new_entries = 0;
        }
        kept
    }
}

/// Publish a successful native creation under the hash of the exact shader
/// bytes, serialized root signature, sampler places and pipeline state used
/// for the blob. The native object keeps its device alive, so a reused device
/// address cannot match a live entry. None of this changes disk lookup or the
/// warm manifest, and dropping the last owner releases this reference.
pub(super) fn publish(
    device: &ID3D12Device,
    name: String,
    made: ID3D12PipelineState,
    share: bool,
) -> (ID3D12PipelineState, Option<Arc<ID3D12PipelineState>>) {
    if !share {
        return (made, None);
    }
    static LIVE: LazyLock<Mutex<Live<ID3D12PipelineState>>> = LazyLock::new(Default::default);
    let live = LIVE.lock().unwrap_or_else(|e| e.into_inner()).intern(
        device.as_raw() as usize,
        name,
        &made,
    );
    // The potentially expensive release of a duplicate takes place with the
    // registry unlocked.
    if made.as_raw() != live.as_raw() {
        RELEASED.fetch_add(1, Ordering::Relaxed);
    }
    ((*live).clone(), Some(live))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_only_the_same_live_description_on_the_same_device() {
        let mut live = Live::default();
        let first = live.intern(1, "pso".to_owned(), &1);
        assert!(Arc::ptr_eq(&first, &live.intern(1, "pso".to_owned(), &2)));
        assert_eq!(*live.intern(2, "pso".to_owned(), &3), 3);
        assert_eq!(*live.intern(1, "changed".to_owned(), &4), 4);
        let old = Arc::downgrade(&first);
        drop(first);
        assert!(old.upgrade().is_none());
        assert_eq!(*live.intern(1, "pso".to_owned(), &5), 5);
    }

    #[test]
    fn prunes_dead_owners_but_keeps_live_ones() {
        let mut live = Live::default();
        let keep = live.intern(1, "keep".to_owned(), &0);
        for i in 1..PRUNE_INTERVAL {
            live.intern(2, i.to_string(), &0);
        }
        assert_eq!(live.by_device[&2].len(), 1);
        assert!(Arc::ptr_eq(&keep, &live.intern(1, "keep".to_owned(), &1)));
    }
}
