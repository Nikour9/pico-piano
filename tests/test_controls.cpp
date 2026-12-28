#include <vector>

#include "check.hpp"
#include "pp/debounce.hpp"
#include "pp/midi_out.hpp"
#include "pp/spsc_queue.hpp"

using namespace pp;

namespace {

void key_press_is_fast_and_release_is_clean() {
    KeyDebouncer k;
    CHECK(k.update(true) == Edge::None);
    CHECK(k.update(true) == Edge::Press);
    for (int i = 0; i < 1000; ++i) CHECK(k.update(true) == Edge::None);
    for (int i = 0; i < 15; ++i) CHECK(k.update(false) == Edge::None);
    CHECK(k.update(true) == Edge::None);  // bounce restarts the wait
    for (int i = 0; i < 15; ++i) CHECK(k.update(false) == Edge::None);
    CHECK(k.update(false) == Edge::Release);
}

void key_ignores_single_scan_spikes() {
    KeyDebouncer k;
    for (int i = 0; i < 100; ++i) {
        CHECK(k.update(true) == Edge::None);
        CHECK(k.update(false) == Edge::None);
    }
}

struct ButtonRig {
    Button button;
    std::uint32_t now = 0xFFFF0000u;  // crosses the timer wrap early on
    int taps = 0, holds = 0;
    explicit ButtonRig(bool settle = true) {
        if (settle) run(false, 100);
    }
    void run(bool low, int ms) {
        for (int i = 0; i < ms; ++i, now += 1000) {
            const auto e = button.update(low, now);
            taps += e == ButtonEvent::Tap;
            holds += e == ButtonEvent::Hold;
        }
    }
};

void button_behaviour() {
    { ButtonRig r; r.run(true, 1); r.run(false, 200); r.run(true, 20); r.run(false, 200);
      CHECK(r.taps == 0 && r.holds == 0); }
    { ButtonRig r; r.run(true, 120); CHECK(r.taps == 0); r.run(false, 100); CHECK(r.taps == 1 && r.holds == 0); }
    { ButtonRig r; r.run(true, 3); r.run(false, 2); r.run(true, 100); r.run(false, 3); r.run(true, 2); r.run(false, 100);
      CHECK(r.taps == 1); }
    { ButtonRig r; r.run(true, 1005); CHECK(r.holds == 1); r.run(true, 3000); r.run(false, 100);
      CHECK(r.holds == 1 && r.taps == 0); }
    { ButtonRig r; r.run(true, 600); r.run(false, 1); r.run(true, 600); CHECK(r.holds == 0); }
    { ButtonRig r(false); r.run(true, 3000); r.run(false, 100); CHECK(r.holds == 0 && r.taps == 0);
      r.run(true, 100); r.run(false, 100); CHECK(r.taps == 1); }
    { ButtonRig r; CHECK(!r.button.pressed()); r.run(true, 200); CHECK(r.button.pressed());
      r.button.use_as_shift(); r.run(true, 3000); r.run(false, 100);
      CHECK(r.taps == 0 && r.holds == 0 && !r.button.pressed());
      r.run(true, 100); r.run(false, 100); CHECK(r.taps == 1); }
    { ButtonRig r; for (int i = 0; i < 9; ++i) { r.run(true, 80); r.run(false, 80); } CHECK(r.taps == 9); }
}

struct Packet { std::uint8_t b[4]; };

void midi_recovers_when_host_stalls() {
    MidiOut midi;
    std::vector<Packet> sent;
    bool open = true;
    auto write = [&](const std::uint8_t(&p)[4]) {
        if (open) sent.push_back({{p[0], p[1], p[2], p[3]}});
        return open;
    };
    midi.note_on(60);
    midi.flush(write);
    midi.flush(write);
    CHECK(sent.size() == 1);
    CHECK(sent[0].b[0] == 0x09 && sent[0].b[1] == 0x90 && sent[0].b[2] == 60 && sent[0].b[3] == 100);
    open = false;
    midi.note_off(60);
    midi.flush(write);
    midi.note_on(72);
    midi.flush(write);
    open = true;
    midi.flush(write);
    CHECK(sent.size() == 3);
    CHECK(sent[1].b[1] == 0x80 && sent[1].b[2] == 60);
    CHECK(sent[2].b[1] == 0x90 && sent[2].b[2] == 72);
}

void midi_panic_order() {
    MidiOut midi;
    std::vector<Packet> sent;
    auto write = [&](const std::uint8_t(&p)[4]) { sent.push_back({{p[0], p[1], p[2], p[3]}}); return true; };
    midi.note_on(36);
    midi.note_on(84);
    midi.flush(write);
    sent.clear();
    midi.panic();
    midi.note_on(50);  // played right after the panic: must survive it
    midi.flush(write);
    CHECK(sent.size() == 7);
    CHECK(sent[0].b[1] == 0x80 && sent[1].b[1] == 0x80);
    CHECK(sent[3].b[2] == 123);
    CHECK(sent[6].b[1] == 0x90 && sent[6].b[2] == 50);
    midi.note_off(36);  // the held key is released later: nothing more to send
    midi.flush(write);
    CHECK(sent.size() == 7);
}

void queue_wraps_and_reports_full() {
    SpscQueue<int, 8> q;
    int x = 0;
    for (int round = 0; round < 100; ++round) {
        for (int i = 0; i < 8; ++i) CHECK(q.push(i));
        CHECK(!q.push(99));
        for (int i = 0; i < 8; ++i) CHECK(q.pop(x) && x == i);
        CHECK(!q.pop(x));
    }
}

}  // namespace

int main() {
    key_press_is_fast_and_release_is_clean();
    key_ignores_single_scan_spikes();
    button_behaviour();
    midi_recovers_when_host_stalls();
    midi_panic_order();
    queue_wraps_and_reports_full();
    std::printf("%s\n", g_failures ? "FAILED" : "all passed");
    return g_failures != 0;
}
