// D3D12 regression harness for the two shadow overlays. Only synthetic
// descriptors, textures, constant buffers and tile lists are submitted.
// Run from rx7900xtx/local/opt02/bench. Optional B/A paths are relative
// to that working directory. No game process is started.
#define NOMINMAX
#include <windows.h>
#include <initguid.h>
#include <d3d12.h>
#include <dxgi1_4.h>
#include <wrl/client.h>

#include <algorithm>
#include <array>
#include <bit>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iterator>
#include <numeric>
#include <functional>
#include <set>
#include <stdexcept>
#include <string_view>
#include <vector>

#pragma comment(lib, "d3d12.lib")
#pragma comment(lib, "dxgi.lib")

using Microsoft::WRL::ComPtr;
using U = uint32_t;
using F4 = std::array<float, 4>;
using U4 = std::array<U, 4>;
using Path = std::filesystem::path;
#ifndef SHADOW_TEST_WIDTH
#define SHADOW_TEST_WIDTH 192
#endif
#ifndef SHADOW_TEST_HEIGHT
#define SHADOW_TEST_HEIGHT 144
#endif
constexpr U Width = SHADOW_TEST_WIDTH, Height = SHADOW_TEST_HEIGHT, TilesX = Width / 16, TilesY = Height / 16;
static_assert(Width >= 64 && Width <= 2560 && Height >= 64 && Height <= 1440 && Width % 16 == 0 && Height % 16 == 0);
constexpr U Tiles = TilesX * TilesY, TileHeader = 8, TileRecords = 3 * Tiles + 64;
constexpr U ViewHeapCount = 1000000, PlacedSlot = 606783, DynamicSlot = 280;
constexpr U TileSlot = 281, Output0 = 282, Output1 = 283;
constexpr U Table2Base = 4096, FirstStatic = 32;
constexpr DXGI_FORMAT Color = DXGI_FORMAT_R32G32B32A32_FLOAT;
constexpr F4 Clear{ -9.0f, -8.0f, -7.0f, -6.0f };
constexpr U CapturePairs = 16, WarmPairs = 4;
constexpr U MaskWords = (Width * Height + 31u) / 32u;

void check(HRESULT status, const char* operation) {
    if (FAILED(status)) {
        std::fprintf(stderr, "%s failed: 0x%08lX\n", operation, static_cast<unsigned long>(status));
        throw std::runtime_error(operation);
    }
}

ComPtr<ID3D12Device> device(const Path& agility) {
    ComPtr<IDXGIFactory1> factory;
    check(CreateDXGIFactory1(IID_PPV_ARGS(&factory)), "create DXGI factory");
    for (UINT i = 0; ; ++i) {
        ComPtr<IDXGIAdapter1> adapter;
        check(factory->EnumAdapters1(i, &adapter), "find RX 7900 XTX");
        DXGI_ADAPTER_DESC1 desc{};
        check(adapter->GetDesc1(&desc), "adapter description");
        if (desc.VendorId != 0x1002 || (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE)
            || std::wstring_view(desc.Description).find(L"RX 7900 XTX") == std::wstring_view::npos) continue;
        ComPtr<ID3D12Device> result;
        if (agility.empty()) {
            check(D3D12CreateDevice(adapter.Get(), D3D_FEATURE_LEVEL_12_1, IID_PPV_ARGS(&result)), "create system D3D12 device");
        } else {
            ComPtr<ID3D12SDKConfiguration1> config;
            check(D3D12GetInterface(CLSID_D3D12SDKConfiguration, IID_PPV_ARGS(&config)), "D3D12 SDK configuration");
            ComPtr<ID3D12DeviceFactory> factorySDK;
            const auto path = (std::filesystem::absolute(agility) / "").string();
            check(config->CreateDeviceFactory(620, path.c_str(), IID_PPV_ARGS(&factorySDK)), "create Agility SDK 620 factory");
            check(factorySDK->CreateDevice(adapter.Get(), D3D_FEATURE_LEVEL_12_1, IID_PPV_ARGS(&result)), "create Agility D3D12 device");
        }
        std::printf("%ls, %s\n", desc.Description, agility.empty() ? "system D3D12" : "Agility SDK 620");
        return result;
    }
}

ComPtr<ID3D12RootSignature> rootSignature(ID3D12Device* d) {
    std::array<D3D12_ROOT_PARAMETER1, 3> p{};
    p[0].ParameterType = D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS;
    p[0].Constants = {0, 0, 8};
    for (UINT i = 1; i < p.size(); ++i) {
        p[i].ParameterType = D3D12_ROOT_PARAMETER_TYPE_SRV;
        p[i].Descriptor = {251 + i, 1, D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE};
    }

    // Same decoding as crates/larp-shader/src/emit/sampler.rs for this shader's five samplers.
    constexpr U words0[] = {0, 0x92, 0x92, 0x3092, 0x1b6};
    constexpr U words2[] = {0x18500000, 0x14500000, 0x14000000, 0x18500000, 0x14000000};
    constexpr U address[] = {1, 2, 3, 5, 3, 5, 4, 5};
    std::array<D3D12_STATIC_SAMPLER_DESC, 5> samplers{};
    for (UINT i = 0; i < samplers.size(); ++i) {
        auto& s = samplers[i];
        const U w = words0[i];
        const U min = (words2[i] >> 22) & 3u, mag = (words2[i] >> 20) & 3u, mip = (words2[i] >> 26) & 3u;
        s.Filter = static_cast<D3D12_FILTER>((min << 4) | (mag << 2) | (mip == 2 ? 1u : 0u) | (i == 3 ? 128u : 0u));
        s.AddressU = static_cast<D3D12_TEXTURE_ADDRESS_MODE>(address[w & 7u]);
        s.AddressV = static_cast<D3D12_TEXTURE_ADDRESS_MODE>(address[(w >> 3) & 7u]);
        s.AddressW = static_cast<D3D12_TEXTURE_ADDRESS_MODE>(address[(w >> 6) & 7u]);
        s.MaxAnisotropy = 1;
        s.ComparisonFunc = static_cast<D3D12_COMPARISON_FUNC>(((w >> 12) & 7u) + 1u);
        s.MinLOD = 0;
        s.MaxLOD = 12;
        s.ShaderRegister = i;
    }
    D3D12_VERSIONED_ROOT_SIGNATURE_DESC desc{};
    desc.Version = D3D_ROOT_SIGNATURE_VERSION_1_1;
    desc.Desc_1_1 = {static_cast<UINT>(p.size()), p.data(), static_cast<UINT>(samplers.size()),
                    samplers.data(), D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED};
    ComPtr<ID3DBlob> code, errors;
    const auto status = D3D12SerializeVersionedRootSignature(&desc, &code, &errors);
    if (errors) std::fprintf(stderr, "%s\n", static_cast<const char*>(errors->GetBufferPointer()));
    check(status, "serialize root signature");
    ComPtr<ID3D12RootSignature> result;
    check(d->CreateRootSignature(0, code->GetBufferPointer(), code->GetBufferSize(), IID_PPV_ARGS(&result)),
          "create root signature");
    return result;
}

ComPtr<ID3D12PipelineState> makePipeline(ID3D12Device* d, ID3D12RootSignature* r, const Path& p) {
    std::ifstream f(p, std::ios::binary);
    const std::vector<char> shader(std::istreambuf_iterator<char>{f}, {});
    if (shader.empty()) throw std::runtime_error("shader file unreadable or empty");
    D3D12_COMPUTE_PIPELINE_STATE_DESC desc{};
    desc.pRootSignature = r;
    desc.CS = {shader.data(), shader.size()};
    ComPtr<ID3D12PipelineState> result;
    check(d->CreateComputePipelineState(&desc, IID_PPV_ARGS(&result)), "create shadow pipeline");
    std::printf("%ls: %zu bytes\n", p.c_str(), shader.size());
    return result;
}

D3D12_RESOURCE_DESC bufferDesc(UINT64 size, D3D12_RESOURCE_FLAGS flags = D3D12_RESOURCE_FLAG_NONE) {
    D3D12_RESOURCE_DESC desc{};
    desc.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER;
    desc.Width = size;
    desc.Height = 1;
    desc.DepthOrArraySize = 1;
    desc.MipLevels = 1;
    desc.SampleDesc.Count = 1;
    desc.Layout = D3D12_TEXTURE_LAYOUT_ROW_MAJOR;
    desc.Flags = flags;
    return desc;
}

D3D12_RESOURCE_DESC textureDesc(DXGI_FORMAT format, UINT16 slices, D3D12_RESOURCE_FLAGS flags) {
    auto desc = bufferDesc(Width, flags);
    desc.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE2D;
    desc.Layout = D3D12_TEXTURE_LAYOUT_UNKNOWN;
    desc.Height = Height;
    desc.DepthOrArraySize = slices;
    desc.Format = format;
    return desc;
}

ComPtr<ID3D12Resource> resource(ID3D12Device* d, D3D12_RESOURCE_DESC desc, D3D12_HEAP_TYPE type,
                               D3D12_RESOURCE_STATES state) {
    D3D12_HEAP_PROPERTIES heap{};
    heap.Type = type;
    heap.CreationNodeMask = 1;
    heap.VisibleNodeMask = 1;
    ComPtr<ID3D12Resource> result;
    check(d->CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, nullptr, IID_PPV_ARGS(&result)), "allocate resource");
    return result;
}

void transition(ID3D12GraphicsCommandList* list, ID3D12Resource* r, D3D12_RESOURCE_STATES from,
                D3D12_RESOURCE_STATES to) {
    D3D12_RESOURCE_BARRIER b{};
    b.Type = D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
    b.Transition = {r, D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES, from, to};
    list->ResourceBarrier(1, &b);
}

template<class T>
void writeUpload(ID3D12Resource* r, const T* data, size_t count) {
    const D3D12_RANGE none{};
    void* p = nullptr;
    check(r->Map(0, &none, &p), "map input upload");
    std::memcpy(p, data, count * sizeof(T));
    const D3D12_RANGE range{0, count * sizeof(T)};
    r->Unmap(0, &range);
}

struct Samples {
    double ms{};
    std::array<std::vector<U4>, 2> textures;
    std::vector<U4> tileWords;
};

class Bench {
public:
    explicit Bench(ID3D12Device* device) : d(device), root(rootSignature(d)) {
        D3D12_COMMAND_QUEUE_DESC desc{};
        check(d->CreateCommandQueue(&desc, IID_PPV_ARGS(&queue)), "create direct command queue");
        check(queue->GetTimestampFrequency(&frequency), "timestamp frequency");
        check(d->CreateCommandAllocator(desc.Type, IID_PPV_ARGS(&alloc)), "create allocator");
        check(d->CreateCommandList(0, desc.Type, alloc.Get(), nullptr, IID_PPV_ARGS(&list)), "create list");
        check(list->Close(), "close empty list");
        check(d->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&fence)), "create fence");
        const D3D12_QUERY_HEAP_DESC timestamps{D3D12_QUERY_HEAP_TYPE_TIMESTAMP, 2, 0};
        check(d->CreateQueryHeap(&timestamps, IID_PPV_ARGS(&queries)), "create timestamp heap");
        times = resource(d, bufferDesc(16), D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);

        const D3D12_DESCRIPTOR_HEAP_DESC shaderHeap{D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, ViewHeapCount,
                                                   D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, 0};
        const D3D12_DESCRIPTOR_HEAP_DESC cpuHeap{D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, 2,
                                                D3D12_DESCRIPTOR_HEAP_FLAG_NONE, 0};
        check(d->CreateDescriptorHeap(&shaderHeap, IID_PPV_ARGS(&heap)), "create 1M view heap");
        check(d->CreateDescriptorHeap(&cpuHeap, IID_PPV_ARGS(&clears)), "create CPU clear heap");
        descriptorSize = d->GetDescriptorHandleIncrementSize(shaderHeap.Type);

        tile = resource(d, bufferDesc(sizeof(U4)*TileRecords, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS),
                        D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        tileSeed = resource(d, bufferDesc(sizeof(U4)*TileRecords), D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
        tileBack = resource(d, bufferDesc(sizeof(U4)*TileRecords), D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
        D3D12_UNORDERED_ACCESS_VIEW_DESC tileUav{};
        tileUav.Format = Color;
        tileUav.ViewDimension = D3D12_UAV_DIMENSION_BUFFER;
        tileUav.Buffer.NumElements = TileRecords;
        d->CreateUnorderedAccessView(tile.Get(), nullptr, &tileUav, cpu(TileSlot));
        const auto surface = textureDesc(Color, 1, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        d->GetCopyableFootprints(&surface, 0, 1, 0, &outputLayout, nullptr, nullptr, &outputBytes);
        for (U i = 0; i < 2; ++i) {
            out[i] = resource(d, surface, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
            outBack[i] = resource(d, bufferDesc(outputBytes), D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
            D3D12_UNORDERED_ACCESS_VIEW_DESC surfaceUav{};
            surfaceUav.ViewDimension = D3D12_UAV_DIMENSION_TEXTURE2D;
            surfaceUav.Format = Color;
            d->CreateUnorderedAccessView(out[i].Get(), nullptr, &surfaceUav, cpu(Output0+i));
            auto c = clears->GetCPUDescriptorHandleForHeapStart();
            c.ptr += static_cast<SIZE_T>(i)*descriptorSize;
            d->CreateUnorderedAccessView(out[i].Get(), nullptr, &surfaceUav, c);
        }
        event = CreateEventW(nullptr, FALSE, FALSE, nullptr);
        if (!event || !frequency) throw std::runtime_error("invalid fence event or queue frequency");
    }

    ~Bench() { CloseHandle(event); }
    ID3D12RootSignature* signature() const { return root.Get(); }
    const std::vector<U4>& tileInput() const { return seedWords; }

    void prepare(U pattern) {
        reset(nullptr);
        sources.clear();
        temporary.clear();
        std::vector<U> tables(512), shifts(1024);
        auto assign = [&](U table, U byteOffset, U slot) { tables[(table + byteOffset) / 32] = slot; };
        constexpr U textures[] = {0x2c0,0x320,0x340,0x360,0x380,0x3c0,0x3e0,0x420,0x440,0x480,
                                 0x4a0,0x4c0,0x4e0,0x520,0x540,0x560,0x5e0,0x680,0x6a0,0x6e0,0x720,0x740,0x760};
        for (U i = 0; i < std::size(textures); ++i) {
            const U at = textures[i];
            const U slot = FirstStatic+i;
            assign(0, at, slot);
            initTexture(slot, at, pattern);
        }
        initTexture(DynamicSlot, 0x880, pattern);
        assign(0, 0x780, TileSlot);
        assign(0, 0x7c0, Output0);
        assign(0, 0x7e0, Output1);
        std::vector<U> typed(MaskWords);
        for (U i=0; i<typed.size(); ++i) typed[i]=i % 31;
        D3D12_SHADER_RESOURCE_VIEW_DESC typedView{};
        typedView.Format = DXGI_FORMAT_R32_UINT;
        typedView.ViewDimension = D3D12_SRV_DIMENSION_BUFFER;
        typedView.Shader4ComponentMapping = D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;
        typedView.Buffer.NumElements = static_cast<U>(typed.size());
        assign(0, 0xa0, 130);
        d->CreateShaderResourceView(loadWords(typed).Get(), &typedView, cpu(130));

        constexpr U raw0[] = {0x60,0x120,0x140,0x1e0,0x220,0x260,0x840,0x860,0x880,0x8a0};
        constexpr U raw1[] = {0,0x20,0x80,0xc0,0xe0,0x100,0x120};
        std::vector<U> placed;
        for (U i = 0; i < std::size(raw0) + std::size(raw1); ++i) {
            const bool table1 = i >= std::size(raw0);
            const U at = table1 ? raw1[i-std::size(raw0)] : raw0[i];
            const U slot = 150+i;
            const bool cbv = table1 ? at>=0xc0 : at>=0x840;
            const U shift = !cbv && pattern == 2 ? (i % 4)*4 : 0;
            std::vector<U> page(!table1 && at == 0x220 ? MaskWords + 4 : 8192);
            if (!table1 && at == 0x220 && pattern >= 2) {
                for (U word=0; word<MaskWords; ++word)
                    page[word+shift/4] = word % 3 == 0 ? 0x55aa55aa : 0xaa55aa55;
            }
            constants(page, shift/4, table1, at, pattern);
            if (cbv && pattern == 2) {
                const U base = static_cast<U>(placed.size()/4);
                assign(table1 ? Table2Base : 0, at, 0x80000000u | base);
                placed.insert(placed.end(), page.begin(), page.end());
            } else {
                assign(table1 ? Table2Base : 0, at, slot);
                shifts[slot] = shift;
                rawView(slot, page);
            }
        }
        if (!placed.empty()) rawView(PlacedSlot, placed);
        listWords = loadWords(tables);
        shiftWords = loadWords(shifts);

        seedWords.resize(TileRecords);
        for(U i=0;i<TileRecords;++i) seedWords[i]={0x3f000000u+i*17u,0x3f100000u+i,0x3f200000u+i,0x3f300000u+i};
        for (U i = 0; i < Tiles; ++i) {
            const U order = pattern == 0 ? i : (Tiles - 1u - i + 17u*pattern)%Tiles;
            const U flags = pattern==0 ? 0 : ((i%3==0 ? 8u : 0u) | (i%7==0 ? 0x2004u : 0u));
            seedWords[TileHeader+i][0] = order%TilesX | ((order/TilesX)<<8) | (flags<<16);
        }
        writeUpload(tileSeed.Get(), seedWords.data(), seedWords.size());
        submit();
        temporary.clear();
    }

    Samples run(ID3D12PipelineState* p, U repetitions, bool verify) {
        reset(p);
        ID3D12DescriptorHeap* heaps[] = {heap.Get()};
        list->SetDescriptorHeaps(1, heaps);
        transition(list.Get(), tile.Get(), D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_DEST);
        list->CopyBufferRegion(tile.Get(), 0, tileSeed.Get(), 0, sizeof(U4)*TileRecords);
        transition(list.Get(), tile.Get(), D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        for (U i = 0; i < 2; ++i) {
            auto c = clears->GetCPUDescriptorHandleForHeapStart();
            c.ptr += static_cast<SIZE_T>(i)*descriptorSize;
            list->ClearUnorderedAccessViewFloat(gpu(Output0+i), c, out[i].Get(), Clear.data(), 0, nullptr);
        }
        list->SetComputeRootSignature(root.Get());
        const U ud[]{0,0,0,0,0,Table2Base,0,0};
        list->SetComputeRoot32BitConstants(0, 8, ud, 0);
        list->SetComputeRootShaderResourceView(1, listWords->GetGPUVirtualAddress());
        list->SetComputeRootShaderResourceView(2, shiftWords->GetGPUVirtualAddress());

        D3D12_RESOURCE_BARRIER order{};
        order.Type = D3D12_RESOURCE_BARRIER_TYPE_UAV;
        list->ResourceBarrier(1, &order);
        list->EndQuery(queries.Get(), D3D12_QUERY_TYPE_TIMESTAMP, 0);
        for (U i = 0; i < repetitions; ++i) {
            if (i) list->ResourceBarrier(1, &order);
            list->Dispatch(Tiles, 1, 1);
        }
        list->EndQuery(queries.Get(), D3D12_QUERY_TYPE_TIMESTAMP, 1);
        list->ResolveQueryData(queries.Get(), D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, times.Get(), 0);
        if (verify) {
            for (U i=0;i<2;++i) {
                transition(list.Get(), out[i].Get(), D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE);
                D3D12_TEXTURE_COPY_LOCATION src{};
                src.pResource=out[i].Get();
                src.Type=D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX;
                D3D12_TEXTURE_COPY_LOCATION dst{};
                dst.pResource=outBack[i].Get();
                dst.Type=D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT;
                dst.PlacedFootprint=outputLayout;
                list->CopyTextureRegion(&dst, 0,0,0, &src, nullptr);
                transition(list.Get(), out[i].Get(), D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
            }
            transition(list.Get(), tile.Get(), D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE);
            list->CopyBufferRegion(tileBack.Get(), 0, tile.Get(), 0, sizeof(U4)*TileRecords);
            transition(list.Get(), tile.Get(), D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        }
        submit();
        Samples result;
        std::array<UINT64,2> timestamps{};
        read(times.Get(), timestamps.data(), sizeof(timestamps));
        if (timestamps[1] <= timestamps[0]) throw std::runtime_error("invalid GPU timestamps");
        result.ms = static_cast<double>(timestamps[1]-timestamps[0])*1000.0/static_cast<double>(frequency);
        if (verify) {
            std::vector<uint8_t> data(static_cast<size_t>(outputBytes));
            for (U i=0;i<2;++i) {
                read(outBack[i].Get(), data.data(), data.size());
                auto& pixels = result.textures[i];
                pixels.resize(Width*Height);
                for (U y=0;y<Height;++y) {
                    std::memcpy(pixels.data()+static_cast<size_t>(y)*Width,
                                data.data()+outputLayout.Offset+static_cast<size_t>(y)*outputLayout.Footprint.RowPitch,
                                Width*sizeof(U4));
                }
            }
            result.tileWords.resize(TileRecords);
            read(tileBack.Get(), result.tileWords.data(), sizeof(U4)*TileRecords);
        }
        return result;
    }

private:
    D3D12_CPU_DESCRIPTOR_HANDLE cpu(U slot) const {
        auto h = heap->GetCPUDescriptorHandleForHeapStart();
        h.ptr += static_cast<SIZE_T>(slot)*descriptorSize;
        return h;
    }
    D3D12_GPU_DESCRIPTOR_HANDLE gpu(U slot) const {
        auto h = heap->GetGPUDescriptorHandleForHeapStart();
        h.ptr += static_cast<UINT64>(slot)*descriptorSize;
        return h;
    }
    void reset(ID3D12PipelineState* p) {
        check(alloc->Reset(), "reset allocator");
        check(list->Reset(alloc.Get(), p), "reset command list");
    }
    void submit() {
        check(list->Close(), "close command list");
        ID3D12CommandList* lists[] = {list.Get()};
        queue->ExecuteCommandLists(1, lists);
        check(queue->Signal(fence.Get(), ++fenceValue), "signal fence");
        check(fence->SetEventOnCompletion(fenceValue, event), "arm fence");
        if (WaitForSingleObject(event, 5000) != WAIT_OBJECT_0 || fence->GetCompletedValue()==UINT64_MAX) {
            check(d->GetDeviceRemovedReason(), "GPU device removed");
            throw std::runtime_error("GPU timed out");
        }
    }
    void read(ID3D12Resource* r, void* to, size_t size) {
        const D3D12_RANGE range{0,size};
        void* p=nullptr;
        check(r->Map(0,&range,&p), "map readback");
        std::memcpy(to,p,size);
        const D3D12_RANGE none{};
        r->Unmap(0,&none);
    }
    ComPtr<ID3D12Resource> loadWords(const std::vector<U>& words) {
        const auto desc=bufferDesc(words.size()*sizeof(U));
        auto upload=resource(d,desc,D3D12_HEAP_TYPE_UPLOAD,D3D12_RESOURCE_STATE_GENERIC_READ);
        auto target=resource(d,desc,D3D12_HEAP_TYPE_DEFAULT,D3D12_RESOURCE_STATE_COPY_DEST);
        writeUpload(upload.Get(),words.data(),words.size());
        list->CopyResource(target.Get(),upload.Get());
        transition(list.Get(),target.Get(),D3D12_RESOURCE_STATE_COPY_DEST,D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
        temporary.push_back(upload);
        sources.push_back(target);
        return target;
    }
    void rawView(U slot, const std::vector<U>& words) {
        D3D12_SHADER_RESOURCE_VIEW_DESC view{};
        view.Format=DXGI_FORMAT_R32_TYPELESS;
        view.ViewDimension=D3D12_SRV_DIMENSION_BUFFER;
        view.Shader4ComponentMapping=D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;
        view.Buffer.NumElements=static_cast<U>(words.size());
        view.Buffer.Flags=D3D12_BUFFER_SRV_FLAG_RAW;
        d->CreateShaderResourceView(loadWords(words).Get(),&view,cpu(slot));
    }
    static void constants(std::vector<U>& page,U start,bool table1,U offset,U pattern) {
        const auto ui=[&](U b,U value){ page[start+b/4]=value; };
        const auto fl=[&](U b,float value){ ui(b,std::bit_cast<U>(value)); };
        if (table1 && offset==0x20) {
            for (U k=0;k<256;k+=8) ui(k,TileHeader);
        } else if (table1 && offset==0x80) {
            fl(8,1); fl(12,.4f); fl(16,1); fl(24,1);
            fl(36,1); fl(44,1);
            fl(68,float(Width)); fl(72,float(Height)); fl(76,1.f/Width); fl(80,1.f/Height);
        } else if (table1 && offset==0x120) {
            fl(0,1); fl(12,1); fl(20,1); fl(28,1);
            fl(88,pattern==0?.35f:.16f);
        } else if (table1 && offset==0xe0) {
            fl(0,1); fl(20,1); fl(40,1);
            if (pattern == 0) { fl(136,4); fl(140,4); }
            else {
                fl(44,.001f); ui(60,pattern==1?1u:4u); fl(80,.25f); fl(84,.75f); fl(88,1.2f); fl(92,1);
                for (U j=0;j<4;++j) {
                    const U row = 16*j;
                    fl(144+row,.50f+float(j)*.08f);
                    fl(148+row,.45f+float(j)*.05f);
                    fl(152+row,.30f);
                    fl(208+row,.3f); fl(212+row,.28f); fl(216+row,.32f+float(j)*.06f);
                    fl(272+j*4,.06f); fl(288+j*4,.05f); fl(304+j*4,.35f);
                    fl(112+j*4,pattern==3 ? 12.f : 1.0f);
                    if (pattern==3) fl(96+j*4,8.f);
                }
                fl(336,64); fl(344,.01f); fl(348,.012f);
                fl(528,.36f); fl(540,.50f); fl(548,.36f); fl(556,.50f);
                fl(560,.12f); fl(564,.18f); fl(572,.85f);
            }
        } else if (table1 && offset==0) {
            fl(280,pattern==2?0.f:-1.f);
        } else if (!table1 && offset==0x120 && pattern!=0) {
            fl(580,.82f); fl(584,.012f);
        } else if (!table1 && offset==0x140) {
            fl(308,.4f); fl(1324,1);
        } else if (!table1 && offset==0x880) {
            ui(536,DynamicSlot);
        }
    }
    static F4 pixel(U slot,U x,U y,U slice,U pattern) {
        const float u=(float(x)+.5f)/Width, v=(float(y)+.5f)/Height;
        const float n=float((x*13u+y*31u+slice*11u+slot*3u+pattern*19u)%127u)/126.f;
        if (slot==0x360) return {pattern == 0 ? .15f+.65f*(.5f*u+.4f*v+.1f*n) : .01f+.75f*(.15f*u+.45f*v+.4f*n),0,0,1};
        if (slot==0x540 || slot==0x6a0 || slot==0x6e0) return {.21f+.65f*(.45f*u+.45f*v+.1f*n),0,0,1};
        if (slot==0x520 && pattern==3) return {.0001f, 1.0f, n, 1.0f};
        if (slot==0x3c0) {
            const U material = pattern==0 ? 1u : ((x/4u+3u*(y/4u)+pattern*7u)&31u);
            return {u,v,n,(float(material)+.25f)/255.f};
        }
        if (slot==0x320) {
            const U bits = pattern==0 ? 0u : (((x/4u+y/4u)%9u==0 ? 7u : (pattern==2?(x/9u+y/11u)%7u:0u)) | ((x+y)%3u==0 ? 64u : 0u));
            return {u,std::bit_cast<float>(0x3f000000u|bits),v,1};
        }
        if (slot==0x680) return {.15f+.65f*n, .48f+.015f*u, .50f+.016f*v, .48f+.025f*n};
        if (slot==0x4e0 && pattern!=0) return {.02f+.08f*n,.72f+.21f*n,1.15f+.24f*u,1};
        if (slot==0x560) return {.22f+.51f*n,.20f,u/255.f,v/255.f};
        if (slot==0x880) return {pattern==2 ? (n-.5f)*2.f : n, u, v, 1};
        return {.12f+.76f*n, .2f+.55f*u, .18f+.6f*v, .35f+.51f*n};
    }
    void initTexture(U slot,U at,U pattern) {
        const bool isArray=at==0x5e0;
        const bool scalar=at==0x360;
        const UINT16 slices=isArray?4:1;
        const auto format=scalar?DXGI_FORMAT_R32_FLOAT:Color;
        const auto desc=textureDesc(format,slices,D3D12_RESOURCE_FLAG_NONE);
        std::array<D3D12_PLACED_SUBRESOURCE_FOOTPRINT,4> feet{};
        UINT64 bytes=0;
        d->GetCopyableFootprints(&desc,0,slices,0,feet.data(),nullptr,nullptr,&bytes);
        std::vector<uint8_t> staging(static_cast<size_t>(bytes));
        const size_t pixelSize=scalar?sizeof(float):sizeof(F4);
        for (U z=0;z<slices;++z) for (U y=0;y<Height;++y) for (U x=0;x<Width;++x) {
            const auto color=pixel(at,x,y,z,pattern);
            const auto offset=feet[z].Offset+static_cast<size_t>(y)*feet[z].Footprint.RowPitch+x*pixelSize;
            std::memcpy(staging.data()+offset,color.data(),pixelSize);
        }
        auto upload=resource(d,bufferDesc(bytes),D3D12_HEAP_TYPE_UPLOAD,D3D12_RESOURCE_STATE_GENERIC_READ);
        auto target=resource(d,desc,D3D12_HEAP_TYPE_DEFAULT,D3D12_RESOURCE_STATE_COPY_DEST);
        writeUpload(upload.Get(),staging.data(),staging.size());
        for (U z=0;z<slices;++z) {
            D3D12_TEXTURE_COPY_LOCATION src{},dst{};
            src.pResource=upload.Get(); src.Type=D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT; src.PlacedFootprint=feet[z];
            dst.pResource=target.Get(); dst.Type=D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX; dst.SubresourceIndex=z;
            list->CopyTextureRegion(&dst,0,0,0,&src,nullptr);
        }
        transition(list.Get(),target.Get(),D3D12_RESOURCE_STATE_COPY_DEST,D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
        D3D12_SHADER_RESOURCE_VIEW_DESC view{};
        view.Format=format;
        view.Shader4ComponentMapping=D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;
        view.ViewDimension=isArray?D3D12_SRV_DIMENSION_TEXTURE2DARRAY:D3D12_SRV_DIMENSION_TEXTURE2D;
        if (isArray) { view.Texture2DArray.MipLevels=1; view.Texture2DArray.ArraySize=slices; }
        else view.Texture2D.MipLevels=1;
        d->CreateShaderResourceView(target.Get(),&view,cpu(slot));
        sources.push_back(target);
        temporary.push_back(upload);
    }

    ID3D12Device* d;
    ComPtr<ID3D12RootSignature> root;
    ComPtr<ID3D12CommandQueue> queue;
    ComPtr<ID3D12CommandAllocator> alloc;
    ComPtr<ID3D12GraphicsCommandList> list;
    ComPtr<ID3D12Fence> fence;
    ComPtr<ID3D12QueryHeap> queries;
    ComPtr<ID3D12DescriptorHeap> heap, clears;
    ComPtr<ID3D12Resource> times, tile, tileSeed, tileBack, listWords, shiftWords;
    std::array<ComPtr<ID3D12Resource>,2> out, outBack;
    std::vector<ComPtr<ID3D12Resource>> temporary,sources;
    std::vector<U4> seedWords;
    UINT descriptorSize{};
    UINT64 frequency{}, fenceValue{}, outputBytes{};
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT outputLayout{};
    HANDLE event{};
};

double quantile(std::vector<double> values,double q) {
    std::sort(values.begin(),values.end());
    const auto ix=static_cast<double>(values.size()-1)*q;
    const auto low=static_cast<size_t>(ix);
    const auto high=std::min(low+1,values.size()-1);
    return values[low]+(values[high]-values[low])*(ix-static_cast<double>(low));
}

void compare(const Samples& a,const Samples& b) {
    for (U i=0;i<2;++i) {
        auto mm=std::mismatch(a.textures[i].begin(),a.textures[i].end(),b.textures[i].begin());
        if(mm.first!=a.textures[i].end()) {
            const auto ix=static_cast<size_t>(mm.first-a.textures[i].begin());
            std::fprintf(stderr,"Texture %u differs first at (%zu,%zu): %08X/%08X/%08X/%08X vs %08X/%08X/%08X/%08X\n",
                         i,ix%Width,ix/Width,(*mm.first)[0],(*mm.first)[1],(*mm.first)[2],(*mm.first)[3],
                         (*mm.second)[0],(*mm.second)[1],(*mm.second)[2],(*mm.second)[3]);
            throw std::runtime_error("GPU output mismatch");
        }
    }
    const auto mm=std::mismatch(a.tileWords.begin(),a.tileWords.end(),b.tileWords.begin());
    if(mm.first!=a.tileWords.end()) {
        std::fprintf(stderr,"Tile UAV record %zu differs\n",static_cast<size_t>(mm.first-a.tileWords.begin()));
        throw std::runtime_error("GPU tile mismatch");
    }
}

bool summarize(const Samples& a,const std::vector<U4>& seed) {
    U4 clear{};
    for (size_t i=0;i<4;++i) clear[i]=std::bit_cast<U>(Clear[i]);
    bool useful=true;
    for (U i=0;i<2;++i) {
        std::set<U4> unique;
        size_t changed=0, nan=0;
        for (const auto& v:a.textures[i]) {
            if (v!=clear) { unique.insert(v); ++changed; }
            if(std::any_of(v.begin(),v.end(),[](U w){return !std::isfinite(std::bit_cast<float>(w));})) ++nan;
        }
        std::printf("out%u wrote %zu/%u pixels, unique+written %zu, nonfinite %zu; ",i,changed,Width*Height,unique.size(),nan);
        if (changed != Width*Height || nan) throw std::runtime_error("incomplete or nonfinite output");
        if(i==1) useful=useful && unique.size()>1;
    }
    const auto modified=static_cast<size_t>(std::inner_product(a.tileWords.begin(),a.tileWords.end(),seed.begin(),0u,
        std::plus<U>(),[](const U4& lhs,const U4& rhs){ return lhs!=rhs ? 1u : 0u; }));
    std::printf("tile UAV records changed %zu/%u\n",modified,TileRecords);
    return useful;
}

int wmain(int argc,wchar_t** argv) {
    try {
        if (argc!=2 && argc!=3) {
            std::fprintf(stderr,"Usage: Bench-Shadow <B.dxil> [A.dxil]\n");
            return 2;
        }
        const Path install=Path(L"..")/L".." /L".." /L".." /L".." /L"LarpCity-RX7900XTX-Opt01"/L"bin";
        const auto original=argc==3 ? Path(argv[2]) : install/L"shader-replace"/L"191ecaed66eea3b1.compute.dxil";
        const Path sdk=install/L"D3D12";
        const auto d=device(std::filesystem::exists(sdk/L"D3D12Core.dll")?sdk:Path{});
        Bench bench(d.Get());
        const auto a=makePipeline(d.Get(),bench.signature(),original);
        const auto b=makePipeline(d.Get(),bench.signature(),argv[1]);
        size_t meaningful=0;
        std::printf("Testing %u x %u synthetic pixels.\n", Width, Height);
        for (U pattern=0;pattern<4;++pattern) {
            bench.prepare(pattern);
            std::printf("\nPattern %u, %u 16x16 tiles: ",pattern,Tiles);
            const auto firstA=bench.run(a.Get(),1,true);
            const auto firstB=bench.run(b.Get(),1,true);
            compare(firstA,firstB);
            if(summarize(firstA,bench.tileInput())) ++meaningful;
            const double single=std::max(firstA.ms,firstB.ms);
            const auto count=static_cast<U>(std::clamp(std::round(1.65/std::max(single,0.02)),1.0,28.0));
            std::vector<double> base, variant, delta;
            for (U i=0;i<WarmPairs+CapturePairs;++i) {
                double aa=0,bb=0;
                if(i%2==0) { aa=bench.run(a.Get(),count,false).ms; bb=bench.run(b.Get(),count,false).ms; }
                else { bb=bench.run(b.Get(),count,false).ms; aa=bench.run(a.Get(),count,false).ms; }
                if(i>=WarmPairs) { base.push_back(aa);variant.push_back(bb);delta.push_back(bb-aa); }
            }
            compare(bench.run(a.Get(),count,true),bench.run(b.Get(),count,true));
            std::printf("PASS texture bytes and tile words, one dispatch and %u repeated dispatches. %u alternating measured pairs after %u warm pairs.\n",
                        count,CapturePairs,WarmPairs);
            std::printf("GPU ms/sample A p10/p50/p90 %.4f/%.4f/%.4f, B %.4f/%.4f/%.4f, paired B-A %.4f/%.4f/%.4f\n",
                        quantile(base,.1),quantile(base,.5),quantile(base,.9),quantile(variant,.1),quantile(variant,.5),
                        quantile(variant,.9),quantile(delta,.1),quantile(delta,.5),quantile(delta,.9));
        }
        if (meaningful<3) throw std::runtime_error("insufficient output coverage");
        std::printf("%zu/4 patterns produced active, varied, finite output.\n",meaningful);
        return 0;
    } catch (const std::exception& e) {
        std::fprintf(stderr,"Shadow benchmark: %s\n",e.what());
        return 1;
    }
}
