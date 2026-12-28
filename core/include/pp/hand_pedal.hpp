// A hand near the sensor holds the piano's sustain pedal down.
#pragma once
#include "pp/hand_tracker.hpp"

namespace pp {

class HandPedal {
public:
    // Two distances, so a hand resting near one of them cannot make the pedal flutter.
    static constexpr float kDownMm = 250;
    static constexpr float kUpMm = 300;

    // No hand, or no working sensor, always means pedal up.
    bool update(const HandTracker& hand) {
        const bool near = hand.present() && hand.mm() < (down_ || blocked_ ? kUpMm : kDownMm);
        if (!near) blocked_ = false;
        down_ = near && !blocked_;
        return down_;
    }
    void lift() { down_ = false; }
    // Up until the hand has moved away.
    void panic() {
        down_ = false;
        blocked_ = true;
    }

private:
    bool down_ = false, blocked_ = false;
};

}  // namespace pp
