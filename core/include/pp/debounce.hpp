// Debouncing for the keys and the GP13 button.
#pragma once
#include <cstdint>

namespace pp {

enum class Edge : std::uint8_t { None, Press, Release };

// Fast to press, slow to release: a press only has to outlast a noise spike,
// while a release waits until contact bounce is over. Call at 2 kHz.
class KeyDebouncer {
public:
    static constexpr std::uint8_t kPressScans = 2;     // 0.5 to 1 ms
    static constexpr std::uint8_t kReleaseScans = 16;  // 8 ms

    Edge update(bool closed) {
        if (closed == down_) {
            count_ = 0;
            return Edge::None;
        }
        if (++count_ < (down_ ? kReleaseScans : kPressScans)) return Edge::None;
        count_ = 0;
        down_ = closed;
        return closed ? Edge::Press : Edge::Release;
    }
    bool down() const { return down_; }

private:
    std::uint8_t count_ = 0;
    bool down_ = false;
};

enum class ButtonEvent : std::uint8_t { None, Tap, Hold };

// Tap fires on release. Hold fires as soon as the level has been low without any
// interruption for kHoldUs, and suppresses the tap.
class Button {
public:
    static constexpr std::uint32_t kStableUs = 35'000;
    static constexpr std::uint32_t kHoldUs = 1'000'000;

    ButtonEvent update(bool low, std::uint32_t now_us) {
        if (low != raw_ || !started_) {
            raw_ = low;
            changed_us_ = now_us;
            started_ = true;
        }
        const std::uint32_t stable = now_us - changed_us_;
        if (stable >= kStableUs && raw_ != pressed_) {
            pressed_ = raw_;
            if (pressed_) {
                held_ = false;
            } else {
                const bool tap = armed_ && !held_;
                armed_ = true;
                if (tap) return ButtonEvent::Tap;
            }
        }
        if (!pressed_ && !raw_ && stable >= kStableUs) armed_ = true;
        if (armed_ && pressed_ && raw_ && !held_ && stable >= kHoldUs) {
            held_ = true;
            return ButtonEvent::Hold;
        }
        return ButtonEvent::None;
    }

    // While pressed, the button can act as a shift for the keys. Calling use_as_shift()
    // cancels this press's tap and hold.
    bool pressed() const { return pressed_ && armed_; }
    void use_as_shift() { held_ = true; }

private:
    std::uint32_t changed_us_ = 0;
    bool started_ = false;
    bool raw_ = false;
    bool pressed_ = false;
    bool held_ = false;
    bool armed_ = false;  // ignore a button already held at power-on
};

}  // namespace pp
