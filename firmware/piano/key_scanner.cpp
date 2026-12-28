#include "key_scanner.hpp"

#include <array>
#include <atomic>

#include "hardware/clocks.h"
#include "hardware/gpio.h"
#include "hardware/irq.h"
#include "hardware/pwm.h"
#include "pico/stdlib.h"
#include "pp/debounce.hpp"
#include "pp/keymap.hpp"

namespace keys {
namespace {

using namespace pp;

constexpr std::uint32_t kScanHz = 2000;
constexpr std::size_t kRowCount = keymap::kRows.size();
constexpr std::size_t kColCount = keymap::kLowCols.size();
constexpr unsigned kPwmSlice = 7;  // used only as a timer; its pins stay with other functions

SpscQueue<KeyEvent, 128> g_queue;
std::array<KeyDebouncer, board::kKeyCount> g_keys;
std::size_t g_row = 0;
std::atomic<std::uint32_t> g_scans{0};
std::atomic<std::uint32_t> g_lost{0};

// Each call reads the row selected last time, then selects the next one. The lines
// get a full 55 us to settle and the CPU never waits for them.
void on_tick() {
    pwm_clear_irq(kPwmSlice);
    const std::uint32_t pins = gpio_get_all();
    const std::size_t row = g_row;
    gpio_set_dir(keymap::kRows[row], GPIO_IN);
    g_row = row + 1 == kRowCount ? 0 : row + 1;
    gpio_set_dir(keymap::kRows[g_row], GPIO_OUT);

    for (std::size_t col = 0; col < kColCount; ++col) {
        const std::size_t key = row * kColCount + col;
        if (key >= board::kKeyCount) break;
        const bool closed = ((pins >> keymap::position(key).col) & 1u) == 0;
        const Edge edge = g_keys[key].update(closed);
        if (edge == Edge::None) continue;
        if (!g_queue.push({time_us_32(), keymap::note(key), edge == Edge::Press})) g_lost.store(g_lost.load() + 1);
    }
    if (row + 1 == kRowCount) g_scans.store(g_scans.load(std::memory_order_relaxed) + 1, std::memory_order_relaxed);
}

}  // namespace

void start() {
    // Rows only ever pull low or let go, so no two outputs can fight.
    for (auto pin : board::kMatrixPins) {
        gpio_init(pin);
        gpio_pull_up(pin);
    }
    gpio_set_dir(keymap::kRows[0], GPIO_OUT);

    pwm_config config = pwm_get_default_config();
    pwm_config_set_wrap(&config, static_cast<std::uint16_t>(clock_get_hz(clk_sys) / (kScanHz * kRowCount) - 1));
    pwm_clear_irq(kPwmSlice);
    pwm_set_irq_enabled(kPwmSlice, true);
    irq_set_exclusive_handler(PWM_IRQ_WRAP, on_tick);
    irq_set_enabled(PWM_IRQ_WRAP, true);
    pwm_init(kPwmSlice, &config, true);
}

bool pop(KeyEvent& event) { return g_queue.pop(event); }
std::uint32_t scan_count() { return g_scans.load(std::memory_order_relaxed); }
std::uint32_t lost_events() { return g_lost.load(std::memory_order_relaxed); }

}  // namespace keys
