//! What the instrument does with keys, button, hand and MIDI.
use core::sync::atomic::Ordering::Relaxed;

use chip::{
    gpio, time,
    usb::{SPEAKER_FRAMES, Usb},
    watchdog::Watchdog,
};
use pico_piano_core::{
    board::{BUTTON_PIN, KEY_COUNT, LOWEST_NOTE},
    debounce::{Button, ButtonEvent},
    hand_pedal::HandPedal,
    hand_tracker::HandTracker,
    midi_in::BendIn,
    midi_out::MidiOut,
    settings::Settings,
    synth::{DEFAULT_VOLUME, FROM_HAND, FROM_KEYS, FROM_USB, Sound, SynthEvent},
    theremin::{NoteSet, Theremin},
    vl53l0x::{DistanceReading, Vl53l0x},
};

use crate::{
    audio_out::{Audio, STATS},
    hand_sensor::I2cBus,
    key_scanner::{KeyEvent, KeyScanner},
    piano_bank,
    saved_settings::SavedSettings,
};

/// Never silent at power-on, or the instrument would seem broken.
const QUIETEST_START: u8 = 10;

/// What was found while starting, for the console.
pub struct StartReport {
    pub reset_reason: &'static str,
    pub flash_bytes: u32,
    pub has_piano: bool,
    pub bank_check: piano_bank::Check,
}

pub struct Piano<'a> {
    pub audio: Audio,
    pub usb: Usb,
    pub keys: KeyScanner,
    pub settings: SavedSettings,
    pub sensor: &'a Vl53l0x<I2cBus>,
    pub watchdog: Watchdog,
    pub report: StartReport,
    /// When this turn of the main loop began.
    pub now_us: u32,
    pub max_loop_us: u32,
    pub key_presses: u32,
    pub volume: u8,
    pub sound: Sound,
    pub hand: HandTracker,
    /// Console test: a hand at this distance, until then.
    pub pretend_hand: Option<(u16, u64)>,
    /// Console: this many more distance readings to print.
    pub show_readings: i32,
    pub pedal_down: bool,
    pub answer: AnswerTime,
    /// Milliseconds of sound received from the PC.
    pub packets: u32,
    /// Since the peaks were reset: milliseconds for which it sent nothing though the speaker was open.
    pub missing: u32,
    packet_us: Option<u32>,

    chosen: Settings, // set on the instrument itself, and remembered
    midi: MidiOut,
    button: Button,
    hand_pedal: HandPedal,
    pedal_by_hand: bool,
    pedal_by_usb: bool, // or by the console
    pc_connected: bool,
    pc_awake: bool,
    usb_bend: BendIn,
    pc_heard: bool, // its sound goes to the speaker
    theremin: Theremin,
    theremin_notes: NoteSet, // sounding now
    theremin_changed: bool,  // a key moved: answer at once
    theremin_us: u32,
}

impl<'a> Piano<'a> {
    pub fn new(
        audio: Audio,
        usb: Usb,
        keys: KeyScanner,
        settings: SavedSettings,
        sensor: &'a Vl53l0x<I2cBus>,
        watchdog: Watchdog,
        report: StartReport,
    ) -> Self {
        let chosen = settings.stored();
        let mut piano = Self {
            audio,
            usb,
            keys,
            settings,
            sensor,
            watchdog,
            report,
            now_us: time::now_us(),
            max_loop_us: 0,
            key_presses: 0,
            volume: DEFAULT_VOLUME,
            sound: Sound::Organ,
            hand: HandTracker::default(),
            pretend_hand: None,
            show_readings: 0,
            pedal_down: false,
            answer: AnswerTime::default(),
            packets: 0,
            missing: 0,
            packet_us: None,
            chosen,
            midi: MidiOut::new(),
            button: Button::default(),
            hand_pedal: HandPedal::default(),
            pedal_by_hand: false,
            pedal_by_usb: false,
            pc_connected: false,
            pc_awake: false,
            usb_bend: BendIn::new(),
            pc_heard: false,
            theremin: Theremin::new(),
            theremin_notes: NoteSet::EMPTY,
            theremin_changed: false,
            theremin_us: 0,
        };
        piano.set_volume(chosen.volume.max(QUIETEST_START).into());
        piano.select_sound(chosen.sound);
        piano
    }

    /// `time_us`: when the key moved, or 0.
    pub fn note(&mut self, note: u8, down: bool, source: u8, time_us: u32) {
        let event =
            if down { SynthEvent::NoteOn { note, source } } else { SynthEvent::NoteOff { note, source } };
        self.audio.send_timed(event, time_us);
    }

    // ---- Keys and button ---------------------------------------------------

    pub fn poll_keys(&mut self) {
        while let Some(event) = self.keys.pop() {
            self.on_key(event);
        }
        match self.button.update(gpio::is_low(BUTTON_PIN), self.now_us) {
            Some(ButtonEvent::Tap) => {
                self.next_sound();
                self.remember_sound();
            }
            Some(ButtonEvent::Hold) => self.panic(),
            None => {}
        }
    }

    fn on_key(&mut self, event: KeyEvent) {
        if event.down && self.button.pressed() && self.shift_key(event.note) {
            self.button.use_as_shift();
            return;
        }
        // Releases always pass, so a note held before GP13 still ends. Releasing a key that only
        // changed a setting does nothing.
        self.play_key(event.note, event.down, event.time_us);
        self.key_presses += u32::from(event.down);
    }

    /// While GP13 is held, two keys change the volume instead of playing. True if this is one.
    fn shift_key(&mut self, note: u8) -> bool {
        const TOP_KEY: u8 = LOWEST_NOTE + KEY_COUNT as u8 - 1;
        const NEXT_KEY: u8 = TOP_KEY - 1;
        const STEP: i32 = 5;
        let volume = i32::from(self.volume);
        match note {
            TOP_KEY => self.set_volume(volume + STEP),
            NEXT_KEY => self.set_volume(volume - STEP),
            _ => return false,
        }
        self.remember_volume();
        self.audio.send(SynthEvent::Chime(72)); // lets you hear the new level
        true
    }

    pub fn play_key(&mut self, note: u8, down: bool, time_us: u32) {
        if self.sound.follows_hand() {
            // The time of the main loop, as for `update`: a later one would be in its future.
            self.theremin.key(note, down, self.now_us);
            self.theremin_changed = true;
            if down {
                return;
            }
        }
        if self.sound == Sound::Pc && down {
            self.answer.ask(time_us); // the PC makes the sound
        } else {
            // With those sounds, a release still ends a note begun with another sound.
            self.note(note, down, FROM_KEYS, time_us);
        }
        self.midi.note(note, down || self.theremin_notes.has(note));
    }

    // ---- Settings ----------------------------------------------------------

    /// Each sound has its own chime, so you can tell where you are without looking.
    fn select_sound(&mut self, mut sound: Sound) {
        if sound == Sound::Piano && !self.report.has_piano {
            sound = Sound::Organ;
        }
        if self.sound.follows_hand() && sound != self.sound {
            self.sound_theremin(NoteSet::EMPTY);
            self.midi.bend(MidiOut::BEND_CENTRE);
        }
        self.theremin.release_keys();
        self.hand_pedal.lift();
        self.pedal_by_hand = false;
        self.update_pedal();
        self.sound = sound;
        self.audio.send(SynthEvent::SelectSound(sound));
        self.audio.send(SynthEvent::Chime(match sound {
            Sound::Organ => 79,
            Sound::Piano => 72,
            Sound::Theremin => 84,
            Sound::Prisoner => 91,
            Sound::Pc => 96,
        }));
    }

    pub fn next_sound(&mut self) {
        let after = |sound: Sound| Sound::ALL[(sound as usize + 1) % Sound::ALL.len()];
        let mut next = after(self.sound);
        if next == Sound::Piano && !self.report.has_piano {
            next = after(next);
        }
        self.select_sound(next);
    }

    pub fn set_volume(&mut self, volume: i32) {
        self.volume = volume.clamp(0, 100) as u8;
        self.audio.send(SynthEvent::Volume(self.volume));
    }

    // Only what the player sets with the button and keys is remembered. The console, used by the
    // test scripts, changes things until the next start.
    // The time must be that of the main loop: a later one would be in the future for `poll_settings`.
    pub fn remember_volume(&mut self) {
        self.chosen.volume = self.volume;
        self.settings.remember(self.chosen, self.now_us);
    }
    pub fn remember_sound(&mut self) {
        self.chosen.sound = self.sound;
        self.settings.remember(self.chosen, self.now_us);
    }

    /// The piano may be played from the first moment. If its recordings turn out to be damaged, that ends.
    pub fn poll_bank_check(&mut self) {
        if self.report.bank_check.poll() == Some(false) {
            self.report.has_piano = false;
            if self.sound == Sound::Piano {
                self.panic();
                self.select_sound(Sound::Organ);
            }
        }
    }

    pub fn poll_settings(&mut self) {
        let (audio, check) = (&self.audio, &self.report.bank_check);
        // SAFETY: apart from the bank's check, only core 1 reads the flash, and only for notes. While this
        // runs, core 0 sends no events, so once `flash_is_free` it stays free.
        unsafe { self.settings.poll(self.now_us, || !check.running() && audio.flash_is_free()) };
    }

    pub fn panic(&mut self) {
        self.hand_pedal.panic();
        self.pedal_by_hand = false;
        self.pedal_by_usb = false;
        self.update_pedal();
        self.audio.send(SynthEvent::AllOff);
        self.theremin.panic();
        self.theremin_notes = NoteSet::EMPTY;
        self.midi.panic();
    }

    // ---- Hand: sustain pedal, Theremin and Prisoner ------------------------

    pub fn poll_hand(&mut self, reading: Option<DistanceReading>) {
        const REFRESH_US: u32 = 5_000;
        let now_us = self.now_us;
        let fresh = reading.is_some();
        if let Some(mut reading) = reading {
            if self.show_readings > 0 {
                self.show_readings -= 1;
                let DistanceReading { time_us, mm, status, signal, .. } = reading;
                self.usb.print(format_args!("D {} {mm} {status} {signal}\n", time_us / 1000));
            }
            if let Some((mm, until)) = self.pretend_hand {
                (reading.mm, reading.valid) = (mm, true);
                if time::uptime_us() >= until {
                    self.pretend_hand = None;
                }
            }
            self.hand.update(&reading);
        }
        self.hand.tick(now_us);
        if matches!(self.sound, Sound::Piano | Sound::Pc) {
            self.pedal_by_hand = self.hand_pedal.update(&self.hand);
            self.update_pedal();
        }
        if !self.sound.follows_hand() {
            return;
        }
        if !fresh && !self.theremin_changed && now_us.wrapping_sub(self.theremin_us) < REFRESH_US {
            return;
        }
        self.theremin_us = now_us;
        self.theremin_changed = false;
        self.play_theremin(now_us);
    }

    fn play_theremin(&mut self, now_us: u32) {
        const FULL_BEND: i32 = Theremin::RANGE as i32 * 256;
        const CENTRE: i32 = MidiOut::BEND_CENTRE as i32;
        self.theremin.update(&self.hand, now_us);
        let bend = self.theremin.bend();
        self.audio.set_bend(bend);
        let notes = self.theremin.notes();
        if !notes.is_empty() {
            self.midi.bend((CENTRE + i32::from(bend.up) * (CENTRE - 1) / FULL_BEND) as u16);
        }
        self.sound_theremin(notes);
    }

    /// Starts and stops notes so that exactly `wanted` sounds.
    fn sound_theremin(&mut self, wanted: NoteSet) {
        let sounding = self.theremin_notes;
        if wanted == sounding {
            return;
        }
        if sounding.is_empty() {
            self.midi.restate_range();
        }
        // New notes first, so a gliding sound can slide to them from the ones about to end.
        for (notes, down) in [(wanted.without(sounding), true), (sounding.without(wanted), false)] {
            for note in notes.iter() {
                self.note(note, down, FROM_HAND, 0);
                self.midi.note(note, down);
            }
        }
        self.theremin_notes = wanted;
    }

    pub fn set_usb_pedal(&mut self, down: bool) {
        self.pedal_by_usb = down;
        self.update_pedal();
    }

    /// The pedal is down while anyone holds it. Only the hand's part goes out over USB.
    fn update_pedal(&mut self) {
        self.midi.pedal(self.pedal_by_hand);
        let down = self.pedal_by_hand || self.pedal_by_usb;
        if down != self.pedal_down {
            self.pedal_down = down;
            self.audio.send(SynthEvent::Pedal(down));
        }
    }

    // ---- USB-MIDI ----------------------------------------------------------

    /// Ends whatever the PC holds.
    fn let_go_usb(&mut self) {
        self.audio.send(SynthEvent::LetGo(FROM_USB));
        self.set_usb_pedal(false);
        self.usb_bend = BendIn::new();
        self.audio.send(SynthEvent::UsbBend(0));
    }

    pub fn poll_midi(&mut self) {
        let (connected, awake) = (self.usb.mounted(), self.usb.awake());
        if connected && !self.pc_connected {
            self.midi.new_pc();
        }
        if self.pc_awake && !awake {
            self.let_go_usb(); // it can no longer do so itself
        }
        (self.pc_connected, self.pc_awake) = (connected, awake);
        // With no room for more, the PC has to wait. Losing an event could leave the pedal down.
        while self.audio.has_room()
            && let Some([_, status, first, second]) = self.usb.read_midi()
        {
            let bend = match status & 0xF0 {
                0xB0 => self.usb_bend.controller(first, second),
                0xE0 => Some(self.usb_bend.wheel(first, second)),
                _ => None,
            };
            if let Some(up) = bend {
                self.audio.send(SynthEvent::UsbBend(up));
            }
            match (status & 0xF0, first) {
                (0x90, note) if second != 0 => {
                    // In that mode a program that sends the keys back would double its own sound.
                    if self.sound != Sound::Pc {
                        self.audio.send(SynthEvent::UsbNote { note, velocity: second });
                    }
                }
                (0x80 | 0x90, note) => self.note(note, false, FROM_USB, 0),
                // Likewise its echo of the hand's pedal. If that program then ends, nobody would lift it.
                (0xB0, 64) => self.set_usb_pedal(second >= 64 && self.sound != Sound::Pc),
                (0xB0, 121) => self.set_usb_pedal(false), // reset all controllers
                (0xB0, 120) => self.let_go_usb(),
                // All notes off. The mode messages after it mean the same. Never the player's own notes.
                (0xB0, 123..=127) => self.audio.send(SynthEvent::LetGo(FROM_USB)),
                _ => {}
            }
        }
        let usb = &mut self.usb;
        self.midi.flush(|packet| usb.send_midi(packet));
    }

    // ---- The PC's sound ----------------------------------------------------

    pub fn poll_pc_sound(&mut self) {
        let heard = self.sound == Sound::Pc && self.usb.speaker_open();
        if heard != self.pc_heard {
            self.pc_heard = heard;
            self.audio.new_pc_session(heard);
        }
        if !self.usb.speaker_open() {
            self.packet_us = None;
        }
        // Taken in any mode, so that nothing old is waiting when it is wanted.
        let mut packet = [0; SPEAKER_FRAMES];
        while let Some(samples) = self.usb.read_speaker(&mut packet) {
            self.packets = self.packets.wrapping_add(1);
            // One a millisecond, give or take the time that this loop takes for a turn.
            let now_us = time::now_us();
            if let Some(before_us) = self.packet_us.replace(now_us) {
                const PAUSE_US: u32 = 100_000; // a program that stops for a while without closing, or a PC that slept
                let since_us = now_us.wrapping_sub(before_us);
                if since_us < PAUSE_US {
                    self.missing += (since_us + 500).saturating_sub(1_000) / 1_000;
                }
            }
            if heard {
                self.audio.send_pc_sound(samples);
                self.answer.listen(samples);
            }
        }
    }
}

/// Measures how long the PC takes to answer a key with sound: from the key's movement until the sound
/// reaches the amplifier. Only for a key pressed in silence, as otherwise nobody could tell the two apart.
#[derive(Default)]
pub struct AnswerTime {
    asked_us: Option<u32>,
    loud_us: u32,
    pub last_us: u32,
    pub longest_us: u32,
}

impl AnswerTime {
    /// 1% of full scale, above the noise and reverb that a program may leave.
    const LOUD: u16 = 328;

    fn ask(&mut self, time_us: u32) {
        const SILENCE_US: u32 = 200_000;
        // Not `time_us`: a packet may have been looked at since.
        let silent = time::now_us().wrapping_sub(self.loud_us) > SILENCE_US;
        if time_us != 0 && self.asked_us.is_none() && silent {
            self.asked_us = Some(time_us);
        }
    }

    fn listen(&mut self, samples: &[i16]) {
        const PATIENCE_US: u32 = 1_000_000;
        let now_us = time::now_us();
        // First: the speaker may have been closed since that key.
        self.asked_us.take_if(|asked_us| now_us.wrapping_sub(*asked_us) > PATIENCE_US);
        if samples.iter().any(|s| s.unsigned_abs() > Self::LOUD) {
            self.loud_us = now_us;
            if let Some(asked_us) = self.asked_us.take() {
                self.last_us = now_us.wrapping_sub(asked_us) + STATS.pc.delay_us.load(Relaxed);
                self.longest_us = self.longest_us.max(self.last_us);
            }
        }
    }
}
