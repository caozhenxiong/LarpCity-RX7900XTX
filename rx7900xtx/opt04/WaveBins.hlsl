// One histogram per wave for comparison with an independent CPU count.
ByteAddressBuffer Inputs : register(t0);
RWByteAddressBuffer Counts : register(u0);
cbuffer Run : register(b0) { uint mask; uint flags; };

void add_bin(uint group, uint key, uint n) {
    Counts.InterlockedAdd((group * 32u + key) * 4u, n);
}

[WaveSize(32)]
[numthreads(32, 1, 1)]
void main(uint3 id: SV_DispatchThreadID, uint3 group: SV_GroupID) {
    uint x = Inputs.Load(id.x * 4);
    if ((x & flags & 32u) != 0) return; // an earlier return in the RT shader
    uint key = ((x & flags & 64u) != 0) ? 65535u : (x & mask);
#if MODE == 0
    uint pending = 1;
    [loop] for (uint i = 0; i < 4096; ++i) {
        uint still = 0;
        if (pending != 0) {
            uint first = WaveReadLaneFirst(key);
            bool same = first == key;
            if (key != 65535u && same) {
                bool chosen = key != 65535u && same;
                uint n = WaveActiveSum(uint(chosen));
                if (firstbitlow(WaveActiveBallot(chosen).x) == WaveGetLaneIndex())
                    add_bin(group.x, first, n);
            }
            still = 1u ^ uint(same);
        }
        if (countbits(WaveActiveBallot(still != 0).x) == 0) break;
        pending = still;
    }
#elif MODE == 1
    if (key != 65535u) {
        uint peers = WaveMatch(key).x;
        if (firstbitlow(peers) == WaveGetLaneIndex())
            add_bin(group.x, key, countbits(peers));
    }
#endif
}
