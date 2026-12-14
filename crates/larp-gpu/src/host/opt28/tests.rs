//! Live D3D12 queue bridge regression. No title data or global host is needed.
use crate::host::{root_param_constants, root_param_descriptor, root_signature_from_params};
use std::mem::ManuallyDrop;
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, Fxc::D3DCompile, ID3DBlob};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter3, IDXGIFactory4,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

const WORDS: usize = 16 * 1024;
const BYTES: u64 = (WORDS * 4) as u64;
const SHADER: &str = r#"
cbuffer Span : register(b0) { uint baseIndex; uint key; };
cbuffer Params : register(b1) { uint addend; };
StructuredBuffer<uint> src : register(t0);
RWStructuredBuffer<uint> dst : register(u0);
[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint i = id.x + baseIndex;
    dst[i] = (src[i] ^ key) + addend;
}
"#;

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
fn opt28_native_dispatch_bridge() {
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
        let other: ID3D12CommandQueue = device
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                ..Default::default()
            })
            .unwrap();
        let root = root_signature_from_params(
            &device,
            &[
                root_param_constants(0, 2),
                root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_CBV, 1),
                root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
                root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
            ],
        )
        .unwrap();
        let mut code: Option<ID3DBlob> = None;
        D3DCompile(
            SHADER.as_ptr().cast(),
            SHADER.len(),
            windows::core::s!("opt28 bridge"),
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

        let make_list = |kind: D3D12_COMMAND_LIST_TYPE| {
            let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(kind).unwrap();
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, kind, &alloc, None).unwrap();
            list.Close().unwrap();
            (alloc, list)
        };
        let mut lane = super::Lane::new(&device).unwrap();
        let done: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        let upload = || {
            buffer(
                &device,
                D3D12_HEAP_TYPE_UPLOAD,
                D3D12_RESOURCE_STATE_GENERIC_READ,
            )
        };
        let gpu = || {
            buffer(
                &device,
                D3D12_HEAP_TYPE_DEFAULT,
                D3D12_RESOURCE_STATE_COMMON,
            )
        };
        let input = upload();
        let params = upload();
        let local = gpu();
        let output = gpu();
        let result = buffer(
            &device,
            D3D12_HEAP_TYPE_READBACK,
            D3D12_RESOURCE_STATE_COPY_DEST,
        );
        let (pre_alloc, pre) = make_list(D3D12_COMMAND_LIST_TYPE_DIRECT);
        let (read_alloc, read) = make_list(D3D12_COMMAND_LIST_TYPE_DIRECT);
        let direct = std::array::from_fn::<_, 2, _>(|_| make_list(D3D12_COMMAND_LIST_TYPE_DIRECT));
        let compute =
            std::array::from_fn::<_, 2, _>(|_| make_list(D3D12_COMMAND_LIST_TYPE_COMPUTE));
        let empty = D3D12_RANGE { Begin: 0, End: 0 };
        let mut value = 0u64;
        for round in 1..=3u32 {
            let gfx = if round == 2 { &other } else { &gfx };
            let key = 0x35b7_4e11u32.wrapping_mul(round);
            let addend = 0x71de_83fcu32.wrapping_mul(round);
            let data: Vec<_> = (0..WORDS as u32)
                .map(|i| i.wrapping_mul(0x9e37_79b9) ^ round)
                .collect();
            let expected: Vec<_> = data
                .iter()
                .map(|&v| (v ^ key).wrapping_add(addend))
                .collect();
            let mut mapped = std::ptr::null_mut();
            input.Map(0, Some(&empty), Some(&mut mapped)).unwrap();
            std::ptr::copy_nonoverlapping(data.as_ptr(), mapped.cast::<u32>(), WORDS);
            input.Unmap(0, None);
            params.Map(0, Some(&empty), Some(&mut mapped)).unwrap();
            mapped.cast::<u32>().write(addend);
            params.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 4 }));

            let mut baseline = Vec::new();
            for native in [false, true] {
                // Poison the destination every time so stale DIRECT output cannot
                // make a skipped native dispatch appear to work. Buffers decay to
                // COMMON between submissions; the bridge provides both GPU waits.
                pre_alloc.Reset().unwrap();
                pre.Reset(&pre_alloc, None).unwrap();
                pre.CopyBufferRegion(&local, 0, &input, 0, BYTES);
                pre.CopyBufferRegion(&output, 0, &input, 0, BYTES);
                pre.Close().unwrap();
                gfx.ExecuteCommandLists(&[Some(pre.cast().unwrap())]);

                let pairs = if native { &compute } else { &direct };
                let mut batch = Vec::<Option<ID3D12CommandList>>::new();
                // Independent, non-overlapping halves exercise a multi-list batch.
                for (index, (alloc, list)) in pairs.iter().enumerate() {
                    alloc.Reset().unwrap();
                    list.Reset(alloc, None).unwrap();
                    list.SetComputeRootSignature(&root);
                    list.SetPipelineState(&pso);
                    let constants = [(index * WORDS / 2) as u32, key];
                    list.SetComputeRoot32BitConstants(0, 2, constants.as_ptr().cast(), 0);
                    list.SetComputeRootConstantBufferView(1, params.GetGPUVirtualAddress());
                    list.SetComputeRootShaderResourceView(2, local.GetGPUVirtualAddress());
                    list.SetComputeRootUnorderedAccessView(3, output.GetGPUVirtualAddress());
                    list.Dispatch((WORDS / 2 / 64) as u32, 1, 1);
                    list.Close().unwrap();
                    batch.push(Some(list.cast().unwrap()));
                }
                if native {
                    lane.run(gfx, &batch).unwrap();
                } else {
                    gfx.ExecuteCommandLists(&batch);
                }

                read_alloc.Reset().unwrap();
                read.Reset(&read_alloc, None).unwrap();
                read.CopyBufferRegion(&result, 0, &output, 0, BYTES);
                read.Close().unwrap();
                gfx.ExecuteCommandLists(&[Some(read.cast().unwrap())]);
                value += 1;
                gfx.Signal(&done, value).unwrap();
                let event = CreateEventW(None, false, false, None).unwrap();
                done.SetEventOnCompletion(value, event).unwrap();
                let waited = WaitForSingleObject(event, 10_000);
                CloseHandle(event).unwrap();
                assert_eq!(waited, WAIT_OBJECT_0);
                device.GetDeviceRemovedReason().unwrap();
                assert_eq!(done.GetCompletedValue(), value);
                result
                    .Map(
                        0,
                        Some(&D3D12_RANGE {
                            Begin: 0,
                            End: BYTES as usize,
                        }),
                        Some(&mut mapped),
                    )
                    .unwrap();
                let words = std::slice::from_raw_parts(mapped.cast::<u32>(), WORDS).to_vec();
                result.Unmap(0, Some(&empty));
                let reference = if native { &baseline } else { &expected };
                assert_eq!(words.len(), reference.len());
                for (i, (&actual, &want)) in words.iter().zip(reference).enumerate() {
                    assert_eq!(actual, want, "round {round}, native={native}, word {i}");
                }
                if !native {
                    baseline = words;
                }
            }
        }
        eprintln!(
            "Opt28 on {}: 3 rounds, 2 DIRECT producers, 2 lists per batch, {WORDS} words per round matched CPU and DIRECT, debug layer = {}",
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
