// How the hand and the keys play the theremin.
//
// - Every held key sounds. The hand raises all of them together, evenly, up to one octave
//   (near). The far end of the reach is a wide zone that plays them exactly as they are.
// - A hand without keys plays whatever was played last, a note or a chord. At first that is
//   middle C.
// - A hand held still gets a gentle vibrato, except in the far zone. A sound with a vibrato
//   of its own loses it there too.
#pragma once
#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>

#include "pp/hand_tracker.hpp"

namespace pp {

// One bit per MIDI note.
struct NoteSet {
    std::array<std::uint32_t, 4> words{};

    void add(std::uint8_t note) { words[note >> 5 & 3] |= 1u << (note & 31); }
    void remove(std::uint8_t note) { words[note >> 5 & 3] &= ~(1u << (note & 31)); }
    void add(const NoteSet& other) {
        for (std::size_t i = 0; i < words.size(); ++i) words[i] |= other.words[i];
    }
    bool has(std::uint8_t note) const { return (words[note >> 5 & 3] >> (note & 31) & 1u) != 0; }
    bool empty() const { return *this == NoteSet{}; }
    bool operator==(const NoteSet&) const = default;
};

// How far the hand bends the notes. Packs into one word, so the newest value simply
// replaces the last: nothing can queue up, get lost or arrive half-written.
struct Bend {
    std::uint16_t up = 0;      // semitones, Q8
    std::uint8_t vibrato = 0;  // 255 is a quarter of a semitone each way
    bool steady = false;       // the hand is in the far zone: no vibrato of any kind

    std::uint32_t pack() const { return (steady ? 1u << 24 : 0u) | static_cast<std::uint32_t>(up) << 8 | vibrato; }
    static Bend unpack(std::uint32_t v) { return {static_cast<std::uint16_t>(v >> 8), static_cast<std::uint8_t>(v), (v >> 24 & 1) != 0}; }
    bool operator==(const Bend&) const = default;
};

class Theremin {
public:
    static constexpr float kRange = 12;  // semitones
    static constexpr float kPureMm = 360;  // from here outwards the notes are not bent
    static constexpr std::uint8_t kFirstNote = 60;

    Theremin() { last_.add(kFirstNote); }

    void key(std::uint8_t note, bool down, std::uint32_t now_us) {
        if (down) {
            if (held_.empty()) last_ = {};
            held_.add(note);
            last_.add(note);
            lifted_ = {};
            return;
        }
        if (!held_.has(note)) return;
        held_.remove(note);
        // Fingers never leave a chord at quite the same moment. Keys let go together stay
        // together as "what was played last"; a key let go on its own is dropped.
        if (now_us - lifted_us_ > kTogetherUs) lifted_ = {};
        lifted_us_ = now_us;
        lifted_.add(note);
        if (held_.empty()) last_.add(lifted_);
        else last_.remove(note);
    }
    void release_keys() { held_ = {}; }
    // Silent until the hand has left and every key is up.
    void panic() { blocked_ = true; }

    void update(const HandTracker& hand, std::uint32_t now_us) {
        const float dt = std::min(static_cast<float>(now_us - last_us_) * 1e-6f, 0.1f);
        last_us_ = now_us;
        if (!hand.present() && held_.empty()) blocked_ = false;
        notes_ = blocked_ ? NoteSet{} : hand.present() ? last_ : held_;

        const bool still = hand.present() && hand.mm() < kPureMm && std::abs(hand.speed()) < kStillSpeed;
        still_for_ = still ? still_for_ + dt : 0;
        const float wanted = still_for_ > kVibratoDelay ? 1.0f : 0.0f;
        vibrato_ += std::clamp(wanted - vibrato_, -dt / 0.15f, dt / 0.6f);

        // One centimetre of slack, so a hand resting on the edge does not flicker.
        steady_ = hand.present() && hand.mm() >= (steady_ ? kPureMm - 10 : kPureMm);

        if (notes_.empty()) return;  // the bend stays, so notes fade at the pitch they had
        float up = 0;
        if (hand.present()) {
            constexpr float kSpan = kPureMm - HandTracker::kNearMm;
            up = std::clamp((kPureMm - hand.mm()) * (kRange / kSpan), 0.0f, kRange);
        }
        bend_ = {static_cast<std::uint16_t>(std::lround(up * 256)), static_cast<std::uint8_t>(vibrato_ * kVibratoDepth),
                 steady_};
    }

    const NoteSet& notes() const { return notes_; }  // what should sound now
    Bend bend() const { return bend_; }

private:
    static constexpr float kStillSpeed = 60;      // mm per second
    static constexpr float kVibratoDelay = 0.35f;
    static constexpr float kVibratoDepth = 180;   // about 18 cents each way
    static constexpr std::uint32_t kTogetherUs = 120'000;

    NoteSet held_{}, last_{}, lifted_{}, notes_{};
    std::uint32_t lifted_us_ = 0, last_us_ = 0;
    float still_for_ = 0, vibrato_ = 0;
    bool blocked_ = false;
    bool steady_ = false;
    Bend bend_{};
};

}  // namespace pp
