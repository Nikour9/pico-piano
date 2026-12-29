// The original C++ core behind a plain C interface, for main.rs to drive.
#include <algorithm>
#include <array>
#include <cmath>
#include <cstring>

namespace std {
// The board's sine function rounds three table entries differently from a PC's. This is what the board
// plays, and what the Rust tables hold.
inline float board_sin(float angle) {
    const long index = lround(static_cast<double>(angle) / 6.283185307179586 * 2048);
    switch (index) {
        case 592: return 15520.0f / 16000;
        case 593: return 15508.0f / 16000;
        case 1331: return -12938.0f / 16000;
        default: return sin(angle);
    }
}
}  // namespace std
#define sin board_sin
#include "synth.cpp"
#undef sin

#include "pp/contact_probe.hpp"
#include "pp/debounce.hpp"
#include "pp/hand_pedal.hpp"
#include "pp/midi_out.hpp"
#include "pp/settings.hpp"

using namespace pp;

struct Flash {
    std::uint8_t bytes[65536];
    int worn_from = 0, worn_to = 0;
    const std::uint8_t* data() const { return bytes; }
    void program(std::uint32_t offset, const std::uint8_t* from, std::uint32_t size) {
        for (std::uint32_t i = 0; i < size; ++i)
            if (int(offset + i) < worn_from || int(offset + i) >= worn_to) bytes[offset + i] &= from[i];
    }
    void erase(std::uint32_t offset) { std::memset(bytes + offset, 0xFF, 4096); }
};

struct Wire {
    void* context;
    void (*on_start)(void*, const std::uint8_t*, std::size_t, std::size_t);
    int (*on_poll)(void*, std::uint8_t*);
    void (*on_unjam)(void*);
    void start(const std::uint8_t* out, std::size_t n, std::size_t in) { on_start(context, out, n, in); }
    BusState poll(std::uint8_t* in) { return static_cast<BusState>(on_poll(context, in)); }
    void unjam() { on_unjam(context); }
};

struct Player {
    HandTracker hand;
    Theremin theremin;
    HandPedal pedal;
    MidiOut midi;
    KeyDebouncer key;
    Button button;
};

extern "C" {
Synth* synth_new(const void* bank, std::size_t bytes) {
    auto* s = new Synth;
    s->set_piano(SampleBank::open(bank, bytes));
    return s;
}
void synth_free(Synth* s) { delete s; }
void synth_handle(Synth* s, std::uint8_t type, std::uint8_t value, std::uint8_t source) {
    s->handle({0, static_cast<SynthEvent::Type>(type), value, source});
}
void synth_render(Synth* s, std::uint32_t bend, std::int16_t* out) {
    std::array<std::int16_t, kBlockFrames> block;
    s->set_bend(Bend::unpack(bend));
    s->render(block);
    std::copy(block.begin(), block.end(), out);
}
std::uint32_t synth_state(Synth* s) {
    return static_cast<std::uint32_t>(s->active_voices()) | (s->reads_samples() ? 256u : 0u) | (s->space().resting() ? 512u : 0u);
}

Player* player_new() { return new Player; }
void player_free(Player* p) { delete p; }
void player_reading(Player* p, std::uint32_t now, std::uint16_t mm, bool valid) { p->hand.update({now, mm, valid, 0, 0}); }
void player_key(Player* p, std::uint8_t note, bool down, std::uint32_t now) {
    p->theremin.key(note, down, now);
    if (down) p->midi.note_on(note); else p->midi.note_off(note);
}
void player_command(Player* p, int command, std::uint16_t value) {
    switch (command) {
        case 0: p->theremin.release_keys(); break;
        case 1: p->theremin.panic(); p->pedal.panic(); p->midi.panic(); break;
        case 2: p->midi.bend(value); break;
        case 3: p->midi.pedal(value & 1); break;
        case 4: p->midi.restate_range(); break;
        case 5: p->pedal.lift(); break;
        case 6: p->button.use_as_shift(); break;
    }
}
// Everything it decides at one moment. `out` takes up to 16 numbers.
void player_update(Player* p, std::uint32_t now, bool low, std::uint32_t* out) {
    p->hand.tick(now);
    p->theremin.update(p->hand, now);
    const float mm = p->hand.mm(), speed = p->hand.speed();
    std::memcpy(&out[0], &mm, 4);
    std::memcpy(&out[1], &speed, 4);
    out[2] = p->hand.present();
    out[3] = p->theremin.bend().pack();
    for (int i = 0; i < 4; ++i) out[4 + i] = p->theremin.notes().words[i];
    out[8] = p->pedal.update(p->hand);
    out[9] = static_cast<std::uint32_t>(p->key.update(low));
    out[10] = static_cast<std::uint32_t>(p->button.update(low, now));
    out[11] = p->button.pressed();
}
std::size_t player_midi(Player* p, std::size_t room, std::uint8_t (*out)[4]) {
    std::size_t count = 0;
    p->midi.flush([&](const std::uint8_t(&packet)[4]) {
        if (count == room) return false;
        std::memcpy(out[count++], packet, 4);
        return true;
    });
    return count;
}

// One power-on: opens the store, saves `count` settings, and reports.
void settings_session(Flash* flash, const std::uint8_t* saves, std::size_t count, std::uint32_t* out) {
    SettingsStore<Flash> store(*flash);
    const auto found = store.open();
    out[0] = found ? 1u << 16 | found->volume << 8 | static_cast<std::uint32_t>(found->sound) : 0;
    out[1] = 0;
    for (std::size_t i = 0; i < count; ++i)
        out[1] += store.save({saves[2 * i], static_cast<Sound>(saves[2 * i + 1])});
    out[2] = store.saves();
    out[3] = store.room();
}

struct Driver { Wire wire; Vl53l0x<Wire> sensor{wire}; };
Driver* sensor_new(Wire wire) { return new Driver{wire}; }
void sensor_free(Driver* d) { delete d; }
bool sensor_update(Driver* d, std::uint32_t now, std::uint32_t* out) {
    d->sensor.update(now);
    DistanceReading r;
    const bool fresh = d->sensor.take(r);
    out[0] = d->sensor.ready(), out[1] = d->sensor.errors(), out[2] = d->sensor.restarts();
    out[3] = r.time_us, out[4] = r.mm, out[5] = r.valid, out[6] = r.status, out[7] = r.signal;
    return fresh;
}

ContactProbe* probe_new() { return new ContactProbe; }
void probe_free(ContactProbe* p) { delete p; }
// Returns the number of contacts of an episode that just ended, or -1.
int probe_update(ContactProbe* p, const std::uint32_t* frame, std::uint32_t now, std::uint32_t* out) {
    ContactFrame f;
    std::copy(frame, frame + f.size(), f.begin());
    if (!p->update(f, now)) return -1;
    const Episode& e = p->episode();
    *out++ = e.overflow, *out++ = e.start_us, *out++ = e.duration_us;
    for (int i = 0; i < e.count; ++i) *out++ = e.contacts[i].driven, *out++ = e.contacts[i].sensed, *out++ = e.contacts[i].delay_us;
    return e.count;
}
}
