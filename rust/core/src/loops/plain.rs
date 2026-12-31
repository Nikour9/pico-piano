//! The loops in plain Rust.

use core::iter::zip;

use super::*;
use crate::synth::Synth;
pub use crate::tables::{ORGAN, SINE, THEREMIN};
use crate::tables::{OVERTONES, TABLE_BITS, Table};

/// A waveform in the form that `table` reads.
pub type Wave = Table;

/// A table at a phase, on a straight line between two entries.
#[inline(always)]
pub fn read(table: &Table, phase: u32) -> i32 {
    let at = (phase >> (32 - TABLE_BITS)) as usize;
    let frac = (phase >> (32 - TABLE_BITS - 15) & 0x7FFF) as i32;
    let (a, b) = (i32::from(table[at]), i32::from(table[at + 1]));
    a + (((b - a) * frac) >> 15)
}

// `inline(never)` keeps the loops in functions of their own. Merged into one, they run out of registers and
// every pass goes through the stack.

#[inline(never)]
pub fn table(run: &mut TableRun, wave: &Wave, bus: &mut Bus) {
    let TableRun { mut phase, mut step, step_slope, mut amp, slope, .. } = *run;
    let mut value = 0;
    for out in bus {
        value = (read(wave, phase) * (amp >> 9)) >> 15;
        *out += value;
        phase = phase.wrapping_add(step);
        step = step.wrapping_add(step_slope);
        amp += slope;
    }
    run.phase = phase;
    run.last = value;
}

#[inline(never)]
pub fn sample(run: &mut SampleRun, window: &[i16; WINDOW], bus: &mut Bus) {
    let SampleRun { mut offset, step, mut amp, slope, .. } = *run;
    let mut value = 0;
    for out in bus {
        let at = (offset >> 16) as usize % (WINDOW - 1); // never wraps, and the compiler can see it fits
        let frac = ((offset & 0xFFFF) >> 2) as i32;
        let (a, b) = (i32::from(window[at]), i32::from(window[at + 1]));
        value = ((a + (((b - a) * frac) >> 14)) * (amp >> 9)) >> 15;
        *out += value;
        offset += step;
        amp += slope;
    }
    run.offset = offset;
    run.last = value;
}

#[inline(never)]
pub fn partials(run: &mut PartialsRun, bus: &mut Bus) {
    let PartialsRun { mut phase, mut step, step_slope, level: mut now, slope, .. } = *run;
    let mut value = 0;
    for out in bus {
        value = (read(&SINE, phase) * (now[0] >> 13)
            + read(&SINE, phase.wrapping_mul(2)) * (now[1] >> 13)
            + read(&OVERTONES, phase) * (now[2] >> 13))
            >> 15;
        *out += value;
        phase = phase.wrapping_add(step);
        step = step.wrapping_add(step_slope);
        for i in 0..3 {
            now[i] += slope[i];
        }
    }
    run.phase = phase;
    run.last = value;
}

/// Adds the result to `mix`.
#[inline(never)]
pub fn chorus(run: &mut ChorusRun, delay: &mut [i32; DELAY_SIZE], input: &Bus, mix: &mut Bus) {
    let ChorusRun { position: mut pos, mut time, slope } = *run;
    for (out, s) in zip(mix, input) {
        delay[pos as usize % DELAY_SIZE] = *s;
        let whole = (time >> 16) as u32;
        let frac = time >> 8 & 0xFF;
        let a = delay[pos.wrapping_sub(whole) as usize % DELAY_SIZE];
        let b = delay[pos.wrapping_sub(whole + 1) as usize % DELAY_SIZE];
        let wet = a + (((b - a) * frac) >> 8);
        *out += ((*s + wet) * 3) >> 2;
        time += slope;
        pos = pos.wrapping_add(1);
    }
    run.position = pos;
}

#[inline(never)]
pub fn filter(run: &mut FilterRun, bus: &mut Bus) {
    filter_any(run, bus);
}

/// `filter` for any number of samples.
#[inline(always)]
pub fn filter_any<const N: usize>(run: &mut FilterRun, bus: &mut [i32; N]) {
    const SHIFT: i32 = 7; // 90 Hz: the speaker cannot use what is below it
    let FilterRun { mut volume, slope, low: [mut low_1, mut low_2], .. } = *run;
    let (mut highest, mut lowest) = (0, 0);
    for s in bus {
        let mut x = ((*s).clamp(-Synth::MIX_LIMIT, Synth::MIX_LIMIT) * (volume >> 12)) >> 12;
        volume += slope;
        low_1 += ((x << 8) - low_1) >> SHIFT;
        x -= (low_1 + 128) >> 8; // to the nearest, so that silence is exactly zero
        low_2 += ((x << 8) - low_2) >> SHIFT;
        x -= (low_2 + 128) >> 8;
        *s = x;
        highest = highest.max(x);
        lowest = lowest.min(x);
    }
    *run = FilterRun { volume, slope, low: [low_1, low_2], highest, lowest };
}

#[inline(never)]
pub fn limit(run: &LimitRun, bus: &Bus, out: &mut [i16; BLOCK_FRAMES]) {
    limit_any(run, bus, out);
}

/// `limit` for any number of samples.
#[inline(always)]
pub fn limit_any<const N: usize>(run: &LimitRun, bus: &[i32; N], out: &mut [i16; N]) {
    let LimitRun { mut gain, slope, lowest } = *run;
    for (o, s) in zip(out, bus) {
        gain = (gain + slope).max(lowest);
        let y = (*s * (gain >> 12)) >> 12;
        *o = y.clamp(-Synth::CEILING, Synth::CEILING) as i16;
    }
}
