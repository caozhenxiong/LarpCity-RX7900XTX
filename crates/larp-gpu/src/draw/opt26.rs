//! Restrict the native lane to the audited Opt25 game-cache programs.
use super::{Arg, Had, HostList, State, This, group_base};
use crate::host::opt28::{self, count};
use crate::pipeline::host::HostPipeline;
use larp_shader::emit::{SLOT_SHIFTS, SLOT_STRIDES, SLOT_TABLES};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use windows::Win32::Graphics::Direct3D12::*;

static FRAME: AtomicU64 = AtomicU64::new(u64::MAX);

fn digest(hash: &str) -> Option<&'static str> {
    Some(match hash {
        "e30970f1727063fd" => "7f9c014f4c1a18779b125b233e7105d00eaba7f229a9a3f70202888b960592af",
        "4a05640ec16718ad" => "ac52f03587ba0f60f1a64f0f1bd10ee1caabb93ed11ea6b575e002165688ffca",
        "82a2ad6d07417d36" => "ea7e20412ac5de6bfd07e23c5524e24852460edad66271ab633c9a25f3a555db",
        "cb90a66c7fe122aa" => "8fd9053bd323c483f74af91db81564cbf454335cfa8cab5aac2f80bded866f34",
        "3cf39f4495b908d0" => "8fea6a6f24b685b1af9d33645914d4aeea0e1cb0520adec3f0907f6923ef609a",
        _ => return None,
    })
}

fn complete(args: &[Had], words: u32, base: u32) -> bool {
    let [c, t, a, b] = args else {
        return false;
    };
    c.kind == Arg::Constants as u8
        && c.words.len() == words as usize
        && c.words.get(base as usize) == Some(&0)
        && t.kind == Arg::Table as u8
        && t.value != 0
        && [a, b]
            .iter()
            .all(|v| v.kind == Arg::Srv as u8 && v.value != 0)
}

// Indirect argument buffers cannot be consumed by this dispatch-only lane.
// Count even excluded matches to distinguish them from an unseen shader.
pub(super) fn indirect(p: &HostPipeline) {
    if opt28::enabled()
        && p.stages
            .first()
            .is_some_and(|s| digest(&s.shader.hash).is_some())
    {
        count(12);
    }
}

impl State {
    pub(super) fn opt26_prepare(&mut self, p: &HostPipeline) -> bool {
        if !opt28::enabled() {
            return false;
        }
        count(0);
        let [s] = p.stages.as_slice() else {
            return false;
        };
        let Some(expected) = digest(&s.shader.hash) else {
            return false;
        };
        count(1);
        if crate::cardzones::sample::active()
            || crate::cardzones::times()
            || crate::pix::capturing()
            || crate::pix::forward_enabled()
        {
            count(4);
            return false;
        }
        let frame = crate::frame::current();
        if FRAME.load(Relaxed) == frame {
            count(10);
            return false;
        }
        let t = s.translated();
        if s.quad
            || s.walks_listed
            || s.heap_structures
            || s.plan.structures
            || t.replaced
            || t.stores_images
            || !s.root_cbvs.is_empty()
            || !s.root_uavs.is_empty()
            || s.root_srvs != [(SLOT_TABLES, 1), (SLOT_SHIFTS, 2), (SLOT_STRIDES, 3)]
            || blake3::hash(&t.host.dxil).to_hex().as_str() != expected
        {
            count(2);
            return false;
        }
        // Rebind all four parameters, including on a reused signature. A
        // skipped optional root must never replay stale state into COMPUTE.
        self.sent.begin(true);
        true
    }

    pub(super) fn opt26_record(
        &self,
        list: &HostList,
        p: &HostPipeline,
        [x, y, z]: [u32; 3],
    ) -> Option<(HostList, opt28::Job)> {
        let reject = || {
            count(3);
            None
        };
        if !list.opt28_safe_boundary() {
            count(13);
            return reject();
        }
        if x > crate::indirect::PART
            || [x, y, z].iter().any(|&v| v == 0 || v > 65535)
            || self.heaps != self.host_heaps
        {
            return reject();
        }
        let Some((0, words)) = p.stages[0].user_data else {
            return reject();
        };
        let Some((0, base)) = group_base(p) else {
            return reject();
        };
        let Some(args) = self.sent.had[1].get(..4) else {
            return reject();
        };
        if !complete(args, words, base) {
            count(14);
            return reject();
        }
        let mut heaps: [Option<ID3D12DescriptorHeap>; 2] = [None, None];
        let mut n = 0;
        for &h in &self.heaps {
            if h != 0 {
                let Some(heap) = crate::descriptor::heap(h as This).host() else {
                    return reject();
                };
                if n == heaps.len() {
                    return reject();
                }
                heaps[n] = Some(heap.heap.clone());
                n += 1;
            }
        }
        if n == 0 {
            return reject();
        }
        // At most one cut per frame, even with concurrent title recorders.
        let frame = crate::frame::current();
        if FRAME
            .fetch_update(Relaxed, Relaxed, |v| {
                (v == u64::MAX || v < frame).then_some(frame)
            })
            .is_err()
        {
            count(10);
            return None;
        }
        // SAFETY: bind held the PSO, root, heaps and scratch resources in
        // this prefix. Its completion fence follows the native dispatch.
        let Some(job) = opt28::build(|l| unsafe {
            l.SetDescriptorHeaps(&heaps[..n]);
            l.SetComputeRootSignature(&p.root);
            l.SetPipelineState(&p.pso);
            l.SetComputeRoot32BitConstants(0, words, args[0].words.as_ptr().cast(), 0);
            l.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: args[1].value });
            l.SetComputeRootShaderResourceView(2, args[2].value);
            l.SetComputeRootShaderResourceView(3, args[3].value);
            l.Dispatch(x, y, z);
        }) else {
            count(5);
            return None;
        };
        let Some(fresh) = crate::list::fresh_list() else {
            count(5);
            return None;
        };
        static FIRST: std::sync::Once = std::sync::Once::new();
        FIRST.call_once(
            || tracing::info!(shader=%p.stages[0].shader.hash, "Opt26 title dispatch recorded"),
        );
        Some((fresh, job))
    }
}

#[test]
fn opt26_refuses_stale_missing_or_split_roots() {
    let mut args = [
        Had {
            kind: Arg::Constants as u8,
            words: vec![1, 0],
            ..Default::default()
        },
        Had {
            kind: Arg::Table as u8,
            value: 2,
            ..Default::default()
        },
        Had {
            kind: Arg::Srv as u8,
            value: 3,
            ..Default::default()
        },
        Had {
            kind: Arg::Srv as u8,
            value: 4,
            ..Default::default()
        },
    ];
    assert!(complete(&args, 2, 1));
    assert!(!complete(&args, 2, 0));
    assert!(!complete(&args, 3, 1));
    assert!(!complete(&args[..3], 2, 1));
    args[1].kind = 0;
    assert!(!complete(&args, 2, 1));
    assert!(digest("unlisted").is_none());
}
