#include "piano_bank.hpp"

#include "hardware/dma.h"
#include "hardware/flash.h"
#include "hardware/regs/addressmap.h"

namespace piano_bank {
namespace {

// Must match tools/piano/bank.py. The last 64 KB of the 4 MB chip are for settings.
constexpr std::uint32_t kBankOffset = 0x40000;
constexpr std::uint32_t kBankEnd = 0x3F0000;

std::uint32_t g_flash_bytes = 0;

// Flash access pauses here, which is safe: all code runs from RAM and audio has not started.
std::uint32_t read_flash_size() {
    const std::uint8_t ask[4] = {0x9F, 0, 0, 0};  // JEDEC ID; the last byte is log2 of the size
    std::uint8_t reply[4] = {};
    flash_do_cmd(ask, reply, sizeof ask);
    return reply[3] >= 16 && reply[3] <= 24 ? 1u << reply[3] : 0;
}

std::uint32_t crc32(const void* data, std::uint32_t bytes) {
    const int channel = dma_claim_unused_channel(true);
    dma_channel_config c = dma_channel_get_default_config(channel);
    channel_config_set_transfer_data_size(&c, DMA_SIZE_32);
    channel_config_set_read_increment(&c, true);
    channel_config_set_write_increment(&c, false);
    channel_config_set_sniff_enable(&c, true);
    dma_sniffer_enable(channel, DMA_SNIFF_CTRL_CALC_VALUE_CRC32R, true);
    dma_sniffer_set_output_reverse_enabled(true);
    dma_sniffer_set_output_invert_enabled(true);
    dma_sniffer_set_data_accumulator(0xFFFFFFFF);
    std::uint32_t sink;
    dma_channel_configure(channel, &c, &sink, data, bytes / 4, true);
    dma_channel_wait_for_finish_blocking(channel);
    const std::uint32_t result = dma_sniffer_get_data_accumulator();
    dma_sniffer_disable();
    dma_hw->intr = 1u << channel;  // leave no "finished" flag behind for the next user
    dma_channel_unclaim(channel);
    return result;
}

}  // namespace

std::uint32_t flash_bytes() { return g_flash_bytes; }

pp::SampleBank open_checked() {
    g_flash_bytes = read_flash_size();
    if (g_flash_bytes < kBankEnd) return {};
    const auto* const flash = reinterpret_cast<const std::uint8_t*>(XIP_BASE + kBankOffset);
    const auto* const header = reinterpret_cast<const pp::SampleBankHeader*>(flash);
    const pp::SampleBank bank = pp::SampleBank::open(flash, kBankEnd - kBankOffset);
    if (!bank || header->total_bytes % 4 != 0) return {};
    return crc32(header + 1, header->total_bytes - sizeof *header) == header->crc32 ? bank : pp::SampleBank{};
}

}  // namespace piano_bank
