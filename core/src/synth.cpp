#include "pp/synth.hpp"

#include <algorithm>
#include <cmath>

namespace pp {
namespace {

constexpr std::int32_t kOne = 1 << 24;              // envelope and volume full scale
constexpr std::int32_t kSilent = kOne >> 13;        // -78 dB: a fading voice may end
constexpr std::int32_t kTablePeak = 16'000;
constexpr std::int32_t kFullVibrato = 96;           // blocks it takes to fade in or out: 0.13 s
constexpr std::uint32_t kChordBlocks = 60;          // 80 ms: keys pressed within this are one chord
constexpr float kBlocksPerSecond = static_cast<float>(kSampleRate) / kBlockFrames;

std::int32_t attack_step(float seconds) {
    return static_cast<std::int32_t>(static_cast<float>(kOne) / (seconds * kBlocksPerSecond));
}

// Per-block multiplier that falls by 60 dB in the given time.
std::int32_t fall_coefficient(float seconds) {
    return static_cast<std::int32_t>(32768.0f * std::pow(10.0f, -3.0f / (seconds * kBlocksPerSecond)));
}

std::int32_t mul_q15(std::int32_t a, std::int32_t q15) {
    return static_cast<std::int32_t>((static_cast<std::int64_t>(a) * q15) >> 15);
}

// Square-law volume, 0..100 to Q24. Full volume is a gain of 2, which puts one organ
// note about 8 dB below the limiter and lets it hold back big chords.
std::int32_t volume_gain(std::uint8_t percent) {
    const std::int32_t v = std::min<std::int32_t>(percent, 100);
    return v * v * (2 * kOne / 10'000);
}

}  // namespace

Synth::Synth() {
    build_tables();
    volume_target_ = volume_ = volume_gain(kDefaultVolume);
}

void Synth::build_tables() {
    constexpr float kTau = 6.28318530718f;
    for (std::size_t i = 0; i <= kTableSize; ++i) {
        const float angle = kTau * static_cast<float>(i % kTableSize) / kTableSize;
        sine_[i] = static_cast<std::int16_t>(std::lround(std::sin(angle) * kTablePeak));
    }
    for (std::size_t note = 0; note < note_step_.size(); ++note) {
        const float hz = 440.0f * std::exp2((static_cast<float>(note) - 69.0f) / 12.0f);
        note_step_[note] = static_cast<std::uint32_t>(hz * (4294967296.0f / kSampleRate));
    }

    // Drawbars, as harmonics of the 16' pipe one octave below the note. The highest
    // partial of the top key is 8.4 kHz, so one table serves the whole keyboard
    // without aliasing.
    struct Drawbar {
        std::uint8_t harmonic;
        std::int32_t level;
    };
    static constexpr Drawbar kRegistration[] = {{1, 5}, {3, 3}, {2, 8}, {4, 6}, {6, 3}, {8, 3}, {16, 1}};
    // Mostly the fundamental with a few falling harmonics, enough for a small speaker to
    // carry the low notes. The top one stays below 17 kHz at the highest pitch.
    static constexpr Drawbar kThereminTone[] = {{1, 100}, {2, 42}, {3, 20}, {4, 9}, {5, 5}, {6, 2}, {8, 1}};
    // Partials 3 to 6 keep these proportions on every note of the recording.
    static constexpr Drawbar kPrisonerOvertones[] = {{3, 1000}, {4, 225}, {5, 55}, {6, 16}};
    const auto fill = [this](Table& table, const auto& tone) {
        // Computed twice rather than stored: a table of sums would not fit the start-up stack.
        const auto sum = [&](std::size_t i) {
            std::int32_t total = 0;
            for (const auto& bar : tone) total += bar.level * sine_[(i * bar.harmonic) % kTableSize];
            return total;
        };
        std::int32_t peak = 1;
        for (std::size_t i = 0; i < kTableSize; ++i) peak = std::max(peak, std::abs(sum(i)));
        for (std::size_t i = 0; i <= kTableSize; ++i)
            table[i] = static_cast<std::int16_t>(static_cast<std::int64_t>(sum(i)) * kTablePeak / peak);
    };
    fill(organ_table_, kRegistration);
    fill(theremin_table_, kThereminTone);
    fill(overtone_table_, kPrisonerOvertones);

    organ_ = {.table = organ_table_.data(), .cycles_log2 = 1, .chorus = true, .gain = 9'000,
              .attack_step = attack_step(0.004f), .decay = 32'768, .sustain = kOne,
              .release = fall_coefficient(0.12f)};
    theremin_ = {.table = theremin_table_.data(), .cycles_log2 = 0, .chorus = false, .hand = true, .gain = 9'000,
                 .attack_step = attack_step(0.04f), .decay = 32'768, .sustain = kOne,
                 .release = fall_coefficient(0.45f)};
    // Measured from the game's recording: full in 10 ms and 2.5 dB over its steady level for
    // a moment, then level for as long as it is held. The recording fades by 14 dB a second;
    // this fades twice as fast, which suits the instrument better.
    prisoner_ = {.table = sine_.data(), .cycles_log2 = 0, .chorus = false, .hand = true, .lead = true,
                 .gain = 9'200, .attack_step = attack_step(0.010f), .decay = fall_coefficient(0.17f),
                 .sustain = kOne / 4 * 3, .release = fall_coefficient(2.0f), .damp = fall_coefficient(0.18f)};
    chime_ = {.table = sine_.data(), .cycles_log2 = 0, .chorus = false, .gain = 12'000,
              .attack_step = attack_step(0.004f), .decay = fall_coefficient(0.5f), .sustain = 0,
              .release = fall_coefficient(0.5f)};
    // The recording carries its own attack and decay; the envelope only adds the damper.
    piano_ = {.table = nullptr, .cycles_log2 = 0, .chorus = false, .pedal = true, .gain = 10'000,
              .attack_step = kOne, .decay = 32'768, .sustain = kOne, .release = 0};
}

void Synth::handle(const SynthEvent& event) {
    using Type = SynthEvent::Type;
    switch (event.type) {
        case Type::NoteOn:
            note_on(event.value & 0x7F, event.source, *sound_);
            break;
        case Type::NoteOff:
            note_off(event.value & 0x7F, event.source);
            break;
        case Type::AllOff:
            for (auto& v : voices_) {
                v.holders = 0;
                if (v.stage == Stage::Idle) continue;
                v.stage = Stage::Release;
                v.damped = true;
            }
            break;
        case Type::Chime:
            note_on(event.value & 0x7F, 0, chime_);
            break;
        case Type::Volume:
            volume_target_ = volume_gain(event.value);
            break;
        case Type::SelectSound:
            // Notes already sounding keep the sound they started with.
            if (event.value == static_cast<std::uint8_t>(Sound::Organ)) sound_ = &organ_;
            if (event.value == static_cast<std::uint8_t>(Sound::Theremin)) sound_ = &theremin_;
            if (event.value == static_cast<std::uint8_t>(Sound::Prisoner)) sound_ = &prisoner_;
            if (event.value == static_cast<std::uint8_t>(Sound::Piano) && piano_bank_) sound_ = &piano_;
            break;
        case Type::Pedal:
            pedal_ = event.value != 0;
            if (!pedal_) release_unheld();
            break;
    }
}

void Synth::release_unheld() {
    for (auto& v : voices_)
        if (v.stage != Stage::Idle && v.patch->pedal && v.holders == 0) v.stage = Stage::Release;
}

// Letting go of a lead note that a later one has replaced ends it quickly. The last note, or
// the last chord, is left to fade.
void Synth::release_voice(Voice& v) {
    v.stage = Stage::Release;
    if (!v.patch->lead) return;
    v.damped = std::any_of(voices_.begin(), voices_.end(), [&](const Voice& other) {
        return other.stage != Stage::Idle && other.patch == v.patch && other.holders != 0 &&
               static_cast<std::int32_t>(other.started - v.started) > static_cast<std::int32_t>(kChordBlocks);
    });
}

// The note a new one should slide from: the newest still held, unless both belong to the
// same chord.
const Synth::Voice* Synth::glide_source(const Patch& patch) const {
    const Voice* newest = nullptr;
    for (const auto& v : voices_) {
        if (v.stage == Stage::Idle || v.patch != &patch || v.holders == 0) continue;
        if (newest == nullptr || next_age_ - v.age < next_age_ - newest->age) newest = &v;
    }
    return newest != nullptr && block_ - newest->started > kChordBlocks ? newest : nullptr;
}

void Synth::note_on(std::uint8_t note, std::uint8_t source, const Patch& patch) {
    if (patch.lead)
        for (auto& v : voices_)
            if (v.patch == &patch && v.stage == Stage::Release) v.damped = true;
    for (auto& v : voices_) {
        if (v.stage == Stage::Idle || v.note != note || v.patch != &patch) continue;
        if (patch.table == nullptr) {
            // A struck string: the old sound is damped while a new strike begins.
            source |= v.holders;
            v.holders = 0;
            v.stage = Stage::Release;
            continue;
        }
        // An organ pipe: the note simply continues, so it cannot click or double up.
        v.holders |= source;
        v.stage = Stage::Attack;
        v.damped = false;
        v.started = block_;
        v.age = next_age_++;
        return;
    }
    start_voice(pick_voice(), note, source, patch);
}

void Synth::start_voice(Voice& v, std::uint8_t note, std::uint8_t source, const Patch& patch) {
    // A stolen organ voice carries its phase and level into the new note, which keeps the
    // waveform continuous. Any other stolen voice is cut and its last value faded out.
    std::int32_t glide = 0;
    std::int32_t vibrato = bend_target_.steady && source != kFromUsb ? 0 : kFullVibrato;
    std::uint32_t phase = 0;
    const Voice* const from = patch.lead ? glide_source(patch) : nullptr;
    if (from != nullptr) {
        glide = ((from->note - note) << 16) + from->glide_2;
        phase = from->phase;
        vibrato = from->vibrato;
    }
    const bool continues = v.stage != Stage::Idle && v.patch == &patch && patch.table != nullptr;
    if (!continues) {
        if (v.stage != Stage::Idle) declick_ += v.last * 256;
        v = {};
    }
    if (patch.table != nullptr) {
        v.step = note_step_[note] >> patch.cycles_log2;
    } else {
        const SampleZone* const zone = piano_bank_.zone_for(note);
        if (zone == nullptr) return;
        // Ratio of two note frequencies in Q16.
        const std::uint32_t divider = std::max<std::uint32_t>(zone->rate_divider, 1);
        const auto step = (static_cast<std::uint64_t>(note_step_[note]) << 16) / note_step_[zone->root_note & 0x7F] / divider;
        // Faster than this, a block could run past the frames stored after the loop.
        constexpr std::uint32_t kMaxStep = 2 << 16;
        static_assert(kLoopOverrun > 2 * kBlockFrames + 1);
        if (step > kMaxStep) return;
        v.zone = zone;
        v.step = static_cast<std::uint32_t>(step);
    }
    v.patch = &patch;
    v.age = next_age_++;
    v.started = block_;
    v.damped = false;
    v.stage = Stage::Attack;
    v.glide_1 = v.glide_2 = glide;
    v.vibrato = vibrato;
    if (from != nullptr && !continues) {
        // Grows out of the old note: in step with it, and without a new attack.
        v.phase = phase;
        v.stage = Stage::Decay;
    }
    v.note = note;
    v.holders = source;
}

void Synth::note_off(std::uint8_t note, std::uint8_t source) {
    for (auto& v : voices_) {
        if (v.stage == Stage::Idle || v.note != note || (v.holders & source) == 0) continue;
        v.holders = static_cast<std::uint8_t>(v.holders & ~source);
        if (v.holders == 0 && !(pedal_ && v.patch->pedal)) release_voice(v);
    }
}

// Free voice, else the quietest released one, else the oldest that only the pedal holds,
// else the oldest under a finger.
Synth::Voice& Synth::pick_voice() {
    Voice* quietest = nullptr;
    Voice* pedalled = nullptr;
    Voice* oldest = &voices_[0];
    const auto older = [this](const Voice& a, const Voice& b) { return next_age_ - a.age > next_age_ - b.age; };
    for (auto& v : voices_) {
        if (v.stage == Stage::Idle) return v;
        if (v.stage == Stage::Release && (!quietest || v.level < quietest->level)) quietest = &v;
        else if (v.holders == 0 && v.stage != Stage::Release && (!pedalled || older(v, *pedalled))) pedalled = &v;
        if (older(v, *oldest)) oldest = &v;
    }
    return quietest ? *quietest : pedalled ? *pedalled : *oldest;
}

std::int32_t Synth::next_level(Voice& v) {
    const Patch& p = *v.patch;
    switch (v.stage) {
        case Stage::Attack:
            if (v.level + p.attack_step < kOne) return v.level + p.attack_step;
            v.stage = Stage::Decay;
            return kOne;
        case Stage::Decay: {
            if (v.zone != nullptr) {
                const auto level = v.position < v.zone->loop_start ? v.level : mul_q15(v.level, v.zone->tail_decay);
                if (level >= kSilent) return level;
                break;
            }
            const auto level = p.sustain + mul_q15(v.level - p.sustain, p.decay);
            if (level >= kSilent) return level;
            break;
        }
        case Stage::Release: {
            const auto level = mul_q15(v.level, v.zone != nullptr ? v.zone->release : p.lead && v.damped ? p.damp : p.release);
            if (level >= kSilent) return level;
            break;
        }
        case Stage::Idle:
            break;
    }
    v.stage = Stage::Idle;  // fades to zero over this block, then the voice is free
    return 0;
}

void Synth::render_voice(Voice& v, Bus& bus) {
    std::uint32_t next_step = v.step;
    std::int32_t pitch = v.note << 16;
    if (v.patch->lead) {
        // Two stages of 31 ms: an S-shaped slide of about 0.12 s, as in the recording.
        v.glide_1 -= v.glide_1 / 23;
        v.glide_2 += (v.glide_1 - v.glide_2) / 23;
    }
    if (v.patch->hand) {
        if (follows_hand(v)) {
            v.bend = bend_2_;
            v.vibrato = std::clamp(v.vibrato + (bend_target_.steady ? -1 : 1), std::int32_t{0}, kFullVibrato);
        }
        pitch += v.bend + v.glide_2 + (v.patch->lead ? lead_sway_ * v.vibrato / kFullVibrato : v.holders == kFromUsb ? 0 : sway_);
        next_step = step_for(pitch);
        if (v.level == 0) v.step = next_step;
    }
    // A recording starts at full level: its own attack must not be softened.
    if (v.zone != nullptr && v.stage == Stage::Attack) {
        v.level = kOne;
        v.stage = Stage::Decay;
    }
    const std::int32_t from = mul_q15(v.level, v.patch->gain);
    v.level = next_level(v);
    if (v.patch->lead) {
        render_partials(v, bus, v.level, pitch, next_step);
        return;
    }
    const std::int32_t to = mul_q15(v.level, v.patch->gain);
    const std::int32_t slope = (to - from) / static_cast<std::int32_t>(kBlockFrames);
    if (v.zone != nullptr) render_sample(v, bus, from, slope);
    else render_table(v, bus, from, slope, next_step);
}

void Synth::render_table(Voice& v, Bus& bus, std::int32_t amp, std::int32_t slope,
                         std::uint32_t next_step) {
    const std::int16_t* const table = v.patch->table;
    std::uint32_t step = v.step;
    const auto step_slope =
        static_cast<std::uint32_t>(static_cast<std::int32_t>(next_step - step) / static_cast<std::int32_t>(kBlockFrames));
    std::uint32_t phase = v.phase;
    std::int32_t value = 0;
    for (auto& out : bus) {
        const std::int16_t* const p = table + (phase >> (32 - kTableBits));
        const auto frac = static_cast<std::int32_t>((phase >> (32 - kTableBits - 15)) & 0x7FFF);
        const std::int32_t sample = p[0] + (((p[1] - p[0]) * frac) >> 15);
        value = (sample * (amp >> 9)) >> 15;
        out += value;
        phase += step;
        step += step_slope;
        amp += slope;
    }
    v.step = next_step;
    v.phase = phase;
    v.last = value;
}

void Synth::render_sample(Voice& v, Bus& bus, std::int32_t amp, std::int32_t slope) const {
    const SampleZone& zone = *v.zone;
    const std::int16_t* const base = piano_bank_.audio(zone) + v.position;
    const std::uint32_t step = v.step;
    std::uint32_t offset = v.phase;  // Q16 frames from base
    std::int32_t value = 0;
    for (auto& out : bus) {
        const std::int16_t* const p = base + (offset >> 16);
        const auto frac = static_cast<std::int32_t>((offset & 0xFFFF) >> 2);
        const std::int32_t sample = p[0] + (((p[1] - p[0]) * frac) >> 14);
        value = (sample * (amp >> 9)) >> 15;
        out += value;
        offset += step;
        amp += slope;
    }
    v.position += offset >> 16;
    v.phase = offset & 0xFFFF;
    const std::uint32_t loop_end = zone.loop_start + zone.loop_frames;
    if (v.position >= loop_end) v.position -= zone.loop_frames;
    v.last = value;
}

// Phase step for a pitch in Q16 semitones. Straight lines between semitones are within
// 0.8 cent of the true curve.
std::uint32_t Synth::step_for(std::int32_t pitch) const {
    pitch = std::clamp<std::int32_t>(pitch, 0, 126 << 16);
    const auto note = static_cast<std::size_t>(pitch >> 16);
    const std::uint32_t gap = note_step_[note + 1] - note_step_[note];
    return note_step_[note] + static_cast<std::uint32_t>((static_cast<std::uint64_t>(gap) * (pitch & 0xFFFF)) >> 16);
}

// Notes from the keys follow the hand while held. Once let go they keep their last pitch,
// and notes from USB never follow it: they are played by the PC.
bool Synth::follows_hand(const Voice& v) const {
    return v.patch != nullptr && v.patch->hand && v.stage != Stage::Release && (v.holders & ~kFromUsb) != 0;
}

// The sensor reports about 60 times a second. Two smoothing stages of 9 ms, and a straight
// glide within each block, turn those steps into one continuous slide.
void Synth::advance_bend() {
    constexpr int kShift = 3;
    constexpr auto kVibratoStep = static_cast<std::uint32_t>(5.5f * 4294967296.0f / kBlocksPerSecond);
    const std::int32_t target = bend_target_.up << 8;
    const bool sounding = std::any_of(voices_.begin(), voices_.end(), [this](const Voice& v) {
        return v.stage != Stage::Idle && v.level != 0 && follows_hand(v);
    });
    if (!sounding) bend_1_ = bend_2_ = target;  // new notes speak at the right pitch at once
    bend_1_ += (target - bend_1_) >> kShift;
    bend_2_ += (bend_1_ - bend_2_) >> kShift;
    vibrato_ += ((bend_target_.vibrato << 8) - vibrato_) >> 4;
    vibrato_phase_ += kVibratoStep;
    sway_ = (sine_[vibrato_phase_ >> (32 - kTableBits)] * (vibrato_ >> 4)) >> 12;

    // The Prisoner's vibrato: 8 Hz, 20 cents each way, on every note measured. Only a hand in
    // the far zone fades it out, voice by voice.
    constexpr auto kLeadStep = static_cast<std::uint32_t>(8.0f * 4294967296.0f / kBlocksPerSecond);
    lead_sway_phase_ += kLeadStep;
    lead_sway_ = sine_[lead_sway_phase_ >> (32 - kTableBits)] * 13'107 / kTablePeak;
}

// The Prisoner's instrument as three groups of partials: the fundamental, the second, and
// the rest. Their levels follow the pitch as measured, note by note, between G4 and D6.
// Below that the overtones rise instead, so a small speaker can still carry the note.
void Synth::render_partials(Voice& v, Bus& bus, std::int32_t level, std::int32_t pitch, std::uint32_t next_step) {
    struct Tone {
        std::int32_t pitch;
        std::array<std::int32_t, 3> level;  // Q12
    };
    static constexpr Tone kTones[] = {
        {36 << 16, {2900, 3250, 1630}}, {48 << 16, {2900, 2580, 750}},  {60 << 16, {2580, 1630, 140}},
        {67 << 16, {2750, 1580, 38}},   {69 << 16, {3450, 2100, 108}},  {71 << 16, {3450, 1790, 95}},
        {72 << 16, {3870, 2050, 105}},  {74 << 16, {4340, 215, 38}},    {76 << 16, {4820, 375, 62}},
        {79 << 16, {3870, 88, 10}},     {81 << 16, {3960, 100, 10}},    {86 << 16, {2053, 74, 6}},
        {97 << 16, {1450, 42, 4}}};
    pitch = std::clamp(pitch, kTones[0].pitch, std::end(kTones)[-1].pitch - 1);
    const Tone* upper = &kTones[1];
    while (upper->pitch <= pitch) ++upper;
    const Tone& lower = upper[-1];
    const std::int32_t mix = (pitch - lower.pitch) / ((upper->pitch - lower.pitch) >> 12);  // Q12

    constexpr auto kFrames = static_cast<std::int32_t>(kBlockFrames);
    const std::int32_t amp = mul_q15(level, v.patch->gain) >> 8;  // finer steps than the output, for smooth fades
    std::array<std::int32_t, 3> now = v.tone, slope;
    for (std::size_t i = 0; i < 3; ++i) {
        const std::int32_t weight = lower.level[i] + (((upper->level[i] - lower.level[i]) * mix) >> 12);
        v.tone[i] = amp * weight;
        slope[i] = (v.tone[i] - now[i]) / kFrames;
    }
    const auto read = [](const Table& table, std::uint32_t phase) {
        const std::int16_t* const p = table.data() + (phase >> (32 - kTableBits));
        const auto frac = static_cast<std::int32_t>((phase >> (32 - kTableBits - 15)) & 0x7FFF);
        return p[0] + (((p[1] - p[0]) * frac) >> 15);
    };
    std::uint32_t phase = v.phase, step = v.step;
    const auto step_slope = static_cast<std::uint32_t>(static_cast<std::int32_t>(next_step - step) / kFrames);
    std::int32_t value = 0;
    for (auto& out : bus) {
        value = (read(sine_, phase) * (now[0] >> 13) + read(sine_, phase * 2) * (now[1] >> 13) +
                 read(overtone_table_, phase) * (now[2] >> 13)) >> 15;
        out += value;
        phase += step;
        step += step_slope;
        for (std::size_t i = 0; i < 3; ++i) now[i] += slope[i];
    }
    v.phase = phase;
    v.step = next_step;
    v.last = value;
}

// Organ chorus: the dry sound plus a copy whose delay sways by a quarter millisecond.
void Synth::apply_chorus(Bus& bus) {
    constexpr std::int32_t kCentre = 72 << 16;
    constexpr std::int32_t kDepth = 12;
    constexpr auto kLfoStep = static_cast<std::uint32_t>(6.4f * 4294967296.0f / kBlocksPerSecond);
    lfo_phase_ += kLfoStep;
    // sine peak 16000 * depth 12 * 4 is close to depth in Q16
    const std::int32_t target = kCentre + sine_[lfo_phase_ >> (32 - kTableBits)] * kDepth * 4;
    if (delay_time_ == 0) delay_time_ = target;
    const std::int32_t slope = (target - delay_time_) / static_cast<std::int32_t>(kBlockFrames);

    std::int32_t time = delay_time_;
    std::uint32_t pos = delay_pos_;
    for (auto& s : bus) {
        delay_[pos & (kDelaySize - 1)] = s;
        const std::uint32_t whole = static_cast<std::uint32_t>(time) >> 16;
        const std::int32_t frac = (time >> 8) & 0xFF;
        const std::int32_t a = delay_[(pos - whole) & (kDelaySize - 1)];
        const std::int32_t b = delay_[(pos - whole - 1) & (kDelaySize - 1)];
        const std::int32_t wet = a + (((b - a) * frac) >> 8);
        s = ((s + wet) * 3) >> 2;
        time += slope;
        ++pos;
    }
    delay_time_ = target;
    delay_pos_ = pos;
}

// Volume, then a 90 Hz high-pass (the speaker cannot use what is below it), then a limiter.
void Synth::master(const Bus& in, std::array<std::int16_t, kBlockFrames>& out) {
    constexpr int kHighPassShift = 7;
    constexpr std::int32_t kMixLimit = 260'000;
    const std::int32_t volume_slope =
        std::clamp(volume_target_ - volume_, -kOne / 64, kOne / 64) / static_cast<std::int32_t>(kBlockFrames);

    Bus buffer;
    std::int32_t volume = volume_;
    std::int32_t hp1 = high_pass_1_;
    std::int32_t hp2 = high_pass_2_;
    std::int32_t peak = 0;
    for (std::size_t i = 0; i < kBlockFrames; ++i) {
        // The clamp is far above any normal mix; it only rules out overflow.
        std::int32_t x = (std::clamp(in[i], -kMixLimit, kMixLimit) * (volume >> 12)) >> 12;
        volume += volume_slope;
        hp1 += ((x << 8) - hp1) >> kHighPassShift;
        x -= (hp1 + 128) >> 8;  // to the nearest, so that silence is exactly zero
        hp2 += ((x << 8) - hp2) >> kHighPassShift;
        x -= (hp2 + 128) >> 8;
        buffer[i] = x;
        peak = std::max(peak, x < 0 ? -x : x);
    }
    volume_ = volume_slope == 0 ? volume_target_ : volume;
    high_pass_1_ = hp1;
    high_pass_2_ = hp2;

    // Gain drops within one block, holds for longer than one cycle of the lowest note
    // so it cannot follow the waveform itself, then recovers over about 0.2 s. The
    // clamp only catches the first moments of a sudden peak.
    constexpr std::int32_t kUnity = 1 << 12;
    constexpr std::int32_t kRecovery = 27;
    constexpr std::uint8_t kHoldBlocks = 30;  // 40 ms
    const std::int32_t wanted = peak > kCeiling ? kCeiling * kUnity / peak : kUnity;
    std::int32_t next = limiter_gain_;
    if (wanted <= limiter_gain_) {
        next = wanted;
        limiter_hold_ = kHoldBlocks;
    } else if (limiter_hold_ > 0) {
        --limiter_hold_;
    } else {
        next = std::min(wanted, limiter_gain_ + kRecovery);
    }
    std::int32_t gain = limiter_gain_ << 12;
    const std::int32_t gain_slope = ((next - limiter_gain_) << 12) / static_cast<std::int32_t>(kBlockFrames);
    for (std::size_t i = 0; i < kBlockFrames; ++i) {
        gain += gain_slope;
        const std::int32_t y = (buffer[i] * (gain >> 12)) >> 12;
        out[i] = static_cast<std::int16_t>(std::clamp(y, -kCeiling, kCeiling));
    }
    limiter_gain_ = next;
}

void Synth::render(std::array<std::int16_t, kBlockFrames>& out) {
    Bus chorus{};
    Bus dry{};
    Bus lead{};
    ++block_;
    advance_bend();
    for (auto& v : voices_)
        if (v.stage != Stage::Idle) render_voice(v, v.patch->chorus ? chorus : v.patch->lead ? lead : dry);
    for (std::size_t i = 0; i < kBlockFrames; ++i) dry[i] += lead[i];
    space_.process(lead, dry);
    apply_chorus(chorus);
    for (std::size_t i = 0; i < kBlockFrames; ++i) {
        dry[i] += chorus[i] + (declick_ >> 8);
        declick_ -= declick_ / 64;
    }
    if (declick_ > -64 && declick_ < 64) declick_ = 0;
    master(dry, out);
}

std::size_t Synth::active_voices() const {
    return static_cast<std::size_t>(std::count_if(voices_.begin(), voices_.end(),
                                                  [](const Voice& v) { return v.stage != Stage::Idle; }));
}

bool Synth::reads_samples() const {
    return std::any_of(voices_.begin(), voices_.end(),
                       [](const Voice& v) { return v.stage != Stage::Idle && v.zone != nullptr; });
}

}  // namespace pp
