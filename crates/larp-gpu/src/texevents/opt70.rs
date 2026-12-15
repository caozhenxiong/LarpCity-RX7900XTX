//! RX 7900 XTX texture submission. Only the submitting thread can use the
//! fast paths, including when Opt56's detailed timing is disabled.
use super::{Arc, D3D12_RESOURCE_DESC, Found, Registry, Shown, View, address, tx56};
use std::cell::{Cell, RefCell};
use std::sync::OnceLock;

thread_local! {
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    static SIZES: RefCell<Sizes> = const { RefCell::new(Sizes { entries: [None; 8], next: 0 }) };
}

#[inline]
pub(crate) fn active() -> bool {
    ACTIVE.get()
}

pub(crate) struct Scope(bool);

impl Scope {
    pub(crate) fn begin() -> Self {
        static REQUEST: OnceLock<bool> = OnceLock::new();
        let requested =
            *REQUEST.get_or_init(|| std::env::var("LARP_OPT70_TEXTURE").as_deref() == Ok("1"));
        Self::enter(requested && crate::opt55::enabled(48))
    }

    fn enter(enabled: bool) -> Self {
        let outer = enabled && !ACTIVE.replace(true);
        if outer {
            tx56::record(|m| m.tx70_calls += 1);
        }
        Self(outer)
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        if self.0 {
            ACTIVE.set(false);
            SIZES.with_borrow_mut(|sizes| sizes.next = 0);
        }
    }
}

// One host device and node mask 0 throughout a texture_send. Match every
// field of the resource the driver actually created (including alignment
// and flags). Never cache a resource reference, address, budget or failure.
struct Sizes {
    entries: [Option<(D3D12_RESOURCE_DESC, u64)>; 8],
    next: usize,
}

#[inline]
pub(super) fn allocation(desc: D3D12_RESOURCE_DESC, query: impl FnOnce() -> u64) -> u64 {
    if !active() {
        return query();
    }
    let hit = SIZES.with_borrow(|sizes| {
        sizes.entries[..sizes.next.min(sizes.entries.len())]
            .iter()
            .flatten()
            .find_map(|(key, bytes)| (*key == desc).then_some(*bytes))
    });
    if let Some(bytes) = hit {
        tx56::record(|m| m.tx70_alloc_hits += 1);
        return bytes;
    }
    // No TLS borrow over a driver call or log hook.
    tx56::record(|m| m.tx70_alloc_queries += 1);
    let bytes = query();
    if bytes != 0 && bytes != u64::MAX {
        SIZES.with_borrow_mut(|sizes| {
            let index = sizes.next % sizes.entries.len();
            sizes.entries[index] = Some((desc, bytes));
            sizes.next += 1;
        });
    }
    bytes
}

impl Registry {
    // Called under the same registry lock after hold's judgement. Reuse
    // map nodes and the slot vector even when an exchange replaced the
    // texture at the same address. Keep forget_slot + push order exactly.
    // No descriptor, generation or resource identity is assumed unchanged.
    pub(super) fn republish70(&mut self, handle: u64, view: &View, found: &Found) -> bool {
        let (Ok((hosted, _)), View::Placed(_, resource, desc)) = (&found.texture, view) else {
            return false;
        };
        let at = address(desc);
        let Some(shown) = self.by_handle.get_mut(&handle) else {
            return false;
        };
        if shown.address != at {
            return false;
        }
        let Some(slots) = self.by_address.get_mut(&at) else {
            return false;
        };
        self.lingering.remove(&handle);
        let mut words = [0; 10];
        words.copy_from_slice(&desc[..10]);
        *shown = Shown {
            address: at,
            key: crate::resource::placed_desc_key(resource),
            view: words,
        };
        if let [(slot, old)] = slots.as_slice()
            && *slot == handle
            && Arc::ptr_eq(old, hosted)
        {
            return true;
        }
        slots.retain(|(h, _)| *h != handle);
        slots.push((handle, hosted.clone()));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt70_allocation_is_exact_bounded_and_local_to_one_send() {
        let d = D3D12_RESOURCE_DESC {
            Width: 256,
            MipLevels: 4,
            ..Default::default()
        };
        let query = |bytes| allocation(d, || bytes);
        {
            let _off = Scope::enter(false);
            assert!(!active());
            assert_eq!(query(1), 1);
            assert_eq!(query(2), 2);
        }
        {
            let _send = Scope::enter(true);
            assert_eq!(query(0), 0);
            assert_eq!(query(u64::MAX), u64::MAX);
            assert_eq!(query(3), 3);
            assert_eq!(allocation(d, || unreachable!()), 3);
            assert_eq!(
                allocation(
                    D3D12_RESOURCE_DESC {
                        Alignment: 4096,
                        ..d
                    },
                    || 4
                ),
                4
            );
            assert_eq!(
                allocation(D3D12_RESOURCE_DESC { MipLevels: 3, ..d }, || 5),
                5
            );
            assert!(!std::thread::spawn(active).join().unwrap());
            for width in 1..=8 {
                assert_eq!(
                    allocation(D3D12_RESOURCE_DESC { Width: width, ..d }, || width),
                    width
                );
            }
            assert_eq!(query(6), 6);
        }
        assert!(!active());
        let _send = Scope::enter(true);
        assert_eq!(query(7), 7);
    }

    // Pure registry test. An unmade Hosted has no COM or device lifetime.
    fn unmade() -> Arc<super::super::Hosted> {
        Arc::new(super::super::Hosted {
            desc: Default::default(),
            title: [0; 14],
            made: Default::default(),
            preparing: Default::default(),
            kind: 0,
            ready: Default::default(),
            sent: Default::default(),
            queued: Default::default(),
            left: Default::default(),
            entries: Default::default(),
            rest: super::super::SHADER_READ,
            #[cfg(feature = "diagnostics")]
            present: Default::default(),
        })
    }

    #[test]
    fn opt70_same_address_preserves_slot_order_mip_identity_and_misses() {
        let a = unmade();
        let b = unmade();
        let mut base = Registry::default();
        let mut candidate = Registry::default();
        // Two slots alias one address. Republish at a different level, then
        // exchange the texture, move the slot and end with a missing entry.
        for (handle, address, first, texture) in [
            (11, 100, 0, Some(&a)),
            (12, 100, 1, Some(&a)),
            (11, 100, 2, Some(&a)),
            (11, 100, 3, Some(&b)),
            (12, 200, 0, Some(&b)),
            (11, 100, 1, Some(&b)),
            (11, 100, 2, None),
        ] {
            let mut desc = [0; 16];
            desc[4] = first;
            desc[10] = address;
            let mut key = [0; 14];
            key[4] = 256 >> first;
            // The slot records the unclamped view, not the adjusted SRV.
            let view = View::Placed(false, key, desc);
            let found = Found {
                texture: texture
                    .map(|t| (t.clone(), [0; 10]))
                    .ok_or(super::super::Miss::NoEntry),
                miss: None,
                clamped: false,
            };
            base.show(handle, &view, &found);
            let reuse = texture.is_some()
                && candidate
                    .by_handle
                    .get(&handle)
                    .is_some_and(|s| s.address == address as u64);
            let old = candidate.by_address.get(&(address as u64)).map(Vec::as_ptr);
            assert_eq!(candidate.republish70(handle, &view, &found), reuse);
            if reuse {
                assert_eq!(old, Some(candidate.by_address[&(address as u64)].as_ptr()));
            } else {
                candidate.show(handle, &view, &found);
            }
            assert_eq!(candidate.by_handle.len(), base.by_handle.len());
            assert_eq!(candidate.by_address.len(), base.by_address.len());
            for (h, s) in &base.by_handle {
                let got = &candidate.by_handle[h];
                assert_eq!((got.address, got.key, got.view), (s.address, s.key, s.view));
            }
            for (at, slots) in &base.by_address {
                let got = &candidate.by_address[at];
                assert_eq!(got.len(), slots.len());
                for ((h, resource), (expected_h, expected_resource)) in got.iter().zip(slots) {
                    assert_eq!(h, expected_h);
                    assert!(Arc::ptr_eq(resource, expected_resource));
                }
            }
        }
        assert_eq!(Arc::strong_count(&a), 1);
        assert_eq!(Arc::strong_count(&b), 3);
    }
}
