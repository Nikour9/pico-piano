//! The sound engine: 16 voices, fixed point, rendered in blocks of 64 samples. Runs on one core only.

use core::iter::zip;
use core::ptr;

use crate::sample_bank::{LOOP_OVERRUN, SampleBank, SampleZone};
use crate::space::Space;
use crate::tables::{self, NOTE_STEP, SINE, TABLE_BITS, TABLE_PEAK, Table};
use crate::theremin::Bend;

pub const SAMPLE_RATE: u32 = 48_000;
pub const BLOCK_FRAMES: usize = 64;
pub const VOICE_COUNT: usize = 16;
pub const DEFAULT_VOLUME: u8 = 50;

/// Who is holding a note. A note sounds until every holder has let go.
pub const FROM_KEYS: u8 = 1;
pub const FROM_USB: u8 = 2;
pub const FROM_TEST: u8 = 4;
pub const FROM_HAND: u8 = 8; // Theremin and Prisoner: the keys and the hand together

/// Saved in flash by number, so add new ones at the end.
#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sound {
    Organ,
    Piano,
    Theremin,
    Prisoner,
}

impl Sound {
    pub const ALL: [Self; 4] = [Self::Organ, Self::Piano, Self::Theremin, Self::Prisoner];

    pub fn from_number(number: u8) -> Option<Self> {
        Self::ALL.get(usize::from(number)).copied()
    }

    /// Played by a hand over the distance sensor, together with the keys.
    pub fn follows_hand(self) -> bool {
        matches!(self, Self::Theremin | Self::Prisoner)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SynthEvent {
    NoteOn {
        note: u8,
        source: u8,
    },
    NoteOff {
        note: u8,
        source: u8,
    },
    /// Silence, whoever holds the notes.
    AllOff,
    /// This holder lets go of everything.
    LetGo(u8),
    Chime(u8),
    /// 0 to 100.
    Volume(u8),
    SelectSound(Sound),
    Pedal(bool),
    /// Pitch bend for the notes of the PC, in semitones, Q8. For the sounds a hand can bend.
    UsbBend(i16),
}

const ONE: i32 = 1 << 24; // envelope and volume full scale
const SILENT: i32 = ONE >> 13; // -78 dB: a fading voice may end
const FULL_VIBRATO: i32 = 96; // blocks it takes to fade in or out: 0.13 s
const CHORD_BLOCKS: u32 = 60; // 80 ms: keys pressed within this are one chord
const BLOCKS_PER_SECOND: f32 = SAMPLE_RATE as f32 / BLOCK_FRAMES as f32;
const FRAMES: i32 = BLOCK_FRAMES as i32;

const fn attack_step(seconds: f32) -> i32 {
    (ONE as f32 / (seconds * BLOCKS_PER_SECOND)) as i32
}

/// Per-block multiplier that falls by 60 dB in the given time.
const fn fall_coefficient(seconds: f32) -> i32 {
    (32768.0 * tables::pow10_f32(-3.0 / (seconds * BLOCKS_PER_SECOND))) as i32
}

/// Phase per block of a slow oscillator, Q32.
const fn slow_step(hz: f32) -> u32 {
    (hz * 4_294_967_296.0 / BLOCKS_PER_SECOND) as u32
}

#[inline]
fn mul_q15(a: i32, q15: i32) -> i32 {
    ((i64::from(a) * i64::from(q15)) >> 15) as i32
}

/// Square-law volume, 0..100 to Q24. Full volume is a gain of 2, which puts one organ note about 8 dB
/// below the limiter and lets it hold back big chords.
const fn volume_gain(percent: u8) -> i32 {
    let v = if percent > 100 { 100 } else { percent as i32 };
    v * v * (2 * ONE / 10_000)
}

/// How one sound is made: a single-cycle table or a sample bank, and an envelope. Envelope levels are
/// Q24; coefficients are Q15 multipliers applied once per block.
struct Patch {
    /// `None` for a sampled sound.
    table: Option<&'static Table>,
    /// The table holds 2^n periods of the note.
    cycles_log2: u8,
    chorus: bool,
    /// The sustain pedal holds this sound.
    pedal: bool,
    /// The hand bends this sound.
    hand: bool,
    /// Glides from note to note, and a new note ends what still rings.
    lead: bool,
    gain: i32, // Q15
    attack_step: i32,
    decay: i32,
    sustain: i32,
    release: i32,
    /// The quick release of a lead note that another has replaced.
    damp: i32,
}

const PLAIN: Patch = Patch {
    table: None,
    cycles_log2: 0,
    chorus: false,
    pedal: false,
    hand: false,
    lead: false,
    gain: 0,
    attack_step: ONE,
    decay: 32_768,
    sustain: ONE,
    release: 0,
    damp: 0,
};
static ORGAN: Patch = Patch {
    table: Some(&tables::ORGAN),
    cycles_log2: 1,
    chorus: true,
    gain: 9_000,
    attack_step: attack_step(0.004),
    release: fall_coefficient(0.12),
    ..PLAIN
};
static THEREMIN: Patch = Patch {
    table: Some(&tables::THEREMIN),
    hand: true,
    gain: 9_000,
    attack_step: attack_step(0.04),
    release: fall_coefficient(0.45),
    ..PLAIN
};
/// Measured from the game's recording: full in 10 ms and 2.5 dB over its steady level for a moment, then
/// level for as long as it is held. The recording fades by 14 dB a second; this fades twice as fast,
/// which suits the instrument better.
static PRISONER: Patch = Patch {
    table: Some(&SINE),
    hand: true,
    lead: true,
    gain: 9_200,
    attack_step: attack_step(0.010),
    decay: fall_coefficient(0.17),
    sustain: ONE / 4 * 3,
    release: fall_coefficient(2.0),
    damp: fall_coefficient(0.18),
    ..PLAIN
};
static CHIME: Patch = Patch {
    table: Some(&SINE),
    gain: 12_000,
    attack_step: attack_step(0.004),
    decay: fall_coefficient(0.5),
    sustain: 0,
    release: fall_coefficient(0.5),
    ..PLAIN
};
/// The recording carries its own attack and decay; the envelope only adds the damper.
static PIANO: Patch = Patch { pedal: true, gain: 10_000, ..PLAIN };

type Bus = [i32; BLOCK_FRAMES];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Idle,
    Attack,
    Decay,
    Release,
}

#[derive(Clone, Copy)]
struct Voice {
    patch: &'static Patch,
    phase: u32,
    step: u32, // table: cycles in Q32. sample: frames in Q16
    /// Set for a sampled voice.
    zone: Option<&'static SampleZone>,
    position: u32, // whole frames into the recording
    last: i32,     // latest output, to hide an abrupt end
    level: i32,    // Q24
    bend: i32,     // semitones, Q16
    glide_1: i32,  // what is left of the slide from the last note, Q16
    glide_2: i32,
    vibrato: i32,   // share of the lead vibrato, 0 to FULL_VIBRATO
    tone: [i32; 3], // present level of each group of partials
    started: u32,   // block number
    age: u32,
    damped: bool,
    stage: Stage,
    note: u8,
    holders: u8,
}

const IDLE: Voice = Voice {
    patch: &ORGAN,
    phase: 0,
    step: 0,
    zone: None,
    position: 0,
    last: 0,
    level: 0,
    bend: 0,
    glide_1: 0,
    glide_2: 0,
    vibrato: 0,
    tone: [0; 3],
    started: 0,
    age: 0,
    damped: false,
    stage: Stage::Idle,
    note: 0,
    holders: 0,
};

impl Voice {
    fn sounding(&self) -> bool {
        self.stage != Stage::Idle
    }
    fn plays(&self, patch: &'static Patch) -> bool {
        ptr::eq(self.patch, patch)
    }
    /// Notes from the keys follow the hand while held. Once let go they keep their last pitch, and notes
    /// from USB never follow it: they are played by the PC.
    fn follows_hand(&self) -> bool {
        self.patch.hand && self.held() && self.holders & !FROM_USB != 0
    }
    /// Notes that only the PC holds follow its pitch bend.
    fn follows_usb(&self) -> bool {
        self.patch.hand && self.held() && self.holders == FROM_USB
    }
    fn held(&self) -> bool {
        !matches!(self.stage, Stage::Release | Stage::Idle)
    }
}

/// A bend in semitones, Q16, smoothed twice.
struct Slide {
    target: i32,
    first: i32,
    second: i32,
}

impl Slide {
    const REST: Self = Self { target: 0, first: 0, second: 0 };

    /// `heard`: some note follows it. Otherwise it jumps, so that new notes speak at the right pitch at once.
    fn advance(&mut self, heard: bool) {
        const SHIFT: i32 = 3;
        if !heard {
            (self.first, self.second) = (self.target, self.target);
        }
        self.first += (self.target - self.first) >> SHIFT;
        self.second += (self.first - self.second) >> SHIFT;
    }
}

const DELAY_SIZE: usize = 256;

pub struct Synth<'a> {
    space: &'a mut Space,
    piano_bank: Option<SampleBank>,
    sound: &'static Patch,
    voices: [Voice; VOICE_COUNT],
    block: u32,
    next_age: u32,
    pedal: bool,
    declick: i32, // Q8, fades out whatever a cut-off voice was doing

    bend_target: Bend,
    bend: Slide,     // of the hand
    usb_bend: Slide, // of the PC
    vibrato: i32,    // Q8
    sway: i32,       // semitones, Q16
    vibrato_phase: u32,
    lead_sway: i32, // semitones, Q16
    lead_sway_phase: u32,

    delay: [i32; DELAY_SIZE],
    delay_pos: u32,
    lfo_phase: u32,
    delay_time: i32, // Q16 samples

    volume_target: i32, // Q24
    volume: i32,        // Q24
    high_pass_1: i32,
    high_pass_2: i32,
    limiter_gain: i32, // Q12
    limiter_hold: u8,
}

// `inline(never)` below keeps the hot loops in functions of their own. Merged into one, they run out of
// registers and every pass goes through the stack.
impl<'a> Synth<'a> {
    /// Loudest sample the limiter lets through: 3 dB below full scale, to spare the original 1-2 W speaker.
    pub const CEILING: i32 = 23_000;

    /// `space` is most of the memory the synth needs, so it comes from outside.
    pub const fn new(space: &'a mut Space) -> Self {
        Self {
            space,
            piano_bank: None,
            sound: &ORGAN,
            voices: [IDLE; VOICE_COUNT],
            block: 0,
            next_age: 0,
            pedal: false,
            declick: 0,
            bend_target: Bend { up: 0, vibrato: 0, steady: false },
            bend: Slide::REST,
            usb_bend: Slide::REST,
            vibrato: 0,
            sway: 0,
            vibrato_phase: 0,
            lead_sway: 0,
            lead_sway_phase: 0,
            delay: [0; DELAY_SIZE],
            delay_pos: 0,
            lfo_phase: 0,
            delay_time: 0,
            volume_target: volume_gain(DEFAULT_VOLUME),
            volume: volume_gain(DEFAULT_VOLUME),
            high_pass_1: 0,
            high_pass_2: 0,
            limiter_gain: 1 << 12,
            limiter_hold: 0,
        }
    }

    pub fn set_piano(&mut self, bank: SampleBank) {
        self.piano_bank = Some(bank);
    }

    /// Bends the theremin notes held on the keys. Call before each block with the newest.
    pub fn set_bend(&mut self, bend: Bend) {
        self.bend_target = bend;
    }

    pub fn space(&self) -> &Space {
        self.space
    }
    pub fn active_voices(&self) -> usize {
        self.voices.iter().filter(|v| v.sounding()).count()
    }
    /// A voice is playing a recording, straight from flash.
    pub fn reads_samples(&self) -> bool {
        self.voices.iter().any(|v| v.sounding() && v.zone.is_some())
    }

    /// What the next `render` will read from the bank, voice by voice, so that something faster than the
    /// processor can fetch it ahead.
    pub fn upcoming(&self) -> impl Iterator<Item = &'static [i16]> {
        let bank = self.piano_bank;
        self.voices.iter().filter(|v| v.sounding()).filter_map(move |v| {
            let frames = ((v.phase + v.step * BLOCK_FRAMES as u32) >> 16) as usize + 2;
            bank.as_ref()?.window::<WINDOW>(v.zone?, v.position)?.get(..frames)
        })
    }

    pub fn handle(&mut self, event: SynthEvent) {
        match event {
            SynthEvent::NoteOn { note, source } => self.note_on(note & 0x7F, source, self.sound),
            SynthEvent::NoteOff { note, source } => self.note_off(note & 0x7F, source),
            SynthEvent::AllOff => {
                for v in &mut self.voices {
                    v.holders = 0;
                    if v.sounding() {
                        v.stage = Stage::Release;
                        v.damped = true;
                    }
                }
            }
            SynthEvent::LetGo(source) => {
                for i in 0..VOICE_COUNT {
                    self.let_go(i, source);
                }
            }
            SynthEvent::Chime(note) => self.note_on(note & 0x7F, 0, &CHIME),
            SynthEvent::Volume(percent) => self.volume_target = volume_gain(percent),
            SynthEvent::UsbBend(up) => self.usb_bend.target = i32::from(up) << 8,
            // Notes already sounding keep the sound they started with.
            SynthEvent::SelectSound(sound) => match sound {
                Sound::Organ => self.sound = &ORGAN,
                Sound::Theremin => self.sound = &THEREMIN,
                Sound::Prisoner => self.sound = &PRISONER,
                Sound::Piano if self.piano_bank.is_some() => self.sound = &PIANO,
                Sound::Piano => {}
            },
            SynthEvent::Pedal(down) => {
                self.pedal = down;
                if !down {
                    for v in &mut self.voices {
                        if v.sounding() && v.patch.pedal && v.holders == 0 {
                            v.stage = Stage::Release;
                        }
                    }
                }
            }
        }
    }

    /// The note a new one should slide from: the newest still held by the same player, unless both belong
    /// to the same chord.
    fn glide_source(&self, patch: &'static Patch, source: u8) -> Option<&Voice> {
        self.voices
            .iter()
            .filter(|v| v.sounding() && v.plays(patch) && v.holders & source != 0)
            .min_by_key(|v| self.next_age.wrapping_sub(v.age))
            .filter(|v| self.block.wrapping_sub(v.started) > CHORD_BLOCKS)
    }

    fn note_on(&mut self, note: u8, mut source: u8, patch: &'static Patch) {
        if patch.lead {
            for v in self.voices.iter_mut().filter(|v| v.stage == Stage::Release && v.plays(patch)) {
                v.damped = true;
            }
        }
        // A note that still fades at another pitch, where the hand left it, is left to fade.
        const SAME_PITCH: i32 = 1 << 14; // a quarter of a semitone
        let bend =
            if source == FROM_USB { self.usb_bend.target } else { i32::from(self.bend_target.up) << 8 };
        for v in self.voices.iter_mut().filter(|v| v.note == note && v.sounding() && v.plays(patch)) {
            if patch.hand && v.stage == Stage::Release && (v.bend - bend).abs() > SAME_PITCH {
                continue;
            }
            if patch.table.is_none() {
                // A struck string: the old sound is damped while a new strike begins.
                source |= v.holders;
                v.holders = 0;
                v.stage = Stage::Release;
                continue;
            }
            // An organ pipe: the note simply continues, so it cannot click or double up.
            v.holders |= source;
            v.stage = Stage::Attack;
            v.damped = false;
            v.started = self.block;
            v.age = self.next_age;
            self.next_age = self.next_age.wrapping_add(1);
            return;
        }
        self.start_voice(note, source, patch);
    }

    #[inline(never)]
    fn start_voice(&mut self, note: u8, source: u8, patch: &'static Patch) {
        // A stolen organ voice carries its phase and level into the new note, which keeps the waveform
        // continuous. Any other stolen voice is cut and its last value faded out.
        let steady = self.bend_target.steady && source != FROM_USB;
        // Slide, phase and vibrato of the note this one grows out of.
        let from = if patch.lead { self.glide_source(patch, source) } else { None }
            .map(|f| (((i32::from(f.note) - i32::from(note)) << 16) + f.glide_2, f.phase, f.vibrato));

        let picked = self.pick_voice();
        let v = &mut self.voices[picked];
        let continues = v.sounding() && v.plays(patch) && patch.table.is_some();
        if !continues {
            if v.sounding() {
                self.declick += v.last * 256;
            }
            *v = IDLE;
        }
        if patch.table.is_some() {
            v.step = NOTE_STEP[usize::from(note)] >> patch.cycles_log2;
        } else {
            let Some(zone) = self.piano_bank.as_ref().and_then(|bank| bank.zone_for(note)) else { return };
            // Ratio of two note frequencies in Q16. One division: they are slow at this width.
            let root = u64::from(NOTE_STEP[usize::from(zone.root_note & 0x7F)]);
            let step = (u64::from(NOTE_STEP[usize::from(note)]) << 16)
                / (root * u64::from(zone.rate_divider.max(1)));
            if step > MAX_SAMPLE_STEP {
                return;
            }
            v.zone = Some(zone);
            v.step = step as u32;
        }
        v.patch = patch;
        v.age = self.next_age;
        self.next_age = self.next_age.wrapping_add(1);
        v.started = self.block;
        v.damped = false;
        v.stage = Stage::Attack;
        (v.glide_1, v.glide_2, v.vibrato) = (0, 0, if steady { 0 } else { FULL_VIBRATO });
        if let Some((glide, phase, vibrato)) = from {
            (v.glide_1, v.glide_2, v.vibrato) = (glide, glide, vibrato);
            if !continues {
                // Grows out of the old note: in step with it, and without a new attack.
                v.phase = phase;
                v.stage = Stage::Decay;
            }
        }
        v.note = note;
        v.holders = source;
    }

    fn note_off(&mut self, note: u8, source: u8) {
        for i in 0..VOICE_COUNT {
            if self.voices[i].note == note {
                self.let_go(i, source);
            }
        }
    }

    fn let_go(&mut self, index: usize, source: u8) {
        let v = &mut self.voices[index];
        if v.holders & source == 0 || !v.sounding() {
            return;
        }
        v.holders &= !source;
        if v.holders == 0 && !(self.pedal && v.patch.pedal) {
            self.release_voice(index);
        }
    }

    /// Letting go of a lead note that a later one has replaced ends it quickly. The last note, or the
    /// last chord, is left to fade.
    fn release_voice(&mut self, index: usize) {
        let v = &mut self.voices[index];
        v.stage = Stage::Release;
        if v.patch.lead {
            let (patch, started) = (v.patch, v.started);
            self.voices[index].damped = self.voices.iter().any(|other| {
                other.sounding()
                    && other.plays(patch)
                    && other.holders != 0
                    && other.started.wrapping_sub(started) as i32 > CHORD_BLOCKS as i32
            });
        }
    }

    /// Free voice, else the quietest released one, else the oldest that only the pedal holds, else the
    /// oldest under a finger.
    #[inline(never)]
    fn pick_voice(&self) -> usize {
        // A free voice is the usual case, and quick to find.
        if let Some(free) = self.voices.iter().position(|v| v.stage == Stage::Idle) {
            return free;
        }
        // Each candidate with its level or age.
        let mut quietest: Option<(usize, i32)> = None;
        let mut pedalled: Option<(usize, u32)> = None;
        let mut oldest = (0, 0);
        for (i, v) in self.voices.iter().enumerate() {
            let age = self.next_age.wrapping_sub(v.age);
            if v.stage == Stage::Release {
                if quietest.is_none_or(|(_, level)| v.level < level) {
                    quietest = Some((i, v.level));
                }
            } else if v.holders == 0 && pedalled.is_none_or(|(_, most)| age > most) {
                pedalled = Some((i, age));
            }
            if age > oldest.1 {
                oldest = (i, age);
            }
        }
        quietest.map(|(i, _)| i).or(pedalled.map(|(i, _)| i)).unwrap_or(oldest.0)
    }

    /// The sensor reports about 60 times a second. Two smoothing stages of 9 ms, and a straight glide
    /// within each block, turn those steps into one continuous slide.
    fn advance_bend(&mut self) {
        let heard = |follows: fn(&Voice) -> bool| self.voices.iter().any(|v| v.level != 0 && follows(v));
        let (by_hand, by_usb) = (heard(Voice::follows_hand), heard(Voice::follows_usb));
        self.bend.target = i32::from(self.bend_target.up) << 8;
        self.bend.advance(by_hand);
        self.usb_bend.advance(by_usb);
        self.vibrato += ((i32::from(self.bend_target.vibrato) << 8) - self.vibrato) >> 4;
        self.vibrato_phase = self.vibrato_phase.wrapping_add(const { slow_step(5.5) });
        self.sway = (sine_at(self.vibrato_phase) * (self.vibrato >> 4)) >> 12;

        // The Prisoner's vibrato: 8 Hz, 20 cents each way, on every note measured. Only a hand in the far
        // zone fades it out, voice by voice.
        self.lead_sway_phase = self.lead_sway_phase.wrapping_add(const { slow_step(8.0) });
        self.lead_sway = sine_at(self.lead_sway_phase) * 13_107 / TABLE_PEAK;
    }

    /// Organ chorus: the dry sound plus a copy whose delay sways by a quarter millisecond.
    #[inline(never)]
    fn apply_chorus(&mut self, bus: &mut Bus) {
        const CENTRE: i32 = 72 << 16;
        const DEPTH: i32 = 12;
        self.lfo_phase = self.lfo_phase.wrapping_add(const { slow_step(6.4) });
        // Sine peak 16000 * depth 12 * 4 is close to depth in Q16.
        let target = CENTRE + sine_at(self.lfo_phase) * DEPTH * 4;
        if self.delay_time == 0 {
            self.delay_time = target;
        }
        let slope = (target - self.delay_time) / FRAMES;

        let mut time = self.delay_time;
        let mut pos = self.delay_pos;
        for s in bus {
            self.delay[pos as usize % DELAY_SIZE] = *s;
            let whole = (time >> 16) as u32;
            let frac = time >> 8 & 0xFF;
            let a = self.delay[pos.wrapping_sub(whole) as usize % DELAY_SIZE];
            let b = self.delay[pos.wrapping_sub(whole + 1) as usize % DELAY_SIZE];
            let wet = a + (((b - a) * frac) >> 8);
            *s = ((*s + wet) * 3) >> 2;
            time += slope;
            pos = pos.wrapping_add(1);
        }
        self.delay_time = target;
        self.delay_pos = pos;
    }

    /// Volume, then a 90 Hz high-pass (the speaker cannot use what is below it), then a limiter.
    #[inline(never)]
    fn master(&mut self, bus: &mut Bus, out: &mut [i16; BLOCK_FRAMES]) {
        const HIGH_PASS_SHIFT: i32 = 7;
        const MIX_LIMIT: i32 = 260_000;
        let volume_slope = (self.volume_target - self.volume).clamp(-ONE / 64, ONE / 64) / FRAMES;

        let mut volume = self.volume;
        let mut hp1 = self.high_pass_1;
        let mut hp2 = self.high_pass_2;
        let mut peak = 0;
        for s in &mut *bus {
            // The clamp is far above any normal mix; it only rules out overflow.
            let mut x = ((*s).clamp(-MIX_LIMIT, MIX_LIMIT) * (volume >> 12)) >> 12;
            volume += volume_slope;
            hp1 += ((x << 8) - hp1) >> HIGH_PASS_SHIFT;
            x -= (hp1 + 128) >> 8; // to the nearest, so that silence is exactly zero
            hp2 += ((x << 8) - hp2) >> HIGH_PASS_SHIFT;
            x -= (hp2 + 128) >> 8;
            *s = x;
            peak = peak.max(x.abs());
        }
        self.volume = if volume_slope == 0 { self.volume_target } else { volume };
        self.high_pass_1 = hp1;
        self.high_pass_2 = hp2;

        // Gain drops within one block, holds for longer than one cycle of the lowest note so it cannot
        // follow the waveform itself, then recovers over about 0.2 s. The clamp only catches the first
        // moments of a sudden peak.
        const UNITY: i32 = 1 << 12;
        const RECOVERY: i32 = 27;
        const HOLD_BLOCKS: u8 = 30; // 40 ms
        let wanted = if peak > Self::CEILING { Self::CEILING * UNITY / peak } else { UNITY };
        let mut next = self.limiter_gain;
        if wanted <= self.limiter_gain {
            next = wanted;
            self.limiter_hold = HOLD_BLOCKS;
        } else if self.limiter_hold > 0 {
            self.limiter_hold -= 1;
        } else {
            next = wanted.min(self.limiter_gain + RECOVERY);
        }
        let mut gain = self.limiter_gain << 12;
        let gain_slope = ((next - self.limiter_gain) << 12) / FRAMES;
        for (o, s) in zip(out, bus) {
            gain += gain_slope;
            let y = (*s * (gain >> 12)) >> 12;
            *o = y.clamp(-Self::CEILING, Self::CEILING) as i16;
        }
        self.limiter_gain = next;
    }

    pub fn render(&mut self, out: &mut [i16; BLOCK_FRAMES]) {
        let mut chorus = [0; BLOCK_FRAMES];
        let mut dry = [0; BLOCK_FRAMES];
        let mut lead = [0; BLOCK_FRAMES];
        self.block = self.block.wrapping_add(1);
        self.advance_bend();
        let hand = Hand {
            bend: self.bend.second,
            usb_bend: self.usb_bend.second,
            steady: self.bend_target.steady,
            sway: self.sway,
            lead_sway: self.lead_sway,
        };
        for v in self.voices.iter_mut().filter(|v| v.sounding()) {
            let bus = if v.patch.chorus {
                &mut chorus
            } else if v.patch.lead {
                &mut lead
            } else {
                &mut dry
            };
            render_voice(v, bus, &hand, self.piano_bank.as_ref());
        }
        for (d, l) in zip(&mut dry, &lead) {
            *d += l;
        }
        self.space.process(&lead, &mut dry);
        self.apply_chorus(&mut chorus);
        for (d, c) in zip(&mut dry, &chorus) {
            *d += c + (self.declick >> 8);
            self.declick -= self.declick / 64;
        }
        if self.declick.abs() < 64 {
            self.declick = 0;
        }
        self.master(&mut dry, out);
    }
}

/// What the hand does to the notes during one block.
struct Hand {
    bend: i32,
    usb_bend: i32, // and the PC, to its own notes
    steady: bool,
    sway: i32,
    lead_sway: i32,
}

/// The nearest value below, for slow movements.
fn sine_at(phase: u32) -> i32 {
    i32::from(SINE[(phase >> (32 - TABLE_BITS)) as usize])
}

/// A table at a phase, on a straight line between two entries.
#[inline(always)]
fn read(table: &Table, phase: u32) -> i32 {
    let at = (phase >> (32 - TABLE_BITS)) as usize;
    let frac = (phase >> (32 - TABLE_BITS - 15) & 0x7FFF) as i32;
    let (a, b) = (i32::from(table[at]), i32::from(table[at + 1]));
    a + (((b - a) * frac) >> 15)
}

/// How much to add to `step` per frame to reach `next_step` in one block.
fn step_slope(step: u32, next_step: u32) -> u32 {
    (next_step.wrapping_sub(step) as i32 / FRAMES) as u32
}

/// Phase step for a pitch in Q16 semitones. Straight lines between semitones are within 0.8 cent of the
/// true curve.
fn step_for(pitch: i32) -> u32 {
    let pitch = pitch.clamp(0, 126 << 16) as u32;
    let note = (pitch >> 16) as usize;
    let (low, high) = (NOTE_STEP[note], NOTE_STEP[note + 1]);
    low + ((u64::from(high - low) * u64::from(pitch & 0xFFFF)) >> 16) as u32
}

fn next_level(v: &mut Voice) -> i32 {
    let p = v.patch;
    let level = match (v.stage, v.zone) {
        (Stage::Attack, _) => {
            if v.level + p.attack_step < ONE {
                return v.level + p.attack_step;
            }
            v.stage = Stage::Decay;
            return ONE;
        }
        (Stage::Decay, Some(zone)) if v.position < zone.loop_start => v.level,
        (Stage::Decay, Some(zone)) => mul_q15(v.level, zone.tail_decay),
        (Stage::Decay, None) => p.sustain + mul_q15(v.level - p.sustain, p.decay),
        (Stage::Release, Some(zone)) => mul_q15(v.level, zone.release),
        (Stage::Release, None) => mul_q15(v.level, if p.lead && v.damped { p.damp } else { p.release }),
        (Stage::Idle, _) => 0,
    };
    if level >= SILENT {
        return level;
    }
    v.stage = Stage::Idle; // fades to zero over this block, then the voice is free
    0
}

fn render_voice(v: &mut Voice, bus: &mut Bus, hand: &Hand, bank: Option<&SampleBank>) {
    let mut next_step = v.step;
    let mut pitch = i32::from(v.note) << 16;
    if v.patch.lead {
        // Two stages of 31 ms: an S-shaped slide of about 0.12 s, as in the recording.
        v.glide_1 -= v.glide_1 / 23;
        v.glide_2 += (v.glide_1 - v.glide_2) / 23;
    }
    if v.patch.hand {
        if v.follows_hand() {
            v.bend = hand.bend;
            v.vibrato = (v.vibrato + if hand.steady { -1 } else { 1 }).clamp(0, FULL_VIBRATO);
        } else if v.follows_usb() {
            v.bend = hand.usb_bend;
        }
        pitch += v.bend
            + v.glide_2
            + if v.patch.lead {
                hand.lead_sway * v.vibrato / FULL_VIBRATO
            } else if v.holders == FROM_USB {
                0
            } else {
                hand.sway
            };
        next_step = step_for(pitch);
        if v.level == 0 {
            v.step = next_step;
        }
    }
    // A recording starts at full level: its own attack must not be softened.
    if v.zone.is_some() && v.stage == Stage::Attack {
        v.level = ONE;
        v.stage = Stage::Decay;
    }
    let from = mul_q15(v.level, v.patch.gain);
    v.level = next_level(v);
    if v.patch.lead {
        render_partials(v, bus, pitch, next_step);
        return;
    }
    let slope = (mul_q15(v.level, v.patch.gain) - from) / FRAMES;
    if let Some(zone) = v.zone {
        render_sample(v, bus, zone, bank, from, slope);
    } else if let Some(table) = v.patch.table {
        render_table(v, bus, table, from, slope, next_step);
    }
}

#[inline(never)]
fn render_table(v: &mut Voice, bus: &mut Bus, table: &Table, mut amp: i32, slope: i32, next_step: u32) {
    let mut step = v.step;
    let step_slope = step_slope(step, next_step);
    let mut phase = v.phase;
    let mut value = 0;
    for out in bus {
        value = (read(table, phase) * (amp >> 9)) >> 15;
        *out += value;
        phase = phase.wrapping_add(step);
        step = step.wrapping_add(step_slope);
        amp += slope;
    }
    v.step = next_step;
    v.phase = phase;
    v.last = value;
}

/// Most frames of a recording that one block can touch.
const WINDOW: usize = 2 * BLOCK_FRAMES + 1;
/// Two frames per sample. Faster, and a block could run past its window.
const MAX_SAMPLE_STEP: u64 = 2 << 16;
const _: () = assert!(LOOP_OVERRUN > WINDOW);

#[inline(never)]
fn render_sample(
    v: &mut Voice,
    bus: &mut Bus,
    zone: &SampleZone,
    bank: Option<&SampleBank>,
    mut amp: i32,
    slope: i32,
) {
    let Some(window) = bank.and_then(|b| b.window::<WINDOW>(zone, v.position)) else {
        v.stage = Stage::Idle; // the bank is shorter than its own list says
        return;
    };
    let mut offset = v.phase; // Q16 frames from the start of the window
    let mut value = 0;
    for out in bus {
        let at = (offset >> 16) as usize % (WINDOW - 1); // never wraps, and the compiler can see it fits
        let frac = ((offset & 0xFFFF) >> 2) as i32;
        let (a, b) = (i32::from(window[at]), i32::from(window[at + 1]));
        value = ((a + (((b - a) * frac) >> 14)) * (amp >> 9)) >> 15;
        *out += value;
        offset += v.step;
        amp += slope;
    }
    v.position += offset >> 16;
    v.phase = offset & 0xFFFF;
    if v.position >= zone.loop_start + zone.loop_frames {
        v.position -= zone.loop_frames;
    }
    v.last = value;
}

/// The Prisoner's instrument as three groups of partials: the fundamental, the second, and the rest.
/// Their levels follow the pitch as measured, note by note, between G4 and D6. Below that the overtones
/// rise instead, so a small speaker can still carry the note.
#[inline(never)]
fn render_partials(v: &mut Voice, bus: &mut Bus, pitch: i32, next_step: u32) {
    /// Pitch, Q16, and the level of each group, Q12.
    #[rustfmt::skip]
    static TONES: [(i32, [i32; 3]); 13] = [
        (36 << 16, [2900, 3250, 1630]), (48 << 16, [2900, 2580, 750]), (60 << 16, [2580, 1630, 140]),
        (67 << 16, [2750, 1580, 38]),   (69 << 16, [3450, 2100, 108]), (71 << 16, [3450, 1790, 95]),
        (72 << 16, [3870, 2050, 105]),  (74 << 16, [4340, 215, 38]),   (76 << 16, [4820, 375, 62]),
        (79 << 16, [3870, 88, 10]),     (81 << 16, [3960, 100, 10]),   (86 << 16, [2053, 74, 6]),
        (97 << 16, [1450, 42, 4])];
    let pitch = pitch.clamp(TONES[0].0, TONES[TONES.len() - 1].0 - 1);
    let mut upper = 1;
    while upper < TONES.len() - 1 && TONES[upper].0 <= pitch {
        upper += 1;
    }
    let (low_pitch, low) = &TONES[upper - 1];
    let (high_pitch, high) = &TONES[upper];
    let mix = (pitch - low_pitch) / ((high_pitch - low_pitch) >> 12); // Q12

    let amp = mul_q15(v.level, v.patch.gain) >> 8; // finer steps than the output, for smooth fades
    let mut now = v.tone;
    let mut slope = [0; 3];
    for i in 0..3 {
        let weight = low[i] + (((high[i] - low[i]) * mix) >> 12);
        v.tone[i] = amp * weight;
        slope[i] = (v.tone[i] - now[i]) / FRAMES;
    }
    let mut phase = v.phase;
    let mut step = v.step;
    let step_slope = step_slope(step, next_step);
    let mut value = 0;
    for out in bus {
        value = (read(&SINE, phase) * (now[0] >> 13)
            + read(&SINE, phase.wrapping_mul(2)) * (now[1] >> 13)
            + read(&tables::OVERTONES, phase) * (now[2] >> 13))
            >> 15;
        *out += value;
        phase = phase.wrapping_add(step);
        step = step.wrapping_add(step_slope);
        for i in 0..3 {
            now[i] += slope[i];
        }
    }
    v.phase = phase;
    v.step = next_step;
    v.last = value;
}
