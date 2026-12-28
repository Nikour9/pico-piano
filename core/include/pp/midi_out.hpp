// USB-MIDI output that cannot leave a note stuck.
//
// It tracks which notes should sound and which the host was told about, and sends
// the difference. If the host stops listening, nothing is lost: the difference is
// sent once it listens again.
#pragma once
#include <array>
#include <cstdint>

namespace pp {

class MidiOut {
public:
    static constexpr std::uint8_t kVelocity = 100;

    void note_on(std::uint8_t note) { want_[note >> 5] |= 1u << (note & 31); }
    void note_off(std::uint8_t note) { want_[note >> 5] &= ~(1u << (note & 31)); }
    void pedal(bool down) { want_pedal_ = down; }

    // Pitch bend, 14 bits. Any bend is preceded by the message that sets its range to one
    // octave, repeated by restate_range() for a program that started listening later.
    static constexpr std::uint16_t kBendCentre = 8192;
    void bend(std::uint16_t value) { want_bend_ = value; }
    void restate_range() { range_step_ = 0; }

    void panic() {
        want_ = {};
        want_pedal_ = false;
        want_bend_ = kBendCentre;
        panic_step_ = 0;
        panic_pending_ = true;
    }

    // write(const std::uint8_t (&packet)[4]) returns false when the USB buffer is full.
    template <typename Write>
    void flush(Write&& write) {
        // Before the note-offs, so a pedal pressed just as the keys rise still catches them.
        if (want_pedal_ != sent_pedal_) {
            const std::uint8_t packet[4] = {0x0B, 0xB0, 64, want_pedal_ ? std::uint8_t{127} : std::uint8_t{0}};
            if (!write(packet)) return;
            sent_pedal_ = want_pedal_;
        }
        if (!send_notes(false, write)) return;
        static constexpr std::uint8_t kPanic[kPanicSteps][4] = {
            {0x0B, 0xB0, 64, 0},      // sustain off
            {0x0B, 0xB0, 123, 0},     // all notes off
            {0x0B, 0xB0, 120, 0},     // all sound off
            {0x0E, 0xE0, 0x00, 0x40}  // pitch bend centre
        };
        for (; panic_step_ < kPanicSteps; ++panic_step_)
            if (!write(kPanic[panic_step_])) return;
        if (panic_pending_) sent_bend_ = kBendCentre, panic_pending_ = false;  // the panic centred it
        if (!send_bend(write)) return;  // before new notes, so they start at the right pitch
        send_notes(true, write);
    }

private:
    static constexpr std::uint8_t kPanicSteps = 4;
    static constexpr std::uint8_t kRangeSteps = 5;

    template <typename Write>
    bool send_bend(Write&& write) {
        static constexpr std::uint8_t kRange[kRangeSteps][4] = {
            {0x0B, 0xB0, 101, 0}, {0x0B, 0xB0, 100, 0},  // select the bend range...
            {0x0B, 0xB0, 6, 12},                         // ...12 semitones...
            {0x0B, 0xB0, 101, 127}, {0x0B, 0xB0, 100, 127}};  // ...and let go of it
        if (want_bend_ == sent_bend_) return true;
        for (; range_step_ < kRangeSteps; ++range_step_)
            if (!write(kRange[range_step_])) return false;
        const std::uint8_t packet[4] = {0x0E, 0xE0, static_cast<std::uint8_t>(want_bend_ & 0x7F),
                                        static_cast<std::uint8_t>(want_bend_ >> 7)};
        if (!write(packet)) return false;
        sent_bend_ = want_bend_;
        return true;
    }

    template <typename Write>
    bool send_notes(bool on, Write&& write) {
        for (std::uint8_t word = 0; word < 4; ++word) {
            const std::uint32_t todo = on ? want_[word] & ~sent_[word] : sent_[word] & ~want_[word];
            if (todo == 0) continue;
            for (std::uint8_t bit = 0; bit < 32; ++bit) {
                if (((todo >> bit) & 1u) == 0) continue;
                const auto note = static_cast<std::uint8_t>(word * 32 + bit);
                const std::uint8_t status = on ? 0x90 : 0x80;
                const std::uint8_t packet[4] = {static_cast<std::uint8_t>(status >> 4), status, note,
                                                on ? kVelocity : std::uint8_t{0}};
                if (!write(packet)) return false;
                sent_[word] ^= 1u << bit;
            }
        }
        return true;
    }

    std::array<std::uint32_t, 4> want_{};
    std::array<std::uint32_t, 4> sent_{};
    std::uint8_t panic_step_ = kPanicSteps;
    std::uint8_t range_step_ = 0;
    bool panic_pending_ = false;
    bool want_pedal_ = false;
    bool sent_pedal_ = false;
    std::uint16_t want_bend_ = kBendCentre;
    std::uint16_t sent_bend_ = kBendCentre;
};

}  // namespace pp
