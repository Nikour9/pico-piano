//! A large, dark room: eight delay lines feeding each other, at half the sample rate. Costs nothing
//! once it has rung out.

#[cfg(all(target_arch = "arm", target_os = "none"))]
mod thumb;

use crate::tables::{exp_f32, pow10_f32};

const RATE: f32 = 24_000.0;
const LINES: usize = 8;
const INPUT_LIMIT: i32 = 20_000;
/// Prime lengths, 45 to 117 ms, so their echoes never pile up.
const LENGTH: [u16; LINES] = [1087, 1283, 1499, 1697, 1949, 2203, 2503, 2797];
const RING_BLOCKS: u32 = 121; // longer than the longest line
const QUIET: i32 = 3; // no line rings louder: the room may go to rest
const START: [u16; LINES] = {
    let mut s = [0; LINES];
    let mut i = 1;
    while i < LINES {
        s[i] = s[i - 1] + LENGTH[i - 1];
        i += 1;
    }
    s
};
const TOTAL: usize = START[LINES - 1] as usize + LENGTH[LINES - 1] as usize;

/// What is left of each line's echo after one pass, Q12.
const GAIN: [i32; LINES] = {
    let mut gain = [0; LINES];
    let mut i = 0;
    while i < LINES {
        let passes = Space::FALL_SECONDS * RATE / LENGTH[i] as f32;
        // 0.3536 undoes the growth of the mixing step in `process`.
        gain[i] = (4096.0 * 0.35355 * pow10_f32(-3.0 / passes)) as i32;
        i += 1;
    }
    gain
};
#[allow(clippy::approx_constant)] // the value its sound was tuned with
const DAMPING: i32 = (4096.0 * (1.0 - exp_f32(-6.2832 * Space::DAMPING_HZ / RATE))) as i32;

pub struct Space {
    line: [i32; TOTAL],
    at: [u16; LINES], // position in each line
    damped: [i32; LINES],
    last: i32,
    loudest: i32,
    ring: u32, // quiet blocks to go before it rests
}

impl Space {
    /// Time to fall by 60 dB at low frequencies. High ones die sooner.
    pub const FALL_SECONDS: f32 = 2.0;
    pub const DAMPING_HZ: f32 = 2_900.0;
    /// The products in `process` fit 32 bits up to here.
    pub const SAFE: i32 = 400_000;

    /// All zeros, so a static one takes no room in the program image.
    pub const fn new() -> Self {
        Self { line: [0; TOTAL], at: [0; LINES], damped: [0; LINES], last: 0, loudest: 0, ring: 0 }
    }

    /// Adds the room's answer to `input` onto `out`. The block length must be even.
    pub fn process<const N: usize>(&mut self, input: &[i32; N], out: &mut [i32; N]) {
        #[cfg(not(all(target_arch = "arm", target_os = "none")))]
        self.process_with(Self::echo, input, out);
        #[cfg(all(target_arch = "arm", target_os = "none"))]
        self.process_with(Self::echo_thumb, input, out);
    }

    /// `process` in plain Rust on every machine, to compare with.
    pub fn process_plain<const N: usize>(&mut self, input: &[i32; N], out: &mut [i32; N]) {
        self.process_with(Self::echo, input, out);
    }

    #[inline(always)]
    fn process_with<const N: usize>(
        &mut self,
        echo: fn(&mut Self, &[i32; N], &mut [i32; N]) -> bool,
        input: &[i32; N],
        out: &mut [i32; N],
    ) {
        const { assert!(N.is_multiple_of(2)) };
        if input.iter().any(|&x| x != 0) {
            self.ring = RING_BLOCKS;
        }
        if self.resting() {
            return;
        }
        self.ring = if echo(self, input, out) { RING_BLOCKS } else { self.ring - 1 };
    }

    /// The echoes of one block. True if any line is louder than `QUIET`.
    #[inline(never)]
    fn echo<const N: usize>(&mut self, input: &[i32; N], out: &mut [i32; N]) -> bool {
        let mut loudest = 0;
        for (pair, answer) in input.as_chunks::<2>().0.iter().zip(out.as_chunks_mut::<2>().0) {
            let x = ((pair[0] + pair[1]) / 8).clamp(-INPUT_LIMIT, INPUT_LIMIT);
            let mut a = [0; LINES];
            let mut sum = 0;
            for i in 0..LINES {
                let y = self.line[usize::from(START[i] + self.at[i])];
                sum += if i & 1 != 0 { -y } else { y };
                self.damped[i] += (y - self.damped[i]) * DAMPING / 4096;
                a[i] = self.damped[i] * GAIN[i] / 4096; // rounds towards zero, so it always dies out
            }
            for half in [4, 2, 1] {
                for i in 0..LINES {
                    if i & half == 0 {
                        let (p, q) = (a[i], a[i + half]);
                        a[i] = p + q;
                        a[i + half] = p - q;
                    }
                }
            }
            for i in 0..LINES {
                let w = a[i] + if i & 2 != 0 { -x } else { x };
                self.line[usize::from(START[i] + self.at[i])] = w;
                self.at[i] += 1;
                if self.at[i] == LENGTH[i] {
                    self.at[i] = 0;
                }
                loudest = loudest.max(w.abs());
            }
            let now = sum * 5 / 32;
            answer[0] += (self.last + now) / 2;
            answer[1] += now;
            self.last = now;
        }
        self.loudest = self.loudest.max(loudest);
        loudest > QUIET
    }

    /// For tests: true if both rooms will sound the same for ever.
    pub fn same_as(&self, other: &Self) -> bool {
        let numbers = |s: &Self| (s.at, s.damped, s.last, s.ring);
        numbers(self) == numbers(other) && self.line.iter().eq(&other.line)
    }

    pub fn resting(&self) -> bool {
        self.ring == 0
    }
    /// For tests: stays below `SAFE`. Only the plain version keeps it.
    pub fn loudest(&self) -> i32 {
        self.loudest
    }
}

impl Default for Space {
    fn default() -> Self {
        Self::new()
    }
}
