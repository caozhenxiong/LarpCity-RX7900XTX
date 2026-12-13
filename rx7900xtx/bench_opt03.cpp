// Synthetic RX 7900 XTX benchmark for fd46520032208bed. Build and run from rx7900xtx/local/opt03/bench.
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
constexpr DXGI_FORMAT Color = DXGI_FORMAT_R32G32B32A32_FLOAT;
constexpr F4 Clear{-9,-8,-7,-6};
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

    // Static sampler from the original HostShader metadata.
    std::array<D3D12_STATIC_SAMPLER_DESC,1> samplers{};
    auto& s=samplers[0];
    s.Filter=D3D12_FILTER_MIN_MAG_LINEAR_MIP_POINT;
    s.AddressU=s.AddressV=s.AddressW=D3D12_TEXTURE_ADDRESS_MODE_CLAMP;
    s.MaxAnisotropy=1;
    s.ComparisonFunc=D3D12_COMPARISON_FUNC_NEVER;
    s.MinLOD=0;
    s.MaxLOD=12;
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
    check(d->CreateComputePipelineState(&desc, IID_PPV_ARGS(&result)), "create histogram pipeline");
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

D3D12_RESOURCE_DESC textureDesc(D3D12_RESOURCE_DIMENSION dim, U width, U height, U depth,
                               D3D12_RESOURCE_FLAGS flags) {
    auto desc = bufferDesc(width, flags);
    desc.Dimension = dim;
    desc.Layout = D3D12_TEXTURE_LAYOUT_UNKNOWN;
    desc.Height = height;
    desc.DepthOrArraySize = static_cast<UINT16>(depth);
    desc.Format = Color;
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


struct Sample {
    double ms = 0;
    std::vector<U4> output;
};

class Bench {
public:
    Bench(ID3D12Device* device, U cols, U rows) : d(device), cols(cols), rows(rows), width(cols*64), height(rows*64) {
        root = rootSignature(d);
        D3D12_COMMAND_QUEUE_DESC queueDesc{};
        queueDesc.Type = D3D12_COMMAND_LIST_TYPE_DIRECT;
        check(d->CreateCommandQueue(&queueDesc, IID_PPV_ARGS(&queue)), "create queue");
        check(d->CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT, IID_PPV_ARGS(&alloc)), "create allocator");
        check(d->CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, alloc.Get(), nullptr, IID_PPV_ARGS(&list)), "create list");
        check(list->Close(), "close initial list");
        check(d->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&fence)), "create fence");
        check(queue->GetTimestampFrequency(&frequency), "timestamp frequency");
        D3D12_QUERY_HEAP_DESC qd{};
        qd.Count = 2;
        qd.Type = D3D12_QUERY_HEAP_TYPE_TIMESTAMP;
        check(d->CreateQueryHeap(&qd, IID_PPV_ARGS(&queries)), "timestamp heap");
        timestamps = resource(d, bufferDesc(16), D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
        event = CreateEventW(nullptr, FALSE, FALSE, nullptr);
        if (!event || !frequency) throw std::runtime_error("invalid fence event or timestamp frequency");
        D3D12_DESCRIPTOR_HEAP_DESC hd{D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,1000000,
                                     D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,0};
        check(d->CreateDescriptorHeap(&hd, IID_PPV_ARGS(&heap)), "create visible heap");
        hd.NumDescriptors = 1;
        hd.Flags = D3D12_DESCRIPTOR_HEAP_FLAG_NONE;
        check(d->CreateDescriptorHeap(&hd, IID_PPV_ARGS(&clearHeap)), "create clear heap");
        descriptorSize = d->GetDescriptorHandleIncrementSize(hd.Type);
        const auto desc = textureDesc(D3D12_RESOURCE_DIMENSION_TEXTURE3D, cols, rows, 32,
                                      D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        d->GetCopyableFootprints(&desc, 0, 1, 0, &layout, nullptr, nullptr, &surfaceBytes);
        out = resource(d, desc, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        back = resource(d, bufferDesc(surfaceBytes), D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
        D3D12_UNORDERED_ACCESS_VIEW_DESC uav{};
        uav.Format = Color;
        uav.ViewDimension = D3D12_UAV_DIMENSION_TEXTURE3D;
        uav.Texture3D.WSize = 32;
        d->CreateUnorderedAccessView(out.Get(), nullptr, &uav, cpu(Out));
        d->CreateUnorderedAccessView(out.Get(), nullptr, &uav, clearHeap->GetCPUDescriptorHandleForHeapStart());
    }
    ~Bench() { CloseHandle(event); }
    ID3D12RootSignature* signature() const { return root.Get(); }

    void prepare(U pattern) {
        reset(nullptr);
        resources.clear();
        uploads.clear();
        constexpr U Params=44, Exposure=45;
        // A root SRV has no descriptor bounds. The placed exposure case reads
        // word 2097151 of t253 even though that result is unused.
        std::vector<U> tables(64), shifts(2097152), params(256), exposure(64);
        auto f = [&](U byte, float value) { params[byte/4] = std::bit_cast<U>(value); };
        const bool placed = pattern == 3;
        f(0,pattern>=2?.46f:0.f); f(4,.16f);
        f(16,.45f); f(20,.40f); f(24,1.f); f(28,1.f); f(44,placed?.72f:0.f);
        f(48,.83f); f(52,.07f); f(56,.12f); f(60,.92f); f(64,.045f); f(76,1.27f);
        f(80,.16f); f(84,.12f); f(88,.18f); f(92,.1f); f(96,.28f); f(100,.29f); f(104,.24f); f(108,.32f);
        f(112,.24f); f(116,.27f); f(120,.30f); f(124,.035f);
        f(128,.20f); f(132,.94f); f(136,.35f); f(140,.24f); f(144,.30f); f(148,.32f); f(152,.33f); f(156,.14f);
        f(160,.06f); f(172,.12f); f(176,.12f); f(180,.12f); f(184,.12f); f(188,.17f);
        f(192,.05f); f(196,.80f); f(200,.55f); f(204,.78f); f(220,.21f); f(224,.001f);
        f(240,1.f/width); f(244,1.f/height);
        params[248/4]=width-(placed?11:0);
        params[252/4]=height-(placed?23:0);
        const float intensity = pattern==0?1.f:pattern==1?.83f:pattern==2?1.15f:.94f;
        tables[4]=Exposure;
        shifts[Exposure]=pattern==1?12u:4u;
        exposure[shifts[Exposure]/4]=std::bit_cast<U>(intensity);
        tables[FirstTable1]=Constants;
        tables[FirstTable1+1]=Scene;
        tables[FirstTable1+2]=Alternate;
        tables[FirstTable1+3]=Out;
        tables[FirstTable1+4]=Params;
        if (placed) {
            constexpr U ParamWord=32, ExposureWord=24;
            std::vector<U> page(512);
            std::copy(params.begin(),params.end(),page.begin()+ParamWord);
            page[ExposureWord]=std::bit_cast<U>(intensity);
            tables[FirstTable1+4]=0x80000000u|(ParamWord/4);
            tables[4]=0x80000000u|(ExposureWord/4);
            bindRaw(606783,page);
        } else {
            bindRaw(Params,params);
            bindRaw(Exposure,exposure);
        }
        listData = loadWords(tables);
        shiftData = loadWords(shifts);
        initTexture(Constants, 8, 1, pattern);
        initTexture(Scene, width, height, pattern);
        initTexture(Alternate, width, height, pattern);
        submit();
        uploads.clear();
    }

    Sample run(ID3D12PipelineState* pso, U count, bool verify) {
        reset(pso);
        ID3D12DescriptorHeap* heaps[]{heap.Get()};
        list->SetDescriptorHeaps(1, heaps);
        list->ClearUnorderedAccessViewFloat(gpu(Out), clearHeap->GetCPUDescriptorHandleForHeapStart(),
                                            out.Get(), Clear.data(), 0, nullptr);
        list->SetComputeRootSignature(root.Get());
        constexpr U userData[]{0,0,0,0,0,32*FirstTable1,0,0};
        list->SetComputeRoot32BitConstants(0, 8, userData, 0);
        list->SetComputeRootShaderResourceView(1, listData->GetGPUVirtualAddress());
        list->SetComputeRootShaderResourceView(2, shiftData->GetGPUVirtualAddress());
        D3D12_RESOURCE_BARRIER barrier{};
        barrier.Type = D3D12_RESOURCE_BARRIER_TYPE_UAV;
        barrier.UAV.pResource = out.Get();
        list->ResourceBarrier(1, &barrier);
        list->EndQuery(queries.Get(), D3D12_QUERY_TYPE_TIMESTAMP, 0);
        for (U i=0; i<count; ++i) {
            if (i) list->ResourceBarrier(1, &barrier);
            list->Dispatch(cols, rows, 1);
        }
        list->EndQuery(queries.Get(), D3D12_QUERY_TYPE_TIMESTAMP, 1);
        list->ResolveQueryData(queries.Get(), D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, timestamps.Get(), 0);
        if (verify) {
            transition(list.Get(),out.Get(),D3D12_RESOURCE_STATE_UNORDERED_ACCESS,D3D12_RESOURCE_STATE_COPY_SOURCE);
            D3D12_TEXTURE_COPY_LOCATION from{}, to{};
            from.pResource=out.Get();
            from.Type=D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX;
            to.pResource=back.Get();
            to.Type=D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT;
            to.PlacedFootprint=layout;
            list->CopyTextureRegion(&to,0,0,0,&from,nullptr);
            transition(list.Get(),out.Get(),D3D12_RESOURCE_STATE_COPY_SOURCE,D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        }
        submit();
        UINT64 t[2]{};
        read(timestamps.Get(), t, sizeof(t));
        if (t[1]<=t[0]) throw std::runtime_error("invalid GPU timestamps");
        Sample sample;
        sample.ms=static_cast<double>(t[1]-t[0])*1000.0/frequency;
        if (verify) {
            std::vector<char> bytes(static_cast<size_t>(surfaceBytes));
            read(back.Get(),bytes.data(),bytes.size());
            sample.output.resize(static_cast<size_t>(cols)*rows*32);
            for(U z=0;z<32;++z) for(U y=0;y<rows;++y) {
                const auto at=layout.Offset+(size_t(z)*rows+y)*layout.Footprint.RowPitch;
                std::memcpy(sample.output.data()+(size_t(z)*rows+y)*cols,bytes.data()+at,size_t(cols)*sizeof(U4));
            }
        }
        return sample;
    }
private:
    static constexpr U Constants=40, Scene=41, Alternate=42, Out=43, FirstTable1=16;
    ID3D12Device* d;
    U cols,rows,width,height;
    ComPtr<ID3D12RootSignature> root;
    ComPtr<ID3D12CommandQueue> queue;
    ComPtr<ID3D12CommandAllocator> alloc;
    ComPtr<ID3D12GraphicsCommandList> list;
    ComPtr<ID3D12Fence> fence;
    ComPtr<ID3D12QueryHeap> queries;
    ComPtr<ID3D12Resource> timestamps,out,back,listData,shiftData;
    ComPtr<ID3D12DescriptorHeap> heap,clearHeap;
    std::vector<ComPtr<ID3D12Resource>> resources,uploads;
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT layout{};
    UINT64 surfaceBytes=0,frequency=0,fenceValue=0;
    HANDLE event=nullptr;
    U descriptorSize=0;

    D3D12_CPU_DESCRIPTOR_HANDLE cpu(U slot) const {
        auto h=heap->GetCPUDescriptorHandleForHeapStart();
        h.ptr+=static_cast<SIZE_T>(slot)*descriptorSize;
        return h;
    }
    D3D12_GPU_DESCRIPTOR_HANDLE gpu(U slot) const {
        auto h=heap->GetGPUDescriptorHandleForHeapStart();
        h.ptr+=static_cast<UINT64>(slot)*descriptorSize;
        return h;
    }
    void reset(ID3D12PipelineState* p) {
        check(alloc->Reset(),"reset allocator");
        check(list->Reset(alloc.Get(),p),"reset list");
    }
    void submit() {
        check(list->Close(),"close list");
        ID3D12CommandList* lists[]{list.Get()};
        queue->ExecuteCommandLists(1,lists);
        check(queue->Signal(fence.Get(),++fenceValue),"signal fence");
        check(fence->SetEventOnCompletion(fenceValue,event),"arm fence");
        if(WaitForSingleObject(event,5000)!=WAIT_OBJECT_0 || fence->GetCompletedValue()==UINT64_MAX){
            check(d->GetDeviceRemovedReason(),"device removed");
            throw std::runtime_error("GPU submission timed out");
        }
    }
    static void read(ID3D12Resource* r,void* dst,size_t size) {
        const D3D12_RANGE range{0,size}, none{};
        void* src=nullptr;
        check(r->Map(0,&range,&src),"map readback");
        std::memcpy(dst,src,size);
        r->Unmap(0,&none);
    }
    void uploadTo(ID3D12Resource* dst,const void* data,size_t bytes,
                  const D3D12_PLACED_SUBRESOURCE_FOOTPRINT* footprint=nullptr) {
        auto src=resource(d,bufferDesc(bytes),D3D12_HEAP_TYPE_UPLOAD,D3D12_RESOURCE_STATE_GENERIC_READ);
        writeUpload(src.Get(),static_cast<const char*>(data),bytes);
        if (footprint) {
            D3D12_TEXTURE_COPY_LOCATION a{},b{};
            a.pResource=src.Get(); a.Type=D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT; a.PlacedFootprint=*footprint;
            b.pResource=dst; b.Type=D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX;
            list->CopyTextureRegion(&b,0,0,0,&a,nullptr);
        } else list->CopyResource(dst,src.Get());
        transition(list.Get(),dst,D3D12_RESOURCE_STATE_COPY_DEST,D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
        uploads.push_back(src);
    }
    ComPtr<ID3D12Resource> loadWords(const std::vector<U>& words) {
        const auto bytes=words.size()*sizeof(U);
        auto dst=resource(d,bufferDesc(bytes),D3D12_HEAP_TYPE_DEFAULT,D3D12_RESOURCE_STATE_COPY_DEST);
        uploadTo(dst.Get(),words.data(),bytes);
        return dst;
    }
    void bindRaw(U slot,const std::vector<U>& words) {
        auto buffer=loadWords(words);
        D3D12_SHADER_RESOURCE_VIEW_DESC view{};
        view.Format=DXGI_FORMAT_R32_TYPELESS;
        view.Shader4ComponentMapping=D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;
        view.ViewDimension=D3D12_SRV_DIMENSION_BUFFER;
        view.Buffer.NumElements=static_cast<U>(words.size());
        view.Buffer.Flags=D3D12_BUFFER_SRV_FLAG_RAW;
        d->CreateShaderResourceView(buffer.Get(),&view,cpu(slot));
        resources.push_back(buffer);
    }
    static F4 input(U slot,U x,U y,U w,U h,U p) {
        if(slot==Constants) {
            if(x==4)return {0,.012f,7.5f,1};
            if(x==2)return {.18f,.23f,.70f,1};
            if(x==3)return {.21f,.26f,.41f,1};
            return {.15f,.34f,.42f,1};
        }
        if(p==0)return {.51f,.71f,.80f,1};
        const float u=(float(x)+.5f)/float(w), v=(float(y)+.5f)/float(h);
        const float tile=float((x/64u*3u+y/64u*5u)%11u)/10.f;
        const float n=float((x*17u+y*29u+p*23u)%89u)/88.f;
        if(slot==Alternate) return {.06f+3.15f*(1-u)*v,.08f+4.0f*u*v,.11f+2.4f*tile+.13f*n,1};
        return {.06f+2.35f*u*u+.32f*n,.04f+.75f*u+3.80f*v*v,.09f+2.45f*tile+.15f*n,1};
    }
    void initTexture(U slot,U w,U h,U pattern) {
        const auto desc=textureDesc(D3D12_RESOURCE_DIMENSION_TEXTURE2D,w,h,1,D3D12_RESOURCE_FLAG_NONE);
        D3D12_PLACED_SUBRESOURCE_FOOTPRINT f{};
        UINT64 bytes=0;
        d->GetCopyableFootprints(&desc,0,1,0,&f,nullptr,nullptr,&bytes);
        std::vector<char> data(static_cast<size_t>(bytes));
        for(U y=0;y<h;++y) for(U x=0;x<w;++x) {
            const auto value=input(slot,x,y,w,h,pattern);
            std::memcpy(data.data()+f.Offset+size_t(y)*f.Footprint.RowPitch+size_t(x)*sizeof(value),value.data(),sizeof(value));
        }
        auto dst=resource(d,desc,D3D12_HEAP_TYPE_DEFAULT,D3D12_RESOURCE_STATE_COPY_DEST);
        uploadTo(dst.Get(),data.data(),data.size(),&f);
        D3D12_SHADER_RESOURCE_VIEW_DESC view{};
        view.Format=Color;
        view.Shader4ComponentMapping=D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;
        view.ViewDimension=D3D12_SRV_DIMENSION_TEXTURE2D;
        view.Texture2D.MipLevels=1;
        d->CreateShaderResourceView(dst.Get(),&view,cpu(slot));
        resources.push_back(dst);
    }
};

double quantile(std::vector<double> a,double fraction) {
    std::sort(a.begin(),a.end());
    return a[static_cast<size_t>(std::round(fraction*static_cast<double>(a.size()-1)))];
}
void compare(const Sample& a,const Sample& b,U cols,U rows) {
    const auto mismatch=std::mismatch(a.output.begin(),a.output.end(),b.output.begin(),b.output.end());
    if(mismatch.first!=a.output.end()){
        const size_t at=static_cast<size_t>(mismatch.first-a.output.begin());
        const U4& x=*mismatch.first;
        const U4& y=*mismatch.second;
        std::fprintf(stderr,"Mismatch at tile (%zu,%zu), bin %zu: %08x/%08x %08x/%08x %08x/%08x %08x/%08x\n",
                     at%cols,at/cols%rows,at/(size_t(cols)*rows),x[0],y[0],x[1],y[1],x[2],y[2],x[3],y[3]);
        throw std::runtime_error("output differs");
    }
}
bool summarize(const Sample& s) {
    U4 sentinel{};
    for (size_t i=0;i<Clear.size();++i) sentinel[i]=std::bit_cast<U>(Clear[i]);
    size_t written=0,nonzero=0,bad=0;
    std::set<U4> distinct;
    for(const auto& v:s.output){
        if(v==sentinel) continue;
        ++written;
        if (std::any_of(v.begin(),v.end(),[](U x){return !std::isfinite(std::bit_cast<float>(x));})) ++bad;
        if (std::any_of(v.begin(),v.end(),[](U x){return (x&0x7fffffffu)!=0;})) {++nonzero;distinct.insert(v);}
    }
    std::printf("Wrote %zu/%zu RGBA32F bins, %zu nonzero, %zu distinct nonzero, %zu nonfinite\n",
                written,s.output.size(),nonzero,distinct.size(),bad);
    if(written!=s.output.size()||nonzero==0||bad!=0) throw std::runtime_error("inactive or invalid baseline output");
    return distinct.size()>10;
}
int wmain(int argc,wchar_t** argv) {
    try {
        if(argc>3&&argc!=5) {
            std::fputs("Usage: Bench-Opt03 [B.dxil [A.dxil [tileColumns tileRows]]]\n",stderr);
            return 2;
        }
        const auto defaultA=Path(L"../base/fd46520032208bed.compute.dxil");
        const Path aPath=argc>=3?Path(argv[2]):defaultA;
        const Path bPath=argc>=2?Path(argv[1]):aPath;
        const U cols=argc==5?static_cast<U>(std::stoul(argv[3])):16u;
        const U rows=argc==5?static_cast<U>(std::stoul(argv[4])):9u;
        if(cols==0||rows==0||cols>40||rows>24) throw std::runtime_error("tile dimensions must be 1..40 by 1..24");
        const auto agility=Path(L"../../../../../LarpCity-RX7900XTX-Opt02/bin/D3D12");
        const auto d=device(std::filesystem::exists(agility/L"D3D12Core.dll")?agility:Path{});
        Bench bench(d.Get(),cols,rows);
        const auto a=makePipeline(d.Get(),bench.signature(),aPath);
        const auto b=makePipeline(d.Get(),bench.signature(),bPath);
        constexpr U warm=4, pairs=16;
        const char* labels[]{"uniform scene","HDR spatial ramp","two sampled textures","cropped inputs and placed constants"};
        bool meaningful=false;
        for (U pattern=0;pattern<4;++pattern) {
            bench.prepare(pattern);
            std::printf("\nPattern %u (%s), %u x %u tiles\n",pattern,labels[pattern],cols,rows);
            const auto a1=bench.run(a.Get(),1,true), b1=bench.run(b.Get(),1,true);
            compare(a1,b1,cols,rows);
            meaningful=summarize(a1)||meaningful;
            const U runs=static_cast<U>(std::clamp(std::round(1.8/std::max({a1.ms,b1.ms,.02})),1.0,16.0));
            std::vector<double> am,bm,delta;
            for(U i=0;i<warm+pairs;++i){
                double aa=0,bb=0;
                if(i%2==0){aa=bench.run(a.Get(),runs,false).ms;bb=bench.run(b.Get(),runs,false).ms;}
                else{bb=bench.run(b.Get(),runs,false).ms;aa=bench.run(a.Get(),runs,false).ms;}
                if(i>=warm){am.push_back(aa);bm.push_back(bb);delta.push_back(bb-aa);}
            }
            const auto ar=bench.run(a.Get(),runs,true), br=bench.run(b.Get(),runs,true);
            compare(a1,ar,cols,rows);
            compare(ar,br,cols,rows);
            std::printf("PASS %zu output bytes, one dispatch plus %u repetitions. %u AB/BA pairs after %u warm pairs.\n",
                        a1.output.size()*sizeof(U4),runs,pairs,warm);
            std::printf("GPU ms/sample A p10/p50/p90 %.4f/%.4f/%.4f, B %.4f/%.4f/%.4f, paired B-A %.4f/%.4f/%.4f\n",
                        quantile(am,.1),quantile(am,.5),quantile(am,.9),quantile(bm,.1),quantile(bm,.5),quantile(bm,.9),
                        quantile(delta,.1),quantile(delta,.5),quantile(delta,.9));
            std::printf("GPU medians per dispatch %.4f -> %.4f ms\n",quantile(am,.5)/runs,quantile(bm,.5)/runs);
        }
        if(!meaningful) throw std::runtime_error("no pattern exercised diverse nonzero bins");
        return 0;
    } catch(const std::exception& e) {
        std::fprintf(stderr,"Opt03 histogram benchmark: %s\n",e.what());
        return 1;
    }
}
