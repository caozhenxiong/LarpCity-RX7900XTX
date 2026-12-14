// Share the D3D12 setup, root signature and timestamp helpers with Opt03.
#define main run_half_test
#include "../opt03/Bench-Half.cpp"
#undef main

int main(int argc, char** argv) try {
    if (argc != 2) throw std::runtime_error("Pass the candidate DXIL path");
    Gpu gpu;
    const auto sig = rootSignature(gpu.device.Get());
    const std::array psos{pipeline(gpu.device.Get(), sig.Get(), "bins0.dxil"),
                          pipeline(gpu.device.Get(), sig.Get(), argv[1])};
    constexpr Word groups = 32768, count = groups * 32u, pairs = 24;
    constexpr size_t bytes = count * sizeof(Word);
    Word seed = 0x945ad468;
    std::vector<Word> inputData(count);
    for (auto& v : inputData) v = next(seed);
    auto upload = gpu.buffer(bytes * 2, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
    const D3D12_RANGE empty{0, 0};
    void* mapped = nullptr;
    check(upload->Map(0, &empty, &mapped), "input");
    std::memcpy(mapped, inputData.data(), bytes);
    std::memset(static_cast<char*>(mapped) + bytes, 0, bytes);
    upload->Unmap(0, nullptr);
    auto input = gpu.buffer(bytes, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COPY_DEST);
    gpu.list->CopyBufferRegion(input.Get(), 0, upload.Get(), 0, bytes);
    gpu.transition(input.Get(), D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
    auto output = gpu.buffer(bytes, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COPY_DEST,
                             D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    auto readback = gpu.buffer(bytes * 2, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
    D3D12_QUERY_HEAP_DESC desc{D3D12_QUERY_HEAP_TYPE_TIMESTAMP, pairs * 4, 0};
    ComPtr<ID3D12QueryHeap> q;
    check(gpu.device->CreateQueryHeap(&desc, IID_PPV_ARGS(&q)), "timestamp heap");
    const auto nbytes = desc.Count * sizeof(UINT64);
    auto ticks = gpu.buffer(nbytes, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
    UINT64 freq = 0;
    check(gpu.queue->GetTimestampFrequency(&freq), "frequency");
    if (!freq) throw std::runtime_error("no clock");
    gpu.submit();
    for (Word flags : {0u, 64u, 96u}) for (Word mask : {0u, 1u, 3u, 7u, 31u}) {
        std::vector<Word> reference(count);
        for (Word i=0; i<count; ++i) if (!(inputData[i] & flags))
            ++reference[(i & ~31u) + (inputData[i] & mask)];
        gpu.reset();
        gpu.list->SetComputeRootSignature(sig.Get());
        gpu.list->SetComputeRootShaderResourceView(0, input->GetGPUVirtualAddress());
        gpu.list->SetComputeRootUnorderedAccessView(1, output->GetGPUVirtualAddress());
        const Word args[] = {mask, flags};
        gpu.list->SetComputeRoot32BitConstants(2, 2, args, 0);
        for (Word i=0; i<2; ++i) {
            gpu.list->CopyBufferRegion(output.Get(), 0, upload.Get(), bytes, bytes);
            gpu.transition(output.Get(), D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
            gpu.list->SetPipelineState(psos[i].Get());
            gpu.list->Dispatch(groups, 1, 1);
            gpu.transition(output.Get(), D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE);
            gpu.list->CopyBufferRegion(readback.Get(), bytes*i, output.Get(), 0, bytes);
            gpu.transition(output.Get(), D3D12_RESOURCE_STATE_COPY_SOURCE,
                           i ? D3D12_RESOURCE_STATE_UNORDERED_ACCESS : D3D12_RESOURCE_STATE_COPY_DEST);
        }
        for (Word i=0; i<8+pairs*2; ++i) {
            const Word m=(i&1)^((i/2)&1);
            gpu.list->SetPipelineState(psos[m].Get());
            if (i>=8) gpu.list->EndQuery(q.Get(), D3D12_QUERY_TYPE_TIMESTAMP, (i-8)*2);
            gpu.list->Dispatch(groups, 1, 1);
            if (i>=8) gpu.list->EndQuery(q.Get(), D3D12_QUERY_TYPE_TIMESTAMP, (i-8)*2+1);
            gpu.uav(output.Get());
        }
        gpu.transition(output.Get(), D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_DEST);
        gpu.list->ResolveQueryData(q.Get(), D3D12_QUERY_TYPE_TIMESTAMP, 0, desc.Count, ticks.Get(), 0);
        gpu.submit();
        const D3D12_RANGE all{0, bytes*2}, timeRange{0, nbytes};
        check(readback->Map(0,&all,&mapped),"histograms");
        for (Word i=0; i<2; ++i)
            if (std::memcmp(reference.data(), static_cast<Word*>(mapped) + i*count, bytes))
                throw std::runtime_error(i ? "candidate disagrees with CPU" : "baseline disagrees with CPU");
        readback->Unmap(0,&empty);
        check(ticks->Map(0,&timeRange,&mapped),"timestamp read");
        auto* t=static_cast<UINT64*>(mapped);
        std::array<std::vector<double>,2> ms;
        std::vector<double> ratios;
        for (Word i=0; i<pairs*2; ++i) {
            const Word m=(i&1)^((i/2)&1);
            if (t[2*i+1]<=t[2*i]) throw std::runtime_error("timestamp order");
            ms[m].push_back(1e3*(t[2*i+1]-t[2*i])/freq);
            if(i&1) ratios.push_back(ms[1].back()/ms[0].back());
        }
        ticks->Unmap(0,&empty);
        std::printf("PASS flags=%u bins=%2u groups=%u AB/BA pairs=%u %.5f -> %.5f ms ratio=%.4f\n",
                    flags, mask+1, groups, pairs, median(ms[0]), median(ms[1]), median(ratios));
    }
    return 0;
} catch (const std::exception& e) {
    std::fprintf(stderr, "Bench-Bins failed: %s\n", e.what());
    return 1;
}
