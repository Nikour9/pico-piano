// Key wiring, measured on the real keybed (data/matrix-capture.txt).
//
// Nine rows of six keys, left to right. The keybed has two column groups: the
// first three rows use the low group, the rest use the high group. GP12 is the
// sixth column of both groups; that is the real wiring, not a typo.
// Each key conducts only from column to row, so rows must be driven and columns read.
#pragma once
#include <array>
#include <cstddef>
#include <cstdint>

#include "pp/board.hpp"

namespace pp::keymap {

struct Position {
    std::uint8_t row;  // GPIO driven low
    std::uint8_t col;  // GPIO that reads low when the key is down
};

inline constexpr std::array<std::uint8_t, 9> kRows{21, 20, 1, 2, 0, 4, 3, 5, 6};
inline constexpr std::array<std::uint8_t, 6> kLowCols{22, 16, 17, 15, 14, 12};
inline constexpr std::array<std::uint8_t, 6> kHighCols{7, 8, 9, 10, 11, 12};
inline constexpr std::size_t kLowGroupRows = 3;

// key: 0 = leftmost.
constexpr Position position(std::size_t key) {
    const std::size_t row = key / kLowCols.size();
    const std::size_t col = key % kLowCols.size();
    return {kRows[row], row < kLowGroupRows ? kLowCols[col] : kHighCols[col]};
}

constexpr std::uint8_t note(std::size_t key) {
    return static_cast<std::uint8_t>(board::kLowestNote + key);
}

}  // namespace pp::keymap
