ByteAddressBuffer Inputs : register(t0);
RWByteAddressBuffer Output : register(u0);
cbuffer Run : register(b0) {
    uint Count;
    uint Rounds;
};

uint narrow(uint x) {
    uint sign = (x >> 16) & 0x8000u;
    uint a = x & 0x7fffffffu;
    uint e = a >> 23;
    uint s = min(126u - e, 31u);
    uint mant = (a & 0x7fffffu) | 0x800000u;
    uint normal;
    uint den;
#ifdef OPT05
    normal = min(((a - 0x38000000u + 4095u + ((a >> 13) & 1u)) >> 13), 0x7c00u);
    precise float biased = asfloat(a) + 0.5f;
    den = asuint(biased) - 0x3f000000u;
#elif defined(FOLDED)
    normal = min(((a - 0x38000000u + 4095u + ((a >> 13) & 1u)) >> 13), 0x7c00u);
    den = (mant + (((1u << s) >> 1) - 1u) + ((mant >> s) & 1u)) >> s;
#else
    uint rebased = a - 0x38000000u;
    normal = (rebased + 0xfffu + ((rebased >> 13) & 1u)) >> 13;
    normal = normal >= 0x7c00u ? 0x7c00u : normal;
    normal = a == 0x7f800000u ? 0x7c00u : normal;
    mant = e == 0u ? 0u : mant;
    uint q = mant >> s;
    // s is nonzero on small halves. Protect the evaluated but discarded arm.
    uint s1 = (s - 1u) & 31u;
    uint halfBit = (mant >> s1) & 1u;
    uint rest = (mant & ((1u << s1) - 1u)) != 0u ? 1u : 0u;
    den = q + (halfBit & (rest | (q & 1u)));
#endif
    uint result = a < 0x38800000u ? den : normal;
    uint nan = ((a >> 13) & 0x3ffu) | 0x7e00u;
    return (a > 0x7f800000u ? nan : result) | sign;
}

[numthreads(256, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (id.x >= Count) return;
    uint bits = Inputs.Load(id.x * 4u);
    uint result = 0u;
    [loop]
    for (uint i = 0; i < Rounds; ++i) {
        result = (result * 33u) ^ narrow(bits);
        bits += 0x9e3779b9u;
    }
    Output.Store(id.x * 4u, result);
}
