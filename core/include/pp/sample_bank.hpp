// A bank of recorded notes, read in place from flash. Built by tools/piano/bank.py.
#pragma once
#include <array>
#include <cstddef>
#include <cstdint>
#include <cstring>

namespace pp {

// One recording and the keys it serves. After loop_start the sound repeats for ever
// while the synth fades it by tail_decay, which continues the natural decay.
struct SampleZone {
    std::uint8_t low_note;
    std::uint8_t high_note;
    std::uint8_t root_note;
    std::uint8_t rate_divider;  // stored at 48 kHz divided by this
    std::uint32_t start;        // first frame, counted from the start of the audio data
    std::uint32_t loop_start;   // relative to start
    std::uint32_t loop_frames;
    std::int32_t tail_decay;    // Q15 per block, once inside the loop
    std::int32_t release;       // Q15 per block, damper on the string
};
static_assert(sizeof(SampleZone) == 24);

struct SampleBankHeader {
    static constexpr std::uint32_t kMagic = 0x31425050;  // "PPB1"
    std::uint32_t magic;
    std::uint32_t total_bytes;  // header, zones and audio
    std::uint32_t crc32;        // of everything after this header
    std::uint32_t zone_count;
};
static_assert(sizeof(SampleBankHeader) == 16);

// Frames stored past each loop end, so a block never has to stop at the seam.
inline constexpr std::uint32_t kLoopOverrun = 160;

class SampleBank {
public:
    SampleBank() = default;
    // `data` must stay valid and be 4-byte aligned. Returns an empty bank if it is not one.
    static SampleBank open(const void* data, std::size_t max_bytes) {
        SampleBank bank;
        if (data == nullptr || max_bytes < sizeof(SampleBankHeader)) return bank;
        const auto* header = static_cast<const SampleBankHeader*>(data);
        if (header->magic != SampleBankHeader::kMagic || header->total_bytes > max_bytes) return bank;
        if (header->zone_count == 0 || header->zone_count > 128) return bank;
        bank.zones_ = reinterpret_cast<const SampleZone*>(header + 1);
        bank.count_ = header->zone_count;
        bank.audio_ = reinterpret_cast<const std::int16_t*>(bank.zones_ + bank.count_);
        return bank;
    }
    explicit operator bool() const { return count_ != 0; }

    // Nearest zone, so notes from the computer outside the keyboard still sound.
    const SampleZone* zone_for(std::uint8_t note) const {
        for (std::uint32_t i = 0; i < count_; ++i)
            if (note <= zones_[i].high_note) return &zones_[i];
        return count_ ? &zones_[count_ - 1] : nullptr;
    }
    const std::int16_t* audio(const SampleZone& zone) const { return audio_ + zone.start; }

private:
    const SampleZone* zones_ = nullptr;
    const std::int16_t* audio_ = nullptr;
    std::uint32_t count_ = 0;
};

}  // namespace pp
