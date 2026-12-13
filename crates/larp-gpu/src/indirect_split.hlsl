// One indirect dispatch without a count buffer. Same binding layout and
// saturating list budget as the general argument clamp in indirect.rs.
// The host invokes exactly one group with one thread, so no group memory
// or group barriers are needed. Other clamps may race on the shared budget.
cbuffer Record : register(b0) {
    uint kind, stride, records, args_offset, has_count, count_offset;
};
StructuredBuffer<uint> src_args : register(t0);
RWStructuredBuffer<uint> dst_args : register(u0);
RWStructuredBuffer<uint> budget : register(u1);

static const uint BUDGET = 1u << 27;
static const uint GROUPS = 1u << 20;
static const uint PART = 65535u;
static const uint SPLIT = 4;

[numthreads(1, 1, 1)]
void main() {
    uint at = args_offset / 4u;
    uint3 given = uint3(src_args[at], src_args[at + 1u], src_args[at + 2u]);
    uint3 groups = min(given, uint3(PART, PART, PART));
    if (groups.y <= 1u && groups.z <= 1u && given.x <= SPLIT * PART) {
        groups.x = given.x;
    }
    // x*y fits in uint even for an invalid record. Check z before multiplying.
    if (groups.z != 0 && groups.x * groups.y > GROUPS / groups.z) {
        groups = uint3(0, 0, 0);
    }
    uint cost = groups.x * groups.y * groups.z * 64u;
    // A zero-cost record always fits, even after the budget is exhausted.
    if (cost != 0) {
        uint before;
        InterlockedOr(budget[0], 0, before);
        [allow_uav_condition]
        while (before < BUDGET) {
            uint next = min(BUDGET, before + cost);
            uint prev;
            InterlockedCompareExchange(budget[0], before, next, prev);
            if (prev == before) break;
            before = prev;
        }
        if (before >= BUDGET || cost > BUDGET - before) {
            groups = uint3(0, 0, 0);
        }
    }
    uint was;
    InterlockedAdd(budget[6], 1u, was);
    if (any(groups != given)) {
        InterlockedAdd(budget[5], 1u, was);
    }
    [unroll]
    for (uint part = 0; part < SPLIT; part++) {
        uint start = part * PART;
        dst_args[part * 3u] = groups.x > start ? min(groups.x - start, PART) : 0u;
        dst_args[part * 3u + 1u] = groups.y;
        dst_args[part * 3u + 2u] = groups.z;
    }
}
