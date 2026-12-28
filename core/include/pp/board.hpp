// Wiring of the MT-68 retrofit. The only place GPIO numbers are written down.
#pragma once
#include <array>
#include <cstddef>
#include <cstdint>

namespace pp::board {

// Every GPIO wired to the keybed, in ascending order. The probe treats them all
// alike; which are rows and which are columns is a result, not an assumption.
inline constexpr std::array<std::uint8_t, 20> kMatrixPins{
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 14, 15, 16, 17, 20, 21, 22};

inline constexpr std::uint8_t kButtonPin = 13;  // to GND, active low
inline constexpr std::uint8_t kLedPin = 25;
inline constexpr std::uint8_t kSdaPin = 18;  // distance sensor
inline constexpr std::uint8_t kSclPin = 19;
inline constexpr std::size_t kKeyCount = 49;
inline constexpr std::uint8_t kLowestNote = 36;

consteval std::uint32_t matrix_mask() {
    std::uint32_t mask = 0;
    for (auto pin : kMatrixPins) mask |= 1u << pin;
    return mask;
}
inline constexpr std::uint32_t kMatrixMask = matrix_mask();

static_assert((kMatrixMask & (1u << kButtonPin)) == 0, "button must not be driven by the matrix");

}  // namespace pp::board
