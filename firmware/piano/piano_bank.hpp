// The piano's sample bank, in its own area of flash (written by tools/piano/bank.py).
#pragma once
#include "pp/sample_bank.hpp"

namespace piano_bank {

// Checks the whole bank against its CRC. Empty if missing or damaged. Uses a DMA channel
// and the sniffer, so call it before audio starts.
pp::SampleBank open_checked();

// Size the flash chip itself reports, whatever the board is supposed to have. Only valid
// after open_checked().
std::uint32_t flash_bytes();

}  // namespace piano_bank
