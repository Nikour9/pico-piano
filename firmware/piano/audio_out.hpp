// Core 1: renders the synth and feeds the I2S amplifier.
#pragma once
#include <atomic>
#include <cstdint>

#include "pp/spsc_queue.hpp"
#include "pp/synth.hpp"

namespace audio {

struct Stats {
    std::atomic<std::uint32_t> blocks{0};      // heartbeat, 750 per second
    std::atomic<std::uint32_t> missed{0};      // blocks not ready in time
    std::atomic<std::uint32_t> last_cycles{0};
    std::atomic<std::uint32_t> max_cycles{0};
    std::atomic<std::uint32_t> max_wait_us{0};  // key event to start of rendering
    std::atomic<std::uint32_t> peak{0};
    std::atomic<std::uint32_t> voices{0};
    std::atomic<bool> reset_peaks{false};
};

inline constexpr std::uint32_t kCyclesPerBlock = 4000 * pp::kBlockFrames;

extern Stats stats;

// Starts core 1. After this only core 0 may call send(). `piano` may be empty.
void start(const pp::SampleBank& piano);

// Queues an event for the synth. If the queue is ever full, all notes are released
// instead, because a lost note-off would drone forever.
void send(pp::SynthEvent::Type type, std::uint8_t value = 0, std::uint8_t source = 0,
          std::uint32_t time_us = 0);

// True if core 1 has carried out every event sent so far and is playing no recording. It
// then leaves the flash alone until the next send(), so core 0 may write to it.
bool flash_is_free();

// Hangs core 1 for good, to test that the watchdog notices.
void freeze_for_test();

// The theremin notes follow the newest bend. Set it before starting a note.
void set_bend(pp::Bend bend);

}  // namespace audio
