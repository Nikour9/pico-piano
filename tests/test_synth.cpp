// Built with overflow trapping, so any fixed-point overflow fails the test.
#include <algorithm>
#include <cmath>
#include <vector>

#include "check.hpp"
#include "pp/synth.hpp"

using namespace pp;
using Type = SynthEvent::Type;

namespace {

struct Rig {
    Synth synth;
    std::vector<int> audio;
    explicit Rig(std::uint8_t volume = 100) {
        send(Type::Volume, volume);
        run(0.2);
        audio.clear();
    }
    void send(Type type, int value = 0, std::uint8_t source = kFromKeys) {
        synth.handle({0, type, static_cast<std::uint8_t>(value), source});
    }
    void run(double seconds) {
        std::array<std::int16_t, kBlockFrames> block;
        for (int n = static_cast<int>(seconds * 750); n > 0; --n) {
            synth.render(block);
            audio.insert(audio.end(), block.begin(), block.end());
        }
    }
    int peak() const {
        int p = 0;
        for (int s : audio) p = std::max(p, std::abs(s));
        return p;
    }
    int max_step() const {
        int m = 0;
        for (std::size_t i = 1; i < audio.size(); ++i) m = std::max(m, std::abs(audio[i] - audio[i - 1]));
        return m;
    }
    double level_at(double hz) const {
        double re = 0, im = 0;
        for (std::size_t i = 0; i < audio.size(); ++i) {
            const double w = 6.283185307179586 * hz * static_cast<double>(i) / kSampleRate;
            const double hann = 1 - std::cos(6.283185307179586 * static_cast<double>(i) / static_cast<double>(audio.size()));
            re += audio[i] * hann * std::cos(w);
            im += audio[i] * hann * std::sin(w);
        }
        return 2 * std::hypot(re, im) / static_cast<double>(audio.size());
    }
};

void idle_is_exact_silence() {
    Rig r;
    r.run(0.5);
    CHECK(r.peak() == 0);
}

void every_key_is_in_tune() {
    for (int note = 36; note <= 84; ++note) {
        Rig r;
        r.send(Type::Chime, note);
        r.run(0.5);
        const double hz = 440 * std::exp2((note - 69) / 12.0);
        double best = 0, best_cents = 99;
        for (double cents = -20; cents <= 20; cents += 2) {
            const double level = r.level_at(hz * std::exp2(cents / 1200));
            if (level > best) best = level, best_cents = cents;
        }
        CHECK(std::abs(best_cents) <= 2);
    }
}

void note_starts_and_stops_without_clicks() {
    Rig r;
    r.send(Type::NoteOn, 60);
    r.run(0.3);
    r.audio.clear();
    r.run(0.5);
    const int steady = r.max_step();
    r.audio.clear();
    for (int i = 0; i < 40; ++i) {
        r.send(Type::NoteOff, 60);
        r.run(0.013);
        r.send(Type::NoteOn, 60);
        r.run(0.021);
    }
    CHECK(r.max_step() <= steady * 5 / 4);
    r.send(Type::NoteOff, 60);
    r.run(0.4);
    CHECK(r.synth.active_voices() == 0);
}

void sixteen_notes_are_limited_not_clipped() {
    Rig r;
    for (int i = 0; i < 16; ++i) r.send(Type::NoteOn, 36 + i * 3);
    r.run(1.0);
    CHECK(r.synth.active_voices() == 16);
    CHECK(r.peak() <= Synth::kCeiling);
    r.audio.clear();
    r.run(1.0);
    const auto at_ceiling = std::count_if(r.audio.begin(), r.audio.end(),
                                          [](int s) { return std::abs(s) >= Synth::kCeiling; });
    std::printf("16 notes: %.3f%% of samples touch the ceiling\n",
                100.0 * static_cast<double>(at_ceiling) / static_cast<double>(r.audio.size()));
    CHECK(at_ceiling * 200 < static_cast<long long>(r.audio.size()));
}

void notes_are_equally_loud_with_headroom() {
    double quietest = 1e18, loudest = 0;
    int quiet_note = 0, loud_note = 0;
    for (int note = 36; note <= 84; ++note) {
        Rig r;
        r.send(Type::NoteOn, note);
        r.run(0.7);
        CHECK(r.peak() < Synth::kCeiling / 2);
        double energy = 0;
        for (int s : r.audio) energy += static_cast<double>(s) * s;
        if (energy < quietest) quiet_note = note;
        if (energy > loudest) loud_note = note;
        quietest = std::min(quietest, energy);
        loudest = std::max(loudest, energy);
    }
    const double spread = 10 * std::log10(loudest / quietest);
    std::printf("loudness spread %.1f dB (note %d to %d)\n", spread, quiet_note, loud_note);
    CHECK(spread < 4);
}

void stealing_never_sticks() {
    Rig r;
    for (int note = 36; note <= 84; ++note) r.send(Type::NoteOn, note), r.run(0.004);
    CHECK(r.synth.active_voices() == kVoiceCount);
    for (int note = 36; note <= 84; ++note) r.send(Type::NoteOff, note);
    r.run(0.5);
    CHECK(r.synth.active_voices() == 0);
    r.audio.clear();
    r.run(0.1);
    CHECK(r.peak() == 0);
}

void two_holders_share_a_note() {
    Rig r;
    r.send(Type::NoteOn, 60, kFromKeys);
    r.send(Type::NoteOn, 60, kFromUsb);
    r.run(0.1);
    CHECK(r.synth.active_voices() == 1);
    r.send(Type::NoteOff, 60, kFromUsb);
    r.run(0.5);
    CHECK(r.synth.active_voices() == 1);
    r.send(Type::NoteOff, 60, kFromKeys);
    r.run(0.5);
    CHECK(r.synth.active_voices() == 0);
}

void panic_silences() {
    Rig r;
    for (int n = 40; n < 50; ++n) r.send(Type::NoteOn, n);
    r.run(0.1);
    r.send(Type::AllOff);
    r.run(0.5);
    CHECK(r.synth.active_voices() == 0);
    r.send(Type::NoteOff, 40);
    r.send(Type::NoteOn, 40);
    r.run(0.1);
    CHECK(r.synth.active_voices() == 1);
}

void volume_zero_is_silent() {
    Rig r(0);
    r.send(Type::NoteOn, 60);
    r.run(0.2);
    CHECK(r.peak() == 0);
}

}  // namespace

int main() {
    idle_is_exact_silence();
    every_key_is_in_tune();
    note_starts_and_stops_without_clicks();
    sixteen_notes_are_limited_not_clipped();
    notes_are_equally_loud_with_headroom();
    stealing_never_sticks();
    two_holders_share_a_note();
    panic_silences();
    volume_zero_is_silent();
    std::printf("%s\n", g_failures ? "FAILED" : "all passed");
    return g_failures != 0;
}
