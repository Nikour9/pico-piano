//! Shared by the tests: a synth with a recorder on its output.
#![allow(dead_code)]

use std::f64::consts::TAU;

use pico_piano_core::space::Space;
use pico_piano_core::synth::{BLOCK_FRAMES, FROM_KEYS, SAMPLE_RATE, Sound, Synth, SynthEvent};

pub struct Rig {
    pub synth: Synth<'static>,
    pub audio: Vec<i32>,
}

impl Rig {
    pub fn new(sound: Sound, volume: u8) -> Self {
        let mut rig = Self { synth: Synth::new(Box::leak(Box::default())), audio: Vec::new() };
        rig.send(SynthEvent::SelectSound(sound));
        rig.send(SynthEvent::Volume(volume));
        rig.run(0.2);
        rig.audio.clear();
        rig
    }
    pub fn send(&mut self, event: SynthEvent) {
        self.synth.handle(event);
    }
    pub fn on(&mut self, note: u8) {
        self.send(SynthEvent::NoteOn { note, source: FROM_KEYS });
    }
    pub fn off(&mut self, note: u8) {
        self.send(SynthEvent::NoteOff { note, source: FROM_KEYS });
    }
    pub fn blocks(&mut self, count: usize) {
        let mut block = [0; BLOCK_FRAMES];
        for _ in 0..count {
            self.synth.render(&mut block);
            self.audio.extend(block.iter().map(|&s| i32::from(s)));
        }
    }
    pub fn run(&mut self, seconds: f64) {
        self.blocks((seconds * 750.0).round() as usize);
    }
    pub fn peak(&self) -> i32 {
        peak(&self.audio)
    }
    pub fn max_step(&self) -> i32 {
        self.audio.windows(2).map(|w| (w[1] - w[0]).abs()).max().unwrap_or(0)
    }
    pub fn space(&self) -> &Space {
        self.synth.space()
    }
    /// Level at one frequency over the whole recording.
    pub fn level_at(&self, hz: f64) -> f64 {
        level_at(&self.audio, hz)
    }
}

pub fn peak(audio: &[i32]) -> i32 {
    audio.iter().map(|s| s.abs()).max().unwrap_or(0)
}

pub fn hz(note: f64) -> f64 {
    440.0 * ((note - 69.0) / 12.0).exp2()
}

pub fn level_at(audio: &[i32], hz: f64) -> f64 {
    let count = audio.len() as f64;
    let (mut re, mut im) = (0.0, 0.0);
    for (i, &s) in audio.iter().enumerate() {
        let t = i as f64;
        let (sin, cos) = (TAU * hz * t / f64::from(SAMPLE_RATE)).sin_cos();
        let s = f64::from(s) * (1.0 - (TAU * t / count).cos());
        re += s * cos;
        im += s * sin;
    }
    2.0 * re.hypot(im) / count
}

/// Repeatable random numbers.
pub struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 32) as u32
    }
    pub fn below(&mut self, limit: u32) -> u32 {
        self.next() % limit
    }
    /// From a bell curve of width 1.
    pub fn normal(&mut self) -> f64 {
        let uniform = |x: u32| (f64::from(x) + 0.5) / 4_294_967_296.0;
        let (a, b) = (uniform(self.next()), uniform(self.next()));
        (-2.0 * a.ln()).sqrt() * (TAU * b).cos()
    }
}
