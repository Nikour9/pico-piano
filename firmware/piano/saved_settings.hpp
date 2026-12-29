// Volume and sound, remembered in the last 64 KB of flash.
#pragma once
#include <cstdint>

#include "pp/settings.hpp"

namespace saved_settings {

// Reads the settings, or the defaults if there are none. May erase old sectors, which
// takes up to about a second, so call it before audio starts and before the watchdog.
pp::Settings open(std::uint32_t flash_bytes);

// The player chose this. It is saved once nothing has changed for a second.
void remember(const pp::Settings& settings, std::uint32_t now_us);

// Call from the main loop. Writes when it is time and no recording is being read.
void poll(std::uint32_t now_us);

struct Status {
    pp::Settings stored;
    const char* state;           // "ok", "waiting", "failed" or "off"
    std::uint32_t saves, room;   // since the area was new; left before the next start
    std::uint32_t write_max_us;  // longest the main loop has stood still for a save
};
Status status();

}  // namespace saved_settings
