//! Sound from the PC, played at the pace of our own clock.
//!
//! The PC sends 48 samples every millisecond of its clock, and the amplifier takes 64 every 1.333 ms of
//! ours. The two clocks never agree exactly, so a plain queue would run empty or overflow sooner or later.
//! Here the samples are read a few millionths faster or slower than they come, with a filter that finds the
//! values between them. That holds the queue, and with it the delay, at a small and steady size.

use core::f64::consts::PI;

use crate::{
    loops::Bus,
    spsc_queue::Consumer,
    synth::{BLOCK_FRAMES, SAMPLE_RATE},
    tables::sin,
};

/// Samples that one output value is made of.
const TAPS: usize = 16;
const PHASE_BITS: u32 = 6;
const PHASES: usize = 1 << PHASE_BITS;
const COEFFICIENT_BITS: u32 = 14;

/// The filter for each of 64 places between two samples, and for the second of those samples: a windowed
/// sinc. On a sample it is that sample alone, so nothing changes where nothing has to.
static FILTERS: [[i16; TAPS]; PHASES + 1] = {
    // The Kaiser window's Bessel function.
    const fn bessel(x: f64) -> f64 {
        let (mut term, mut sum, mut n) = (1.0, 1.0, 1.0);
        while n < 30.0 {
            term *= x * x / (4.0 * n * n);
            sum += term;
            n += 1.0;
        }
        sum
    }
    const fn root(x: f64) -> f64 {
        let (mut r, mut i) = (1.0, 0);
        while i < 40 {
            r = (r + x / r) / 2.0;
            i += 1;
        }
        r
    }
    const BETA: f64 = 6.5;
    let mut filters = [[0; TAPS]; PHASES + 1];
    let mut phase = 0;
    while phase <= PHASES {
        let between = phase as f64 / PHASES as f64;
        let mut exact = [0.0; TAPS];
        let (mut tap, mut sum) = (0, 0.0);
        while tap < TAPS {
            let n = tap as i32 - (TAPS as i32 / 2 - 1);
            let x = n as f64 - between;
            exact[tap] = if x.abs() < 1e-9 {
                1.0
            } else if phase % PHASES == 0 {
                0.0
            } else {
                let sine = if n % 2 == 0 { -sin(PI * between) } else { sin(PI * between) };
                let edge = x / (TAPS as f64 / 2.0);
                sine / (PI * x) * bessel(BETA * root(1.0 - edge * edge)) / bessel(BETA)
            };
            sum += exact[tap];
            tap += 1;
        }
        tap = 0;
        while tap < TAPS {
            let c = exact[tap] / sum * (1 << COEFFICIENT_BITS) as f64;
            filters[phase][tap] = (if c < 0.0 { c - 0.5 } else { c + 0.5 }) as i16;
            tap += 1;
        }
        phase += 1;
    }
    filters
};

/// One millionth, as a share of 2^32.
const PPM: i32 = 4_295;
/// 1.7 hundredths of a semitone: nobody hears it, and no two crystals are this far apart.
const MOST_DRIFT: i32 = 1_000 * PPM;
/// The most that USB allows two clocks to differ. Whatever seems to be more is missing sound.
const MOST_LEARNED: i32 = 500 * PPM;
/// The most samples a block can take in.
const BLOCK_NEEDS: usize = BLOCK_FRAMES + 1;
/// 1 ms: a packet may be late by this much without being missed.
const MARGIN: usize = 48;
const MARGIN_STEP: usize = 48;
const MOST_MARGIN: usize = 240;
/// Packets of 48 and blocks of 64 do not line up. The queue right after a packet can be this much longer
/// than when the two meet least well.
const UNEVEN: usize = 32;
/// 4 ms more than at the start, and the sound is too far behind. Less is worked off within seconds.
const TOO_MUCH: usize = 192;
/// Room for everything above, and for several packets more.
pub const QUEUE: usize = 1024;
const _: () = assert!(BLOCK_NEEDS + MOST_MARGIN + UNEVEN + TOO_MUCH + 400 < QUEUE);

const WINDOW_BLOCKS: u32 = 32; // 43 ms
/// Per sample that the queue is too long. The level then settles in a few seconds, without swinging.
const PULL: i32 = 16 * PPM;
const LEARN: i32 = PPM / 8;

/// What happened to the last stream.
#[derive(Clone, Copy)]
struct End {
    session: u32,
    ran_dry: bool,
    blocks_ago: u32,
}

/// The reading end. It lives on the audio core.
pub struct PcAudio {
    playing: bool,
    /// The next block is the first one.
    fresh: bool,
    /// The last samples, twice in a row, so that any 16 of them can be read in one stretch.
    history: [i16; 2 * TAPS],
    oldest: usize,
    /// How far between two samples the next value lies, as a share of 2^32.
    between: u32,
    /// How much faster than one sample per sample to read: what was learned of the clocks, and in all.
    learned: i32,
    drift: i32,
    margin: usize,
    /// Over the present window: fewest samples left after a block, and the sum of all queue lengths.
    fewest_left: usize,
    total: usize,
    blocks: u32,
    average: usize,
    end: Option<End>,
    gaps: u32,
}

impl PcAudio {
    pub const fn new() -> Self {
        Self {
            playing: false,
            fresh: false,
            history: [0; 2 * TAPS],
            oldest: 0,
            between: 0,
            learned: 0,
            drift: 0,
            margin: MARGIN,
            fewest_left: usize::MAX,
            total: 0,
            blocks: 0,
            average: 0,
            end: None,
            gaps: 0,
        }
    }

    pub fn playing(&self) -> bool {
        self.playing
    }
    /// How often the sound broke off although the PC went on.
    pub fn gaps(&self) -> u32 {
        self.gaps
    }
    /// Samples between the arrival of a packet and its turn, on average.
    pub fn delay(&self) -> usize {
        if self.playing { self.average + TAPS / 2 } else { 0 }
    }
    /// How much faster the PC's clock runs, in millionths.
    pub fn drift_ppm(&self) -> i32 {
        self.learned / PPM
    }

    /// The next block. False, leaving `out` alone, while there is nothing to play. `session` is any number
    /// that changes whenever the PC opens or closes the stream: a break in one session is a fault.
    pub fn render<const N: usize>(
        &mut self,
        input: &mut Consumer<'_, i16, N>,
        session: u32,
        out: &mut Bus,
    ) -> bool {
        const FULL: i32 = 1 << 15;
        const FADE: i32 = FULL / BLOCK_FRAMES as i32;
        if !self.playing && !self.begin(input, session) {
            return false;
        }
        let waiting = input.waiting();
        let ran_dry = waiting < BLOCK_NEEDS;
        let (mut gain, mut slope) = (FULL, 0);
        if ran_dry || waiting > self.start_level() + TOO_MUCH {
            // Fade out over this block, holding the last sample if there are no more. Then begin afresh.
            self.playing = false;
            self.end = Some(End { session, ran_dry, blocks_ago: 0 });
            slope = -FADE;
        } else if self.fresh {
            (gain, slope) = (0, FADE);
        }
        self.fresh = false;
        self.steer(waiting);
        for o in out {
            let (between, turns) = self.between.overflowing_add_signed(self.drift);
            // One sample further, unless the drift crosses a sample in either direction.
            let steps = match (turns, self.drift < 0) {
                (false, _) => 1,
                (true, false) => 2,
                (true, true) => 0,
            };
            self.between = between;
            for _ in 0..steps {
                self.take(input);
            }
            *o = (self.value() * gain) >> 15;
            gain += slope;
        }
        true
    }

    /// Moves on by one sample. If there is none, the last one stands in for it.
    #[inline]
    fn take<const N: usize>(&mut self, input: &mut Consumer<'_, i16, N>) {
        let sample = input.pop().unwrap_or(self.history[self.oldest + TAPS - 1]);
        self.history[self.oldest] = sample;
        self.history[self.oldest + TAPS] = sample;
        self.oldest = (self.oldest + 1) % TAPS;
    }

    /// True once enough has come in to start.
    fn begin<const N: usize>(&mut self, input: &mut Consumer<'_, i16, N>, session: u32) -> bool {
        const SHORT_BLOCKS: u32 = 75; // 0.1 s
        // Including the time to fill the queue again. After a longer pause, a margin would not have helped.
        const COVERED_BLOCKS: u32 = 8;
        if let Some(end) = &mut self.end {
            end.blocks_ago = end.blocks_ago.saturating_add(1);
        }
        let mut waiting = input.waiting();
        if waiting < self.start_level() + TAPS {
            return false;
        }
        if let Some(end) = self.end.take() {
            if end.session != session {
                self.margin = MARGIN; // perhaps another program, or a better setting
            } else if end.blocks_ago < SHORT_BLOCKS {
                self.gaps += 1;
                if end.ran_dry && end.blocks_ago <= COVERED_BLOCKS {
                    // This PC is less punctual than thought. The queue then fills a little further.
                    self.margin = (self.margin + MARGIN_STEP).min(MOST_MARGIN);
                    if waiting < self.start_level() + TAPS {
                        return self.wait_for_more(session);
                    }
                }
            }
        }
        while waiting > self.start_level() + TAPS {
            input.pop();
            waiting -= 1;
        }
        for _ in 0..TAPS {
            self.take(input);
        }
        self.between = 0;
        self.drift = self.learned;
        self.average = self.start_level();
        (self.playing, self.fresh) = (true, true);
        self.new_window();
        true
    }

    /// The break has been dealt with, and still goes on for a block or two.
    fn wait_for_more(&mut self, session: u32) -> bool {
        self.end = Some(End { session, ran_dry: false, blocks_ago: u32::MAX });
        false
    }

    fn start_level(&self) -> usize {
        BLOCK_NEEDS + self.margin + UNEVEN
    }

    fn new_window(&mut self) {
        (self.blocks, self.fewest_left, self.total) = (0, usize::MAX, 0);
    }

    /// Reads a little faster when more is left over than the margin, and slower when less is.
    fn steer(&mut self, waiting: usize) {
        self.fewest_left = self.fewest_left.min(waiting.saturating_sub(BLOCK_NEEDS));
        self.total += waiting;
        self.blocks += 1;
        if self.blocks == WINDOW_BLOCKS {
            let excess = self.fewest_left as i32 - self.margin as i32;
            self.learned = (self.learned + excess * LEARN).clamp(-MOST_LEARNED, MOST_LEARNED);
            self.drift = (self.learned + excess * PULL).clamp(-MOST_DRIFT, MOST_DRIFT);
            self.average = self.total / WINDOW_BLOCKS as usize;
            self.new_window();
        }
    }

    /// The value at `between`, on a straight line between two of the filters.
    #[inline]
    fn value(&self) -> i32 {
        const FRACTION_BITS: u32 = 12;
        let phase = (self.between >> (32 - PHASE_BITS)) as usize;
        let fraction =
            (self.between >> (32 - PHASE_BITS - FRACTION_BITS)) as i32 & ((1 << FRACTION_BITS) - 1);
        let (Some(window), Some([a, b])) =
            (self.history[self.oldest..].first_chunk::<TAPS>(), FILTERS[phase..].first_chunk::<2>())
        else {
            return 0; // cannot be: `oldest` is below 16 and `phase` below 64
        };
        let (mut low, mut high) = (0, 0);
        for i in 0..TAPS {
            let sample = i32::from(window[i]);
            low += sample * i32::from(a[i]);
            high += sample * i32::from(b[i]);
        }
        let value = low + ((high - low) >> FRACTION_BITS) * fraction;
        (value + (1 << (COEFFICIENT_BITS - 1))) >> COEFFICIENT_BITS
    }
}

impl Default for PcAudio {
    fn default() -> Self {
        Self::new()
    }
}

/// Samples as microseconds.
pub const fn frames_to_us(frames: usize) -> u32 {
    frames as u32 * 1_000 / (SAMPLE_RATE / 1_000)
}
