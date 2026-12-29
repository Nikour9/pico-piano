// The Prisoner's instrument: tone, slides, chords, fading, and the room around it.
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
    explicit Rig(int volume = 50) {
        send(Type::SelectSound, static_cast<int>(Sound::Prisoner));
        send(Type::Volume, volume);
        run(0.2);
        audio.clear();
    }
    void send(Type type, int value) {
        synth.handle({0, type, static_cast<std::uint8_t>(value), kFromKeys});
    }
    void on(int note) { send(Type::NoteOn, note); }
    void off(int note) { send(Type::NoteOff, note); }
    void run(double seconds) {
        std::array<std::int16_t, kBlockFrames> block;
        for (int n = static_cast<int>(std::lround(seconds * 750)); n > 0; --n) {
            synth.render(block);
            audio.insert(audio.end(), block.begin(), block.end());
        }
    }
    // Level around a note just now, over a window short enough for the vibrato to stand still.
    double level(double note) const {
        constexpr std::size_t n = 3360;  // 70 ms
        double total = 0;
        for (double cents = -30; cents <= 30; cents += 10) {
            const double w = 6.283185307179586 * 440 * std::exp2((note + cents / 100 - 69) / 12) / kSampleRate;
            double re = 0, im = 0;
            for (std::size_t i = 0; i < n; ++i) {
                const double t = static_cast<double>(i), s = audio[audio.size() - n + i];
                const double hann = 1 - std::cos(6.283185307179586 * t / static_cast<double>(n));
                re += s * hann * std::cos(w * t), im += s * hann * std::sin(w * t);
            }
            total = std::max(total, 2 * std::hypot(re, im) / static_cast<double>(n));
        }
        return 20 * std::log10(total + 0.01);
    }
    // How far the pitch strays from a note over the last `seconds`, in cents, either way.
    double stray(double note, double seconds) const {
        constexpr std::size_t kWindow = 960, kHop = 240;
        const double w = 6.283185307179586 * 440 * std::exp2((note - 69) / 12) / kSampleRate;
        double before = 0, worst = 0;
        bool first = true;
        for (std::size_t at = audio.size() - static_cast<std::size_t>(seconds * kSampleRate); at + kWindow <= audio.size(); at += kHop) {
            double re = 0, im = 0;
            for (std::size_t i = 0; i < kWindow; ++i) {
                const double hann = 1 - std::cos(6.283185307179586 * static_cast<double>(i) / kWindow);
                re += audio[at + i] * hann * std::cos(w * static_cast<double>(at + i));
                im -= audio[at + i] * hann * std::sin(w * static_cast<double>(at + i));
            }
            const double angle = std::atan2(im, re);
            if (!first) worst = std::max(worst, std::abs(std::remainder(angle - before, 6.283185307179586)));
            before = angle, first = false;
        }
        return 1200 * std::log2(1 + worst / kHop / w);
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
};

void second_partial_matches_the_recording() {
    const struct { int note; double db; } kMeasured[] = {{67, -3.7}, {69, -3.7}, {71, -5.9}, {72, -5.6}, {74, -23.7},
                                                         {76, -21.2}, {79, -33.0}, {81, -31.7}, {86, -29.1}};
    double worst = 0;
    for (const auto& m : kMeasured) {
        Rig r;
        r.on(m.note);
        r.run(1);
        worst = std::max(worst, std::abs(r.level(m.note + 12) - r.level(m.note) - m.db));
    }
    std::printf("second partial within %.1f dB of the recording on every note\n", worst);
    CHECK(worst < 4);
}

void a_replaced_note_slides_and_leaves_only_an_echo() {
    Rig r;
    r.on(76);
    r.run(1);
    const double held = r.level(76);
    r.on(74);
    r.run(0.02);
    r.off(76);
    r.run(0.04);
    CHECK(r.synth.active_voices() == 2);
    r.run(0.5);
    const double echo = r.level(76) - held;
    std::printf("echo of the replaced note: %.0f dB\n", echo);
    CHECK(echo < -12 && echo > -32);
    CHECK(r.synth.active_voices() == 1);
    CHECK(std::abs(r.level(74) - held) < 3);
}

void vibrato_fades_out_in_the_far_zone_only() {
    Rig r;
    r.on(76);
    r.run(1);
    const double without_hand = r.stray(76, 0.5);
    r.synth.set_bend({0, 0, true});
    r.run(0.7);
    const double far = r.stray(76, 0.5);  // the room still holds a little of the old vibrato
    r.run(1);
    const double settled = r.stray(76, 0.5);
    r.on(74);  // sliding to another note stays steady
    r.run(0.02);
    r.off(76);
    r.run(1.2);
    const double slid = r.stray(74, 0.3);
    r.off(74);  // and so does letting go
    r.synth.set_bend({0, 0, false});
    r.run(0.4);
    const double released = r.stray(74, 0.3);
    r.on(79);  // no longer in the zone
    r.run(1);
    const double back = r.stray(79, 0.5);
    std::printf("pitch strays, in cents: no hand %.1f, far zone %.1f then %.1f, slid %.1f, released %.1f, zone left %.1f\n",
                without_hand, far, settled, slid, released, back);
    // 20 cents by design; the echo of the moment before adds to the worst instant.
    CHECK(without_hand > 15 && without_hand < 32 && back > 15 && back < 32);
    CHECK(far < 3 && settled < 0.5 && slid < 1 && released < 2);

    Rig usb;  // notes from the PC never follow the hand
    usb.synth.set_bend({0, 0, true});
    usb.synth.handle({0, Type::NoteOn, 76, kFromUsb});
    usb.run(1);
    CHECK(usb.stray(76, 0.5) > 15);
}

void a_chord_rings_until_the_next_note() {
    Rig r;
    for (int n : {60, 64, 67}) r.on(n), r.run(0.015);
    r.run(0.8);
    const double before[] = {r.level(60), r.level(64), r.level(67)};
    for (int n : {64, 60, 67}) r.off(n), r.run(0.03);  // uneven fingers
    r.run(0.4);
    int i = 0;
    for (int n : {60, 64, 67}) CHECK(before[i++] - r.level(n) < 20);  // fading, but still there
    CHECK(r.synth.active_voices() == 3);
    r.on(72);
    r.run(0.5);
    CHECK(r.synth.active_voices() == 1);
}

void adding_a_note_keeps_the_held_ones() {
    Rig r;
    r.on(60);
    r.run(0.5);
    const double before = r.level(60);
    r.on(67);
    r.run(0.6);
    CHECK(std::abs(r.level(60) - before) < 4);
    CHECK(r.level(67) > before - 8);
}

void everything_fades_to_true_silence() {
    Rig r;
    for (int n : {60, 64, 67, 71}) r.on(n);
    r.run(1);
    for (int n : {60, 64, 67, 71}) r.off(n);
    r.run(14);
    r.audio.clear();
    r.run(0.5);
    std::printf("after the fade: peak %d, %zu voices, room %s\n", r.peak(), r.synth.active_voices(), r.synth.space().resting() ? "at rest" : "busy");
    CHECK(r.peak() == 0 && r.synth.active_voices() == 0 && r.synth.space().resting());
}

void full_load_is_limited_and_smooth() {
    Rig r(100);
    for (int i = 0; i < 16; ++i) r.on(36 + i * 3);
    r.run(6);
    CHECK(r.peak() <= Synth::kCeiling);
    std::printf("loudest value in the room: %d of %d\n", r.synth.space().loudest(), Space::kSafe);
    CHECK(r.synth.space().loudest() < Space::kSafe);

    Rig steady;
    steady.synth.set_bend({12 * 256, 0});
    for (int n : {69, 72}) steady.on(n);
    steady.run(2);
    Rig moving;
    for (int i = 0; i < 150; ++i) {
        moving.synth.set_bend({static_cast<std::uint16_t>(i * 977 % 3072), 0});
        const int n = 60 + i * 5 % 13;
        moving.on(n);
        moving.run(0.05);
        moving.off(n);
        moving.run(i % 3 == 0 ? 0.03 : 0);
    }
    std::printf("largest step: steady %d, playing fast %d\n", steady.max_step(), moving.max_step());
    CHECK(moving.max_step() <= steady.max_step() * 3 / 2);
}

void room_holds_for_the_worst_pitch() {
    Space room;
    std::array<std::int32_t, 64> in, out{};
    double t = 0;
    for (int b = 0; b < 750 * 8; ++b) {  // a full-scale sweep, slow enough to excite every resonance
        for (auto& x : in) x = static_cast<std::int32_t>(160'000 * std::sin(t)), t += (60 + b * 0.02) * 6.2832 / 48'000;
        room.process(in, out);
    }
    std::printf("sweep: loudest %d of %d\n", room.loudest(), Space::kSafe);
    CHECK(room.loudest() < Space::kSafe);
}

}  // namespace

int main() {
    second_partial_matches_the_recording();
    a_replaced_note_slides_and_leaves_only_an_echo();
    vibrato_fades_out_in_the_far_zone_only();
    a_chord_rings_until_the_next_note();
    adding_a_note_keeps_the_held_ones();
    everything_fades_to_true_silence();
    full_load_is_limited_and_smooth();
    room_holds_for_the_worst_pitch();
    std::printf("%s\n", g_failures ? "FAILED" : "all passed");
    return g_failures != 0;
}
