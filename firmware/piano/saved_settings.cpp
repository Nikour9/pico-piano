#include "saved_settings.hpp"

#include <algorithm>
#include <array>
#include <cstring>

#include "audio_out.hpp"
#include "hardware/flash.h"
#include "hardware/regs/addressmap.h"
#include "pico/time.h"

namespace saved_settings {
namespace {

constexpr std::uint32_t kAreaOffset = 0x3F0000;  // right after the piano bank's area

// Interrupts stay on throughout: their handlers run from RAM, so keys are still scanned.
struct Flash {
    // The address that bypasses the cache, so what is read back is what the chip holds.
    const std::uint8_t* data() const {
        return reinterpret_cast<const std::uint8_t*>(XIP_NOCACHE_NOALLOC_BASE + kAreaOffset);
    }
    void program(std::uint32_t offset, const std::uint8_t* bytes, std::uint32_t size) {
        // The chip takes whole pages. Ones leave what is already there as it is.
        std::array<std::uint8_t, FLASH_PAGE_SIZE> page;
        page.fill(0xFF);
        const std::uint32_t within = offset % FLASH_PAGE_SIZE;
        std::copy_n(bytes, size, page.begin() + within);
        flash_range_program(kAreaOffset + offset - within, page.data(), page.size());
    }
    void erase(std::uint32_t offset) { flash_range_erase(kAreaOffset + offset, FLASH_SECTOR_SIZE); }
};
using Store = pp::SettingsStore<Flash>;
static_assert(Store::kSectorBytes == FLASH_SECTOR_SIZE);
static_assert(FLASH_PAGE_SIZE % Store::kRecordBytes == 0);  // a record never crosses a page
static_assert(kAreaOffset + Store::kAreaBytes <= PICO_FLASH_SIZE_BYTES);

Flash g_flash;
Store g_store{g_flash};
pp::SaveTimer g_timer;
bool g_on = false;
bool g_failed = false;
std::uint32_t g_write_max_us = 0;

}  // namespace

pp::Settings open(std::uint32_t flash_bytes) {
    g_on = flash_bytes >= kAreaOffset + Store::kAreaBytes;  // a smaller chip would wrap around
    const pp::Settings settings = g_on ? g_store.open().value_or(pp::Settings{}) : pp::Settings{};
    g_timer = pp::SaveTimer{settings};
    return settings;
}

void remember(const pp::Settings& settings, std::uint32_t now_us) { g_timer.want(settings, now_us); }

void poll(std::uint32_t now_us) {
    if (!g_on || !g_timer.due(now_us) || !audio::flash_is_free()) return;
    const std::uint32_t begin = time_us_32();
    const bool ok = g_store.save(g_timer.wanted());
    g_write_max_us = std::max(g_write_max_us, time_us_32() - begin);
    g_failed = !ok;
    g_timer.done(ok);
}

Status status() {
    const char* const state = !g_on ? "off" : g_timer.waiting() ? "waiting" : g_failed ? "failed" : "ok";
    return {g_timer.stored(), state, g_store.saves(), g_store.room(), g_write_max_us};
}

}  // namespace saved_settings
