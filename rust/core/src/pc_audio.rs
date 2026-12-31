//! Sound from the PC, played at the pace of our own clock.
//!
//! The PC sends 48 samples every millisecond of its clock, and the amplifier takes 48 in a millisecond of
//! ours. The two clocks never agree exactly, so a plain queue would run empty or overflow sooner or later.
//! Here the samples are read a few millionths faster or slower than they come, with a filter that finds the
//! values between them. That holds the queue, and with it the delay, at a small and steady size.

use core::{f64::consts::PI, mem::replace};

use crate::{
    spsc_queue::Consumer,
    synth::{BLOCK_FRAMES, PIECE_FRAMES, SAMPLE_RATE},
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
    const BETA: f64 = 8.0;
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
/// The most samples a piece can take in.
const PIECE_NEEDS: usize = PIECE_FRAMES + 1;
/// 1 ms: a packet may be late by this much without being missed.
const MARGIN: usize = 48;
const MARGIN_STEP: usize = 48;
const MOST_MARGIN: usize = 240;
/// Packets of 48 and pieces of 16 do not line up. The queue right after a packet can be this much longer
/// than when the two meet least well.
const UNEVEN: usize = 32;
/// 4 ms more than at the start, and the sound is too far behind. Less is worked off within seconds.
const TOO_MUCH: usize = 192;
/// The sound of the last 10 ms, to fill a hole with. A power of two.
const PAST: usize = 512;
/// How far to go back for that. The longer, the lower the notes that go on without a break.
const LEAST_BACK: usize = 64;
const MOST_BACK: usize = 224;
/// The sound there must be like that of the last samples, and changes over to it within as many.
const ALIKE: usize = 32;
/// 5 ms filled, and still nothing comes: the PC has stopped.
const ENOUGH: usize = 240;
const _: () = assert!(PAST.is_power_of_two() && PIECE_NEEDS + MOST_BACK + ALIKE <= PAST);
/// Two holes within a minute, and the margin grows. Two minutes that needed less, and it shrinks.
const SOON: u32 = 60 * PIECES_PER_SECOND;
const LONG: u32 = 2 * SOON;
/// And then a third of a millisecond more than was needed remains.
const SPARE: usize = 16;
const PIECES_PER_SECOND: u32 = SAMPLE_RATE / PIECE_FRAMES as u32;
/// Room for everything above, and for several packets more.
pub const QUEUE: usize = 1024;
const _: () = assert!(PIECE_NEEDS + MOST_MARGIN + UNEVEN + TOO_MUCH + 400 < QUEUE);

const WINDOW_PIECES: u32 = 128; // 43 ms
/// Per sample that the queue is too long. The level then settles in a few seconds, without swinging.
const PULL: i32 = 16 * PPM;
const LEARN: i32 = PPM / 8;
/// More is not the clocks but a missing packet or a filled hole, and says little about them.
const MOST_TO_LEARN: i32 = 12;

/// Volume 1. The filter can make nearly twice of the loudest sample.
const FULL_BITS: u32 = 14;
const FULL: i32 = 1 << FULL_BITS;
/// Per sample: a fade takes 1.3 ms.
const FADE: i32 = FULL / BLOCK_FRAMES as i32;

/// What happened to the last stream.
#[derive(Clone, Copy)]
struct End {
    session: u32,
    ran_dry: bool,
    pieces_ago: u32,
}

/// The reading end. It lives on the audio core.
pub struct PcAudio {
    /// The session seen last, and the one that the present stream belongs to.
    session: u32,
    begun: u32,
    playing: bool,
    /// Fades in and out: the volume now, and what it gains per sample.
    gain: i32,
    slope: i32,
    /// The last samples, twice in a row, so that any 16 of them can be read in one stretch.
    history: [i16; 2 * TAPS],
    oldest: usize,
    /// How far between two samples the next value lies, as a share of 2^32.
    between: u32,
    /// How much faster than one sample per sample to read: what was learned of the clocks, in all, and at
    /// the moment, on the way there.
    learned: i32,
    aim: i32,
    drift: i32,
    margin: usize,
    /// Pieces since the last hole.
    calm: u32,
    /// Pieces over which the margin was watched, and the fewest samples left in that time.
    watched: u32,
    least_left: usize,
    /// Over the present window: fewest samples left after a piece, and the sum of all queue lengths.
    fewest_left: usize,
    total: usize,
    pieces: u32,
    average: usize,
    end: Option<End>,
    gaps: u32,
    /// What came in, round and round, and where the next sample goes.
    past: [i16; PAST],
    newest: usize,
    /// So many of them are to be played before the next one from the PC, and that is so much further back.
    again: usize,
    back: usize,
    /// Samples until the change to them is complete.
    change: usize,
    filled: usize,
    /// The PC fell silent, and nothing has come since.
    hole: bool,
}

impl PcAudio {
    pub const fn new() -> Self {
        Self {
            session: 0,
            begun: 0,
            playing: false,
            gain: 0,
            slope: 0,
            history: [0; 2 * TAPS],
            oldest: 0,
            between: 0,
            learned: 0,
            aim: 0,
            drift: 0,
            margin: MARGIN,
            calm: u32::MAX,
            watched: 0,
            least_left: usize::MAX,
            fewest_left: usize::MAX,
            total: 0,
            pieces: 0,
            average: 0,
            end: None,
            gaps: 0,
            past: [0; PAST],
            newest: 0,
            again: 0,
            back: 0,
            change: 0,
            filled: 0,
            hole: false,
        }
    }

    pub fn playing(&self) -> bool {
        self.playing
    }
    /// How often the PC's sound broke off although it went on. Most of these holes are filled.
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

    /// The next piece. False, leaving `out` alone, while there is nothing to play. `session` is any number
    /// that changes whenever the PC opens or closes the stream: a break in one session is a fault.
    pub fn render<const N: usize>(
        &mut self,
        input: &mut Consumer<'_, i16, N>,
        session: u32,
        out: &mut [i32; PIECE_FRAMES],
    ) -> bool {
        if replace(&mut self.session, session) != session && !self.playing {
            // A stream that ended before it could start left these.
            while input.pop().is_some() {}
        }
        if !self.playing && !self.begin(input, session) {
            return false;
        }
        let ending = self.slope < 0;
        if !ending && input.waiting() != 0 {
            self.end_hole();
        }
        let mut waiting = input.waiting() + self.again;
        // Not a hole if the PC has closed the stream: this is the end of it.
        let ran_dry = waiting < PIECE_NEEDS && (self.filled >= ENOUGH || self.begun != session);
        if waiting < PIECE_NEEDS {
            waiting += self.repeat(input);
        }
        if !ending && (ran_dry || waiting > self.start_level() + TOO_MUCH) {
            // Fade out over a block, and then begin afresh.
            self.end = Some(End { session: self.begun, ran_dry, pieces_ago: 0 });
            self.slope = -FADE;
        }
        if !self.hole {
            self.steer(waiting);
        }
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
            *o = (self.value() * self.gain) >> FULL_BITS;
            self.gain += self.slope;
        }
        if self.gain <= 0 {
            self.playing = false;
        } else if self.gain == FULL {
            self.slope = 0;
        }
        true
    }

    /// Moves on by one sample.
    #[inline]
    fn take<const N: usize>(&mut self, input: &mut Consumer<'_, i16, N>) {
        let sample = if self.again != 0 {
            self.old_sample()
        } else if let Some(sample) = input.pop() {
            self.keep(sample);
            sample
        } else {
            self.history[self.oldest + TAPS - 1] // cannot be: `render` sees to it that there are enough
        };
        self.history[self.oldest] = sample;
        self.history[self.oldest + TAPS] = sample;
        self.oldest = (self.oldest + 1) % TAPS;
    }

    #[inline]
    fn keep(&mut self, sample: i16) {
        self.past[self.newest] = sample;
        self.newest = (self.newest + 1) % PAST;
    }

    /// Fills a hole: what sounds most like the end is played again, until more comes in. Returns how many
    /// samples that adds.
    fn repeat<const N: usize>(&mut self, input: &mut Consumer<'_, i16, N>) -> usize {
        const EVERY: usize = 4; // enough to tell
        while let Some(sample) = input.pop() {
            self.keep(sample);
            self.again += 1;
        }
        let before_end = |ago: usize| i32::from(self.past[(self.newest + PAST - 1 - ago) % PAST]);
        let end: [i32; ALIKE / EVERY] = core::array::from_fn(|i| before_end(i * EVERY));
        let mut least = i32::MAX;
        for back in (LEAST_BACK..=MOST_BACK).step_by(EVERY) {
            let mut difference = 0;
            for (i, sample) in end.iter().enumerate() {
                difference += (sample - before_end(i * EVERY + back)).abs();
            }
            if difference < least {
                (least, self.back) = (difference, back);
            }
        }
        self.again += self.back;
        self.change = ALIKE;
        self.filled += self.back;
        self.hole = true;
        self.back
    }

    /// The next sample to be played again. The step to it from what should have come fades away.
    fn old_sample(&mut self) -> i16 {
        const FADE: [i32; ALIKE] = {
            let (mut fade, mut i) = ([0; ALIKE], 0);
            while i < ALIKE {
                let x = (2 * i + 1) as i32; // of 64
                fade[i] = x * x * (3 * 64 - 2 * x); // an S, Q18
                i += 1;
            }
            fade
        };
        let place = self.newest + PAST - self.again;
        self.again -= 1;
        let mut sample = i32::from(self.past[place % PAST]);
        if self.change != 0 {
            self.change -= 1;
            let due = (place + self.back).min(self.newest + PAST - 1);
            let step = i32::from(self.past[due % PAST]) - i32::from(self.past[(due - self.back) % PAST]);
            sample += (step * (FADE[self.change] >> 6)) >> 12;
        }
        sample.clamp(i16::MIN.into(), i16::MAX.into()) as i16
    }

    /// The PC goes on.
    fn end_hole(&mut self) {
        const SAME_HOLE: u32 = 32; // pieces: sound that only trickled in at first
        self.filled = 0;
        if replace(&mut self.hole, false) {
            if self.calm > SAME_HOLE {
                self.gaps += 1;
                self.widen();
            }
            self.new_window();
        }
    }

    /// If this PC is less punctual than thought, the queue fills a little further.
    fn widen(&mut self) {
        if self.calm < SOON {
            self.margin = (self.margin + MARGIN_STEP).min(MOST_MARGIN);
        }
        (self.calm, self.watched, self.least_left) = (0, 0, usize::MAX);
    }

    /// And if it has become punctual again, less far.
    fn narrow(&mut self, left: usize) {
        self.calm = self.calm.saturating_add(1);
        self.watched += 1;
        self.least_left = self.least_left.min(left);
        if self.watched == LONG {
            let needed = (self.margin + SPARE).saturating_sub(self.least_left);
            self.margin = needed.clamp(MARGIN, self.margin);
            (self.watched, self.least_left) = (0, usize::MAX);
        }
    }

    /// True once enough has come in to start.
    fn begin<const N: usize>(&mut self, input: &mut Consumer<'_, i16, N>, session: u32) -> bool {
        const SHORT_PIECES: u32 = 300; // 0.1 s
        // Including the time to fill the queue again. After a longer pause, a margin would not have helped.
        const COVERED_PIECES: u32 = 32;
        if let Some(end) = &mut self.end {
            end.pieces_ago = end.pieces_ago.saturating_add(1);
        }
        let mut waiting = input.waiting();
        if waiting < self.start_level() + TAPS {
            return false;
        }
        if let Some(end) = self.end.take() {
            if end.session != session {
                self.margin = MARGIN; // perhaps another program, or a better setting
            } else if end.pieces_ago < SHORT_PIECES {
                self.gaps += 1;
                if end.ran_dry && end.pieces_ago <= COVERED_PIECES {
                    self.widen();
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
        (self.again, self.filled, self.hole) = (0, 0, false);
        self.begun = session;
        for _ in 0..TAPS {
            self.take(input);
        }
        self.between = 0;
        (self.aim, self.drift) = (self.learned, self.learned);
        self.average = self.start_level();
        self.playing = true;
        (self.gain, self.slope) = (0, FADE);
        self.new_window();
        true
    }

    /// The break has been dealt with, and still goes on for a moment.
    fn wait_for_more(&mut self, session: u32) -> bool {
        self.end = Some(End { session, ran_dry: false, pieces_ago: u32::MAX });
        false
    }

    fn start_level(&self) -> usize {
        PIECE_NEEDS + self.margin + UNEVEN
    }

    fn new_window(&mut self) {
        (self.pieces, self.fewest_left, self.total) = (0, usize::MAX, 0);
    }

    /// Reads a little faster when more is left over than the margin, and slower when less is.
    fn steer(&mut self, waiting: usize) {
        let left = waiting.saturating_sub(PIECE_NEEDS);
        self.narrow(left);
        self.fewest_left = self.fewest_left.min(left);
        self.total += waiting;
        self.pieces += 1;
        if self.pieces == WINDOW_PIECES {
            let excess = self.fewest_left as i32 - self.margin as i32;
            let lesson = excess.clamp(-MOST_TO_LEARN, MOST_TO_LEARN) * LEARN;
            self.learned = (self.learned + lesson).clamp(-MOST_LEARNED, MOST_LEARNED);
            self.aim = (self.learned + excess * PULL).clamp(-MOST_DRIFT, MOST_DRIFT);
            self.average = self.total / WINDOW_PIECES as usize;
            self.new_window();
        }
        self.drift += (self.aim - self.drift) >> 6; // over 20 ms: a jump would be a kink in the wave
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
