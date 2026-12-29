// Hand tracking, the playing rules, the voice, and pitch bend over MIDI.
#include <cmath>
#include <initializer_list>
#include <random>
#include <vector>

#include "check.hpp"
#include "pp/hand_pedal.hpp"
#include "pp/midi_out.hpp"
#include "pp/synth.hpp"

using namespace pp;

namespace {

constexpr std::uint32_t kReadingUs = 16'850;  // as measured on the board

struct Hand {
    HandTracker tracker;
    std::uint32_t now = 1'000'000;
    void see(double mm) {
        now += kReadingUs;
        tracker.update({now, static_cast<std::uint16_t>(std::lround(mm)), true, 11, 500});
        tracker.tick(now);
    }
    void miss() {
        now += kReadingUs;
        tracker.update({now, 8190, false, 6, 30});
        tracker.tick(now);
    }
    void hold(double mm, int readings) { while (readings-- > 0) see(mm); }
};

void still_hand_is_calm_and_moving_hand_is_not_late() {
    Hand h;
    std::mt19937 rng(1);
    std::normal_distribution<double> noise(0, 4);
    h.hold(250, 60);
    double sum = 0;
    for (int i = 0; i < 600; ++i) {
        h.see(250 + noise(rng));
        sum += (h.tracker.mm() - 250) * (h.tracker.mm() - 250);
    }
    const double wobble_cents = std::sqrt(sum / 600) / 300 * 1200;
    // A quick move: 200 mm in 0.4 s, then stop.
    double worst = 0, position = 350;
    h.hold(350, 60);
    for (; position > 150; position -= 500 * kReadingUs * 1e-6) {
        h.see(position);
        worst = std::max(worst, std::abs(h.tracker.mm() - position));
    }
    const double lag_ms = worst / 500 * 1000;
    int settle = 0;
    while (std::abs(h.tracker.mm() - 150) > 7.5 && settle < 100) h.see(150), ++settle;
    std::printf("still hand: %.1f cents rms from 4 mm noise. moving: %.0f ms behind, settles in %.0f ms\n",
                wobble_cents, lag_ms, settle * kReadingUs * 1e-3);
    CHECK(wobble_cents < 7);
    CHECK(lag_ms < 60);
    CHECK(settle * kReadingUs < 150'000);
}

void glitches_and_edges() {
    Hand h;
    h.see(200);
    CHECK(!h.tracker.present());  // one reading proves nothing
    h.see(205);
    CHECK(h.tracker.present());
    h.hold(200, 30);
    const float before = h.tracker.mm();
    h.see(400);  // one wild reading
    CHECK(h.tracker.present() && std::abs(h.tracker.mm() - before) < 1);
    h.hold(200, 3);
    h.miss();
    CHECK(h.tracker.present());  // one dropout
    h.see(200);
    h.hold(330, 2);  // a real jump is believed on the second reading
    CHECK(std::abs(h.tracker.mm() - 330) < 1);
    h.miss();
    h.miss();
    CHECK(!h.tracker.present());
    h.hold(200, 5);
    h.tracker.tick(h.now + 150'000);  // the sensor went quiet
    CHECK(!h.tracker.present());
}

NoteSet notes(std::initializer_list<int> list) {
    NoteSet set;
    for (int n : list) set.add(static_cast<std::uint8_t>(n));
    return set;
}

struct Player {
    Hand hand;
    Theremin t;
    void key(int note, bool down) { t.key(static_cast<std::uint8_t>(note), down, hand.now); }
    void wait(double seconds) { hand.now += static_cast<std::uint32_t>(seconds * 1e6); }
    const NoteSet& playing() {
        t.update(hand.tracker, hand.now);
        return t.notes();
    }
    double up() {
        t.update(hand.tracker, hand.now);
        return t.bend().up / 256.0;
    }
};

void every_held_key_sounds_and_bends() {
    Player p;
    CHECK(p.playing().empty());
    for (int n : {60, 64, 67}) p.key(n, true);
    CHECK(p.playing() == notes({60, 64, 67}) && p.up() == 0 && !p.t.bend().steady);  // no hand needed
    for (double mm : {419.0, 435.0, 400.0, 370.0}) {  // anywhere in the far zone: exact, no vibrato
        p.hand.hold(mm, 60);
        CHECK(p.playing() == notes({60, 64, 67}) && p.up() == 0 && p.t.bend().vibrato == 0);
        CHECK(p.t.bend().steady && Bend::unpack(p.t.bend().pack()) == p.t.bend());
    }
    p.hand.hold(210, 80);
    p.playing();
    CHECK(!p.t.bend().steady && Bend::unpack(p.t.bend().pack()) == p.t.bend());
    CHECK(std::abs(p.up() - 6) < 0.05);
    p.hand.hold(40, 80);
    CHECK(p.up() == 12);
    p.key(64, false);  // one finger up: only that note ends
    CHECK(p.playing() == notes({60, 67}));
    p.key(65, true);
    CHECK(p.playing() == notes({60, 65, 67}));
}

void hand_alone_keeps_the_last_chord() {
    Player p;
    p.hand.hold(200, 3);
    CHECK(p.playing() == notes({60}));  // before any key: middle C
    for (int n : {57, 60, 64}) p.key(n, true);
    CHECK(p.playing() == notes({57, 60, 64}));
    p.wait(0.5);
    for (int n : {60, 57, 64}) p.key(n, false), p.wait(0.03);  // fingers lift unevenly
    p.hand.hold(200, 3);
    CHECK(p.playing() == notes({57, 60, 64}));
    p.key(50, true);  // a new key starts afresh
    CHECK(p.playing() == notes({50}));
    // Playing a line with overlapping keys leaves only its last note.
    p.wait(0.3);
    p.key(52, true);
    p.wait(0.1);
    p.key(50, false);
    p.wait(0.4);
    p.key(52, false);
    CHECK(p.playing() == notes({52}));
    const double before = p.up();
    p.hand.miss();
    p.hand.miss();
    CHECK(p.playing().empty() && p.up() == before);  // fades at the pitch it had
}

void panic_waits_for_hands_off() {
    Player p;
    p.hand.hold(200, 10);
    p.key(60, true);
    CHECK(!p.playing().empty());
    p.t.panic();
    p.hand.hold(200, 10);
    CHECK(p.playing().empty());
    p.key(60, false);
    CHECK(p.playing().empty());
    p.hand.miss();
    p.hand.miss();
    CHECK(p.playing().empty());
    p.hand.hold(200, 10);
    CHECK(!p.playing().empty());
}

void vibrato_only_when_still() {
    Player p;
    int while_moving = 0;
    for (double mm = 400; mm > 100; mm -= 4) {
        p.hand.see(mm);
        p.up();
        while_moving = std::max<int>(while_moving, p.t.bend().vibrato);
    }
    CHECK(while_moving == 0);
    for (int i = 0; i < 120; ++i) p.hand.see(100), p.up();
    CHECK(p.t.bend().vibrato > 150);
}

struct Voice {
    Synth synth;
    std::vector<int> audio;
    Voice() { synth.handle({0, SynthEvent::Type::SelectSound, static_cast<std::uint8_t>(Sound::Theremin), 0}); }
    void key(int note, bool down, std::uint8_t source = kFromKeys) {
        synth.handle({0, down ? SynthEvent::Type::NoteOn : SynthEvent::Type::NoteOff, static_cast<std::uint8_t>(note), source});
    }
    void run(double semitones_up, int blocks, int vibrato = 0) {
        std::array<std::int16_t, kBlockFrames> block;
        synth.set_bend({static_cast<std::uint16_t>(std::lround(semitones_up * 256)), static_cast<std::uint8_t>(vibrato)});
        while (blocks-- > 0) {
            synth.render(block);
            audio.insert(audio.end(), block.begin(), block.end());
        }
    }
    double level(double note) const {
        const double w = 6.283185307179586 * 440 * std::exp2((note - 69) / 12) / 48000;
        double re = 0, im = 0;
        for (std::size_t i = 0; i < audio.size(); ++i) {
            const double t = static_cast<double>(i);
            const double hann = 1 - std::cos(6.283185307179586 * t / static_cast<double>(audio.size()));
            re += audio[i] * hann * std::cos(w * t), im += audio[i] * hann * std::sin(w * t);
        }
        return 2 * std::hypot(re, im) / static_cast<double>(audio.size());
    }
    int max_step() const {
        int m = 0;
        for (std::size_t i = 1; i < audio.size(); ++i) m = std::max(m, std::abs(audio[i] - audio[i - 1]));
        return m;
    }
};

void whole_chord_moves_in_tune() {
    for (double up : {0.0, 3.5, 7.25, 12.0}) {
        Voice v;
        for (int n : {60, 64, 67}) v.key(n, true);
        v.run(up, 200);
        v.audio.clear();
        v.run(up, 750);
        for (int n : {60, 64, 67}) {
            double best = 0, best_cents = 99;
            for (double cents = -20; cents <= 20; cents += 1) {
                const double level = v.level(n + up + cents / 100);
                if (level > best) best = level, best_cents = cents;
            }
            CHECK(best > 1000 && std::abs(best_cents) <= 2);
        }
        CHECK(v.level(62.5 + up) < 20);  // and nothing in between
    }
}

void released_and_usb_notes_stay_put() {
    Voice v;
    v.key(60, true, kFromUsb);
    v.key(67, true);
    v.run(12, 200);
    v.audio.clear();
    v.run(12, 500);
    CHECK(v.level(60) > 1000 && v.level(79) > 1000);
    v.key(67, false);
    v.key(72, true);  // starts unbent while the old note is still fading
    v.audio.clear();
    v.run(0, 60);
    CHECK(v.level(79) > 5 * v.level(67));
}

void slides_and_edges_are_clean() {
    Voice steady;
    for (int n : {60, 64, 67}) steady.key(n, true);
    steady.run(12, 1500);
    Voice v;
    for (int i = 0; i < 200; ++i) {
        for (int n : {60, 64, 67}) v.key(n, (i + n) % 7 < 5);
        v.run((i * 977 % 3072) / 256.0, 13, 180);
    }
    std::printf("largest step: steady chord %d, sliding and restarting %d\n", steady.max_step(), v.max_step());
    CHECK(v.max_step() <= steady.max_step() * 11 / 10);
    for (int n : {60, 64, 67}) v.key(n, false);
    v.run(0, 750);
    v.audio.clear();
    v.run(0, 10);
    CHECK(v.max_step() == 0 && v.synth.active_voices() == 0);
}

void bend_comes_before_the_note() {
    MidiOut midi;
    std::vector<std::array<std::uint8_t, 4>> sent;
    const auto write = [&](const std::uint8_t(&p)[4]) { return sent.push_back({p[0], p[1], p[2], p[3]}), true; };
    midi.flush(write);
    CHECK(sent.empty());  // nothing until it is used
    midi.bend(12000);
    midi.note_on(60);
    midi.flush(write);
    CHECK(sent.size() == 7 && sent[2][3] == 12);
    CHECK(sent[5][1] == 0xE0 && (sent[5][2] | sent[5][3] << 7) == 12000);
    CHECK(sent[6][1] == 0x90);
    sent.clear();
    midi.bend(9000);
    midi.flush(write);
    CHECK(sent.size() == 1);
    sent.clear();
    midi.panic();
    midi.flush(write);
    CHECK(sent.size() == 5 && sent.back()[1] == 0xE0 && sent.back()[3] == 0x40);  // centred once
}

void hand_works_the_pedal() {
    Hand h;
    HandPedal pedal;
    CHECK(!pedal.update(h.tracker));
    h.hold(400, 20);
    CHECK(!pedal.update(h.tracker));
    std::mt19937 rng(2);
    std::normal_distribution<double> noise(0, 5);
    int changes = 0;
    bool was = false;
    for (double rest : {250.0, 300.0, 275.0, 250.0})  // resting on the thresholds themselves
        for (int i = 0; i < 300; ++i) {
            h.see(rest + noise(rng));
            const bool down = pedal.update(h.tracker);
            changes += down != was;
            was = down;
        }
    std::printf("pedal changed %d times in 20 s on the thresholds\n", changes);
    CHECK(changes <= 4);
    h.hold(150, 30);
    CHECK(pedal.update(h.tracker));
    int readings = 0;
    for (; pedal.update(h.tracker) && readings < 50; ++readings) h.see(std::min(400.0, 150 + 12.0 * readings));
    std::printf("pedal up %d readings after a quick lift begins\n", readings);
    CHECK(readings < 18);
    h.hold(150, 30);
    CHECK(pedal.update(h.tracker));
    pedal.panic();
    h.hold(270, 30);
    CHECK(!pedal.update(h.tracker));  // panic holds until the hand has gone
    h.hold(150, 30);
    CHECK(!pedal.update(h.tracker));
    h.hold(380, 30);
    pedal.update(h.tracker);
    h.hold(150, 30);
    CHECK(pedal.update(h.tracker));
    h.tracker.tick(h.now + 150'000);  // sensor lost
    CHECK(!pedal.update(h.tracker));
}

void pedal_goes_out_before_note_offs() {
    MidiOut midi;
    std::vector<std::array<std::uint8_t, 4>> sent;
    const auto write = [&](const std::uint8_t(&p)[4]) { return sent.push_back({p[0], p[1], p[2], p[3]}), true; };
    midi.note_on(60);
    midi.flush(write);
    midi.pedal(true);
    midi.note_off(60);
    midi.flush(write);
    CHECK(sent.size() == 3 && sent[1][2] == 64 && sent[1][3] == 127 && sent[2][1] == 0x80);
    midi.pedal(false);
    midi.flush(write);
    CHECK(sent.size() == 4 && sent[3][2] == 64 && sent[3][3] == 0);
}

}  // namespace

int main() {
    hand_works_the_pedal();
    pedal_goes_out_before_note_offs();
    still_hand_is_calm_and_moving_hand_is_not_late();
    glitches_and_edges();
    every_held_key_sounds_and_bends();
    hand_alone_keeps_the_last_chord();
    panic_waits_for_hands_off();
    vibrato_only_when_still();
    whole_chord_moves_in_tune();
    released_and_usb_notes_stay_put();
    slides_and_edges_are_clean();
    bend_comes_before_the_note();
    std::printf("%s\n", g_failures ? "FAILED" : "all passed");
    return g_failures != 0;
}
