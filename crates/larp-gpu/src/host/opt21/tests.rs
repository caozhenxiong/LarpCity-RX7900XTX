use super::*;
use crate::host::{CARD_COMPARE_WIDE, card_compare_root_signature, transition};
use std::mem::ManuallyDrop;
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, Fxc::D3DCompile, ID3DBlob};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter3, IDXGIFactory4,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

const BYTES: u64 = 65536;

fn buffer(
    device: &ID3D12Device,
    heap: D3D12_HEAP_TYPE,
    state: D3D12_RESOURCE_STATES,
) -> ID3D12Resource {
    let mut out = None;
    let flags = if heap == D3D12_HEAP_TYPE_DEFAULT {
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
    } else {
        D3D12_RESOURCE_FLAG_NONE
    };
    // SAFETY: descriptors are valid for the duration of creation.
    unsafe {
        device
            .CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: heap,
                    CreationNodeMask: 1,
                    VisibleNodeMask: 1,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: BYTES,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    Flags: flags,
                    ..Default::default()
                },
                state,
                None,
                &mut out,
            )
            .unwrap();
    }
    out.unwrap()
}

#[test]
#[ignore = "native AMD DX12 hardware; run alone"]
fn opt21_native_hash_and_fences_match_direct() {
    // SAFETY: an isolated test device. The graphics completion fence is
    // waited with a timeout before any list, allocator or buffer is reused.
    unsafe {
        let mut debug: Option<ID3D12Debug> = None;
        if D3D12GetDebugInterface(&mut debug).is_ok()
            && let Some(layer) = &debug
        {
            layer.EnableDebugLayer();
        }
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
        let device = device.unwrap();
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
        let adapter: IDXGIAdapter3 = factory.EnumAdapterByLuid(device.GetAdapterLuid()).unwrap();
        let desc = adapter.GetDesc1().unwrap();
        assert_eq!(desc.VendorId, 0x1002);
        let info = device.cast::<ID3D12InfoQueue>().ok();
        if let Some(info) = &info {
            info.ClearStoredMessages();
        }
        let gfx: ID3D12CommandQueue = device
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                ..Default::default()
            })
            .unwrap();
        let root = card_compare_root_signature(&device).unwrap();
        let mut code: Option<ID3DBlob> = None;
        D3DCompile(
            CARD_COMPARE_WIDE.as_ptr().cast(),
            CARD_COMPARE_WIDE.len(),
            windows::core::s!("buffer hash"),
            None,
            None,
            windows::core::s!("main"),
            windows::core::s!("cs_5_1"),
            0,
            0,
            &mut code,
            None,
        )
        .unwrap();
        let code = code.unwrap();
        let pso_desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: ManuallyDrop::new(Some(root.clone())),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.GetBufferPointer().cast(),
                BytecodeLength: code.GetBufferSize(),
            },
            ..Default::default()
        };
        let pso: ID3D12PipelineState = device.CreateComputePipelineState(&pso_desc).unwrap();
        drop(ManuallyDrop::into_inner(pso_desc.pRootSignature));
        let make_direct = || {
            let alloc: ID3D12CommandAllocator = device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .unwrap();
            let list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
                .unwrap();
            list.Close().unwrap();
            (alloc, list)
        };
        let mut lane = Lane::new(&device).unwrap();
        let done: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        let mut answers = Vec::new();
        for (i, native) in [false, true, false, true].into_iter().enumerate() {
            let input = buffer(
                &device,
                D3D12_HEAP_TYPE_UPLOAD,
                D3D12_RESOURCE_STATE_GENERIC_READ,
            );
            let local = buffer(
                &device,
                D3D12_HEAP_TYPE_DEFAULT,
                D3D12_RESOURCE_STATE_COMMON,
            );
            let hashes = buffer(
                &device,
                D3D12_HEAP_TYPE_DEFAULT,
                D3D12_RESOURCE_STATE_COMMON,
            );
            let scratch = buffer(
                &device,
                D3D12_HEAP_TYPE_DEFAULT,
                D3D12_RESOURCE_STATE_COMMON,
            );
            let result = buffer(
                &device,
                D3D12_HEAP_TYPE_READBACK,
                D3D12_RESOURCE_STATE_COPY_DEST,
            );
            let mut mapped = std::ptr::null_mut();
            input
                .Map(
                    0,
                    Some(&D3D12_RANGE { Begin: 0, End: 0 }),
                    Some(&mut mapped),
                )
                .unwrap();
            std::ptr::write_bytes(mapped.cast::<u8>(), 31 + (i / 2) as u8, BYTES as usize);
            input.Unmap(0, None);
            let pair = if native {
                lane.take(&device).unwrap()
            } else {
                make_direct()
            };
            let (alloc, list) = &pair;
            alloc.Reset().unwrap();
            list.Reset(alloc, None).unwrap();
            list.CopyBufferRegion(&local, 0, &input, 0, BYTES);
            list.ResourceBarrier(&[transition(
                &local,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            )]);
            list.SetComputeRootSignature(&root);
            list.SetPipelineState(&pso);
            let constants = [0u32, 0, BYTES as u32, 1, 0, 0];
            list.SetComputeRoot32BitConstants(0, 6, constants.as_ptr().cast(), 0);
            list.SetComputeRootShaderResourceView(1, local.GetGPUVirtualAddress());
            list.SetComputeRootUnorderedAccessView(2, hashes.GetGPUVirtualAddress());
            list.SetComputeRootUnorderedAccessView(3, scratch.GetGPUVirtualAddress());
            list.Dispatch(1, 1, 1);
            list.Close().unwrap();
            // In the last round exercise the Opt46 split with a distinct
            // upload and readback. Retain every object through the same
            // graphics fence as the hash consumer below.
            let mut independent = None;
            if native && i == 3 {
                let side_in = buffer(
                    &device,
                    D3D12_HEAP_TYPE_UPLOAD,
                    D3D12_RESOURCE_STATE_GENERIC_READ,
                );
                let side_out = buffer(
                    &device,
                    D3D12_HEAP_TYPE_READBACK,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                );
                side_in
                    .Map(
                        0,
                        Some(&D3D12_RANGE { Begin: 0, End: 0 }),
                        Some(&mut mapped),
                    )
                    .unwrap();
                std::ptr::write_bytes(mapped.cast::<u8>(), 0xa7, BYTES as usize);
                side_in.Unmap(0, None);
                let (a, l) = make_direct();
                a.Reset().unwrap();
                l.Reset(&a, None).unwrap();
                l.CopyBufferRegion(&side_out, 0, &side_in, 0, BYTES);
                l.Close().unwrap();
                let token = lane.begin_group(&gfx, list, 1).unwrap();
                gfx.ExecuteCommandLists(&[Some(l.cast().unwrap())]);
                lane.join_group(&gfx, token).unwrap();
                independent = Some((side_in, side_out, a, l));
            } else if native {
                lane.submit(&gfx, list, 1).unwrap();
            } else {
                gfx.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            }
            // A separate DIRECT command consumes the hash after the exit
            // fence. Buffer decay applies across ExecuteCommandLists calls.
            let (read_alloc, read) = make_direct();
            read_alloc.Reset().unwrap();
            read.Reset(&read_alloc, None).unwrap();
            read.CopyBufferRegion(&result, 0, &hashes, 0, 16);
            read.Close().unwrap();
            gfx.ExecuteCommandLists(&[Some(read.cast().unwrap())]);
            let value = i as u64 + 1;
            gfx.Signal(&done, value).unwrap();
            let event = CreateEventW(None, false, false, None).unwrap();
            done.SetEventOnCompletion(value, event).unwrap();
            let waited = WaitForSingleObject(event, 10_000);
            CloseHandle(event).unwrap();
            assert_eq!(waited, WAIT_OBJECT_0);
            device.GetDeviceRemovedReason().unwrap();
            assert_eq!(done.GetCompletedValue(), value);
            if let Some((_in, out, _a, _l)) = independent {
                let range = D3D12_RANGE {
                    Begin: 0,
                    End: BYTES as usize,
                };
                out.Map(0, Some(&range), Some(&mut mapped)).unwrap();
                let bytes = std::slice::from_raw_parts(mapped.cast::<u8>(), BYTES as usize);
                assert!(bytes.iter().all(|&x| x == 0xa7));
                out.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            }
            result
                .Map(
                    0,
                    Some(&D3D12_RANGE { Begin: 0, End: 16 }),
                    Some(&mut mapped),
                )
                .unwrap();
            answers.push(mapped.cast::<[u32; 4]>().read_unaligned());
            result.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            if native {
                lane.recycle(pair);
            }
        }
        assert_eq!(lane.exit.GetCompletedValue(), 2);
        assert_eq!(answers[0], answers[1]);
        assert_eq!(answers[2], answers[3]);
        assert_ne!(answers[0], answers[2]);
        eprintln!(
            "Opt21/46 on {}: COMPUTE and DIRECT hash readbacks matched with an independent copy before join: {answers:?}, debug layer = {}",
            String::from_utf16_lossy(&desc.Description).trim_end_matches('\0'),
            info.is_some()
        );
        if let Some(info) = info {
            assert_eq!(
                info.GetNumStoredMessages(),
                0,
                "unexpected D3D12 validation messages"
            );
        }
    }
}
