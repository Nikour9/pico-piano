// Turns raw distance readings into a steady hand position.
//
// A hand appears after two readings that agree and is gone after two misses. One wild
// reading is ignored. Smoothing is strong while the hand is still and light while it moves
// (the "One Euro" filter), so held notes are calm and quick moves are not late.
#pragma once
#include <algorithm>
#include <cmath>
#include <cstdint>

#include "pp/vl53l0x.hpp"

namespace pp {

class HandTracker {
public:
    static constexpr float kNearMm = 60;
    static constexpr float kFarMm = 420;
    static constexpr float kLeaveMm = 440;   // a little past kFarMm, so the edge cannot chatter
    static constexpr float kJumpMm = 80;     // more than a hand moves between two readings
    static constexpr std::uint32_t kStaleUs = 100'000;

    void update(const DistanceReading& r) {
        const auto mm = static_cast<float>(r.mm);
        const float dt = std::clamp(static_cast<float>(r.time_us - last_us_) * 1e-6f, 0.005f, 0.1f);
        last_us_ = r.time_us;
        if (!r.valid || mm > (present_ ? kLeaveMm : kFarMm)) {
            has_candidate_ = false;
            if (present_ && ++misses_ >= 2) present_ = false;
            return;
        }
        misses_ = 0;
        const bool agrees = has_candidate_ && std::abs(mm - candidate_) < kJumpMm;
        if (!present_ || std::abs(mm - raw_) >= kJumpMm) {
            if (agrees) {
                begin(mm);
            } else {
                candidate_ = mm;
                has_candidate_ = true;
            }
            return;
        }
        has_candidate_ = false;
        const float speed = (mm - raw_) / dt;
        raw_ = mm;
        speed_ += smoothing(kSpeedHz, dt) * (speed - speed_);
        mm_ += smoothing(kStillHz + kSpeedGain * std::abs(speed_), dt) * (mm - mm_);
    }
    // Call regularly: a sensor that stops talking means no hand.
    void tick(std::uint32_t now_us) {
        if (present_ && static_cast<std::int32_t>(now_us - last_us_) > static_cast<std::int32_t>(kStaleUs))
            present_ = false;
    }

    bool present() const { return present_; }
    float mm() const { return mm_; }
    float speed() const { return speed_; }  // mm per second

private:
    static constexpr float kStillHz = 1.5f;
    static constexpr float kSpeedGain = 0.03f;
    static constexpr float kSpeedHz = 2.0f;

    static float smoothing(float hz, float dt) {
        const float x = 6.2832f * hz * dt;
        return x / (1 + x);
    }
    void begin(float mm) {
        present_ = true;
        has_candidate_ = false;
        raw_ = mm_ = mm;
        speed_ = 0;
    }

    std::uint32_t last_us_ = 0;
    float raw_ = 0, mm_ = 0, speed_ = 0, candidate_ = 0;
    bool present_ = false, has_candidate_ = false;
    std::uint8_t misses_ = 0;
};

}  // namespace pp
