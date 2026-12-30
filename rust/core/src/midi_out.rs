//! USB-MIDI output that cannot leave a note stuck.
//!
//! It tracks which notes should sound and which the host was told about, and sends the difference. If
//! the host stops listening, nothing is lost: the difference is sent once it listens again.

use crate::theremin::NoteSet;

pub type Packet = [u8; 4];

pub struct MidiOut {
    want: NoteSet,
    sent: NoteSet,
    panic_step: usize,
    range_step: usize,
    panic_pending: bool,
    want_pedal: bool,
    sent_pedal: bool,
    want_bend: u16,
    sent_bend: u16,
}

const PANIC: [Packet; 4] = [
    [0x0B, 0xB0, 64, 0],      // sustain off
    [0x0B, 0xB0, 123, 0],     // all notes off
    [0x0B, 0xB0, 120, 0],     // all sound off
    [0x0E, 0xE0, 0x00, 0x40], // pitch bend centre
];
const RANGE: [Packet; 5] = [
    [0x0B, 0xB0, 101, 0], // select the bend range...
    [0x0B, 0xB0, 100, 0],
    [0x0B, 0xB0, 6, 12],    // ...12 semitones...
    [0x0B, 0xB0, 101, 127], // ...and let go of it
    [0x0B, 0xB0, 100, 127],
];

impl MidiOut {
    pub const VELOCITY: u8 = 100;
    pub const BEND_CENTRE: u16 = 8192;

    pub const fn new() -> Self {
        Self {
            want: NoteSet::EMPTY,
            sent: NoteSet::EMPTY,
            panic_step: PANIC.len(),
            range_step: 0,
            panic_pending: false,
            want_pedal: false,
            sent_pedal: false,
            want_bend: Self::BEND_CENTRE,
            sent_bend: Self::BEND_CENTRE,
        }
    }

    pub fn note(&mut self, note: u8, down: bool) {
        if down { self.want.add(note) } else { self.want.remove(note) }
    }
    pub fn pedal(&mut self, down: bool) {
        self.want_pedal = down;
    }
    /// Pitch bend, 14 bits. Any bend is preceded by the message that sets its range to one octave,
    /// repeated by `restate_range()` for a program that started listening later.
    pub fn bend(&mut self, value: u16) {
        self.want_bend = value;
    }
    pub fn restate_range(&mut self) {
        self.range_step = 0;
    }

    pub fn panic(&mut self) {
        self.want = NoteSet::EMPTY;
        self.want_pedal = false;
        self.want_bend = Self::BEND_CENTRE;
        self.panic_step = 0;
        self.panic_pending = true;
        self.range_step = 0;
    }
    /// A PC that has just been connected knows nothing yet. It is told only what differs from silence:
    /// Windows can get out of step if messages come before a program listens.
    pub fn new_pc(&mut self) {
        self.sent = NoteSet::EMPTY;
        (self.sent_pedal, self.sent_bend) = (false, Self::BEND_CENTRE);
        self.panic_pending = false;
        self.range_step = 0;
    }

    /// `write` returns false when the USB buffer is full.
    pub fn flush(&mut self, mut write: impl FnMut(Packet) -> bool) {
        // `None` means that the host is not taking any more for now.
        let _ = self.send(&mut |packet| write(packet).then_some(()));
    }

    fn send(&mut self, write: &mut impl FnMut(Packet) -> Option<()>) -> Option<()> {
        if self.panic_pending {
            // Also the notes that are wanted again since: the panic ends them.
            for note in self.sent.iter() {
                write([0x08, 0x80, note, 0])?;
                self.sent.remove(note);
            }
            while let Some(&packet) = PANIC.get(self.panic_step) {
                write(packet)?;
                self.panic_step += 1;
            }
            (self.sent_pedal, self.sent_bend) = (false, Self::BEND_CENTRE);
            self.panic_pending = false;
        }
        // Before the note-offs, so a pedal pressed just as the keys rise still catches them.
        if self.want_pedal != self.sent_pedal {
            write([0x0B, 0xB0, 64, if self.want_pedal { 127 } else { 0 }])?;
            self.sent_pedal = self.want_pedal;
        }
        if self.sent != self.want {
            for note in self.sent.without(self.want).iter() {
                write([0x08, 0x80, note, 0])?;
                self.sent.remove(note);
            }
        }
        // Before new notes, so they start at the right pitch.
        if self.want_bend != self.sent_bend {
            while let Some(&packet) = RANGE.get(self.range_step) {
                write(packet)?;
                self.range_step += 1;
            }
            write([0x0E, 0xE0, (self.want_bend & 0x7F) as u8, (self.want_bend >> 7) as u8])?;
            self.sent_bend = self.want_bend;
        }
        if self.sent != self.want {
            for note in self.want.without(self.sent).iter() {
                write([0x09, 0x90, note, Self::VELOCITY])?;
                self.sent.add(note);
            }
        }
        Some(())
    }
}

impl Default for MidiOut {
    fn default() -> Self {
        Self::new()
    }
}
