//! What the instrument remembers without power: a log of small records in its own area of flash. Every
//! save adds a record; nothing is ever overwritten, so a power cut at any moment leaves either the old
//! settings or the new ones.

use crate::synth::{DEFAULT_VOLUME, Sound};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Settings {
    pub volume: u8,
    pub sound: Sound,
}

impl Settings {
    pub const DEFAULT: Self = Self { volume: DEFAULT_VOLUME, sound: Sound::Piano };
}
impl Default for Settings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

pub const AREA_BYTES: u32 = 64 * 1024;
pub const SECTOR_BYTES: u32 = 4096;
pub const RECORD_BYTES: u32 = 16;
pub type RecordBytes = [u8; RECORD_BYTES as usize];

const MAGIC: u32 = 0x3153_5050; // "PPS1"
const SLOTS: u32 = AREA_BYTES / RECORD_BYTES;
const SLOTS_PER_SECTOR: u32 = SECTOR_BYTES / RECORD_BYTES;
const SECTORS: u32 = AREA_BYTES / SECTOR_BYTES;
const BLANK: RecordBytes = [0xFF; RECORD_BYTES as usize];

/// Offsets count from the start of the settings area.
pub trait Flash {
    fn read(&self, offset: u32) -> RecordBytes;
    /// May only turn ones into zeros.
    fn program(&mut self, offset: u32, bytes: &RecordBytes);
    /// One sector, back to all ones.
    fn erase(&mut self, offset: u32);
}

#[derive(Clone, Copy)]
struct Record {
    sequence: u32,
    settings: Settings,
}

impl Record {
    // magic, sequence, volume, sound, two spare bytes, CRC of all that. Little-endian.
    fn to_bytes(self) -> RecordBytes {
        let mut b = [0; RECORD_BYTES as usize];
        b[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        b[4..8].copy_from_slice(&self.sequence.to_le_bytes());
        b[8] = self.settings.volume;
        b[9] = self.settings.sound as u8;
        let crc = crc32(&b[..12]);
        b[12..16].copy_from_slice(&crc.to_le_bytes());
        b
    }
    fn from_bytes(b: &RecordBytes) -> Option<Self> {
        let word = |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
        if word(0) != MAGIC || word(12) != crc32(&b[..12]) || b[8] > 100 {
            return None;
        }
        Some(Self {
            sequence: word(4),
            settings: Settings { volume: b[8], sound: Sound::from_number(b[9])? },
        })
    }
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 != 0 { 0xEDB8_8320 } else { 0 };
        }
    }
    !crc
}

pub struct SettingsStore<F> {
    flash: F,
    sequence: u32,
    next: u32,
    left: u32,
}

impl<F: Flash> SettingsStore<F> {
    pub const fn new(flash: F) -> Self {
        Self { flash, sequence: 0, next: 0, left: 0 }
    }

    /// Finds the newest settings and clears old sectors. Erasing is slow (about 50 ms a sector), so this
    /// is for start-up; `save()` never erases. Sectors take turns, so wear is even.
    pub fn open(&mut self) -> Option<Settings> {
        let mut newest: Option<(u32, Record)> = None;
        for slot in 0..SLOTS {
            if let Some(r) = Record::from_bytes(&self.flash.read(slot * RECORD_BYTES))
                && newest.is_none_or(|(_, best)| r.sequence > best.sequence)
            {
                newest = Some((slot, r));
            }
        }
        let keep = newest.map(|(slot, _)| slot / SLOTS_PER_SECTOR);
        for sector in 0..SECTORS {
            let first = sector * SLOTS_PER_SECTOR;
            if Some(sector) != keep && !(first..first + SLOTS_PER_SECTOR).all(|slot| self.blank(slot)) {
                self.flash.erase(sector * SECTOR_BYTES);
            }
        }

        self.next = 0;
        self.left = SLOTS;
        if let (Some(keep), Some((_, record))) = (keep, newest) {
            self.sequence = record.sequence;
            // After the last used slot of the sector, which may be a record cut short.
            let mut end = (keep + 1) * SLOTS_PER_SECTOR;
            self.left = SLOTS - SLOTS_PER_SECTOR;
            while self.blank(end - 1) {
                end -= 1;
                self.left += 1;
            }
            self.next = end % SLOTS;
        }
        newest.map(|(_, r)| r.settings)
    }

    /// Takes less than a millisecond. False if the flash refused, or if thousands of saves since
    /// power-on have used up the cleared space.
    pub fn save(&mut self, settings: Settings) -> bool {
        let record = Record { sequence: self.sequence.wrapping_add(1), settings };
        let bytes = record.to_bytes();
        for _attempt in 0..3 {
            if self.left == 0 {
                break;
            }
            let offset = self.next * RECORD_BYTES;
            self.next = (self.next + 1) % SLOTS;
            self.left -= 1;
            self.flash.program(offset, &bytes);
            if self.flash.read(offset) == bytes {
                self.sequence = record.sequence;
                return true;
            } // else a worn-out spot: use the next
        }
        false
    }

    /// Since the area was new.
    pub fn saves(&self) -> u32 {
        self.sequence
    }
    /// Saves left before the next start-up.
    pub fn room(&self) -> u32 {
        self.left
    }

    fn blank(&self, slot: u32) -> bool {
        self.flash.read(slot * RECORD_BYTES) == BLANK
    }
}

/// Decides when to save: once the player has stopped changing things, and only if something is
/// different from what is stored.
pub struct SaveTimer {
    stored: Settings,
    wanted: Settings,
    changed_us: u32,
    waiting: bool,
    settled: bool, // stays set, so a long wait for silence cannot wrap the clock
}

impl SaveTimer {
    pub const SETTLE_US: u32 = 1_000_000;

    pub const fn new(stored: Settings) -> Self {
        Self { stored, wanted: stored, changed_us: 0, waiting: false, settled: false }
    }
    pub fn want(&mut self, settings: Settings, now_us: u32) {
        self.wanted = settings;
        self.waiting = self.wanted != self.stored;
        self.changed_us = now_us;
        self.settled = false;
    }
    pub fn due(&mut self, now_us: u32) -> bool {
        self.settled =
            self.waiting && (self.settled || now_us.wrapping_sub(self.changed_us) >= Self::SETTLE_US);
        self.settled
    }
    /// After a failed save the same value is not tried again until the next change.
    pub fn done(&mut self, ok: bool) {
        if ok {
            self.stored = self.wanted;
        }
        self.waiting = false;
        self.settled = false;
    }
    pub fn wanted(&self) -> Settings {
        self.wanted
    }
    pub fn stored(&self) -> Settings {
        self.stored
    }
    pub fn waiting(&self) -> bool {
        self.waiting
    }
}
