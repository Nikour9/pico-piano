//! Everything the synth looks up, worked out by the compiler: the board does no floating point for it.

use core::f64::consts::{LN_2, LN_10, TAU};

pub const TABLE_BITS: u32 = 11;
pub const TABLE_SIZE: usize = 1 << TABLE_BITS;
pub const TABLE_PEAK: i32 = 16_000;
/// One more than the size, for interpolation.
pub type Table = [i16; TABLE_SIZE + 1];

pub(crate) const fn sin(x: f64) -> f64 {
    let x = if x > TAU / 2.0 { x - TAU } else { x };
    let (mut term, mut sum, mut n) = (x, x, 1.0);
    while n < 40.0 {
        term *= -x * x / ((n + 1.0) * (n + 2.0));
        sum += term;
        n += 2.0;
    }
    sum
}

const fn exp(x: f64) -> f64 {
    // Halved ten times, so that the series converges at once, then squared back up.
    let x = x / 1024.0;
    let (mut term, mut sum, mut n) = (1.0, 1.0, 1.0);
    while n < 12.0 {
        term *= x / n;
        sum += term;
        n += 1.0;
    }
    let mut i = 0;
    while i < 10 {
        sum *= sum;
        i += 1;
    }
    sum
}

pub(crate) const fn exp_f32(x: f32) -> f32 {
    exp(x as f64) as f32
}
pub(crate) const fn pow10_f32(x: f32) -> f32 {
    exp(x as f64 * LN_10) as f32
}

pub static SINE: Table = SINE_TABLE;
const SINE_TABLE: Table = {
    let mut table = [0; TABLE_SIZE + 1];
    let mut i = 0;
    while i < TABLE_SIZE {
        let angle = TAU as f32 * i as f32 / TABLE_SIZE as f32;
        let x = sin(angle as f64) as f32 * TABLE_PEAK as f32;
        table[i] = if x < 0.0 { x as f64 - 0.5 } else { x as f64 + 0.5 } as i16;
        i += 1;
    }
    // Three values within 0.0003 of a half, as the first firmware's sine function rounded them. They keep
    // this synth sample for sample the same.
    table[592] = 15_520;
    table[593] = 15_508;
    table[1331] = -12_938;
    table
};

/// Phase per sample for each MIDI note, Q32.
pub static NOTE_STEP: [u32; 128] = {
    let mut steps = [0; 128];
    let mut note = 0;
    while note < 128 {
        let hz = 440.0 * exp(((note as f32 - 69.0) / 12.0) as f64 * LN_2) as f32;
        steps[note] = (hz * (4_294_967_296.0 / crate::synth::SAMPLE_RATE as f32)) as u32;
        note += 1;
    }
    steps
};

/// Adds up harmonics, each given as (number, level), and scales the sum to the full range.
const fn mix(tone: &[(usize, i32)]) -> Table {
    let mut sums = [0i32; TABLE_SIZE + 1];
    let (mut i, mut peak) = (0, 1);
    while i <= TABLE_SIZE {
        let mut bar = 0;
        while bar < tone.len() {
            sums[i] += tone[bar].1 * SINE_TABLE[(i * tone[bar].0) % TABLE_SIZE] as i32;
            bar += 1;
        }
        if sums[i].abs() > peak {
            peak = sums[i].abs();
        }
        i += 1;
    }
    let mut table = [0; TABLE_SIZE + 1];
    i = 0;
    while i <= TABLE_SIZE {
        table[i] = (sums[i] as i64 * TABLE_PEAK as i64 / peak as i64) as i16;
        i += 1;
    }
    table
}

/// Drawbars, as harmonics of the 16' pipe one octave below the note. The highest partial of the top key
/// is 8.4 kHz, so one table serves the whole keyboard without aliasing.
pub static ORGAN: Table = mix(&[(1, 5), (3, 3), (2, 8), (4, 6), (6, 3), (8, 3), (16, 1)]);
/// Mostly the fundamental with a few falling harmonics, enough for a small speaker to carry the low
/// notes. The top one stays below 17 kHz at the highest pitch.
pub static THEREMIN: Table = mix(&[(1, 100), (2, 42), (3, 20), (4, 9), (5, 5), (6, 2), (8, 1)]);
/// Partials 3 to 6 keep these proportions on every note of the Prisoner recording.
pub static OVERTONES: Table = mix(&[(3, 1000), (4, 225), (5, 55), (6, 16)]);

/// A table in the form that `loops::thumb` reads. Each word holds an entry and the way to the next one,
/// so that a reading takes one load, one multiplication, and no masks.
pub type Packed = [u32; TABLE_SIZE];

/// With entry `a` at `index`, `d` to the next entry and `f` the fraction in Q15, a reading is
/// `a + (d * f >> 15)`, the same as `(a << 16) + 2 * d * f` shifted down by 16.
///
/// The phase shifted down by 6, as a signed number, is `F = (index << 15) + f`, where `index` counts
/// from -1024. So the reading is also `((a - d * index) << 16) + 2 * d * F`. That needs no fraction cut
/// out of the phase, and whatever does not fit 32 bits cancels.
///
/// The upper half of a word is `a - d * index`. The lower half is `g = -2 * d`, signed, and it borrows
/// from the upper half. Adding `g * !F = -g * F - g` to the whole word also takes `g` out of it again,
/// and leaves exactly the sum above. `!F` comes from keeping the phase inverted, which reverses the order
/// of the table.
pub const fn pack(table: &Table) -> Packed {
    let mut packed = [0; TABLE_SIZE];
    let mut i = 0;
    while i < TABLE_SIZE {
        let index = if i < TABLE_SIZE / 2 { i as i32 } else { i as i32 - TABLE_SIZE as i32 };
        let (a, d) = (table[i] as i32, table[i + 1] as i32 - table[i] as i32);
        assert!(d.abs() < 1 << 14);
        packed[TABLE_SIZE - 1 - i] = (((a - d * index) as u32) << 16).wrapping_add((-2 * d) as u32);
        i += 1;
    }
    packed
}
