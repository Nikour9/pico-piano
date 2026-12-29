// What the instrument remembers without power: a log of small records in its own area of
// flash. Every save adds a record; nothing is ever overwritten, so a power cut at any moment
// leaves either the old settings or the new ones.
#pragma once
#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <optional>

#include "pp/synth.hpp"

namespace pp {

struct Settings {
    std::uint8_t volume = kDefaultVolume;
    Sound sound = Sound::Piano;
    bool operator==(const Settings&) const = default;
};

// Flash needs:
//   const std::uint8_t* data()                      the whole area, readable
//   void program(offset, const Record bytes, size)  may only turn ones into zeros
//   void erase(offset)                              one sector, back to all ones
template <class Flash>
class SettingsStore {
public:
    static constexpr std::uint32_t kAreaBytes = 64 * 1024;
    static constexpr std::uint32_t kSectorBytes = 4096;
    static constexpr std::uint32_t kRecordBytes = 16;

    explicit SettingsStore(Flash& flash) : flash_(flash) {}

    // Finds the newest settings and clears old sectors. Erasing is slow (about 50 ms a sector),
    // so this is for start-up; save() never erases. Sectors take turns, so wear is even.
    std::optional<Settings> open() {
        std::optional<Settings> found;
        std::uint32_t newest = 0;
        for (std::uint32_t slot = 0; slot < kSlots; ++slot) {
            Record r;
            std::memcpy(&r, at(slot), sizeof r);
            if (!valid(r) || (found && r.sequence <= sequence_)) continue;
            found = Settings{r.volume, static_cast<Sound>(r.sound)};
            sequence_ = r.sequence;
            newest = slot;
        }
        const std::uint32_t keep = found ? newest / kSlotsPerSector : kSectors;
        for (std::uint32_t s = 0; s < kSectors; ++s)
            if (s != keep && !blank(s * kSlotsPerSector, kSlotsPerSector)) flash_.erase(s * kSectorBytes);

        next_ = 0;
        left_ = kSlots;
        if (found) {
            // After the last used slot of the sector, which may be a record cut short.
            std::uint32_t end = (keep + 1) * kSlotsPerSector;
            left_ = kSlots - kSlotsPerSector;
            while (blank(end - 1, 1)) --end, ++left_;
            next_ = end % kSlots;
        }
        return found;
    }

    // Takes about a millisecond. False if the flash refused, or if thousands of saves since
    // power-on have used up the cleared space.
    bool save(const Settings& settings) {
        Record r{kMagic, sequence_ + 1, settings.volume, static_cast<std::uint8_t>(settings.sound), 0, 0};
        r.crc = crc32(r);
        for (int attempt = 0; attempt < 3 && left_ != 0; ++attempt) {
            const std::uint32_t slot = next_;
            next_ = (next_ + 1) % kSlots;
            --left_;
            std::array<std::uint8_t, kRecordBytes> bytes;
            std::memcpy(bytes.data(), &r, sizeof r);
            flash_.program(slot * kRecordBytes, bytes.data(), kRecordBytes);
            if (std::memcmp(at(slot), &r, sizeof r) != 0) continue;  // a worn-out spot: use the next
            sequence_ = r.sequence;
            return true;
        }
        return false;
    }

    std::uint32_t saves() const { return sequence_; }  // since the area was new
    std::uint32_t room() const { return left_; }       // saves left before the next start-up

private:
    struct Record {
        std::uint32_t magic, sequence;
        std::uint8_t volume, sound;
        std::uint16_t spare;
        std::uint32_t crc;
    };
    static_assert(sizeof(Record) == kRecordBytes);
    static constexpr std::uint32_t kMagic = 0x31535050;  // "PPS1"
    static constexpr std::uint32_t kSlots = kAreaBytes / kRecordBytes;
    static constexpr std::uint32_t kSlotsPerSector = kSectorBytes / kRecordBytes;
    static constexpr std::uint32_t kSectors = kAreaBytes / kSectorBytes;

    static std::uint32_t crc32(const Record& r) {
        std::array<std::uint8_t, kRecordBytes> bytes;
        std::memcpy(bytes.data(), &r, sizeof r);
        std::uint32_t crc = ~0u;
        for (std::size_t i = 0; i < offsetof(Record, crc); ++i) {
            crc ^= bytes[i];
            for (int bit = 0; bit < 8; ++bit) crc = (crc >> 1) ^ ((crc & 1) != 0 ? 0xEDB88320u : 0u);
        }
        return ~crc;
    }
    static bool valid(const Record& r) {
        return r.magic == kMagic && r.crc == crc32(r) && r.volume <= 100 &&
               r.sound < static_cast<std::uint8_t>(Sound::Count);
    }
    const std::uint8_t* at(std::uint32_t slot) const { return flash_.data() + slot * kRecordBytes; }
    bool blank(std::uint32_t slot, std::uint32_t count) const {
        return std::all_of(at(slot), at(slot) + count * kRecordBytes, [](std::uint8_t b) { return b == 0xFF; });
    }

    Flash& flash_;
    std::uint32_t sequence_ = 0;
    std::uint32_t next_ = 0;
    std::uint32_t left_ = 0;
};

// Decides when to save: once the player has stopped changing things, and only if something
// is different from what is stored.
class SaveTimer {
public:
    static constexpr std::uint32_t kSettleUs = 1'000'000;

    explicit SaveTimer(const Settings& stored = {}) : stored_(stored), wanted_(stored) {}

    void want(const Settings& settings, std::uint32_t now_us) {
        wanted_ = settings;
        waiting_ = wanted_ != stored_;
        changed_us_ = now_us;
    }
    bool due(std::uint32_t now_us) {
        settled_ = waiting_ && (settled_ || now_us - changed_us_ >= kSettleUs);
        return settled_;
    }
    // After a failed save the same value is not tried again until the next change.
    void done(bool ok) {
        if (ok) stored_ = wanted_;
        waiting_ = settled_ = false;
    }
    const Settings& wanted() const { return wanted_; }
    const Settings& stored() const { return stored_; }
    bool waiting() const { return waiting_; }

private:
    Settings stored_, wanted_;
    std::uint32_t changed_us_ = 0;
    bool waiting_ = false;
    bool settled_ = false;  // stays set, so a long wait for silence cannot wrap the clock
};

}  // namespace pp
