// Sample playback, checked with a small made-up bank. Overflow traps are on.
#include <algorithm>
#include <cmath>
#include <vector>

#include "check.hpp"
#include "pp/synth.hpp"

using namespace pp;
using Type = SynthEvent::Type;

namespace {

constexpr std::uint32_t kLoopStart = 24'000;
constexpr std::uint32_t kLoopFrames = 4'800;  // whole cycles of 200 Hz

// Two zones of a 200 Hz sine. Frames after the stored ones are poison: reading them is a bug.
struct FakeBank {
    std::vector<std::uint32_t> words;
    FakeBank() {
        const std::uint32_t frames = kLoopStart + kLoopFrames + kLoopOverrun;
        const std::uint32_t bytes = 16 + 2 * 24 + 2 * frames * 2;
        words.assign(bytes / 4 + 4096, 0x7FFF7FFF);
        const SampleBankHeader h{SampleBankHeader::kMagic, bytes, 0, 2};
        const SampleZone z[2] = {{0, 60, 60, 0, 0, kLoopStart, kLoopFrames, 32'700, 30'000},
                                 {61, 127, 72, 0, frames, kLoopStart, kLoopFrames, 32'700, 30'000}};
        std::memcpy(words.data(), &h, sizeof h);
        std::memcpy(words.data() + 4, z, sizeof z);
        auto* audio = reinterpret_cast<std::int16_t*>(words.data() + 16);
        for (std::uint32_t i = 0; i < 2 * frames; ++i)
            audio[i] = static_cast<std::int16_t>(std::lround(20'000 * std::sin(6.283185307 * 200 * (i % frames) / kSampleRate)));
    }
};

struct Rig {
    FakeBank bank;
    Synth synth;
    std::vector<int> audio;
    Rig() {
        synth.set_piano(SampleBank::open(bank.words.data(), bank.words.size() * 4));
        send(Type::SelectSound, static_cast<int>(Sound::Piano));
        send(Type::Volume, 50);
        run(200);
        audio.clear();
    }
    void send(Type type, int value = 0, std::uint8_t source = kFromKeys) {
        synth.handle({0, type, static_cast<std::uint8_t>(value), source});
    }
    void run(int blocks) {
        std::array<std::int16_t, kBlockFrames> b;
        while (blocks-- > 0) {
            synth.render(b);
            audio.insert(audio.end(), b.begin(), b.end());
        }
    }
    int max_step(std::size_t from = 1) const {
        int m = 0;
        for (std::size_t i = std::max<std::size_t>(from, 1); i < audio.size(); ++i)
            m = std::max(m, std::abs(audio[i] - audio[i - 1]));
        return m;
    }
    int peak(std::size_t from, std::size_t to) const {
        int p = 0;
        for (std::size_t i = from; i < to; ++i) p = std::max(p, std::abs(audio[i]));
        return p;
    }
};

void loop_is_seamless_and_fades() {
    Rig r;
    r.send(Type::NoteOn, 60);
    r.run(300);
    const int before = r.max_step();
    r.run(4000);  // many times round the loop
    CHECK(r.max_step() <= before + 2);
    CHECK(r.peak(r.audio.size() - 4800, r.audio.size()) < r.peak(0, 4800) / 50);
    r.run(2500);
    CHECK(r.synth.active_voices() == 0);  // fades to nothing by itself
}

void neighbours_are_pitched() {
    Rig r;
    r.send(Type::NoteOn, 59);
    r.run(300);
    int crossings = 0;
    for (std::size_t i = 1; i < 19'200; ++i) crossings += r.audio[i - 1] < 0 && r.audio[i] >= 0;
    CHECK(std::abs(crossings / 0.4 - 200 * std::exp2(-1 / 12.0)) < 3);
}

void half_rate_zones_play_at_pitch() {
    Rig r;
    auto* zones = reinterpret_cast<SampleZone*>(r.bank.words.data() + 4);
    zones[0].rate_divider = 2;
    r.send(Type::NoteOn, 60);
    r.run(300);
    int crossings = 0;
    for (std::size_t i = 1; i < 19'200; ++i) crossings += r.audio[i - 1] < 0 && r.audio[i] >= 0;
    CHECK(std::abs(crossings / 0.4 - 100) < 3);  // the 200 Hz test tone, read at half speed
}

void pedal_holds_and_drops() {
    Rig r;
    r.send(Type::Pedal, 1);
    r.send(Type::NoteOn, 60);
    r.run(20);
    r.send(Type::NoteOff, 60);
    r.run(200);
    CHECK(r.synth.active_voices() == 1);
    r.send(Type::NoteOn, 62);
    r.run(5);
    r.send(Type::Pedal, 0);
    r.run(200);
    CHECK(r.synth.active_voices() == 1);  // the key still held keeps sounding
    r.send(Type::NoteOff, 62);
    r.run(200);
    CHECK(r.synth.active_voices() == 0);
}

void a_held_key_outlives_pedalled_notes() {
    Rig r;
    r.send(Type::Pedal, 1);
    r.send(Type::NoteOn, 48);  // the oldest note, but a finger is on it
    r.run(3);
    for (int i = 0; i < 40; ++i) {
        r.send(Type::NoteOn, 52 + i % 24);
        r.run(2);
        r.send(Type::NoteOff, 52 + i % 24);
        r.run(1);
    }
    CHECK(r.synth.active_voices() == kVoiceCount);
    r.send(Type::Pedal, 0);
    r.run(200);
    CHECK(r.synth.active_voices() == 1);
}

void stealing_and_repeats_do_not_click() {
    Rig r;
    r.send(Type::Pedal, 1);
    for (int i = 0; i < 16; ++i) r.send(Type::NoteOn, 45 + i);
    r.run(100);
    const int before = r.max_step();
    r.audio.clear();
    for (int i = 0; i < 60; ++i) {
        r.send(Type::NoteOn, 45 + (i * 7) % 28);
        r.run(3);
    }
    CHECK(r.synth.active_voices() == kVoiceCount);
    CHECK(r.max_step() <= before * 3 / 2);
}

void far_notes_never_read_past_the_audio() {
    Rig r;
    for (int note = 0; note < 128; ++note) {
        r.send(Type::NoteOn, note, kFromUsb);
        r.run(600);
        r.send(Type::NoteOff, note, kFromUsb);
        r.run(40);
    }
    CHECK(r.peak(0, r.audio.size()) < 9'000);  // poison would be louder
}

void changing_sound_keeps_held_notes() {
    Rig r;
    r.send(Type::NoteOn, 60);
    r.run(10);
    r.send(Type::SelectSound, static_cast<int>(Sound::Organ));
    r.send(Type::NoteOn, 64);
    r.run(10);
    CHECK(r.synth.active_voices() == 2);
    r.send(Type::NoteOff, 60);
    r.send(Type::NoteOff, 64);
    r.run(300);
    CHECK(r.synth.active_voices() == 0);
}

void bad_banks_are_refused() {
    FakeBank bank;
    CHECK(!SampleBank::open(nullptr, 100));
    CHECK(!SampleBank::open(bank.words.data(), 1000));
    bank.words[0] = 0xFFFFFFFF;  // erased flash
    CHECK(!SampleBank::open(bank.words.data(), bank.words.size() * 4));
    Synth synth;
    synth.handle({0, Type::SelectSound, static_cast<std::uint8_t>(Sound::Piano), 0});
    synth.handle({0, Type::NoteOn, 60, kFromKeys});
    CHECK(synth.active_voices() == 1);  // still the organ
}

}  // namespace

int main() {
    loop_is_seamless_and_fades();
    neighbours_are_pitched();
    half_rate_zones_play_at_pitch();
    pedal_holds_and_drops();
    a_held_key_outlives_pedalled_notes();
    stealing_and_repeats_do_not_click();
    far_notes_never_read_past_the_audio();
    changing_sound_keeps_held_notes();
    bad_banks_are_refused();
    std::printf("%s\n", g_failures ? "FAILED" : "all passed");
    return g_failures != 0;
}
