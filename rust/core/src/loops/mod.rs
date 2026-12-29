//! The loops that take nearly all of the audio core's time. They run once per sample, most of them for
//! every voice.
//!
//! [`plain`] defines what they do, and does it on a PC. On the board `thumb` gives exactly the same results
//! in less than half the time: it is written in assembly, because the compiler makes little use of half
//! of this processor's registers. `firmware/loops` runs both on the chip and compares them.

pub mod plain;
#[cfg(all(target_arch = "arm", target_os = "none"))]
pub mod thumb;

#[cfg(not(all(target_arch = "arm", target_os = "none")))]
pub use plain::*;
#[cfg(all(target_arch = "arm", target_os = "none"))]
pub use thumb::*;

use crate::synth::BLOCK_FRAMES;

/// One block of a mix.
pub type Bus = [i32; BLOCK_FRAMES];

/// Most frames of a recording that one block can touch.
pub const WINDOW: usize = 2 * BLOCK_FRAMES + 1;
/// Two frames per sample, Q16. Faster, and a block could run past its window.
pub const MAX_SAMPLE_STEP: u32 = 2 << 16;
/// Samples in the chorus's delay line.
pub const DELAY_SIZE: usize = 256;

// What each loop needs to know about one block. Slopes are added after every sample. A loop leaves `phase`
// and the like where the next block goes on, and the latest output in `last`.

/// A voice that reads one table.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TableRun {
    /// One turn through the table is 2^32.
    pub phase: u32,
    pub step: u32,
    pub step_slope: u32,
    pub amp: i32, // Q24
    pub slope: i32,
    pub last: i32,
}

/// A voice that reads a recording.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SampleRun {
    /// Q16 frames from the start of the window, below 1.0 when a block begins.
    pub offset: u32,
    /// At most `MAX_SAMPLE_STEP`.
    pub step: u32,
    pub amp: i32, // Q24
    pub slope: i32,
    pub last: i32,
}

/// The Prisoner's three groups of partials: the fundamental, the second, and the rest.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PartialsRun {
    pub phase: u32,
    pub step: u32,
    pub step_slope: u32,
    /// Level of each group.
    pub level: [i32; 3],
    pub slope: [i32; 3],
    pub last: i32,
}

/// The dry sound plus a delayed copy.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ChorusRun {
    /// Where the next sample goes in the delay line. Only its lowest 8 bits count.
    pub position: u32,
    /// Delay in samples, Q16.
    pub time: i32,
    pub slope: i32,
}

/// Volume, then two high-pass filters in a row.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FilterRun {
    pub volume: i32, // Q24
    pub slope: i32,
    /// What each filter takes away, Q8.
    pub low: [i32; 2],
    /// Highest and lowest sample of the block, or zero.
    pub highest: i32,
    pub lowest: i32,
}

/// The limiter's gain.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LimitRun {
    pub gain: i32, // Q24
    pub slope: i32,
    /// The gain falls no further than this.
    pub lowest: i32,
}
