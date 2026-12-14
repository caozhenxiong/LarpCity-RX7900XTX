// Standalone D3D12 probe. No game files, game process or shader cache.
// cl /nologo /std:c++17 /EHsc check-packed-copy.cpp d3d12.lib dxgi.lib
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <d3d12.h>
#include <d3d12sdklayers.h>
#include <dxgi1_6.h>
#include <wrl/client.h>
#include <array>
#include <cstring>
#include <cstdio>
#include <vector>
using Microsoft::WRL::ComPtr;
using Resource = ComPtr<ID3D12Resource>;

static void check(HRESULT hr, int line) {
    if (FAILED(hr)) { std::printf("line %d HRESULT %08lx\n", line, hr); throw hr; }
}
#define OK(x) check((x), __LINE__)

int main(int argc, char** argv) try {
    const bool depth32 = argc == 2 && std::strcmp(argv[1], "depth32") == 0;
    const bool depth16 = argc == 2 && std::strcmp(argv[1], "depth16") == 0;
    const bool depth = depth32 || depth16;
    if (argc > 1 && !depth) return 6;
    const auto src = depth32 ? DXGI_FORMAT_D32_FLOAT : depth16 ? DXGI_FORMAT_D16_UNORM : DXGI_FORMAT_R32_UINT;
    const auto dst = depth32 ? DXGI_FORMAT_R32_TYPELESS : depth16 ? DXGI_FORMAT_R16_TYPELESS : DXGI_FORMAT_R9G9B9E5_SHAREDEXP;
    constexpr UINT levels = 2, layers = 3, parts = levels * layers;
    ComPtr<ID3D12Debug> debug;
    if (SUCCEEDED(D3D12GetDebugInterface(IID_PPV_ARGS(&debug)))) debug->EnableDebugLayer();
    ComPtr<IDXGIFactory4> factory;
    OK(CreateDXGIFactory2(0, IID_PPV_ARGS(&factory)));
    ComPtr<IDXGIAdapter1> gpu;
    DXGI_ADAPTER_DESC1 adapter{};
    for (UINT i = 0; ; ++i) {
        OK(factory->EnumAdapters1(i, gpu.ReleaseAndGetAddressOf()));
        OK(gpu->GetDesc1(&adapter));
        if (adapter.VendorId == 0x1002 && !(adapter.Flags & DXGI_ADAPTER_FLAG_SOFTWARE)) break;
    }
    std::printf("AMD %ls debug_layer=%s\n", adapter.Description, debug ? "on" : "unavailable");
    ComPtr<ID3D12Device10> device;
    OK(D3D12CreateDevice(gpu.Get(), D3D_FEATURE_LEVEL_12_0, IID_PPV_ARGS(&device)));
    D3D12_FEATURE_DATA_D3D12_OPTIONS12 options{};
    OK(device->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS12, &options, sizeof(options)));
    if (!options.EnhancedBarriersSupported) return 3;
    ComPtr<ID3D12InfoQueue> info;
    if (debug) OK(device.As(&info));
    ComPtr<ID3D12CommandQueue> queue;
    D3D12_COMMAND_QUEUE_DESC q{};
    OK(device->CreateCommandQueue(&q, IID_PPV_ARGS(&queue)));
    ComPtr<ID3D12CommandAllocator> allocator;
    OK(device->CreateCommandAllocator(q.Type, IID_PPV_ARGS(&allocator)));
    ComPtr<ID3D12GraphicsCommandList7> list;
    OK(device->CreateCommandList(0, q.Type, allocator.Get(), nullptr, IID_PPV_ARGS(&list)));
    auto texture = [&](DXGI_FORMAT format, D3D12_BARRIER_LAYOUT initial, D3D12_RESOURCE_FLAGS flags) {
        Resource r;
        D3D12_HEAP_PROPERTIES hp{D3D12_HEAP_TYPE_DEFAULT};
        D3D12_RESOURCE_DESC1 d{};
        d.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
        d.Width = 131; d.Height = 97; d.DepthOrArraySize = layers; d.MipLevels = levels;
        d.Format = format; d.SampleDesc.Count = 1; d.Flags = flags;
        OK(device->CreateCommittedResource3(&hp, D3D12_HEAP_FLAG_NONE, &d, initial, nullptr, nullptr,
                                             0, nullptr, IID_PPV_ARGS(&r)));
        return r;
    };
    auto a = texture(src, D3D12_BARRIER_LAYOUT_COPY_DEST,
                     depth ? D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL : D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    auto b = texture(dst, D3D12_BARRIER_LAYOUT_COMMON,
                     depth ? D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS : D3D12_RESOURCE_FLAG_NONE);
    std::array<D3D12_PLACED_SUBRESOURCE_FOOTPRINT, parts> rows{};
    auto desc = a->GetDesc();
    UINT64 size = 0;
    device->GetCopyableFootprints(&desc, 0, parts, 0, rows.data(), nullptr, nullptr, &size);
    auto buffer = [&](D3D12_HEAP_TYPE heap, D3D12_RESOURCE_STATES state) {
        Resource r;
        D3D12_HEAP_PROPERTIES hp{heap};
        D3D12_RESOURCE_DESC d{};
        d.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER;
        d.Width = size; d.Height = d.DepthOrArraySize = d.MipLevels = d.SampleDesc.Count = 1;
        d.Layout = D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
        OK(device->CreateCommittedResource(&hp, D3D12_HEAP_FLAG_NONE, &d, state, nullptr, IID_PPV_ARGS(&r)));
        return r;
    };
    auto up = buffer(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
    auto down = buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
    std::vector<unsigned char> bytes(size);
    for (UINT64 i = 0; i < size; ++i) bytes[i] = (unsigned char)((i * 131u) ^ (i >> 8) ^ (i >> 16));
    void* mapped = nullptr;
    D3D12_RANGE none{};
    OK(up->Map(0, &none, &mapped));
    std::memcpy(mapped, bytes.data(), size);
    up->Unmap(0, nullptr);
    auto transfer = [&](bool input) {
        for (UINT i = 0; i < parts; ++i) {
            D3D12_TEXTURE_COPY_LOCATION tex{}, mem{};
            tex.pResource = input ? a.Get() : b.Get();
            tex.Type = D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX;
            tex.SubresourceIndex = i;
            mem.pResource = input ? up.Get() : down.Get();
            mem.Type = D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT;
            mem.PlacedFootprint = rows[i];
            mem.PlacedFootprint.Footprint.Format = tex.pResource->GetDesc().Format;
            list->CopyTextureRegion(input ? &tex : &mem, 0, 0, 0, input ? &mem : &tex, nullptr);
        }
    };
    auto barrier = [&](ID3D12Resource* target, D3D12_BARRIER_LAYOUT before, D3D12_BARRIER_LAYOUT after) {
        D3D12_TEXTURE_BARRIER t{};
        t.SyncBefore = t.SyncAfter = D3D12_BARRIER_SYNC_COPY;
        t.AccessBefore = D3D12_BARRIER_ACCESS_COPY_DEST;
        t.AccessAfter = D3D12_BARRIER_ACCESS_COPY_SOURCE;
        t.LayoutBefore = before; t.LayoutAfter = after; t.pResource = target;
        t.Subresources = {0, levels, 0, layers, 0, 1};
        D3D12_BARRIER_GROUP g{};
        g.Type = D3D12_BARRIER_TYPE_TEXTURE; g.NumBarriers = 1; g.pTextureBarriers = &t;
        list->Barrier(1, &g);
    };
    transfer(true);
    barrier(a.Get(), D3D12_BARRIER_LAYOUT_COPY_DEST,
            depth ? D3D12_BARRIER_LAYOUT_COMMON : D3D12_BARRIER_LAYOUT_GENERIC_READ);
    list->CopyResource(b.Get(), a.Get());
    barrier(b.Get(), D3D12_BARRIER_LAYOUT_COMMON, D3D12_BARRIER_LAYOUT_COPY_SOURCE);
    transfer(false);
    OK(list->Close());
    ComPtr<ID3D12Fence> fence;
    OK(device->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&fence)));
    ID3D12CommandList* work[] = {list.Get()};
    queue->ExecuteCommandLists(1, work);
    OK(queue->Signal(fence.Get(), 1));
    HANDLE done = CreateEventW(nullptr, FALSE, FALSE, nullptr);
    if (!done) return 4;
    OK(fence->SetEventOnCompletion(1, done));
    auto status = WaitForSingleObject(done, 10000);
    CloseHandle(done);
    OK(device->GetDeviceRemovedReason());
    if (status != WAIT_OBJECT_0) return 5;
    OK(down->Map(0, nullptr, &mapped));
    UINT64 checked = 0, mismatches = 0;
    for (auto& row : rows) {
        for (UINT y = 0; y < row.Footprint.Height; ++y) {
            UINT64 offset = row.Offset + y * row.Footprint.RowPitch;
            for (UINT x = 0; x < row.Footprint.Width * (depth16 ? 2 : 4); ++x) {
                ++checked;
                mismatches += bytes[offset + x] != static_cast<unsigned char*>(mapped)[offset + x];
            }
        }
    }
    down->Unmap(0, &none);
    unsigned errors = 0;
    if (info) {
        for (UINT64 i = 0; i < info->GetNumStoredMessages(); ++i) {
            SIZE_T length = 0;
            OK(info->GetMessage(i, nullptr, &length));
            std::vector<unsigned char> space(length);
            auto message = reinterpret_cast<D3D12_MESSAGE*>(space.data());
            OK(info->GetMessage(i, message, &length));
            if (message->Severity <= D3D12_MESSAGE_SEVERITY_WARNING) {
                std::printf("validation: %s\n", message->pDescription);
                ++errors;
            }
        }
    }
    std::printf("DXGI %u -> %u levels=%u slices=%u checked=%llu mismatches=%llu\n",
                unsigned(src), unsigned(dst), levels, layers, checked, mismatches);
    return mismatches || errors ? 1 : 0;
} catch (HRESULT) {
    return 2;
}
