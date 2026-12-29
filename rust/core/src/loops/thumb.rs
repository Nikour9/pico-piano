//! The loops in assembly, for the board. Each gives the same results as its namesake in `plain`, down to
//! the way a sum wraps.
//!
//! This processor computes only in r0 to r7. What a loop adds once per sample lives in r8 and up, where
//! `add` still reaches it in one cycle. Loads and stores take two cycles, `ldm` and `stm` one plus one per
//! register, all else one.

use core::{arch::naked_asm, mem::offset_of};

use super::*;
use crate::synth::Synth;
use crate::tables::{self, TABLE_SIZE, pack};

/// Passes written out one after the other before a loop looks whether it is done.
const UNROLL: usize = 16;
const _: () = assert!(BLOCK_FRAMES.is_multiple_of(UNROLL));
// `movs` takes numbers up to here.
const _: () = assert!(BLOCK_FRAMES <= 255);

/// A waveform in the form that `table` reads.
pub struct Wave {
    /// `TABLE_SIZE` packed entries.
    entries: &'static [u32],
    /// Log2 of the bytes from one entry to the next.
    shift: u32,
}

impl Wave {
    const fn new(entries: &'static [u32], shift: u32) -> Self {
        assert!(entries.len() * 4 == TABLE_SIZE << shift);
        Self { entries, shift }
    }
}

/// The sine and the overtones side by side, because `partials` reads both at the same phase.
static TONES: [[u32; 2]; TABLE_SIZE] = {
    let (sine, overtones) = (pack(&tables::SINE), pack(&tables::OVERTONES));
    let mut tones = [[0; 2]; TABLE_SIZE];
    let mut i = 0;
    while i < TABLE_SIZE {
        tones[i] = [sine[i], overtones[i]];
        i += 1;
    }
    tones
};
pub static SINE: Wave = Wave::new(TONES.as_flattened(), 3);
pub static ORGAN: Wave = Wave::new(&pack(&tables::ORGAN), 2);
pub static THEREMIN: Wave = Wave::new(&pack(&tables::THEREMIN), 2);

pub fn table(run: &mut TableRun, wave: &Wave, bus: &mut Bus) {
    // SAFETY: the loop reads entries 0 to `TABLE_SIZE - 1`, and the whole of `bus` and `run`.
    unsafe { table_loop(run, wave.entries.as_ptr(), bus, wave.shift) }
}

/// 20 cycles per sample. See `tables::pack` for how a table is read.
#[unsafe(naked)]
unsafe extern "C" fn table_loop(run: *mut TableRun, entries: *const u32, bus: *mut Bus, shift: u32) {
    // r0 phase, inverted    r1 entries    r2 bus    r3 amp    r7 shift
    // r8 -step    r9 -step_slope    r12 slope    lr end of the bus
    naked_asm!(
        "push {{r0, r4, r5, r6, r7, lr}}",
        "mov r4, r8",
        "mov r5, r9",
        "push {{r4, r5}}",
        "mov r7, r3",
        "movs r3, #{frames}",
        "lsls r3, r3, #2",
        "add r3, r2",
        "mov lr, r3",
        "ldmia r0!, {{r3, r4, r5, r6}}",
        "ldr r0, [r0]",
        "mov r12, r0",
        "mvns r0, r3", // steps are taken away from the inverted phase
        "rsbs r4, r4, #0",
        "mov r8, r4",
        "rsbs r5, r5, #0",
        "mov r9, r5",
        "mov r3, r6",
        "2:",
        ".rept {unroll}",
        "lsrs r4, r0, #21", // the entry
        "lsls r4, r4, r7",
        "ldr r4, [r1, r4]",
        "asrs r5, r0, #6", // the reading, r4
        "sxth r6, r4",
        "muls r6, r5, r6",
        "adds r4, r4, r6",
        "asrs r4, r4, #16",
        "asrs r6, r3, #9", // times the level
        "muls r4, r6, r4",
        "asrs r4, r4, #15",
        "ldr r6, [r2]",
        "adds r6, r6, r4",
        "stmia r2!, {{r6}}",
        "add r0, r8",
        "add r8, r9",
        "add r3, r12",
        ".endr",
        "cmp r2, lr",
        "beq 3f",
        "b 2b", // too far for a condition
        "3:",
        "pop {{r2, r3}}",
        "mov r8, r2",
        "mov r9, r3",
        "pop {{r1}}",
        "mvns r0, r0",
        "str r0, [r1, #{phase}]",
        "str r4, [r1, #{last}]",
        "pop {{r4, r5, r6, r7, pc}}",
        frames = const BLOCK_FRAMES,
        unroll = const UNROLL,
        phase = const offset_of!(TableRun, phase),
        last = const offset_of!(TableRun, last),
    )
}

pub fn sample(run: &mut SampleRun, window: &[i16; WINDOW], bus: &mut Bus) {
    // As promised by whoever fills `run`. It keeps the loop inside the window.
    run.offset &= 0xFFFF;
    run.step = run.step.min(MAX_SAMPLE_STEP);
    // SAFETY: the last frame read is number 1 + (offset + step * (BLOCK_FRAMES - 1)) >> 16, below `WINDOW`.
    unsafe { sample_loop(run, window, bus) }
}

/// 22 cycles per sample.
#[unsafe(naked)]
unsafe extern "C" fn sample_loop(run: *mut SampleRun, window: *const [i16; WINDOW], bus: *mut Bus) {
    // r0 offset    r1 window    r2 bus    r3 amp    r7 window, one frame on
    // r8 step    r12 slope    lr end of the bus
    naked_asm!(
        "push {{r0, r4, r5, r6, r7, lr}}",
        "mov r4, r8",
        "push {{r4}}",
        "adds r7, r1, #2",
        "movs r3, #{frames}",
        "lsls r3, r3, #2",
        "add r3, r2",
        "mov lr, r3",
        "ldmia r0!, {{r3, r4, r5, r6}}",
        "mov r0, r3",
        "mov r8, r4",
        "mov r3, r5",
        "mov r12, r6",
        "2:",
        ".rept {unroll}",
        "lsrs r6, r0, #16", // two frames next to each other
        "lsls r6, r6, #1",
        "ldrsh r4, [r1, r6]",
        "ldrsh r5, [r7, r6]",
        "lsls r6, r0, #16", // the fraction, Q14
        "lsrs r6, r6, #18",
        "subs r5, r5, r4",
        "muls r5, r6, r5",
        "asrs r5, r5, #14",
        "adds r4, r4, r5",
        "asrs r6, r3, #9", // times the level
        "muls r4, r6, r4",
        "asrs r4, r4, #15",
        "ldr r6, [r2]",
        "adds r6, r6, r4",
        "stmia r2!, {{r6}}",
        "add r0, r8",
        "add r3, r12",
        ".endr",
        "cmp r2, lr",
        "beq 3f",
        "b 2b",
        "3:",
        "pop {{r1, r2}}",
        "mov r8, r1",
        "str r0, [r2, #{offset}]",
        "str r4, [r2, #{last}]",
        "pop {{r4, r5, r6, r7, pc}}",
        frames = const BLOCK_FRAMES,
        unroll = const UNROLL,
        offset = const offset_of!(SampleRun, offset),
        last = const offset_of!(SampleRun, last),
    )
}

pub fn partials(run: &mut PartialsRun, bus: &mut Bus) {
    // SAFETY: the loop reads pairs 0 to `TABLE_SIZE - 1`, and the whole of `bus` and `run`.
    unsafe { partials_loop(run, bus, &TONES) }
}

/// 48 cycles per sample.
#[unsafe(naked)]
unsafe extern "C" fn partials_loop(
    run: *mut PartialsRun,
    bus: *mut Bus,
    tones: *const [[u32; 2]; TABLE_SIZE],
) {
    // r0 phase, inverted    r1 bus    r3 sum    r6, r7, lr levels
    // r8 tones    r9 -step    r10 -step_slope    r11, r12, [sp] slopes    [sp, #4] end of the bus
    naked_asm!(
        "push {{r4, r5, r6, r7, lr}}",
        "mov r4, r8",
        "mov r5, r9",
        "mov r6, r10",
        "mov r7, r11",
        "push {{r0, r4, r5, r6, r7}}",
        "sub sp, #8",
        "mov r8, r2",
        "movs r2, #{frames}",
        "lsls r2, r2, #2",
        "add r2, r1",
        "str r2, [sp, #4]",
        "ldmia r0!, {{r2, r3, r4}}",
        "rsbs r3, r3, #0",
        "mov r9, r3",
        "rsbs r4, r4, #0",
        "mov r10, r4",
        "ldmia r0!, {{r3, r4, r5}}",
        "mov r6, r3",
        "mov r7, r4",
        "mov lr, r5",
        "ldmia r0!, {{r3, r4, r5}}",
        "mov r11, r3",
        "mov r12, r4",
        "str r5, [sp]",
        "mvns r0, r2", // steps are taken away from the inverted phase
        "2:",
        ".rept {unroll}",
        "lsrs r2, r0, #21", // sine and overtones
        "lsls r2, r2, #3",
        "add r2, r8",
        "ldmia r2!, {{r3, r4}}",
        "asrs r5, r0, #6",
        "sxth r2, r3", // the fundamental
        "muls r2, r5, r2",
        "adds r3, r3, r2",
        "asrs r3, r3, #16",
        "asrs r2, r6, #13",
        "muls r3, r2, r3",
        "add r6, r11",
        "sxth r2, r4", // the rest
        "muls r2, r5, r2",
        "adds r4, r4, r2",
        "asrs r4, r4, #16",
        "mov r2, lr",
        "asrs r2, r2, #13",
        "muls r4, r2, r4",
        "ldr r2, [sp]",
        "add lr, r2",
        "adds r3, r3, r4",
        "adds r5, r0, r0", // twice the phase. Inverted, its lowest bit would be set, but nothing reads that
        "lsrs r2, r5, #21",
        "lsls r2, r2, #3",
        "add r2, r8",
        "ldr r4, [r2]",
        "asrs r5, r5, #6",
        "sxth r2, r4", // the second
        "muls r2, r5, r2",
        "adds r4, r4, r2",
        "asrs r4, r4, #16",
        "asrs r2, r7, #13",
        "muls r4, r2, r4",
        "add r7, r12",
        "adds r3, r3, r4",
        "asrs r3, r3, #15",
        "ldr r2, [r1]",
        "adds r2, r2, r3",
        "stmia r1!, {{r2}}",
        "add r0, r9",
        "add r9, r10",
        ".endr",
        "ldr r2, [sp, #4]",
        "cmp r1, r2",
        "beq 3f",
        "b 2b",
        "3:",
        "add sp, #8",
        "pop {{r1, r4, r5, r6, r7}}",
        "mov r8, r4",
        "mov r9, r5",
        "mov r10, r6",
        "mov r11, r7",
        "mvns r0, r0",
        "str r0, [r1, #{phase}]",
        "str r3, [r1, #{last}]",
        "pop {{r4, r5, r6, r7, pc}}",
        frames = const BLOCK_FRAMES,
        unroll = const UNROLL,
        phase = const offset_of!(PartialsRun, phase),
        last = const offset_of!(PartialsRun, last),
    )
}

/// Adds the result to `mix`.
pub fn chorus(run: &mut ChorusRun, delay: &mut [i32; DELAY_SIZE], input: &Bus, mix: &mut Bus) {
    // SAFETY: every index into `delay` is cut to 8 bits. The loop uses the whole of the rest.
    unsafe { chorus_loop(run, delay, input, mix) }
    run.position = run.position.wrapping_add(BLOCK_FRAMES as u32);
}

const _: () = assert!(DELAY_SIZE == 1 << 8);

/// 40 cycles per sample.
#[unsafe(naked)]
unsafe extern "C" fn chorus_loop(
    run: *const ChorusRun,
    delay: *mut [i32; DELAY_SIZE],
    input: *const Bus,
    mix: *mut Bus,
) {
    // Positions are kept in the top 8 bits, where they wrap by themselves.
    // r0 input    r1 delay    r2 position    r3 time    r7 mix
    // r8 slope    r9 one position    r10 minus one position    r12 mix    lr end of the input
    naked_asm!(
        "push {{r4, r5, r6, r7, lr}}",
        "mov r4, r8",
        "mov r5, r9",
        "mov r6, r10",
        "push {{r4, r5, r6}}",
        "mov r12, r3",
        "movs r7, #{frames}",
        "lsls r7, r7, #2",
        "add r7, r2",
        "mov lr, r7",
        "ldmia r0!, {{r4, r5, r6}}",
        "mov r0, r2",
        "lsls r2, r4, #24",
        "mov r3, r5",
        "mov r8, r6",
        "movs r4, #1",
        "lsls r4, r4, #24",
        "mov r9, r4",
        "rsbs r4, r4, #0",
        "mov r10, r4",
        "2:",
        "ldmia r0!, {{r4}}",
        "lsrs r5, r2, #24",
        "lsls r5, r5, #2",
        "str r4, [r1, r5]",
        "lsrs r5, r3, #16", // the newer of two old samples, r6
        "lsls r5, r5, #24",
        "subs r5, r2, r5",
        "lsrs r6, r5, #24",
        "lsls r6, r6, #2",
        "ldr r6, [r1, r6]",
        "add r5, r10", // the older one, r5
        "lsrs r5, r5, #24",
        "lsls r5, r5, #2",
        "ldr r5, [r1, r5]",
        "subs r5, r5, r6",
        "lsls r7, r3, #16", // the fraction, Q8
        "lsrs r7, r7, #24",
        "muls r5, r7, r5",
        "asrs r5, r5, #8",
        "adds r5, r5, r6",
        "adds r4, r4, r5", // times 3/4
        "lsls r5, r4, #1",
        "adds r4, r4, r5",
        "asrs r4, r4, #2",
        "mov r7, r12",
        "ldr r5, [r7]",
        "adds r4, r4, r5",
        "stmia r7!, {{r4}}",
        "mov r12, r7",
        "add r3, r8",
        "add r2, r9",
        "cmp r0, lr",
        "bne 2b",
        "pop {{r4, r5, r6}}",
        "mov r8, r4",
        "mov r9, r5",
        "mov r10, r6",
        "pop {{r4, r5, r6, r7, pc}}",
        frames = const BLOCK_FRAMES,
    )
}

pub fn filter(run: &mut FilterRun, bus: &mut Bus) {
    // SAFETY: the loop uses the whole of `bus` and `run`.
    unsafe { filter_loop(run, bus) }
}

/// 33 cycles per sample. Each filter's state is kept 128 higher than in `plain`, which rounds it to the
/// nearest without another addition: `low + 128 += ((x << 8) + 128 - (low + 128)) >> 7`.
#[unsafe(naked)]
unsafe extern "C" fn filter_loop(run: *mut FilterRun, bus: *mut Bus) {
    // r0 bus    r1 volume    r2, r3 the filters    r6 highest    r7 lowest
    // r8 mix limit    r9 minus the mix limit    r10 slope    lr end of the bus
    naked_asm!(
        "push {{r0, r4, r5, r6, r7, lr}}",
        "mov r4, r8",
        "mov r5, r9",
        "mov r6, r10",
        "push {{r4, r5, r6}}",
        "ldr r4, ={mix_limit}",
        "mov r8, r4",
        "rsbs r4, r4, #0",
        "mov r9, r4",
        "movs r4, #{frames}",
        "lsls r4, r4, #2",
        "add r4, r1",
        "mov lr, r4",
        "ldmia r0!, {{r4, r5, r6, r7}}",
        "mov r0, r1",
        "mov r1, r4",
        "mov r10, r5",
        "mov r2, r6",
        "adds r2, #128",
        "mov r3, r7",
        "adds r3, #128",
        "movs r6, #0",
        "movs r7, #0",
        "2:",
        "ldr r4, [r0]",
        "cmp r4, r8",
        "bgt 6f",
        "cmp r4, r9",
        "blt 7f",
        "3:",
        "asrs r5, r1, #12",
        "muls r4, r5, r4",
        "asrs r4, r4, #12",
        "add r1, r10",
        ".irp low, r2, r3",
        "lsls r5, r4, #8",
        "adds r5, #128",
        "subs r5, r5, \\low",
        "asrs r5, r5, #7",
        "adds \\low, \\low, r5",
        "asrs r5, \\low, #8",
        "subs r4, r4, r5",
        ".endr",
        "stmia r0!, {{r4}}",
        "cmp r4, r6",
        "bgt 8f",
        "cmp r4, r7",
        "blt 9f",
        "4:",
        "cmp r0, lr",
        "bne 2b",
        "pop {{r4, r5}}",
        "mov r8, r4",
        "mov r9, r5",
        "pop {{r4, r5}}",
        "mov r10, r4",
        "subs r2, #128",
        "subs r3, #128",
        "str r1, [r5, #{volume}]",
        "adds r5, #{low}",
        "stmia r5!, {{r2, r3, r6, r7}}",
        "pop {{r4, r5, r6, r7, pc}}",
        // Rare turnings, out of the way.
        "6: mov r4, r8",
        "b 3b",
        "7: mov r4, r9",
        "b 3b",
        "8: mov r6, r4",
        "b 4b",
        "9: mov r7, r4",
        "b 4b",
        ".pool",
        frames = const BLOCK_FRAMES,
        mix_limit = const Synth::MIX_LIMIT,
        volume = const offset_of!(FilterRun, volume),
        low = const offset_of!(FilterRun, low),
    )
}

pub fn limit(run: &LimitRun, bus: &Bus, out: &mut [i16; BLOCK_FRAMES]) {
    // SAFETY: the loop uses the whole of `bus`, `out` and `run`.
    unsafe { limit_loop(run, bus, out) }
}

/// 16 cycles per sample.
#[unsafe(naked)]
unsafe extern "C" fn limit_loop(run: *const LimitRun, bus: *const Bus, out: *mut [i16; BLOCK_FRAMES]) {
    // r0 gain    r1 bus    r2 out    r3 slope    r5 ceiling    r6 minus the ceiling    r7 end of the bus
    naked_asm!(
        "push {{r4, r5, r6, r7, lr}}",
        "ldmia r0!, {{r4, r5}}",
        "mov r0, r4",
        "mov r3, r5",
        "ldr r5, ={ceiling}",
        "rsbs r6, r5, #0",
        "movs r7, #{frames}",
        "lsls r7, r7, #2",
        "add r7, r1",
        "mov r12, r7",
        "2:",
        "adds r0, r0, r3",
        "asrs r7, r0, #12",
        "ldmia r1!, {{r4}}",
        "muls r4, r7, r4",
        "asrs r4, r4, #12",
        "cmp r4, r5",
        "bgt 4f",
        "cmp r4, r6",
        "blt 5f",
        "3:",
        "strh r4, [r2]",
        "adds r2, #2",
        "cmp r1, r12",
        "bne 2b",
        "pop {{r4, r5, r6, r7, pc}}",
        "4: mov r4, r5",
        "b 3b",
        "5: mov r4, r6",
        "b 3b",
        ".pool",
        frames = const BLOCK_FRAMES,
        ceiling = const Synth::CEILING,
    )
}
