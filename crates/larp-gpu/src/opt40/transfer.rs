//! Standalone Opt35 copy validation. Run alone so the debug layer is
//! enabled before the process creates its first D3D12 device.

use crate::{host, hostmem::Pool};
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1,
    IDXGIFactory4,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

const BYTES: usize = 1 << 20;

fn validate_messages(info: &ID3D12InfoQueue) {
    // SAFETY: the message and its description are copied into one buffer
    // of the size requested by the debug layer, aligned for D3D12_MESSAGE.
    unsafe {
        let messages = info.GetNumStoredMessages();
        for index in 0..messages {
            let mut size = 0;
            info.GetMessage(index, None, &mut size).unwrap();
            assert!(size >= size_of::<D3D12_MESSAGE>());
            let mut storage = vec![0u64; size.div_ceil(8)];
            let ptr = storage.as_mut_ptr().cast::<D3D12_MESSAGE>();
            info.GetMessage(index, Some(ptr), &mut size).unwrap();
            let msg = &*ptr;
            if msg.Severity.0 <= D3D12_MESSAGE_SEVERITY_ERROR.0 {
                let text = std::slice::from_raw_parts(msg.pDescription, msg.DescriptionByteLength);
                panic!(
                    "D3D12 validation error {}: {}",
                    msg.ID.0,
                    String::from_utf8_lossy(text)
                );
            }
        }
        assert_eq!(info.GetNumMessagesDiscardedByMessageCountLimit(), 0);
        eprintln!("Opt35 debug_layer=on messages={messages} errors=0");
    }
}

#[test]
#[ignore = "native RX 7900 XTX, requires GPU_UPLOAD support; run alone"]
fn opt35_upload_transfer() {
    assert!(host::host_cell().get().is_none(), "run this test alone");
    // SAFETY: the host creates the only device after debug setup. All lists,
    // resources and the allocator live until the copy queue signals its fence.
    unsafe {
        let mut debug: Option<ID3D12Debug> = None;
        if !host::d3d12_debug_on()
            && D3D12GetDebugInterface(&mut debug).is_ok()
            && let Some(layer) = &debug
        {
            layer.EnableDebugLayer();
        }
        let host = host::host().expect("LarpCity D3D12 host");
        let device = &host.device;
        let info = device.cast::<ID3D12InfoQueue>().ok();
        if info.is_none() {
            assert!(
                debug.is_none() && !host::d3d12_debug_on(),
                "requested debug layer unavailable"
            );
            eprintln!("Opt35 debug_layer=unavailable validation=skipped");
        }
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
        let adapter: IDXGIAdapter1 = factory.EnumAdapterByLuid(device.GetAdapterLuid()).unwrap();
        let desc = adapter.GetDesc1().unwrap();
        let name = String::from_utf16_lossy(&desc.Description);
        eprintln!(
            "Opt35 adapter={} vendor={:04x} device={:04x}",
            name.trim_end_matches('\0'),
            desc.VendorId,
            desc.DeviceId
        );
        assert_eq!(desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32, 0);
        assert!(
            host.opt24_adapter(),
            "expected native AMD Radeon RX 7900 XTX"
        );

        let kind = D3D12_COMMAND_LIST_TYPE_COPY;
        let queue: ID3D12CommandQueue = device
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: kind,
                ..Default::default()
            })
            .unwrap();
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(kind).unwrap();
        let list: ID3D12GraphicsCommandList =
            device.CreateCommandList(0, kind, &allocator, None).unwrap();
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        let gpu = host
            .card_mapped_buffer(Pool::Upload, BYTES as u64)
            .expect("GPU_UPLOAD required");
        let system = host
            .upload_buffer(Pool::Upload, BYTES as u64)
            .expect("UPLOAD required");
        let output = host
            .read_back_buffer(Pool::ReadBack, (BYTES * 2) as u64)
            .expect("READBACK required");
        // Different deterministic byte streams detect swapped or repeated
        // sources. Only the CPU reference and the readback are ever read.
        let mut x = 0x35d0_c0deu32;
        let expected: Vec<u8> = (0..BYTES * 2)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        for (index, ((source, mapped), heap)) in [
            (&gpu, D3D12_HEAP_TYPE_GPU_UPLOAD),
            (&system, D3D12_HEAP_TYPE_UPLOAD),
        ]
        .into_iter()
        .enumerate()
        {
            let mut properties = D3D12_HEAP_PROPERTIES::default();
            source
                .GetHeapProperties(Some(&mut properties), None)
                .unwrap();
            assert_eq!(properties.Type, heap, "unexpected fallback heap");
            assert!(!mapped.is_null());
            let offset = index * BYTES;
            std::ptr::copy_nonoverlapping(expected.as_ptr().add(offset), *mapped, BYTES);
            source.Unmap(0, None);
            list.CopyBufferRegion(&output, offset as u64, source, 0, BYTES as u64);
        }
        list.Close().unwrap();
        let event = CreateEventW(None, false, false, None).unwrap();
        queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
        queue.Signal(&fence, 1).unwrap();
        fence.SetEventOnCompletion(1, event).unwrap();
        let status = WaitForSingleObject(event, 10_000);
        CloseHandle(event).unwrap();
        assert_eq!(status, WAIT_OBJECT_0, "COPY fence timeout");
        device.GetDeviceRemovedReason().unwrap();
        assert_eq!(fence.GetCompletedValue(), 1);

        let mut data = std::ptr::null_mut();
        output
            .Map(
                0,
                Some(&D3D12_RANGE {
                    Begin: 0,
                    End: expected.len(),
                }),
                Some(&mut data),
            )
            .unwrap();
        assert!(!data.is_null());
        let actual = std::slice::from_raw_parts(data.cast::<u8>(), expected.len());
        let mismatch = actual
            .iter()
            .copied()
            .zip(expected.iter().copied())
            .enumerate()
            .find(|(_, (a, b))| a != b);
        output.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        if let Some(info) = &info {
            validate_messages(info);
        }
        if let Some((offset, (got, want))) = mismatch {
            let path = if offset < BYTES {
                "GPU_UPLOAD"
            } else {
                "UPLOAD"
            };
            panic!(
                "{path} mismatch at byte {}: read {got}, expected {want}",
                offset % BYTES
            );
        }
        eprintln!(
            "Opt35 COPY GPU_UPLOAD={BYTES} UPLOAD={BYTES} readback={} mismatches=0",
            expected.len()
        );
    }
}

#[test]
#[ignore = "run alone with Opt40 feature flags on the idle 7900 XTX"]
fn opt40_policy_on_hardware() {
    let h = host::host().expect("D3D12");
    assert!(h.opt24_adapter());
    let f = crate::cardmem::figures().expect("video memory metrics");
    let limit = super::mirror_limit(super::MIB, 1024 * super::MIB);
    eprintln!(
        "Opt40 used={} budget={} mirror_limit={} order={} batch={}",
        f.used,
        f.budget,
        limit,
        super::order(),
        super::batch()
    );
    assert!(super::order() && super::batch() && limit > 1024 * super::MIB);
    let mut staging = crate::staging::Staging::new("Opt40 test", |_, _| {});
    let mut count = 0;
    // Keep all pieces outstanding. Each group of four requires a fresh arena.
    for i in 0..=16 {
        let n = 4 * super::MIB;
        let p = match staging.cut(n) {
            Ok(p) => p,
            Err(want) => staging
                .cut_with(n, want.make().expect("allocation"))
                .ok()
                .unwrap(),
        };
        let mut props = D3D12_HEAP_PROPERTIES::default();
        // SAFETY: the piece owns this resource for the entire query.
        unsafe {
            p.buffer.GetHeapProperties(Some(&mut props), None).unwrap();
        }
        if i < 16 {
            assert_eq!(props.Type, D3D12_HEAP_TYPE_GPU_UPLOAD);
            count += 1;
        } else {
            assert_eq!(props.Type, D3D12_HEAP_TYPE_UPLOAD);
        }
    }
    assert_eq!(super::ARENAS.load(super::Relaxed), 64 * super::MIB);
    eprintln!(
        "Opt40 staging verified {count} GPU_UPLOAD pieces, fifth arena correctly used UPLOAD"
    );
}
