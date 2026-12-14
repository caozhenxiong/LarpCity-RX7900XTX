//! Sparse IA layouts on the RDNA 3 path. Keep the command list's exact
//! previous bindings outside the range written. Never omit a slot used by
//! this input layout, including an explicit unbind of an active slot.
use super::{D3D12_VERTEX_BUFFER_VIEW as View, SentInput};
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

static SKIPPED: AtomicU64 = AtomicU64::new(0);
static REMOVED: AtomicU64 = AtomicU64::new(0);

pub(crate) fn report_opt55() {
    if crate::opt55::enabled(55) {
        let skipped = SKIPPED.swap(0, Relaxed);
        let removed = REMOVED.swap(0, Relaxed);
        tracing::info!("Opt55 vertex skipped_binds={skipped} removed_slots={removed}");
    }
}

impl SentInput {
    /// 'slots' is derived directly from the HostPipeline input layout,
    /// not from the title's buffer bindings. Views have already been
    /// refreshed and retained as usual. Leave unobserved slots outside
    /// the required write intact, never rebind a stale view into a hole.
    pub(super) fn sparse_span(&mut self, views: &[View], slots: u32) -> Option<Range<usize>> {
        let prior = &self.vertex;
        // Unknown slots, e.g. after replay, must be initialized explicitly.
        if prior.len() < views.len() || views.len() > 32 {
            return self.vertex_span(views, crate::opt40::batch());
        }
        let mut dirty = 0u32;
        for (i, (a, b)) in prior.iter().zip(views).enumerate() {
            dirty |= u32::from(a != b) << i;
        }
        if dirty == 0 {
            return None;
        }
        let span = |bits: u32| bits.trailing_zeros() as usize..(32 - bits.leading_zeros()) as usize;
        let used = dirty & slots;
        if used == 0 {
            SKIPPED.fetch_add(1, Relaxed);
            REMOVED.fetch_add(span(dirty).len() as u64, Relaxed);
            return None;
        }
        let range = span(used);
        let removed = span(dirty).len() - range.len();
        if removed != 0 {
            REMOVED.fetch_add(removed as u64, Relaxed);
        }
        // Interior holes use the same null views as Opt47. Retaining the
        // original outside this span is important when another PSO reads it.
        self.vertex[range.clone()].copy_from_slice(&views[range.clone()]);
        Some(range)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt55_sparse_binds_skip_only_inactive_changes() {
        let v = |address| View {
            BufferLocation: address,
            ..View::default()
        };
        let mut sent = SentInput::default();
        let full = [v(1), v(2), v(3), v(4)];
        assert_eq!(sent.sparse_span(&full, 15), Some(0..4));
        assert_eq!(sent.sparse_span(&[v(0), v(2), v(0), v(4)], 10), None);
        assert_eq!(sent.vertex, full);
        assert_eq!(sent.sparse_span(&[v(0), v(0), v(0), v(4)], 10), Some(1..2));
        assert_eq!(sent.vertex, [v(1), v(0), v(3), v(4)]);
        assert_eq!(sent.sparse_span(&full, 15), Some(1..2));
        sent.clear();
        assert_eq!(sent.sparse_span(&[v(0), v(0), v(0), v(4)], 8), Some(0..4));
    }

    #[test]
    fn opt55_sparse_spans_replay_on_modeled_host_ia() {
        let mut sent = SentInput::default();
        let mut host = [View::default(); 32];
        let mut seed = 0x8dd3e7a5u32;
        for step in 0..4096u32 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let slots = seed.rotate_left(step % 32);
            if step % 211 == 0 {
                sent.clear();
                host.fill(View::default());
            }
            let n = (32 - slots.leading_zeros()) as usize;
            let mut next = [View::default(); 32];
            for (slot, v) in next.iter_mut().enumerate() {
                if slots & (1 << slot) != 0 {
                    v.BufferLocation = u64::from((slot as u32 + step / 17) % 31);
                }
            }
            if let Some(span) = sent.sparse_span(&next[..n], slots) {
                host[span.clone()].copy_from_slice(&next[span]);
            }
            assert_eq!(sent.vertex, &host[..sent.vertex.len()]);
            for (i, (actual, wanted)) in host.iter().zip(next).enumerate() {
                if slots & (1 << i) != 0 {
                    assert_eq!(*actual, wanted);
                }
            }
        }
    }
}
