//! How the hand and the keys play the theremin.
//!
//! - Every held key sounds. The hand raises all of them together, evenly, up to one octave (near).
//!   The far end of the reach is a wide zone that plays them exactly as they are.
//! - A hand without keys plays whatever was played last, a note or a chord. At first that is middle C.
//! - A hand held still gets a gentle vibrato, except in the far zone. A sound with a vibrato of its own
//!   loses it there too.

use crate::hand_tracker::HandTracker;

/// One bit per MIDI note.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct NoteSet(u128);

impl NoteSet {
    pub const EMPTY: Self = Self(0);

    pub const fn of(notes: &[u8]) -> Self {
        let mut set = 0;
        let mut i = 0;
        while i < notes.len() {
            set |= 1 << (notes[i] & 127);
            i += 1;
        }
        Self(set)
    }
    pub fn add(&mut self, note: u8) {
        self.0 |= 1 << (note & 127);
    }
    pub fn remove(&mut self, note: u8) {
        self.0 &= !(1 << (note & 127));
    }
    pub fn add_all(&mut self, other: Self) {
        self.0 |= other.0;
    }
    pub fn has(&self, note: u8) -> bool {
        self.0 >> (note & 127) & 1 != 0
    }
    pub fn is_empty(&self) -> bool {
        self.0 == 0
    }
    /// The notes in this set that are not in `other`.
    pub fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
    /// Lowest first.
    pub fn iter(self) -> impl Iterator<Item = u8> {
        let mut words = [0u32; 4];
        for (i, word) in words.iter_mut().enumerate() {
            *word = (self.0 >> (32 * i)) as u32;
        }
        (0..4u8).flat_map(move |i| {
            let mut left = words[usize::from(i)];
            core::iter::from_fn(move || {
                (left != 0).then(|| {
                    let bit = left.trailing_zeros() as u8;
                    left &= left - 1;
                    i * 32 + bit
                })
            })
        })
    }
}

/// How far the hand bends the notes. Packs into one word, so the newest value simply replaces the
/// last: nothing can queue up, get lost or arrive half-written.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Bend {
    /// Semitones, Q8.
    pub up: u16,
    /// 255 is a quarter of a semitone each way.
    pub vibrato: u8,
    /// The hand is in the far zone: no vibrato of any kind.
    pub steady: bool,
}

impl Bend {
    pub const fn pack(self) -> u32 {
        (self.steady as u32) << 24 | (self.up as u32) << 8 | self.vibrato as u32
    }
    pub const fn unpack(v: u32) -> Self {
        Self { up: (v >> 8) as u16, vibrato: v as u8, steady: v >> 24 & 1 != 0 }
    }
}

pub struct Theremin {
    held: NoteSet,
    last: NoteSet,
    lifted: NoteSet,
    notes: NoteSet,
    lifted_us: u32,
    pressed_us: u32,
    last_us: u32,
    still_for: f32,
    vibrato: f32,
    blocked: bool,
    steady: bool,
    bend: Bend,
}

impl Theremin {
    /// Semitones.
    pub const RANGE: f32 = 12.0;
    /// From here outwards the notes are not bent.
    pub const PURE_MM: f32 = 360.0;
    pub const FIRST_NOTE: u8 = 60;
    const STILL_SPEED: f32 = 60.0; // mm per second
    const VIBRATO_DELAY: f32 = 0.35;
    const VIBRATO_DEPTH: f32 = 180.0; // about 18 cents each way
    const TOGETHER_US: u32 = 120_000;
    /// With a hand there, a key lifted from a chord sounds this much longer. If the rest of the chord
    /// follows, the note never stops.
    const LINGER_US: u32 = 50_000;

    pub const fn new() -> Self {
        Self {
            held: NoteSet::EMPTY,
            last: NoteSet::of(&[Self::FIRST_NOTE]),
            lifted: NoteSet::EMPTY,
            notes: NoteSet::EMPTY,
            lifted_us: 0,
            pressed_us: 0,
            last_us: 0,
            still_for: 0.0,
            vibrato: 0.0,
            blocked: false,
            steady: false,
            bend: Bend { up: 0, vibrato: 0, steady: false },
        }
    }

    /// `now_us` must not be later than that of the next `update`.
    pub fn key(&mut self, note: u8, down: bool, now_us: u32) {
        if down {
            if self.held.is_empty() {
                self.last = NoteSet::EMPTY;
            }
            self.held.add(note);
            self.last.add(note);
            self.lifted = NoteSet::EMPTY;
            self.pressed_us = now_us;
            return;
        }
        if !self.held.has(note) {
            return;
        }
        self.held.remove(note);
        // Fingers never leave a chord at quite the same moment. Keys let go together stay together as
        // "what was played last"; a key let go on its own is dropped.
        if now_us.wrapping_sub(self.lifted_us) > Self::TOGETHER_US {
            self.lifted = NoteSet::EMPTY;
        }
        self.lifted_us = now_us;
        self.lifted.add(note);
        if self.held.is_empty() {
            self.last.add_all(self.lifted);
        } else {
            self.last.remove(note);
        }
    }
    pub fn release_keys(&mut self) {
        self.held = NoteSet::EMPTY;
        self.lifted = NoteSet::EMPTY;
    }
    /// Silent until the hand has left and every key is up.
    pub fn panic(&mut self) {
        self.blocked = true;
    }

    pub fn update(&mut self, hand: &HandTracker, now_us: u32) {
        let dt = (now_us.wrapping_sub(self.last_us) as f32 * 1e-6).min(0.1);
        self.last_us = now_us;
        if !hand.present() && self.held.is_empty() {
            self.blocked = false;
        }
        let since_lift = now_us.wrapping_sub(self.lifted_us);
        if since_lift > Self::TOGETHER_US {
            self.lifted = NoteSet::EMPTY;
        }
        // Not after a new key: from one note to the next, the old one ends with its key.
        let chord = self.lifted_us.wrapping_sub(self.pressed_us) > Self::TOGETHER_US;
        self.notes = if self.blocked {
            NoteSet::EMPTY
        } else if hand.present() {
            let mut notes = self.last;
            if chord && since_lift < Self::LINGER_US {
                notes.add_all(self.lifted);
            }
            notes
        } else {
            self.held
        };

        let still = hand.present() && hand.mm() < Self::PURE_MM && hand.speed().abs() < Self::STILL_SPEED;
        self.still_for = if still { self.still_for + dt } else { 0.0 };
        let wanted = if self.still_for > Self::VIBRATO_DELAY { 1.0 } else { 0.0 };
        self.vibrato += (wanted - self.vibrato).clamp(-dt / 0.15, dt / 0.6);

        // One centimetre of slack, so a hand resting on the edge does not flicker.
        self.steady =
            hand.present() && hand.mm() >= if self.steady { Self::PURE_MM - 10.0 } else { Self::PURE_MM };

        if self.notes.is_empty() {
            return; // the bend stays, so notes fade at the pitch they had
        }
        let mut up = 0.0;
        if hand.present() {
            const SPAN: f32 = Theremin::PURE_MM - HandTracker::NEAR_MM;
            up = ((Self::PURE_MM - hand.mm()) * (Self::RANGE / SPAN)).clamp(0.0, Self::RANGE);
        }
        self.bend = Bend {
            up: libm::roundf(up * 256.0) as u16,
            vibrato: (self.vibrato * Self::VIBRATO_DEPTH) as u8,
            steady: self.steady,
        };
    }

    /// What should sound now.
    pub fn notes(&self) -> NoteSet {
        self.notes
    }
    pub fn bend(&self) -> Bend {
        self.bend
    }
}

impl Default for Theremin {
    fn default() -> Self {
        Self::new()
    }
}
