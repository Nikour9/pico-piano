// Scans the keybed from a timer interrupt on core 0.
#pragma once
#include <cstdint>

#include "pp/spsc_queue.hpp"

namespace keys {

struct KeyEvent {
    std::uint32_t time_us;
    std::uint8_t note;
    bool down;
};

void start();
bool pop(KeyEvent& event);
std::uint32_t scan_count();  // full scans since boot, 2000 per second
std::uint32_t lost_events();

}  // namespace keys
