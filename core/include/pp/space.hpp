// A large, dark room: eight delay lines feeding each other, at half the sample rate.
// Costs nothing once it has rung out.
#pragma once
#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>

namespace pp {

class Space {
public:
    // Time to fall by 60 dB at low frequencies. High ones die sooner.
    static constexpr float kFallSeconds = 2.0f;
    static constexpr float kDampingHz = 2'900;

    Space() {
        for (std::size_t i = 0; i < kLines; ++i) {
            const float passes = kFallSeconds * kRate / static_cast<float>(kLength[i]);
            // 0.3536 undoes the growth of the mixing step below.
            gain_[i] = static_cast<std::int32_t>(4096 * 0.35355f * std::pow(10.0f, -3.0f / passes));
        }
        damping_ = static_cast<std::int32_t>(4096 * (1 - std::exp(-6.2832f * kDampingHz / kRate)));
    }

    // Adds the room's answer to `in` onto `out`. The block length must be even.
    template <std::size_t N>
    void process(const std::array<std::int32_t, N>& in, std::array<std::int32_t, N>& out) {
        static_assert(N % 2 == 0);
        std::int32_t busiest = 0;
        for (const auto x : in) busiest |= x;
        if (busiest != 0) quiet_blocks_ = 0;
        if (resting()) return;

        std::int32_t loudest = 0;
        for (std::size_t n = 0; n < N; n += 2) {
            const std::int32_t x = std::clamp((in[n] + in[n + 1]) / 8, -kInputLimit, kInputLimit);
            std::array<std::int32_t, kLines> a;
            std::int32_t sum = 0;
            for (std::size_t i = 0; i < kLines; ++i) {
                const std::int32_t y = line_[start_[i] + at_[i]];
                sum += (i & 1) != 0 ? -y : y;
                damped_[i] += (y - damped_[i]) * damping_ / 4096;
                a[i] = damped_[i] * gain_[i] / 4096;  // rounds towards zero, so it always dies out
            }
            for (std::size_t half = 4; half != 0; half /= 2)
                for (std::size_t i = 0; i < kLines; ++i)
                    if ((i & half) == 0) {
                        const std::int32_t p = a[i], q = a[i + half];
                        a[i] = p + q;
                        a[i + half] = p - q;
                    }
            for (std::size_t i = 0; i < kLines; ++i) {
                const std::int32_t w = a[i] + ((i & 2) != 0 ? -x : x);
                line_[start_[i] + at_[i]] = w;
                if (++at_[i] == kLength[i]) at_[i] = 0;
                loudest = std::max(loudest, std::abs(w));
            }
            const std::int32_t now = sum * 5 / 32;
            out[n] += (last_ + now) / 2;
            out[n + 1] += now;
            last_ = now;
        }
        quiet_blocks_ = loudest > 3 ? 0 : quiet_blocks_ + 1;
        loudest_ = std::max(loudest_, loudest);
    }

    bool resting() const { return quiet_blocks_ > kRestBlocks; }
    std::int32_t loudest() const { return loudest_; }  // for tests: stays below kSafe
    static constexpr std::int32_t kSafe = 400'000;     // the products above fit 32 bits up to here

private:
    static constexpr float kRate = 24'000;
    static constexpr std::size_t kLines = 8;
    static constexpr std::int32_t kInputLimit = 20'000;
    // Prime lengths, 45 to 117 ms, so their echoes never pile up.
    static constexpr std::array<std::uint16_t, kLines> kLength{1087, 1283, 1499, 1697, 1949, 2203, 2503, 2797};
    static constexpr std::uint32_t kRestBlocks = 120;  // longer than the longest line
    static constexpr std::array<std::uint16_t, kLines> kStart = [] {
        std::array<std::uint16_t, kLines> s{};
        for (std::size_t i = 1; i < kLines; ++i) s[i] = static_cast<std::uint16_t>(s[i - 1] + kLength[i - 1]);
        return s;
    }();
    static constexpr std::size_t kTotal = kStart[kLines - 1] + kLength[kLines - 1];

    std::array<std::int32_t, kTotal> line_{};
    std::array<std::uint16_t, kLines> start_ = kStart;
    std::array<std::uint16_t, kLines> at_{};
    std::array<std::int32_t, kLines> damped_{};
    std::array<std::int32_t, kLines> gain_{};
    std::int32_t damping_ = 0;
    std::int32_t last_ = 0;
    std::int32_t loudest_ = 0;
    std::uint32_t quiet_blocks_ = ~0u / 2;
};

}  // namespace pp
