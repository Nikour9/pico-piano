// Turns raw matrix scans into "episodes": everything that touched between one
// all-open moment and the next. Pressing one key gives one episode, whatever the
// wiring behind it turns out to be. Portable: no SDK dependency.
#pragma once
#include <array>
#include <cstddef>
#include <cstdint>

#include "pp/board.hpp"

namespace pp {

// frame[i] = GPIO bitmask that read low while kMatrixPins[i] was driven low.
using ContactFrame = std::array<std::uint32_t, board::kMatrixPins.size()>;

struct Contact {
    std::uint8_t driven;
    std::uint8_t sensed;
    std::uint32_t delay_us;  // after the first contact of the episode
};

struct Episode {
    static constexpr std::size_t kMaxContacts = 12;
    std::array<Contact, kMaxContacts> contacts{};
    std::uint8_t count = 0;
    bool overflow = false;  // more contacts than we could store
    std::uint32_t start_us = 0;
    std::uint32_t duration_us = 0;
};

class ContactProbe {
public:
    // A contact counts once it is seen in this many consecutive scans.
    static constexpr std::uint8_t kConfirmScans = 3;
    // An episode ends after everything has been open for this long.
    static constexpr std::uint32_t kReleaseUs = 15'000;

    // Contacts present in `frame` are ignored from now on (e.g. a wiring short).
    void set_baseline(const ContactFrame& frame) {
        baseline_ = frame;
        reset();
    }
    const ContactFrame& baseline() const { return baseline_; }
    bool active() const { return active_; }

    // Feed one scan. Returns true when an episode has just finished; read it with
    // episode() before the next call.
    bool update(const ContactFrame& raw, std::uint32_t now_us) {
        if (finished_) reset();

        bool any_closed = false;
        for (std::size_t d = 0; d < raw.size(); ++d) {
            const std::uint32_t closed = raw[d] & ~baseline_[d];
            any_closed |= closed != 0;
            for (std::size_t s = 0; s < board::kMatrixPins.size(); ++s) {
                const bool on = (closed >> board::kMatrixPins[s]) & 1u;
                auto& run = run_[d][s];
                if (!on) {
                    if (run < kConfirmScans) run = 0;  // confirmed contacts stay latched
                    continue;
                }
                if (run >= kConfirmScans) continue;
                if (run == 0) first_seen_[d][s] = now_us;
                if (++run == kConfirmScans) {
                    add(board::kMatrixPins[d], board::kMatrixPins[s], first_seen_[d][s]);
                }
            }
        }

        if (!active_) return false;
        if (any_closed) {
            last_closed_us_ = now_us;
            return false;
        }
        if (now_us - last_closed_us_ < kReleaseUs) return false;
        episode_.duration_us = last_closed_us_ - episode_.start_us;
        finished_ = true;
        active_ = false;
        return true;
    }

    const Episode& episode() const { return episode_; }

private:
    void reset() {
        run_ = {};
        episode_ = {};
        active_ = false;
        finished_ = false;
    }

    void add(std::uint8_t driven, std::uint8_t sensed, std::uint32_t seen_us) {
        if (!active_) {
            active_ = true;
            episode_.start_us = seen_us;
            last_closed_us_ = seen_us;
        }
        // Confirmation order can differ from closing order by a scan or two.
        const auto delta = static_cast<std::int32_t>(seen_us - episode_.start_us);
        if (episode_.count == Episode::kMaxContacts) {
            episode_.overflow = true;
            return;
        }
        episode_.contacts[episode_.count++] = {driven, sensed,
                                               delta > 0 ? static_cast<std::uint32_t>(delta) : 0u};
    }

    static constexpr std::size_t N = board::kMatrixPins.size();
    ContactFrame baseline_{};
    std::array<std::array<std::uint8_t, N>, N> run_{};
    std::array<std::array<std::uint32_t, N>, N> first_seen_{};
    Episode episode_{};
    std::uint32_t last_closed_us_ = 0;
    bool active_ = false;
    bool finished_ = false;
};

}  // namespace pp
