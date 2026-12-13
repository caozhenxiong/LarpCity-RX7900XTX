#include <algorithm>
#include <array>
#include <chrono>
#include <cstdint>
#include <cstdio>
#include <thread>

// Scalar model of crates/larp-shader/src/emit/lower.rs f16_bits(f, false).
constexpr std::uint32_t reference(std::uint32_t x) {
    const std::uint32_t sign = (x >> 16) & 0x8000u;
    const std::uint32_t a = x & 0x7fffffffu;
    const std::uint32_t rebased = a - 0x38000000u;
    const std::uint32_t lsb = (rebased >> 13) & 1u;
    std::uint32_t normal = (rebased + 0xfffu + lsb) >> 13;
    normal = normal >= 0x7c00u ? 0x7c00u : normal;
    normal = a == 0x7f800000u ? 0x7c00u : normal;

    std::uint32_t result = normal;
    if (a < 0x38800000u) {
        // Only the selected arm matters. Here e <= 112 and 14 <= shift <= 31.
        const std::uint32_t e = a >> 23;
        const std::uint32_t shift = std::min(126u - e, 31u);
        const std::uint32_t mant = e == 0 ? 0 : (a & 0x7fffffu) | 0x800000u;
        const std::uint32_t q = mant >> shift;
        const std::uint32_t half = (mant >> (shift - 1u)) & 1u;
        const std::uint32_t below = (1u << (shift - 1u)) - 1u;
        const std::uint32_t rest = (mant & below) != 0;
        result = q + (half & (rest | (q & 1u)));
    }

    if (a > 0x7f800000u) {
        result = ((a >> 13) & 0x3ffu) | 0x7e00u;
    }
    return result | sign;
}

constexpr std::uint32_t folded(std::uint32_t x) {
    const std::uint32_t sign = (x >> 16) & 0x8000u;
    const std::uint32_t a = x & 0x7fffffffu;
    const std::uint32_t normal = std::min(
        (a - 0x38000000u + 4095u + ((a >> 13) & 1u)) >> 13, 0x7c00u);

    const std::uint32_t e = a >> 23;
    const std::uint32_t shift = std::min(126u - e, 31u);
    const std::uint32_t mant = (a & 0x7fffffu) | 0x800000u;
    // The clamp also makes both shifts safe when this whole arm is unselected.
    const std::uint32_t bias = ((1u << shift) >> 1) - 1u;
    const std::uint32_t den = (mant + bias + ((mant >> shift) & 1u)) >> shift;
    std::uint32_t result = a < 0x38800000u ? den : normal;

    if (a > 0x7f800000u) {
        result = ((a >> 13) & 0x3ffu) | 0x7e00u;
    }
    return result | sign;
}

static_assert(folded(0x80000000u) == 0x8000u);
static_assert(folded(0x33000000u) == 0x0000u);
static_assert(folded(0x33000001u) == 0x0001u);
static_assert(folded(0x387fdfffu) == 0x03ffu);
static_assert(folded(0x387fe000u) == 0x0400u);
static_assert(folded(0x477fefffu) == 0x7bffu);
static_assert(folded(0x477ff000u) == 0x7c00u);
static_assert(folded(0xff800000u) == 0xfc00u);
static_assert(folded(0xff812345u) == 0xfe09u);

struct Result {
    std::uint64_t checked = 0;
    std::uint64_t mismatches = 0;
    std::uint32_t first_mismatch = 0;
};

int main() {
    constexpr std::uint64_t total = std::uint64_t{1} << 32;
    constexpr unsigned max_workers = 16;
    const unsigned workers = std::clamp(std::thread::hardware_concurrency(), 1u, max_workers);
    std::array<Result, max_workers> results;
    std::array<std::thread, max_workers> threads;
    const auto start = std::chrono::steady_clock::now();

    for (unsigned worker = 0; worker < workers; ++worker) {
        threads[worker] = std::thread([&results, worker, workers, total] {
            const std::uint64_t begin = total * worker / workers;
            const std::uint64_t end = total * (worker + 1) / workers;
            Result result;
            for (std::uint64_t input = begin; input < end; ++input) {
                const auto x = static_cast<std::uint32_t>(input);
                if (reference(x) != folded(x)) {
                    if (result.mismatches == 0) {
                        result.first_mismatch = x;
                    }
                    ++result.mismatches;
                }
                ++result.checked;
            }
            results[worker] = result;
        });
    }

    std::uint64_t checked = 0;
    std::uint64_t mismatches = 0;
    for (unsigned worker = 0; worker < workers; ++worker) {
        threads[worker].join();
        const Result& result = results[worker];
        checked += result.checked;
        mismatches += result.mismatches;
        if (result.mismatches != 0) {
            const std::uint32_t x = result.first_mismatch;
            std::printf("first mismatch in partition %u: input %08x, reference %04x, folded %04x\n",
                        worker, x, reference(x), folded(x));
        }
    }

    const double seconds = std::chrono::duration<double>(std::chrono::steady_clock::now() - start).count();
    std::printf("nearest-even: %llu/%llu inputs checked, %llu mismatches, %u workers, %.3f s\n",
                static_cast<unsigned long long>(checked), static_cast<unsigned long long>(total),
                static_cast<unsigned long long>(mismatches), workers, seconds);
    return checked == total && mismatches == 0 ? 0 : 1;
}
