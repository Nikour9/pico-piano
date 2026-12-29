#include "audio_out.hpp"

#include <algorithm>

#include "hardware/clocks.h"
#include "hardware/dma.h"
#include "hardware/pio.h"
#include "hardware/structs/systick.h"
#include "i2s.pio.h"
#include "pico/multicore.h"
#include "pico/stdlib.h"

namespace audio {

Stats stats;

namespace {

constexpr unsigned kBclkPin = 26;  // LRCLK is the next pin, GP27
constexpr unsigned kDataPin = 28;
constexpr unsigned kCyclesPerBit = 5;
constexpr unsigned kRingBits = 8;  // one block is 64 words = 256 bytes
static_assert(pp::kBlockFrames * sizeof(std::uint32_t) == 1u << kRingBits);

// Two blocks. Each DMA channel loops over its own block and then starts the other,
// so the hardware plays forever without any interrupt.
alignas(1u << kRingBits) std::uint32_t g_blocks[2][pp::kBlockFrames];

pp::SpscQueue<pp::SynthEvent, 128> g_events;
std::atomic<bool> g_lost_event{false};
std::atomic<std::uint32_t> g_bend{0};
std::uint32_t g_sent = 0;                   // events queued, counted by core 0
std::uint32_t g_taken = 0;                  // and taken out, by core 1
std::atomic<std::uint32_t> g_finished{0};   // g_taken after the block that used them
std::atomic<bool> g_reads_samples{false};
std::atomic<bool> g_freeze{false};
pp::Synth g_synth;
std::uint32_t g_stack[1024];

void start_i2s(const int (&dma)[2]) {
    const PIO pio = pio0;
    const unsigned sm = pio_claim_unused_sm(pio, true);
    const unsigned offset = pio_add_program(pio, &i2s_tx_program);

    pio_sm_config c = i2s_tx_program_get_default_config(offset);
    sm_config_set_out_pins(&c, kDataPin, 1);
    sm_config_set_sideset_pins(&c, kBclkPin);
    sm_config_set_out_shift(&c, false, true, 32);
    sm_config_set_fifo_join(&c, PIO_FIFO_JOIN_TX);
    const std::uint32_t pio_hz = pp::kSampleRate * 32 * kCyclesPerBit;
    hard_assert(clock_get_hz(clk_sys) % pio_hz == 0);  // whole divider: no clock jitter
    sm_config_set_clkdiv_int_frac(&c, static_cast<std::uint16_t>(clock_get_hz(clk_sys) / pio_hz), 0);

    const std::uint32_t pins = (1u << kDataPin) | (3u << kBclkPin);
    pio_sm_set_pins_with_mask(pio, sm, 0, pins);
    pio_sm_set_pindirs_with_mask(pio, sm, pins, pins);
    for (unsigned pin : {kBclkPin, kBclkPin + 1, kDataPin}) pio_gpio_init(pio, pin);
    pio_sm_init(pio, sm, offset + i2s_tx_offset_entry, &c);

    for (int i = 0; i < 2; ++i) {
        dma_channel_config d = dma_channel_get_default_config(dma[i]);
        channel_config_set_read_increment(&d, true);
        channel_config_set_write_increment(&d, false);
        channel_config_set_ring(&d, false, kRingBits);
        channel_config_set_dreq(&d, pio_get_dreq(pio, sm, true));
        channel_config_set_chain_to(&d, dma[1 - i]);
        channel_config_set_high_priority(&d, true);
        dma_channel_configure(dma[i], &d, &pio->txf[sm], g_blocks[i], pp::kBlockFrames, false);
    }
    dma_hw->intr = (1u << dma[0]) | (1u << dma[1]);  // flags left by earlier users of these channels
    dma_channel_start(dma[0]);
    pio_sm_set_enabled(pio, sm, true);
}

void raise(std::atomic<std::uint32_t>& peak, std::uint32_t value) {
    if (value > peak.load(std::memory_order_relaxed)) peak.store(value, std::memory_order_relaxed);
}

void render(std::uint32_t* block) {
    while (g_freeze.load(std::memory_order_relaxed)) tight_loop_contents();
    const std::uint32_t begin = systick_hw->cvr;
    if (stats.reset_peaks.load(std::memory_order_relaxed)) {
        stats.max_cycles = 0;
        stats.max_wait_us = 0;
        stats.peak = 0;
        stats.reset_peaks = false;
    }

    pp::SynthEvent event;
    while (g_events.pop(event)) {
        if (event.time_us != 0) raise(stats.max_wait_us, time_us_32() - event.time_us);
        g_synth.handle(event);
        ++g_taken;
    }
    if (g_lost_event.load(std::memory_order_acquire)) {
        g_lost_event.store(false, std::memory_order_release);
        g_synth.handle({});  // default event: all notes off
    }

    g_synth.set_bend(pp::Bend::unpack(g_bend.load(std::memory_order_relaxed)));

    std::array<std::int16_t, pp::kBlockFrames> samples;
    g_synth.render(samples);
    int peak = 0;
    for (std::size_t i = 0; i < samples.size(); ++i) {
        const auto s = static_cast<std::uint16_t>(samples[i]);
        block[i] = (static_cast<std::uint32_t>(s) << 16) | s;  // same signal left and right
        peak = std::max(peak, std::abs(static_cast<int>(samples[i])));
    }

    const std::uint32_t cycles = (begin - systick_hw->cvr) & 0x00FFFFFF;
    stats.last_cycles.store(cycles, std::memory_order_relaxed);
    raise(stats.max_cycles, cycles);
    raise(stats.peak, static_cast<std::uint32_t>(peak));
    stats.voices.store(g_synth.active_voices(), std::memory_order_relaxed);
    g_reads_samples.store(g_synth.reads_samples(), std::memory_order_relaxed);
    g_finished.store(g_taken, std::memory_order_release);  // last: vouches for the line above
    stats.blocks.store(stats.blocks.load(std::memory_order_relaxed) + 1, std::memory_order_relaxed);
}

void core1_main() {
    systick_hw->rvr = 0x00FFFFFF;
    systick_hw->cvr = 0;
    systick_hw->csr = 5;  // free-running at the CPU clock, no interrupt

    const int dma[2] = {dma_claim_unused_channel(true), dma_claim_unused_channel(true)};
    start_i2s(dma);
    const std::uint32_t both = (1u << dma[0]) | (1u << dma[1]);
    while (true) {
        std::uint32_t done;
        while ((done = dma_hw->intr & both) == 0) tight_loop_contents();
        dma_hw->intr = done;
        // Ask the hardware which block is playing rather than counting, so a late block
        // can never leave the two sides out of step.
        const int idle = dma_channel_is_busy(dma[0]) ? 1 : 0;
        render(g_blocks[idle]);
        // If the playing block has finished meanwhile, this one was needed before it was ready.
        if (dma_hw->intr & (1u << dma[1 - idle])) stats.missed.store(stats.missed.load() + 1);
    }
}

}  // namespace

void start(const pp::SampleBank& piano) {
    g_synth.set_piano(piano);
    multicore_launch_core1_with_stack(core1_main, g_stack, sizeof g_stack);
}

void send(pp::SynthEvent::Type type, std::uint8_t value, std::uint8_t source, std::uint32_t time_us) {
    if (g_events.push({time_us, type, value, source})) ++g_sent;
    else g_lost_event.store(true, std::memory_order_release);
}

bool flash_is_free() {
    return g_finished.load(std::memory_order_acquire) == g_sent && !g_reads_samples.load(std::memory_order_relaxed);
}

void freeze_for_test() { g_freeze.store(true, std::memory_order_relaxed); }

void set_bend(pp::Bend bend) { g_bend.store(bend.pack(), std::memory_order_relaxed); }

}  // namespace audio
