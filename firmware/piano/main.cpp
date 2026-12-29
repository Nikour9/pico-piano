// Core 0: keys, button, USB-MIDI, console, watchdog. Core 1 is all audio.
#include <algorithm>
#include <array>
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <iterator>

#include "audio_out.hpp"
#include "hand_sensor.hpp"
#include "hardware/structs/watchdog.h"
#include "hardware/watchdog.h"
#include "key_scanner.hpp"
#include "piano_bank.hpp"
#include "pico/bootrom.h"
#include "pico/stdlib.h"
#include "pp/board.hpp"
#include "pp/debounce.hpp"
#include "pp/hand_pedal.hpp"
#include "pp/hand_tracker.hpp"
#include "pp/midi_out.hpp"
#include "pp/theremin.hpp"
#include "saved_settings.hpp"
#include "tusb.h"

namespace {

using pp::SynthEvent;
using Type = SynthEvent::Type;

constexpr std::uint32_t kWatchdogMs = 500;
constexpr std::uint32_t kAudioStallUs = 100'000;
constexpr std::uint32_t kAudioStallMark = 0xA0D10BAD;
constexpr int kQuietestStart = 10;

pp::MidiOut g_midi;
pp::Button g_button;
const char* g_reset_reason = "power-on";
std::uint32_t g_max_loop_us = 0;
std::uint32_t g_key_presses = 0;
int g_volume = pp::kDefaultVolume;
pp::Sound g_sound = pp::Sound::Organ;
pp::Settings g_chosen;  // set on the instrument itself, and remembered
bool g_has_piano = false;
std::uint32_t g_bank_check_us = 0;

void note(std::uint8_t number, bool down, std::uint8_t source, std::uint32_t time_us) {
    audio::send(down ? Type::NoteOn : Type::NoteOff, number, source, time_us);
}

// ---- Sounds the hand plays: Theremin and Prisoner --------------------------

pp::HandTracker g_hand;
pp::Theremin g_theremin;
bool hand_plays(pp::Sound sound) { return sound == pp::Sound::Theremin || sound == pp::Sound::Prisoner; }
bool g_theremin_changed = false;  // a key moved: answer at once
pp::NoteSet g_theremin_notes;     // sounding now
int g_show_readings = 0;
int g_pretend_mm = 0;             // console test: a hand at this distance
absolute_time_t g_pretend_until;

// Starts and stops notes so that exactly `wanted` sounds.
void sound_theremin(const pp::NoteSet& wanted) {
    if (wanted == g_theremin_notes) return;
    if (g_theremin_notes.empty()) g_midi.restate_range();
    // New notes first, so a gliding sound can slide to them from the ones about to end.
    for (const bool on : {true, false})
        for (std::uint8_t n = 0; n < 128; ++n) {
            if (wanted.has(n) == g_theremin_notes.has(n) || wanted.has(n) != on) continue;
            note(n, on, pp::kFromKeys, 0);
            on ? g_midi.note_on(n) : g_midi.note_off(n);
        }
    g_theremin_notes = wanted;
}

void play_theremin(std::uint32_t now) {
    g_theremin.update(g_hand, now);
    const pp::Bend bend = g_theremin.bend();
    audio::set_bend(bend);
    constexpr int kFullBend = static_cast<int>(pp::Theremin::kRange) * 256;
    if (!g_theremin.notes().empty())
        g_midi.bend(static_cast<std::uint16_t>(pp::MidiOut::kBendCentre + bend.up * (pp::MidiOut::kBendCentre - 1) / kFullBend));
    sound_theremin(g_theremin.notes());
}

// ---- Sustain pedal ---------------------------------------------------------

pp::HandPedal g_hand_pedal;
bool g_pedal_by_hand = false;
bool g_pedal_by_usb = false;  // or by the console
bool g_pedal_down = false;

// The pedal is down while anyone holds it. Only the hand's part goes out over USB.
void update_pedal() {
    g_midi.pedal(g_pedal_by_hand);
    const bool down = g_pedal_by_hand || g_pedal_by_usb;
    if (down == g_pedal_down) return;
    g_pedal_down = down;
    audio::send(Type::Pedal, down);
}

void print(const char* format, ...) __attribute__((format(printf, 1, 2)));

void poll_hand(std::uint32_t now) {
    static std::uint32_t last_us = 0;
    pp::DistanceReading reading;
    const bool fresh = hand_sensor::poll(now, reading);
    if (fresh) {
        if (g_show_readings > 0) {
            --g_show_readings;
            print("D %lu %u %u %u\n", reading.time_us / 1000, reading.mm, reading.status, reading.signal);
        }
        if (g_pretend_mm > 0) {
            reading.mm = static_cast<std::uint16_t>(g_pretend_mm);
            reading.valid = true;
            if (time_reached(g_pretend_until)) g_pretend_mm = 0;
        }
        g_hand.update(reading);
    }
    g_hand.tick(now);
    if (g_sound == pp::Sound::Piano) {
        g_pedal_by_hand = g_hand_pedal.update(g_hand);
        update_pedal();
    }
    if (!hand_plays(g_sound)) return;
    constexpr std::uint32_t kRefreshUs = 5'000;
    if (!fresh && !g_theremin_changed && now - last_us < kRefreshUs) return;
    last_us = now;
    g_theremin_changed = false;
    play_theremin(now);
}

void play_key(std::uint8_t number, bool down, std::uint32_t time_us) {
    if (hand_plays(g_sound)) {
        g_theremin.key(number, down, time_us_32());
        g_theremin_changed = true;
        // Other releases go on: they end a note begun with another sound.
        if (down || g_theremin_notes.has(number)) return;
    }
    note(number, down, pp::kFromKeys, time_us);
    down ? g_midi.note_on(number) : g_midi.note_off(number);
}

const char* sound_name(pp::Sound sound = g_sound) {
    static constexpr const char* kNames[] = {"organ", "piano", "theremin", "prisoner"};
    static_assert(std::size(kNames) == static_cast<std::size_t>(pp::Sound::Count));
    return kNames[static_cast<std::size_t>(sound)];
}

// Each sound has its own chime, so you can tell where you are without looking.
void select_sound(pp::Sound sound) {
    if (sound == pp::Sound::Piano && !g_has_piano) sound = pp::Sound::Organ;
    if (hand_plays(g_sound) && sound != g_sound) {
        sound_theremin({});
        g_midi.bend(pp::MidiOut::kBendCentre);
    }
    g_theremin.release_keys();
    g_hand_pedal.lift();
    g_pedal_by_hand = false;
    update_pedal();
    g_sound = sound;
    audio::send(Type::SelectSound, static_cast<std::uint8_t>(sound));
    audio::send(Type::Chime, std::array<std::uint8_t, 4>{79, 72, 84, 91}[static_cast<std::size_t>(sound)]);
}

void next_sound() {
    const auto after = [](pp::Sound s) {
        return static_cast<pp::Sound>((static_cast<int>(s) + 1) % static_cast<int>(pp::Sound::Count));
    };
    pp::Sound next = after(g_sound);
    if (next == pp::Sound::Piano && !g_has_piano) next = after(next);
    select_sound(next);
}

void panic() {
    g_hand_pedal.panic();
    g_pedal_by_hand = g_pedal_by_usb = false;
    update_pedal();
    audio::send(Type::AllOff);
    g_theremin.panic();
    g_theremin_notes = {};
    g_midi.panic();
}

void set_volume(int volume) {
    g_volume = volume < 0 ? 0 : volume > 100 ? 100 : volume;
    audio::send(Type::Volume, static_cast<std::uint8_t>(g_volume));
}

// Only what the player sets with the button and keys is remembered. The console, used by
// the test scripts, changes things until the next start.
void remember_volume() {
    g_chosen.volume = static_cast<std::uint8_t>(g_volume);
    saved_settings::remember(g_chosen, time_us_32());
}
void remember_sound() {
    g_chosen.sound = g_sound;
    saved_settings::remember(g_chosen, time_us_32());
}

// Keys pressed while GP13 is held change settings instead of playing.
void shift_key(std::uint8_t number) {
    constexpr std::uint8_t kTopKey = pp::board::kLowestNote + pp::board::kKeyCount - 1;
    constexpr int kVolumeStep = 5;
    if (number == kTopKey) set_volume(g_volume + kVolumeStep);
    else if (number == kTopKey - 1) set_volume(g_volume - kVolumeStep);
    else return;
    remember_volume();
    audio::send(Type::Chime, 72);  // lets you hear the new level
}

void on_key(const keys::KeyEvent& event) {
    if (event.down && g_button.pressed()) {
        g_button.use_as_shift();
        shift_key(event.note);
        return;
    }
    // Releases always pass, so a note held before GP13 still ends. Releasing a key that
    // only changed a setting does nothing.
    play_key(event.note, event.down, event.time_us);
    g_key_presses += event.down;
}

void poll_midi_in() {
    std::uint8_t p[4];
    while (tud_midi_packet_read(p)) {
        const std::uint8_t kind = p[1] & 0xF0;
        if (kind == 0x90 && p[3] != 0) note(p[2], true, pp::kFromUsb, 0);
        else if (kind == 0x80 || kind == 0x90) note(p[2], false, pp::kFromUsb, 0);
        else if (kind == 0xB0 && p[2] == 64) g_pedal_by_usb = p[3] >= 64, update_pedal();
        else if (kind == 0xB0 && (p[2] == 120 || p[2] == 123)) audio::send(Type::AllOff);
    }
}

// ---- Console -------------------------------------------------------------

void print(const char* format, ...) {
    char text[256];
    va_list args;
    va_start(args, format);
    const int n = std::vsnprintf(text, sizeof text, format, args);
    va_end(args);
    if (n > 0) tud_cdc_write(text, static_cast<std::uint32_t>(n) < sizeof text ? n : sizeof text - 1);
    tud_cdc_write_flush();
}

// Scripted key presses, going through the same path as a real key.
struct TestPress {
    absolute_time_t release_at;
    pp::NoteSet notes;
} g_test_press;

void press_test_keys(const pp::NoteSet& notes, bool down) {
    for (std::uint8_t n = 0; n < 128; ++n)
        if (notes.has(n)) play_key(n, down, down ? time_us_32() : 0);
}

absolute_time_t g_load_until;
bool g_load_active = false;

void set_load(bool on) {
    for (std::uint8_t i = 0; i < pp::kVoiceCount; ++i) note(36 + i * 3, on, pp::kFromTest, 0);
    g_load_active = on;
}

void print_status() {
    const auto& s = audio::stats;
    const auto percent10 = [](std::uint32_t cycles) { return cycles * 1000 / audio::kCyclesPerBlock; };
    const std::uint32_t now = percent10(s.last_cycles), top = percent10(s.max_cycles);
    print("PIANO up=%lus reset=%s sound=%s flash=%luKB bank=%s check=%lums\n", to_ms_since_boot(get_absolute_time()) / 1000ul,
          g_reset_reason, sound_name(), piano_bank::flash_bytes() / 1024, g_has_piano ? "ok" : "missing", g_bank_check_us / 1000);
    print("audio now=%lu.%lu%% max=%lu.%lu%% missed=%lu blocks=%lu voices=%lu peak=%lu vol=%d\n", now / 10, now % 10,
          top / 10, top % 10, s.missed.load(), s.blocks.load(), s.voices.load(), s.peak.load(), g_volume);
    print("keys presses=%lu scans=%lu lost=%lu wait_max=%luus loop_max=%luus midi=%s\n", g_key_presses,
          keys::scan_count(), keys::lost_events(), s.max_wait_us.load(), g_max_loop_us,
          tud_midi_mounted() ? "on" : "off");
    const auto hand = hand_sensor::health();
    print("hand sensor=%s errors=%lu restarts=%lu at=%dmm pedal=%s\n", hand.ready ? "ok" : "missing", hand.errors, hand.restarts,
          g_hand.present() ? static_cast<int>(g_hand.mm()) : -1, g_pedal_down ? "down" : "up");
    const auto kept = saved_settings::status();
    print("settings state=%s kept=%d/%s saves=%lu room=%lu write_max=%luus\n", kept.state, kept.stored.volume,
          sound_name(kept.stored.sound), kept.saves, kept.room, kept.write_max_us);
}

void run_command(const char* line) {
    const int value = std::atoi(line + 1);
    switch (line[0]) {
        case 'i': print_status(); break;
        case 'r':
            audio::stats.reset_peaks = true;
            g_max_loop_us = 0;
            print("peaks reset\n");
            break;
        case 'v':
            set_volume(value);
            print("volume %d\n", g_volume);
            break;
        case 'k':
            if (!g_test_press.notes.empty()) break;
            g_test_press.release_at = make_timeout_time_ms(200);
            for (char* p = const_cast<char*>(line) + 1; *p != 0;) {  // one or more notes
                char* const start = p;
                const long n = std::strtol(start, &p, 10);
                if (p == start) break;
                if (n >= 0 && n < 128) g_test_press.notes.add(static_cast<std::uint8_t>(n));
            }
            press_test_keys(g_test_press.notes, true);
            print("keys pressed\n");
            break;
        case 'l':
            set_load(true);
            g_load_until = make_timeout_time_ms(1000);
            print("16 voices for 1 s\n");
            break;
        case 's': next_sound(); print("sound %s\n", sound_name()); break;
        case 'h': g_pedal_by_usb = value != 0; update_pedal(); print("pedal %d\n", value != 0); break;
        case 'd': g_show_readings = value; break;
        case 'x':
            g_pretend_mm = value;
            g_pretend_until = make_timeout_time_ms(1000);
            print("pretend hand at %d mm for 1 s\n", value);
            break;
        case 'm': remember_volume(); remember_sound(); print("will remember %d %s\n", g_volume, sound_name()); break;
        case 'R': print("restarting\n"); tud_task(); watchdog_reboot(0, 0, 50); while (true) tud_task();
        case 'p': panic(); print("panic\n"); break;
        case 'W': print("hanging core 0\n"); while (true) tight_loop_contents();
        case 'A': print("hanging the audio core\n"); audio::freeze_for_test(); break;
        case 'B': watchdog_disable(); reset_usb_boot(0, 0); break;
        default: break;
    }
}

void poll_console() {
    static char line[32];
    static std::size_t length = 0;
    while (tud_cdc_available()) {
        const std::int32_t c = tud_cdc_read_char();
        if (c == '\n' || c == '\r') {
            line[length] = '\0';
            if (length > 0) run_command(line);
            length = 0;
        } else if (length < sizeof line - 1) {
            line[length++] = static_cast<char>(c);
        }
    }
    if (!g_test_press.notes.empty() && time_reached(g_test_press.release_at)) {
        press_test_keys(g_test_press.notes, false);
        g_test_press.notes = {};
    }
    if (g_load_active && time_reached(g_load_until)) set_load(false);
}

// ---- Watchdog ------------------------------------------------------------

void read_reset_reason() {
    if (watchdog_enable_caused_reboot())
        g_reset_reason = watchdog_hw->scratch[0] == kAudioStallMark ? "audio-core-stall" : "main-loop-stall";
    watchdog_hw->scratch[0] = 0;
}

// Fed only while both cores make progress, so a stall in either one restarts the board.
void feed_watchdog(std::uint32_t now_us) {
    static std::uint32_t seen_blocks = 0;
    static std::uint32_t seen_us = now_us;
    const std::uint32_t blocks = audio::stats.blocks.load(std::memory_order_relaxed);
    if (blocks != seen_blocks) {
        seen_blocks = blocks;
        seen_us = now_us;
    }
    if (now_us - seen_us > kAudioStallUs) {
        watchdog_hw->scratch[0] = kAudioStallMark;
        return;
    }
    watchdog_update();
}

}  // namespace

// Opening the serial port at 1200 baud asks for the bootloader (scripts/flash.ps1).
extern "C" void tud_cdc_line_coding_cb(std::uint8_t, const cdc_line_coding_t* coding) {
    if (coding->bit_rate == 1200) {
        watchdog_disable();
        reset_usb_boot(0, 0);
    }
}

int main() {
    read_reset_reason();
    gpio_init(pp::board::kButtonPin);
    gpio_pull_up(pp::board::kButtonPin);
    keys::start();
    hand_sensor::start();
    tusb_init();
    const std::uint32_t check_start = time_us_32();
    const pp::SampleBank bank = piano_bank::open_checked();
    g_bank_check_us = time_us_32() - check_start;
    g_has_piano = static_cast<bool>(bank);
    g_chosen = saved_settings::open(piano_bank::flash_bytes());
    audio::start(bank);
    // Never silent at power-on, or the instrument would seem broken.
    set_volume(std::max<int>(g_chosen.volume, kQuietestStart));
    select_sound(g_chosen.sound);
    watchdog_enable(kWatchdogMs, true);

    std::uint32_t last_us = time_us_32();
    while (true) {
        const std::uint32_t now = time_us_32();
        if (now - last_us > g_max_loop_us) g_max_loop_us = now - last_us;
        last_us = now;

        keys::KeyEvent event;
        while (keys::pop(event)) on_key(event);
        switch (g_button.update(!gpio_get(pp::board::kButtonPin), now)) {
            case pp::ButtonEvent::Tap: next_sound(); remember_sound(); break;
            case pp::ButtonEvent::Hold: panic(); break;
            case pp::ButtonEvent::None: break;
        }
        poll_hand(now);
        poll_midi_in();
        g_midi.flush([](const std::uint8_t(&packet)[4]) { return tud_midi_packet_write(packet); });
        poll_console();
        saved_settings::poll(now);
        tud_task();
        feed_watchdog(now);
    }
}
