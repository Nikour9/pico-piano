// The sound engine: 16 voices, fixed point, rendered in blocks of 64 samples.
// Runs on one core only. Portable: no SDK dependency.
#pragma once
#include <array>
#include <cstddef>
#include <cstdint>

#include "pp/sample_bank.hpp"
#include "pp/space.hpp"
#include "pp/theremin.hpp"

namespace pp {

inline constexpr std::uint32_t kSampleRate = 48'000;
inline constexpr std::size_t kBlockFrames = 64;
inline constexpr std::size_t kVoiceCount = 16;
inline constexpr std::uint8_t kDefaultVolume = 50;

// Who is holding a note. A note sounds until every holder has let go.
enum Source : std::uint8_t { kFromKeys = 1, kFromUsb = 2, kFromTest = 4 };

// Saved in flash by number, so add new ones at the end.
enum class Sound : std::uint8_t { Organ, Piano, Theremin, Prisoner, Count };

struct SynthEvent {
    enum class Type : std::uint8_t { NoteOn, NoteOff, AllOff, Chime, Volume, SelectSound, Pedal };
    std::uint32_t time_us = 0;
    Type type = Type::AllOff;
    std::uint8_t value = 0;  // note, volume 0..100, Sound, or pedal 0/1
    std::uint8_t source = 0;
};

// How one sound is made: a single-cycle table or a sample bank, and an envelope.
// Envelope levels are Q24; coefficients are Q15 multipliers applied once per block.
struct Patch {
    const std::int16_t* table = nullptr;  // null for a sampled sound
    std::uint8_t cycles_log2 = 0;  // the table holds 2^n periods of the note
    bool chorus = false;
    bool pedal = false;  // the sustain pedal holds this sound
    bool hand = false;   // the hand bends this sound
    bool lead = false;   // glides from note to note, and a new note ends what still rings
    std::int32_t gain = 0;  // Q15
    std::int32_t attack_step = 0;
    std::int32_t decay = 0;
    std::int32_t sustain = 0;
    std::int32_t release = 0;
    std::int32_t damp = 0;  // the quick release of a lead note that another has replaced
};

class Synth {
public:
    Synth();
    void set_piano(const SampleBank& bank) { piano_bank_ = bank; }
    void handle(const SynthEvent& event);
    // Bends the theremin notes held on the keys. Call before each block with the newest.
    void set_bend(Bend bend) { bend_target_ = bend; }
    void render(std::array<std::int16_t, kBlockFrames>& out);

    std::size_t active_voices() const;
    bool reads_samples() const;  // a voice is playing a recording, straight from flash
    const Space& space() const { return space_; }

    // Loudest sample the limiter lets through: 3 dB below full scale, to spare the
    // original 1-2 W speaker.
    static constexpr std::int32_t kCeiling = 23'000;

private:
    static constexpr std::size_t kTableBits = 11;
    static constexpr std::size_t kTableSize = 1u << kTableBits;
    using Table = std::array<std::int16_t, kTableSize + 1>;  // +1 for interpolation
    using Bus = std::array<std::int32_t, kBlockFrames>;

    enum class Stage : std::uint8_t { Idle, Attack, Decay, Release };
    struct Voice {
        const Patch* patch = nullptr;
        std::uint32_t phase = 0;
        std::uint32_t step = 0;               // table: cycles in Q32. sample: frames in Q16
        const SampleZone* zone = nullptr;     // set for a sampled voice
        std::uint32_t position = 0;           // whole frames into the recording
        std::int32_t last = 0;                // latest output, to hide an abrupt end
        std::int32_t level = 0;  // Q24
        std::int32_t bend = 0;   // semitones, Q16
        std::int32_t glide_1 = 0;  // what is left of the slide from the last note, Q16
        std::int32_t glide_2 = 0;
        std::int32_t vibrato = 0;  // share of the lead vibrato, 0 to kFullVibrato
        std::array<std::int32_t, 3> tone{};  // present level of each group of partials
        std::uint32_t started = 0;           // block number
        bool damped = false;
        std::uint32_t age = 0;
        Stage stage = Stage::Idle;
        std::uint8_t note = 0;
        std::uint8_t holders = 0;
    };

    void build_tables();
    void note_on(std::uint8_t note, std::uint8_t source, const Patch& patch);
    void note_off(std::uint8_t note, std::uint8_t source);
    Voice& pick_voice();
    void start_voice(Voice& voice, std::uint8_t note, std::uint8_t source, const Patch& patch);
    void release_unheld();
    void release_voice(Voice& voice);
    const Voice* glide_source(const Patch& patch) const;
    static std::int32_t next_level(Voice& voice);
    static void render_table(Voice& voice, Bus& bus, std::int32_t amp, std::int32_t slope, std::uint32_t next_step);
    void render_partials(Voice& voice, Bus& bus, std::int32_t level, std::int32_t pitch, std::uint32_t next_step);
    void render_sample(Voice& voice, Bus& bus, std::int32_t amp, std::int32_t slope) const;
    void render_voice(Voice& voice, Bus& bus);
    void advance_bend();
    bool follows_hand(const Voice& voice) const;
    std::uint32_t step_for(std::int32_t pitch) const;
    void apply_chorus(Bus& bus);
    void master(const Bus& in, std::array<std::int16_t, kBlockFrames>& out);

    std::array<std::uint32_t, 128> note_step_{};
    Table sine_{};
    Table organ_table_{};
    Table theremin_table_{};
    Table overtone_table_{};
    Patch organ_{};
    Patch chime_{};
    Patch piano_{};
    Patch theremin_{};
    Patch prisoner_{};
    Space space_;
    std::uint32_t block_ = 0;
    SampleBank piano_bank_{};
    const Patch* sound_ = &organ_;
    bool pedal_ = false;
    std::int32_t declick_ = 0;  // Q8, fades out whatever a cut-off voice was doing
    std::array<Voice, kVoiceCount> voices_{};
    std::uint32_t next_age_ = 0;

    Bend bend_target_{};
    std::int32_t bend_1_ = 0;  // semitones, Q16, smoothed twice
    std::int32_t bend_2_ = 0;
    std::int32_t vibrato_ = 0;  // Q8
    std::int32_t sway_ = 0;     // semitones, Q16
    std::uint32_t vibrato_phase_ = 0;
    std::int32_t lead_sway_ = 0;  // semitones, Q16
    std::uint32_t lead_sway_phase_ = 0;

    static constexpr std::size_t kDelaySize = 256;
    std::array<std::int32_t, kDelaySize> delay_{};
    std::uint32_t delay_pos_ = 0;
    std::uint32_t lfo_phase_ = 0;
    std::int32_t delay_time_ = 0;  // Q16 samples

    std::int32_t volume_target_ = 0;  // Q24
    std::int32_t volume_ = 0;         // Q24
    std::int32_t high_pass_1_ = 0;
    std::int32_t high_pass_2_ = 0;
    std::int32_t limiter_gain_ = 1 << 12;  // Q12
    std::uint8_t limiter_hold_ = 0;
};

}  // namespace pp
