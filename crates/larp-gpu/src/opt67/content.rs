//! Diagnostic reproducer, not a renderer fix. Run alone. No title files.
//! The same range and two distinct D3D resources make stale generations visible.
use super::Shadow;
use crate::{
    barriers::{Wait, wait},
    host,
    hostmem::Pool,
    opt67, regions,
};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, D3D12_RANGE, ID3D12Fence};

#[test]
#[ignore = "RX 7900 XTX D3D12, Opt67 enabled. Intentionally triggers stale-read telemetry"]
fn opt67_content_recheck_is_not_a_copyback() {
    larp_core::logging::init();
    let host = host::host().unwrap();
    let mut cpu = vec![0x11u8; 384];
    let base = cpu.as_ptr() as usize;
    let start = base + 128;
    let (buffer, ptr) = host.upload_buffer(Pool::Upload, 384).unwrap();
    // SAFETY: live buffer for the CPU window used by Shadow::copy.
    let addr = unsafe { buffer.GetGPUVirtualAddress() };
    let mut window = Shadow::new(buffer, ptr, addr, base as u64, 384);
    window.window = true;
    // SAFETY: private queue fence. Map only after checking explicit completion.
    let fence: ID3D12Fence = unsafe { host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap() };
    let mut previous = None;
    let mut epoch = opt67::created([2560, 1440], [3840, 2160]);
    assert_ne!(epoch, 0);
    for (version, size, marker) in [(1, [2224, 1248], 0x63u8), (2, [2560, 1440], 0x97)] {
        assert!(regions::take(start, 128));
        let owned = Shadow::owned_copy(start as u64, 128, false).unwrap();
        assert!(owned.taken);
        if let Some(ref old) = previous {
            assert_ne!(&owned.buffer, old);
        }
        let (src, data) = host.upload_buffer(Pool::Upload, 128).unwrap();
        let back = host.read_back_buffer(Pool::ReadBack, 128).unwrap();
        let list = host.new_list().unwrap();
        // SAFETY: mapped private upload and 128 bytes in each live buffer.
        unsafe { data.write_bytes(marker, 128) };
        wait(&list, Wait::CopyBefore);
        unsafe { list.list.CopyBufferRegion(&owned.buffer, 0, &src, 0, 128) };
        wait(&list, Wait::CopyAfter);
        wait(&list, Wait::CopyBefore);
        unsafe { list.list.CopyBufferRegion(&back, 0, &owned.buffer, 0, 128) };
        wait(&list, Wait::CopyAfter);
        list.close();
        host.run_own_on_queue_for_test(crate::queues::GRAPHICS, &list.list, &fence, version)
            .unwrap();
        opt67::destroyed(epoch, true);
        let next = opt67::created(size, [3840, 2160]);
        assert!(next > epoch);
        epoch = next;
        let until = Instant::now() + Duration::from_secs(15);
        // SAFETY: the queue and its private signal are live throughout the test.
        while unsafe { fence.GetCompletedValue() } < version {
            assert!(Instant::now() < until);
            std::thread::yield_now();
        }
        assert_eq!(unsafe { fence.GetCompletedValue() }, version);
        let mut mapped = std::ptr::null_mut();
        let range = D3D12_RANGE { Begin: 0, End: 128 };
        // SAFETY: completed 128-byte readback of this resource, no CPU write.
        let fresh = unsafe {
            back.Map(0, Some(&range), Some(&mut mapped)).unwrap();
            let bytes = std::slice::from_raw_parts(mapped.cast::<u8>(), 128).to_vec();
            back.Unmap(0, Some(&D3D12_RANGE::default()));
            bytes
        };
        assert_eq!(fresh, [marker; 128]);
        list.release();
        let check = |from: usize, to: usize, expected: &[u8]| {
            let mut direct = vec![0; to - from];
            assert!(host::read_into((base + from) as *const u8, &mut direct));
            assert_eq!(direct, &expected[from..to]);
            assert_eq!(window.copy(base + from, base + to), to - from);
            // SAFETY: mapped CPU window contains these bytes after the synchronous copy.
            assert_eq!(
                unsafe { std::slice::from_raw_parts(ptr.add(from), to - from) },
                &expected[from..to]
            );
        };
        let mut landed = cpu.clone();
        landed[128..256].copy_from_slice(&fresh);
        let ranges = [(144, 224), (64, 192), (192, 320)];
        for (a, b) in ranges {
            assert_ne!(cpu[a..b], landed[a..b]);
            check(a, b, &cpu);
            opt67::sweep();
            check(a, b, &cpu);
        }
        // Positive control: install the verified snapshot in this private fixture
        // only. A real CPU landing would also require proof of the last writer,
        // allocation generation and the absence of subsequent interfering writes.
        assert!(regions::untake(start));
        cpu[128..256].copy_from_slice(&fresh);
        for (a, b) in ranges {
            check(a, b, &landed);
            check(a, b, &landed);
        }
        previous = Some(owned.buffer.clone());
        eprintln!(
            "Opt67 content epoch={epoch} fence={version} ranges=3 readers=2 first=stale repeat=stale after_explicit_landing=fresh"
        );
    }
}
