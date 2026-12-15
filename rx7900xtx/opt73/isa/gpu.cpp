// Create both audited pipelines. Dispatch only the controlled address test.
#define NOMINMAX
#include <windows.h>
#include <d3d12.h>
#include <dxgi1_4.h>
#include <wrl/client.h>
#include <algorithm>
#include <array>
#include <cstdint>
#include <cstdio>
#include <fstream>
#include <iterator>
#include <stdexcept>
#include <vector>

using Microsoft::WRL::ComPtr;
using U = uint32_t;
constexpr U count = 65536, buffer_bytes = 16 * count;

static void check(HRESULT hr) {
    if (FAILED(hr)) {
        std::fprintf(stderr, "D3D12 failure 0x%08lx\n", hr);
        throw std::runtime_error("D3D12 operation failed");
    }
}

static std::vector<char> read_file(const char* path) {
    std::ifstream f(path, std::ios::binary);
    if (!f) throw std::runtime_error(path);
    return {std::istreambuf_iterator<char>(f), {}};
}

static ComPtr<ID3D12Device> device() {
    ComPtr<IDXGIFactory4> factory;
    check(CreateDXGIFactory2(0, IID_PPV_ARGS(&factory)));
    for (UINT i = 0;; ++i) {
        ComPtr<IDXGIAdapter1> adapter;
        HRESULT status = factory->EnumAdapters1(i, &adapter);
        if (status == DXGI_ERROR_NOT_FOUND) throw std::runtime_error("RX 7900 XTX required");
        check(status);
        DXGI_ADAPTER_DESC1 desc{};
        check(adapter->GetDesc1(&desc));
        if (desc.VendorId != 0x1002 || desc.DeviceId != 0x744c ||
            wcscmp(desc.Description, L"AMD Radeon RX 7900 XTX")) continue;
        ComPtr<ID3D12Device> dev;
        check(D3D12CreateDevice(adapter.Get(), D3D_FEATURE_LEVEL_12_0, IID_PPV_ARGS(&dev)));
        return dev;
    }
}

static ComPtr<ID3D12RootSignature> root(ID3D12Device* dev, const char* filename) {
    auto bytes = read_file(filename);
    ComPtr<ID3D12RootSignature> out;
    check(dev->CreateRootSignature(0, bytes.data(), bytes.size(), IID_PPV_ARGS(&out)));
    return out;
}

static ComPtr<ID3D12PipelineState> pso(ID3D12Device* dev, ID3D12RootSignature* sig, const char* name) {
    auto code = read_file(name);
    D3D12_COMPUTE_PIPELINE_STATE_DESC desc{};
    desc.pRootSignature = sig;
    desc.CS = {code.data(), code.size()};
    ComPtr<ID3D12PipelineState> out;
    check(dev->CreateComputePipelineState(&desc, IID_PPV_ARGS(&out)));
    return out;
}

static ComPtr<ID3D12Resource> buffer(ID3D12Device* dev, bool readback) {
    D3D12_HEAP_PROPERTIES props{};
    props.Type = readback ? D3D12_HEAP_TYPE_READBACK : D3D12_HEAP_TYPE_DEFAULT;
    props.CreationNodeMask = props.VisibleNodeMask = 1;
    D3D12_RESOURCE_DESC desc{};
    desc.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER;
    desc.Width = buffer_bytes;
    desc.Height = desc.SampleDesc.Count = 1;
    desc.DepthOrArraySize = desc.MipLevels = 1;
    desc.Layout = D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
    if (!readback) desc.Flags = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    ComPtr<ID3D12Resource> out;
    check(dev->CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc,
        readback ? D3D12_RESOURCE_STATE_COPY_DEST : D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        nullptr, IID_PPV_ARGS(&out)));
    return out;
}

static std::vector<U> run(ID3D12Device* dev, ID3D12RootSignature* sig, const char* kernel) {
    auto pipeline = pso(dev, sig, kernel);
    auto dst = buffer(dev, false), back = buffer(dev, true);
    ComPtr<ID3D12CommandQueue> queue;
    D3D12_COMMAND_QUEUE_DESC desc{};
    check(dev->CreateCommandQueue(&desc, IID_PPV_ARGS(&queue)));
    ComPtr<ID3D12CommandAllocator> allocator;
    check(dev->CreateCommandAllocator(desc.Type, IID_PPV_ARGS(&allocator)));
    ComPtr<ID3D12GraphicsCommandList> list;
    check(dev->CreateCommandList(0, desc.Type, allocator.Get(), pipeline.Get(), IID_PPV_ARGS(&list)));
    list->SetComputeRootSignature(sig);
    list->SetComputeRootUnorderedAccessView(0, dst->GetGPUVirtualAddress());
    list->Dispatch(count / 64, 1, 1);
    D3D12_RESOURCE_BARRIER barrier{};
    barrier.Transition = {dst.Get(), 0, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE};
    list->ResourceBarrier(1, &barrier);
    list->CopyResource(back.Get(), dst.Get());
    check(list->Close());
    ComPtr<ID3D12Fence> fence;
    check(dev->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&fence)));
    ID3D12CommandList* batches[] = {list.Get()};
    queue->ExecuteCommandLists(1, batches);
    check(queue->Signal(fence.Get(), 1));
    check(fence->SetEventOnCompletion(1, nullptr));
    check(dev->GetDeviceRemovedReason());
    if (fence->GetCompletedValue() != 1) throw std::runtime_error("unfinished copy");
    void* mapped = nullptr;
    check(back->Map(0, nullptr, &mapped));
    auto first = static_cast<const U*>(mapped);
    std::vector<U> values(first, first + count * 4);
    D3D12_RANGE none{};
    back->Unmap(0, &none);
    return values;
}

int main() try {
    auto dev = device();
    auto actual = root(dev.Get(), "root.bin");
    auto baseline = pso(dev.Get(), actual.Get(), "mode-0.dxil");
    auto candidate = pso(dev.Get(), actual.Get(), "mode-22.dxil");
    auto test = root(dev.Get(), "fixture.bin");
    auto a = run(dev.Get(), test.Get(), "before.cso");
    auto b = run(dev.Get(), test.Get(), "after.cso");
    if (a != b) throw std::runtime_error("different GPU results");
    for (U i = 0; i < count; ++i) {
        auto cap = [](U x) { return std::min(x, 0x7fffffc0u); };
        U x = i < 8192 ? 0x7fffffc0u - 4096u + i :
            (i < 16384 ? i - 16384u : i * 0x9e3779b9u);
        std::array<U, 4> expected{cap(((x + 3232) >> 5) << 2), cap(std::min(x, 2097151u) << 2),
            i & 1 ? cap(x + 2384) : 0u, cap(x + (i & 2 ? 2384 : 2576))};
        if (!std::equal(expected.begin(), expected.end(), a.begin() + 4 * i))
            throw std::runtime_error("CPU reference mismatch");
    }
    std::printf("RX 7900 XTX: both real PSOs created; %u synthetic cases matched GPU A/B and CPU.\n", count);
    return 0;
} catch (const std::exception& ex) {
    std::fprintf(stderr, "%s\n", ex.what());
    return 1;
}
