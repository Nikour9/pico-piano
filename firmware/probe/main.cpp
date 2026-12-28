// Key-matrix probe. Finds out how the keybed is really wired.
//
// Each matrix pin in turn is pulled low while the other 19 are read. Pins are
// only ever driven low, or driven high while nothing else is driven, so no key
// combination can short two outputs together.
//
// Episodes are kept in RAM, so keys can be pressed with no serial monitor open.
#include <cstdio>

#include "hardware/gpio.h"
#include "pico/bootrom.h"
#include "pico/stdlib.h"
#include "pp/board.hpp"
#include "pp/contact_probe.hpp"

namespace {

using namespace pp;

constexpr std::uint32_t kSettleUs = 15;
constexpr std::size_t kLogSize = 256;

Episode g_log[kLogSize];
std::size_t g_count = 0;
std::uint32_t g_dropped = 0;
std::uint32_t g_scan_us = 0;
ContactProbe g_probe;

void init_pins() {
    for (auto pin : board::kMatrixPins) {
        gpio_init(pin);
        gpio_pull_up(pin);
    }
    gpio_init(board::kButtonPin);
    gpio_pull_up(board::kButtonPin);
    gpio_init(board::kLedPin);
    gpio_set_dir(board::kLedPin, GPIO_OUT);
}

ContactFrame scan() {
    ContactFrame frame{};
    for (std::size_t i = 0; i < board::kMatrixPins.size(); ++i) {
        const auto pin = board::kMatrixPins[i];
        gpio_put(pin, false);
        gpio_set_dir(pin, GPIO_OUT);
        busy_wait_us_32(kSettleUs);
        frame[i] = ~gpio_get_all() & board::kMatrixMask & ~(1u << pin);
        gpio_put(pin, true);  // recharge the line quickly, then let go
        busy_wait_us_32(1);
        gpio_set_dir(pin, GPIO_IN);
        busy_wait_us_32(kSettleUs);
    }
    return frame;
}

void print_frame(const char* label, const ContactFrame& frame) {
    std::printf("%s", label);
    bool any = false;
    for (std::size_t i = 0; i < frame.size(); ++i) {
        for (auto pin : board::kMatrixPins) {
            if ((frame[i] >> pin) & 1u) {
                std::printf(" %u>%u", board::kMatrixPins[i], pin);
                any = true;
            }
        }
    }
    std::printf("%s\n", any ? "" : " none");
}

// EP <n> t=<ms> dur=<ms> : driven>sensed@delay_us ...
void print_episode(std::size_t n, const Episode& e) {
    std::printf("EP %u t=%lu dur=%lu :", static_cast<unsigned>(n + 1),
                static_cast<unsigned long>(e.start_us / 1000),
                static_cast<unsigned long>(e.duration_us / 1000));
    for (std::size_t i = 0; i < e.count; ++i) {
        const auto& c = e.contacts[i];
        std::printf(" %u>%u@%lu", c.driven, c.sensed, static_cast<unsigned long>(c.delay_us));
    }
    std::printf("%s\n", e.overflow ? " OVERFLOW" : "");
}

void handle_command(int c) {
    switch (c) {
        case 'i':
            std::printf("PROBE v1 episodes=%u dropped=%lu scan_us=%lu button=%s\n",
                        static_cast<unsigned>(g_count), static_cast<unsigned long>(g_dropped),
                        static_cast<unsigned long>(g_scan_us),
                        gpio_get(board::kButtonPin) ? "up" : "down");
            print_frame("BASELINE", g_probe.baseline());
            print_frame("NOW", scan());
            break;
        case 'd':
            for (std::size_t i = 0; i < g_count; ++i) print_episode(i, g_log[i]);
            std::printf("END %u\n", static_cast<unsigned>(g_count));
            break;
        case 'c':
            g_count = 0;
            g_dropped = 0;
            std::printf("CLEARED\n");
            break;
        case 'z':
            g_probe.set_baseline(scan());
            print_frame("BASELINE", g_probe.baseline());
            break;
        case 'B':
            reset_usb_boot(0, 0);
            break;
        default:
            break;
    }
}

}  // namespace

int main() {
    init_pins();
    stdio_init_all();
    sleep_ms(50);
    g_probe.set_baseline(scan());

    while (true) {
        const std::uint32_t start = time_us_32();
        const ContactFrame frame = scan();
        g_scan_us = time_us_32() - start;

        if (g_probe.update(frame, start)) {
            if (g_count < kLogSize) {
                g_log[g_count] = g_probe.episode();
                print_episode(g_count, g_log[g_count]);
                ++g_count;
            } else {
                ++g_dropped;
            }
        }
        gpio_put(board::kLedPin, g_probe.active());
        handle_command(getchar_timeout_us(0));
    }
}
