//! The echoes of one block in assembly, for the board, with exactly the same results as `Space::echo`.
//!
//! `echo` visits all lines for each pair of frames. But a line is longer than a block, so what a block
//! writes is never read within the same block, and each line can be worked through in one go. Then all it
//! needs stays in registers. First comes what each line gives, then the mixing, then what each line gets.

use core::{arch::naked_asm, iter::zip};

use super::*;

/// Most pairs of frames worked through at a time.
const PAIRS: usize = 32;
const _: () = assert!(PAIRS <= LENGTH[0] as usize);
/// Echoes of one moment, one from each line.
type Row = [i32; LINES];

impl Space {
    #[inline(never)]
    pub(super) fn echo_thumb<const N: usize>(&mut self, input: &[i32; N], out: &mut [i32; N]) -> bool {
        let mut loud = false;
        for (input, out) in zip(input.chunks(2 * PAIRS), out.chunks_mut(2 * PAIRS)) {
            let count = input.len() / 2;
            let mut sums = [0; PAIRS];
            let mut echoes = [[0; LINES]; PAIRS];
            for i in 0..LINES {
                let line = &self.line[usize::from(START[i])..][..usize::from(LENGTH[i])];
                let (mut done, mut at) = (0, usize::from(self.at[i]));
                while done < count {
                    let n = (count - done).min(line.len() - at);
                    let (sums, echoes) = (&mut sums[done..done + n], &mut echoes[done..done + n]);
                    self.damped[i] = listen(&line[at..at + n], sums, echoes, i, self.damped[i]);
                    done += n;
                    at = 0; // if there is more, the line has come to its end
                }
            }
            mix(&mut echoes[..count], input);
            const HALF: usize = LINES / 2;
            for i in 0..HALF {
                let (low, high) = self.line.split_at_mut(usize::from(START[i + HALF]));
                let low = &mut low[usize::from(START[i])..][..usize::from(LENGTH[i])];
                let high = &mut high[..usize::from(LENGTH[i + HALF])];
                let (mut a, mut b) = (usize::from(self.at[i]), usize::from(self.at[i + HALF]));
                let mut done = 0;
                while done < count {
                    let n = (count - done).min(low.len() - a).min(high.len() - b);
                    let (low_part, high_part) = (&mut low[a..a + n], &mut high[b..b + n]);
                    feed(&echoes[done..done + n], i, low_part, high_part);
                    // Finds one at once, unless the room is about to fall silent.
                    loud = loud || low_part.iter().chain(&*high_part).any(|w| w.abs() > QUIET);
                    done += n;
                    a = if a + n == low.len() { 0 } else { a + n };
                    b = if b + n == high.len() { 0 } else { b + n };
                }
                self.at[i] = a as u16;
                self.at[i + HALF] = b as u16;
            }
            self.last = answer(&sums[..count], out, self.last);
        }
        loud
    }
}

#[repr(C)]
struct ListenArgs {
    line: *const i32,
    sums: *mut i32,
    echoes: *mut i32,
    damped: i32,
    gain: i32,
    damping: i32,
}

/// Damps what comes out of a line and puts it into its column of `echoes`. Returns the new state of the
/// damping. Each sum becomes the line's value minus the sum so far. After all eight lines that is minus the
/// sum with alternating signs that `echo` makes.
fn listen(line: &[i32], sums: &mut [i32], echoes: &mut [Row], i: usize, damped: i32) -> i32 {
    let count = line.len();
    assert!(count <= PAIRS && sums.len() == count && echoes.len() == count && i < LINES);
    let echoes = echoes.as_mut_ptr().cast::<i32>().wrapping_add(i);
    let (line, sums) = (line.as_ptr(), sums.as_mut_ptr());
    let args = ListenArgs { line, sums, echoes, damped, gain: GAIN[i], damping: DAMPING };
    // SAFETY: as just checked, there are `count` of everything.
    unsafe { listen_loop(&args, count) }
}

/// 21 cycles per pair of frames.
#[unsafe(naked)]
unsafe extern "C" fn listen_loop(args: *const ListenArgs, count: usize) -> i32 {
    // r1 line    r2 sums    r3 echoes    r4 damped    r5 gain    r6 damping    r8 4095
    // To divide by 4096 towards zero, 4095 is added to a negative number before the shift.
    naked_asm!(
        "push {{r4, r5, r6, r7, lr}}",
        "mov r4, r8",
        "push {{r4}}",
        "movs r7, #{pairs}", // all passes are written out. The jump leaves out those that are too many
        "subs r7, r7, r1",
        "ldr r6, 6f",
        "muls r7, r6, r7",
        "movs r4, #255",
        "lsls r4, r4, #4",
        "adds r4, #15",
        "mov r8, r4",
        "ldmia r0!, {{r1, r2, r3, r4, r5, r6}}",
        "adr r0, 2f",
        "adds r0, r0, r7",
        "mov pc, r0",
        ".balign 4",
        "6: .long (5f - 2f) / {pairs}", // bytes in one pass
        "2:",
        ".rept {pairs}",
        "ldmia r1!, {{r0}}",
        "ldr r7, [r2]",
        "subs r7, r0, r7",
        "stmia r2!, {{r7}}",
        "subs r0, r0, r4",
        "muls r0, r6, r0",
        "bpl 3f",
        "add r0, r8",
        "3: asrs r0, r0, #12",
        "adds r4, r4, r0",
        "mov r7, r4",
        "muls r7, r5, r7",
        "bpl 4f",
        "add r7, r8",
        "4: asrs r7, r7, #12",
        "str r7, [r3]",
        "adds r3, #{row_bytes}",
        ".endr",
        "5:",
        "mov r0, r4",
        "pop {{r1}}",
        "mov r8, r1",
        "pop {{r4, r5, r6, r7, pc}}",
        pairs = const PAIRS,
        row_bytes = const size_of::<Row>(),
    )
}

/// Adds the input to each row and mixes the lines, except for the last step, which `feed` does.
///
/// In `echo` the input enters every line after the mixing, with a minus where bit 1 of the line's number is
/// set. The mixing spreads echo 2 in just that way, so adding the input to echo 2 before it does the same.
fn mix(echoes: &mut [Row], input: &[i32]) {
    assert!(input.len() == 2 * echoes.len() && !input.is_empty());
    // SAFETY: as just checked, there are two frames for each row.
    unsafe { mix_loop(echoes.as_mut_ptr(), input.as_ptr(), input.as_ptr().add(input.len()), INPUT_LIMIT) }
}

/// 55 cycles per pair of frames.
#[unsafe(naked)]
unsafe extern "C" fn mix_loop(echoes: *mut Row, input: *const i32, end: *const i32, limit: i32) {
    // r0 echoes    r1 input    r8 limit    r9 minus the limit    r12 end of the input
    naked_asm!(
        "push {{r4, r5, r6, r7, lr}}",
        "mov r4, r8",
        "mov r5, r9",
        "push {{r4, r5}}",
        "mov r12, r2",
        "mov r8, r3",
        "rsbs r3, r3, #0",
        "mov r9, r3",
        "2:",
        "ldmia r1!, {{r2, r3}}",
        "adds r2, r2, r3",
        "bpl 3f",
        "adds r2, #7", // to divide by 8 towards zero
        "3: asrs r2, r2, #3",
        "cmp r2, r8",
        "bgt 6f",
        "cmp r2, r9",
        "blt 7f",
        "4:",
        ".irp has_input, 1, 0", // the first four lines, then the others
        "ldmia r0!, {{r4, r5, r6, r7}}",
        ".if \\has_input",
        "adds r6, r6, r2",
        ".endif",
        "adds r2, r4, r5",
        "subs r4, r4, r5",
        "adds r3, r6, r7",
        "subs r6, r6, r7",
        "subs r7, r4, r6",
        "adds r4, r4, r6",
        "subs r6, r2, r3",
        "adds r2, r2, r3",
        "subs r0, #16",
        "stmia r0!, {{r2, r4, r6, r7}}",
        ".endr",
        "cmp r1, r12",
        "bne 2b",
        "pop {{r4, r5}}",
        "mov r8, r4",
        "mov r9, r5",
        "pop {{r4, r5, r6, r7, pc}}",
        "6: mov r2, r8",
        "b 4b",
        "7: mov r2, r9",
        "b 4b",
    )
}

/// The last step of the mixing, for lines `i` and `i + 4`, whose sum and difference go into the lines.
fn feed(echoes: &[Row], i: usize, low: &mut [i32], high: &mut [i32]) {
    let count = echoes.len();
    assert!(count <= PAIRS && low.len() == count && high.len() == count && i < LINES / 2);
    let echoes = echoes.as_ptr().cast::<i32>().wrapping_add(i);
    // SAFETY: as just checked, there are `count` of everything.
    unsafe { feed_loop(echoes, low.as_mut_ptr(), high.as_mut_ptr(), count) }
}

/// 11 cycles per pair of frames.
#[unsafe(naked)]
unsafe extern "C" fn feed_loop(echoes: *const i32, low: *mut i32, high: *mut i32, count: usize) {
    // r0 echoes    r1, r2 lines
    naked_asm!(
        "push {{r4, r5, lr}}",
        "movs r5, #{pairs}", // as in `listen_loop`
        "subs r5, r5, r3",
        "ldr r4, 6f",
        "muls r5, r4, r5",
        "adr r3, 2f",
        "adds r3, r3, r5",
        "mov pc, r3",
        ".balign 4",
        "6: .long (5f - 2f) / {pairs}",
        "2:",
        ".rept {pairs}",
        "ldr r3, [r0]",
        "ldr r4, [r0, #{half_row}]",
        "adds r0, #{row_bytes}",
        "adds r5, r3, r4",
        "subs r3, r3, r4",
        "stmia r1!, {{r5}}",
        "stmia r2!, {{r3}}",
        ".endr",
        "5:",
        "pop {{r4, r5, pc}}",
        pairs = const PAIRS,
        half_row = const size_of::<Row>() / 2,
        row_bytes = const size_of::<Row>(),
    )
}

/// Adds the room's answer to `out`, two frames for each sum. `last` is what the frame before got, and the
/// result is what the last one got.
fn answer(sums: &[i32], out: &mut [i32], last: i32) -> i32 {
    assert!(out.len() == 2 * sums.len() && !out.is_empty());
    let end = out.as_mut_ptr_range().end;
    // SAFETY: as just checked, there are two frames for each sum.
    unsafe { answer_loop(sums.as_ptr(), out.as_mut_ptr(), end, last) }
}

/// 25 cycles per pair of frames. Each sum comes with the opposite sign, see `listen`.
#[unsafe(naked)]
unsafe extern "C" fn answer_loop(sums: *const i32, out: *mut i32, end: *const i32, last: i32) -> i32 {
    // r0 sums    r1 out    r2 its end    r3 last
    naked_asm!(
        "push {{r4, r5, r6, lr}}",
        "2:",
        "ldmia r0!, {{r4}}",
        "rsbs r4, r4, #0",
        "lsls r5, r4, #2",
        "adds r4, r4, r5",
        "bpl 3f",
        "adds r4, #31", // to divide by 32 towards zero
        "3: asrs r4, r4, #5",
        "adds r3, r3, r4", // halfway between the last and this one
        "bpl 4f",
        "adds r3, #1",
        "4: asrs r3, r3, #1",
        "ldr r5, [r1]",
        "ldr r6, [r1, #4]",
        "adds r5, r5, r3",
        "adds r6, r6, r4",
        "stmia r1!, {{r5, r6}}",
        "mov r3, r4",
        "cmp r1, r2",
        "bne 2b",
        "mov r0, r3",
        "pop {{r4, r5, r6, pc}}",
    )
}
