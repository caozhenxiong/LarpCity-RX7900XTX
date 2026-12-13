#define NOMINMAX
#include <windows.h>
#include <d3d12.h>
#include <dxgi1_4.h>
#include <wrl/client.h>
#include <algorithm>
#include <array>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <iterator>
#include <stdexcept>
#include <string_view>
#include <vector>

#pragma comment(lib, "d3d12.lib")
#pragma comment(lib, "dxgi.lib")
using Microsoft::WRL::ComPtr;
using Word = uint32_t;

void check(HRESULT hr, const char* message) {
    if (FAILED(hr)) {
        std::fprintf(stderr, "%s (0x%08lx)\n", message, static_cast<unsigned long>(hr));
        throw std::runtime_error(message);
    }
}

ComPtr<ID3D12Device> makeDevice() {
    ComPtr<IDXGIFactory1> factory;
    check(CreateDXGIFactory1(IID_PPV_ARGS(&factory)), "CreateDXGIFactory1");
    for (UINT i = 0; ; ++i) {
        ComPtr<IDXGIAdapter1> adapter;
        check(factory->EnumAdapters1(i, &adapter), "Find RX 7900 XTX");
        DXGI_ADAPTER_DESC1 desc{};
        check(adapter->GetDesc1(&desc), "GetDesc1");
        if (desc.VendorId != 0x1002 || (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE) ||
            std::wstring_view(desc.Description).find(L"RX 7900 XTX") == std::wstring_view::npos) continue;
        ComPtr<ID3D12Device> device;
        check(D3D12CreateDevice(adapter.Get(), D3D_FEATURE_LEVEL_12_0, IID_PPV_ARGS(&device)), "D3D12CreateDevice");
        std::printf("Adapter: %ls, Windows D3D12\n", desc.Description);
        return device;
    }
}

struct Gpu {
    ComPtr<ID3D12Device> device = makeDevice();
    ComPtr<ID3D12CommandQueue> queue;
    ComPtr<ID3D12CommandAllocator> alloc;
    ComPtr<ID3D12GraphicsCommandList> list;
    ComPtr<ID3D12Fence> fence;
    HANDLE event = nullptr;
    UINT64 ticket = 0;

    Gpu() {
        D3D12_COMMAND_QUEUE_DESC desc{};
        desc.Type = D3D12_COMMAND_LIST_TYPE_DIRECT;
        check(device->CreateCommandQueue(&desc, IID_PPV_ARGS(&queue)), "CreateCommandQueue");
        check(device->CreateCommandAllocator(desc.Type, IID_PPV_ARGS(&alloc)), "CreateCommandAllocator");
        check(device->CreateCommandList(0, desc.Type, alloc.Get(), nullptr, IID_PPV_ARGS(&list)), "CreateCommandList");
        check(device->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&fence)), "CreateFence");
        event = CreateEventW(nullptr, FALSE, FALSE, nullptr);
        if (!event) throw std::runtime_error("CreateEventW");
    }
    ~Gpu() { if (event) CloseHandle(event); }

    void submit() {
        check(list->Close(), "Close command list");
        ID3D12CommandList* lists[] = {list.Get()};
        queue->ExecuteCommandLists(1, lists);
        check(queue->Signal(fence.Get(), ++ticket), "Signal fence");
        check(fence->SetEventOnCompletion(ticket, event), "SetEventOnCompletion");
        if (WaitForSingleObject(event, 60000) != WAIT_OBJECT_0) {
            check(device->GetDeviceRemovedReason(), "GPU stopped");
            throw std::runtime_error("Timed out waiting for GPU");
        }
        check(device->GetDeviceRemovedReason(), "GetDeviceRemovedReason");
    }
    void reset() {
        check(alloc->Reset(), "Reset command allocator");
        check(list->Reset(alloc.Get(), nullptr), "Reset command list");
    }
    ComPtr<ID3D12Resource> buffer(size_t n, D3D12_HEAP_TYPE type, D3D12_RESOURCE_STATES state,
                                  D3D12_RESOURCE_FLAGS flags = D3D12_RESOURCE_FLAG_NONE) {
        D3D12_HEAP_PROPERTIES heap{type, D3D12_CPU_PAGE_PROPERTY_UNKNOWN, D3D12_MEMORY_POOL_UNKNOWN, 1, 1};
        D3D12_RESOURCE_DESC desc{D3D12_RESOURCE_DIMENSION_BUFFER, 0, n, 1, 1, 1, DXGI_FORMAT_UNKNOWN,
                                  {1, 0}, D3D12_TEXTURE_LAYOUT_ROW_MAJOR, flags};
        ComPtr<ID3D12Resource> resource;
        check(device->CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, nullptr,
                                               IID_PPV_ARGS(&resource)), "Create buffer");
        return resource;
    }
    void transition(ID3D12Resource* buffer, D3D12_RESOURCE_STATES before, D3D12_RESOURCE_STATES after) {
        D3D12_RESOURCE_BARRIER barrier{};
        barrier.Type = D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
        barrier.Transition = {buffer, D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES, before, after};
        list->ResourceBarrier(1, &barrier);
    }
    void uav(ID3D12Resource* buffer) {
        D3D12_RESOURCE_BARRIER barrier{};
        barrier.Type = D3D12_RESOURCE_BARRIER_TYPE_UAV;
        barrier.UAV.pResource = buffer;
        list->ResourceBarrier(1, &barrier);
    }
};

ComPtr<ID3D12RootSignature> rootSignature(ID3D12Device* device) {
    D3D12_ROOT_PARAMETER params[3]{};
    params[0].ParameterType = D3D12_ROOT_PARAMETER_TYPE_SRV;
    params[1].ParameterType = D3D12_ROOT_PARAMETER_TYPE_UAV;
    params[2].ParameterType = D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS;
    params[2].Constants = {0, 0, 2};
    D3D12_ROOT_SIGNATURE_DESC desc{3, params, 0, nullptr, D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ComPtr<ID3DBlob> blob;
    check(D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &blob, nullptr), "Serialize root signature");
    ComPtr<ID3D12RootSignature> sig;
    check(device->CreateRootSignature(0, blob->GetBufferPointer(), blob->GetBufferSize(), IID_PPV_ARGS(&sig)), "Create root signature");
    return sig;
}

ComPtr<ID3D12PipelineState> pipeline(ID3D12Device* device, ID3D12RootSignature* sig, const char* name) {
    std::ifstream file(name, std::ios::binary);
    if (!file) throw std::runtime_error(name);
    const std::vector<char> code((std::istreambuf_iterator<char>(file)), {});
    D3D12_COMPUTE_PIPELINE_STATE_DESC desc{};
    desc.pRootSignature = sig;
    desc.CS = {code.data(), code.size()};
    ComPtr<ID3D12PipelineState> pso;
    check(device->CreateComputePipelineState(&desc, IID_PPV_ARGS(&pso)), "Create compute pipeline");
    return pso;
}

Word next(Word& x) {
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    return x;
}

std::vector<Word> inputs() {
    std::vector<Word> data;
    data.reserve(7'000'000);
    Word rng = 0xfec2ad19;
    for (unsigned i = 0; i < (1u << 22); ++i) data.push_back(next(rng));
    for (Word sign : {0u, 0x80000000u}) {
        for (Word a : {0u, 1u, 0x007fffffu, 0x00800000u, 0x33000000u, 0x33800000u,
                       0x387fffffu, 0x38800000u, 0x477fefffu, 0x477ff000u, 0x477ff001u,
                       0x7f7fffffu, 0x7f800000u, 0x7f800001u, 0x7fc00000u, 0x7fffffffu}) data.push_back(sign | a);
        for (Word e = 102u; e <= 144u; ++e) {
            const Word shift = e < 113u ? 126u - e : 13u;
            const Word stride = 1u << shift;
            for (Word at = stride / 2; at <= 0x7fffffu; at += stride) {
                for (Word nearby : {at - 1, at, at + 1}) data.push_back(sign | (e << 23) | nearby);
            }
        }
        for (Word i = 0; i < (1u << 19); ++i) {
            const Word fraction = next(rng) & 0x7fffffu;
            data.push_back(sign | fraction);
            data.push_back(sign | 0x7f800000u | fraction);
        }
    }
    return data;
}

Word reference(Word x) {
    const Word sign = (x >> 16) & 0x8000u;
    const Word exponent = (x >> 23) & 255u;
    const Word frac = x & 0x7fffffu;
    if (exponent == 255u) return sign | 0x7c00u | (frac ? (0x200u | (frac >> 13)) : 0u);
    if (exponent < 102u) return sign;
    if (exponent >= 143u) return sign | 0x7c00u;
    const bool normal = exponent >= 113u;
    const Word significand = normal ? frac : (0x800000u | frac);
    const Word divisor = 1u << (normal ? 13u : 126u - exponent);
    const Word lower = significand / divisor;
    const Word residual = significand % divisor;
    const Word carry = residual * 2u > divisor || (residual * 2u == divisor && (lower & 1u));
    return sign | ((normal ? ((exponent - 112u) << 10) : 0u) + lower + carry);
}

double median(std::vector<double> values) {
    std::sort(values.begin(), values.end());
    const size_t mid = values.size() / 2;
    return (values[mid] + values[(values.size() - 1) / 2]) / 2;
}

int main() try {
    Gpu gpu;
    auto sig = rootSignature(gpu.device.Get());
    const std::array psos{pipeline(gpu.device.Get(), sig.Get(), "original.dxil"),
                          pipeline(gpu.device.Get(), sig.Get(), "folded.dxil")};
    auto data = inputs();
    const size_t bytes = data.size() * sizeof(Word);
    const Word count = static_cast<Word>(data.size());
    if (count > 65535 * 256) throw std::runtime_error("Test exceeds maximum Dispatch dimensions");
    auto upload = gpu.buffer(bytes, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
    auto input = gpu.buffer(bytes, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COPY_DEST);
    std::array<ComPtr<ID3D12Resource>, 2> output, readback;
    for (size_t i = 0; i < output.size(); ++i) {
        output[i] = gpu.buffer(bytes, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        readback[i] = gpu.buffer(bytes, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
    }
    const D3D12_RANGE empty{0, 0};
    void* mapped = nullptr;
    check(upload->Map(0, &empty, &mapped), "Map input upload");
    std::memcpy(mapped, data.data(), bytes);
    upload->Unmap(0, nullptr);

    auto bind = [&] {
        gpu.list->SetComputeRootSignature(sig.Get());
        gpu.list->SetComputeRootShaderResourceView(0, input->GetGPUVirtualAddress());
    };
    auto run = [&](unsigned mode, Word n, Word rounds) {
        const Word args[] = {n, rounds};
        gpu.list->SetPipelineState(psos[mode].Get());
        gpu.list->SetComputeRootUnorderedAccessView(1, output[mode]->GetGPUVirtualAddress());
        gpu.list->SetComputeRoot32BitConstants(2, 2, args, 0);
        gpu.list->Dispatch((n + 255) / 256, 1, 1);
    };
    gpu.list->CopyBufferRegion(input.Get(), 0, upload.Get(), 0, bytes);
    gpu.transition(input.Get(), D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
    bind();
    for (unsigned mode = 0; mode < 2; ++mode) {
        run(mode, count, 1);
        gpu.transition(output[mode].Get(), D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE);
        gpu.list->CopyBufferRegion(readback[mode].Get(), 0, output[mode].Get(), 0, bytes);
        gpu.transition(output[mode].Get(), D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    }
    gpu.submit();
    std::array<void*, 2> results{};
    const D3D12_RANGE range{0, bytes};
    for (unsigned i = 0; i < 2; ++i) check(readback[i]->Map(0, &range, &results[i]), "Map shader output");
    const auto* a = static_cast<const Word*>(results[0]);
    const auto* b = static_cast<const Word*>(results[1]);
    size_t bad = 0;
    for (size_t i = 0; i < data.size(); ++i) {
        const Word expected = reference(data[i]);
        if (a[i] != b[i] || a[i] != expected) {
            if (++bad <= 12) std::fprintf(stderr, "Input %08x: original=%04x folded=%04x reference=%04x\n", data[i], a[i], b[i], expected);
        }
    }
    for (const auto& r : readback) r->Unmap(0, &empty);
    std::printf("Correctness: %zu patterns, %zu mismatches (A/B and independent CPU reference)\n", data.size(), bad);
    if (bad) return 2;

    constexpr unsigned pairs = 32;
    D3D12_QUERY_HEAP_DESC queryDesc{D3D12_QUERY_HEAP_TYPE_TIMESTAMP, pairs * 4, 0};
    ComPtr<ID3D12QueryHeap> queries;
    check(gpu.device->CreateQueryHeap(&queryDesc, IID_PPV_ARGS(&queries)), "Create timestamp heap");
    constexpr size_t tickBytes = pairs * 4 * sizeof(UINT64);
    auto timestamps = gpu.buffer(tickBytes, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
    UINT64 frequency = 0;
    check(gpu.queue->GetTimestampFrequency(&frequency), "Read timestamp clock");
    if (!frequency) throw std::runtime_error("Missing GPU timestamp clock");
    for (const auto [n, rounds] : {std::array<Word, 2>{1u << 21, 1}, {1u << 19, 16}}) {
        gpu.reset();
        bind();
        for (unsigned i = 0; i < 8; ++i) {
            run(i & 1, n, rounds);
            gpu.uav(output[i & 1].Get());
        }
        for (unsigned i = 0; i < pairs * 2; ++i) {
            const unsigned mode = (i & 1) ^ ((i / 2) & 1);
            gpu.list->EndQuery(queries.Get(), D3D12_QUERY_TYPE_TIMESTAMP, 2 * i);
            run(mode, n, rounds);
            gpu.list->EndQuery(queries.Get(), D3D12_QUERY_TYPE_TIMESTAMP, 2 * i + 1);
            gpu.uav(output[mode].Get());
        }
        gpu.list->ResolveQueryData(queries.Get(), D3D12_QUERY_TYPE_TIMESTAMP, 0, queryDesc.Count, timestamps.Get(), 0);
        gpu.submit();
        const D3D12_RANGE tickRange{0, tickBytes};
        check(timestamps->Map(0, &tickRange, &mapped), "Map GPU timestamps");
        const auto* ticks = static_cast<const UINT64*>(mapped);
        std::array<std::vector<double>, 2> ms;
        std::vector<double> ratio;
        for (unsigned i = 0; i < pairs * 2; ++i) {
            const unsigned mode = (i & 1) ^ ((i / 2) & 1);
            if (ticks[2 * i + 1] <= ticks[2 * i]) throw std::runtime_error("Invalid GPU timestamp order");
            ms[mode].push_back(1000.0 * (ticks[2 * i + 1] - ticks[2 * i]) / frequency);
            if (i & 1) ratio.push_back(ms[1].back() / ms[0].back());
        }
        timestamps->Unmap(0, &empty);
        std::printf("GPU timestamps %u inputs x %u rounds, %u AB/BA pairs: original %.6f ms, folded %.6f ms; median paired B/A %.4f\n",
                    n, rounds, pairs, median(ms[0]), median(ms[1]), median(ratio));
    }
    return 0;
} catch (const std::exception& e) {
    std::fprintf(stderr, "Bench-Half failed: %s\n", e.what());
    return 1;
}
