// Synthetic arithmetic fixture, never binds or dispatches the original program.
RWByteAddressBuffer checks : register(u0);
#define ROOT "UAV(u0)"

uint clampAddress(uint index) {
#if TRIAL
    return index;
#else
    return min(index, 0x7fffffc0u);
#endif
}

[numthreads(64, 1, 1)]
[RootSignature(ROOT)]
void main(uint3 id : SV_DispatchThreadID) {
    uint i = id.x;
    // Wraparound, clamp boundaries, equality and random-looking bit patterns.
    uint base = i < 8192u ? 0x7fffffc0u - 4096u + i :
        (i < 16384u ? i - 16384u : (i * 0x9e3779b9u));
    uint a = clampAddress(((base + 3232u) >> 5) << 2);
    uint b = clampAddress(min(base, 2097151u) << 2);
#if TRIAL
    uint commonAddress = min(base + 2384u, 0x7fffffc0u);
    uint c = (i & 1) ? commonAddress : 0;
    uint d = (i & 2) ? commonAddress : min(base + 2576u, 0x7fffffc0u);
#else
    uint c = (i & 1) ? min(base + 2384u, 0x7fffffc0u) : 0;
    uint d = (i & 2) ? min(base + 2384u, 0x7fffffc0u) : min(base + 2576u, 0x7fffffc0u);
#endif
    checks.Store4(i * 16, uint4(a, b, c, d));
}
