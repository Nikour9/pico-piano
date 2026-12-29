//! A bank of recorded notes, read in place from flash. Built by tools/piano/bank.py.

use core::mem::size_of;
use core::slice;

/// One recording and the keys it serves. After `loop_start` the sound repeats for ever while the
/// synth fades it by `tail_decay`, which continues the natural decay.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SampleZone {
    pub low_note: u8,
    pub high_note: u8,
    pub root_note: u8,
    /// Stored at 48 kHz divided by this.
    pub rate_divider: u8,
    /// First frame, counted from the start of the audio data.
    pub start: u32,
    /// Relative to `start`.
    pub loop_start: u32,
    pub loop_frames: u32,
    /// Q15 per block, once inside the loop.
    pub tail_decay: i32,
    /// Q15 per block, damper on the string.
    pub release: i32,
}
const _: () = assert!(size_of::<SampleZone>() == 24);

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SampleBankHeader {
    pub magic: u32,
    /// Header, zones and audio.
    pub total_bytes: u32,
    /// Of everything after this header.
    pub crc32: u32,
    pub zone_count: u32,
}
const HEADER_WORDS: usize = size_of::<SampleBankHeader>() / 4;
const ZONE_WORDS: usize = size_of::<SampleZone>() / 4;

impl SampleBankHeader {
    pub const MAGIC: u32 = 0x3142_5050; // "PPB1"
}

/// Frames stored past each loop end, so a block never has to stop at the seam.
pub const LOOP_OVERRUN: usize = 160;

#[derive(Clone, Copy)]
pub struct SampleBank {
    header: SampleBankHeader,
    zones: &'static [SampleZone],
    audio: &'static [i16],
}

impl SampleBank {
    /// `None` if the data is not a bank, or claims to be longer than it is.
    pub fn open(data: &'static [u32]) -> Option<Self> {
        let &[magic, total_bytes, crc32, zone_count, ..] = data else { return None };
        let header = SampleBankHeader { magic, total_bytes, crc32, zone_count };
        let words = total_bytes as usize / 4;
        if magic != SampleBankHeader::MAGIC || total_bytes as usize > size_of_val(data) {
            return None;
        }
        if zone_count == 0 || zone_count > 128 {
            return None;
        }
        let audio_at = HEADER_WORDS + zone_count as usize * ZONE_WORDS;
        let zones = data.get(HEADER_WORDS..audio_at)?;
        let audio = data.get(audio_at..words)?;
        // SAFETY: both views cover exactly the checked slices, words are aligned enough for either type,
        // and every bit pattern is a valid SampleZone or i16.
        let (zones, audio) = unsafe {
            (
                slice::from_raw_parts(zones.as_ptr().cast::<SampleZone>(), zone_count as usize),
                slice::from_raw_parts(audio.as_ptr().cast::<i16>(), audio.len() * 2),
            )
        };
        Some(Self { header, zones, audio })
    }

    pub fn header(&self) -> &SampleBankHeader {
        &self.header
    }

    /// Nearest zone, so notes from the computer outside the keyboard still sound.
    pub fn zone_for(&self, note: u8) -> Option<&'static SampleZone> {
        self.zones.iter().find(|z| note <= z.high_note).or(self.zones.last())
    }

    /// The next `N` frames of a zone's recording from `position`, or `None` if the bank ends before that.
    #[inline]
    pub fn window<const N: usize>(&self, zone: &SampleZone, position: u32) -> Option<&'static [i16; N]> {
        self.audio.get((zone.start as usize).checked_add(position as usize)?..)?.first_chunk()
    }
}
