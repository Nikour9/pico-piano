//! Sound from a PC whose clock is a little off, and whose packets do not come on the dot.

mod common;

use common::{Random, level_at};
use pico_piano_core::loops::Bus;
use pico_piano_core::pc_audio::{PcAudio, QUEUE};
use pico_piano_core::spsc_queue::{Producer, SpscQueue};
use pico_piano_core::synth::{BLOCK_FRAMES, Sound, SynthEvent};
use std::f64::consts::TAU;

const BLOCK_MS: f64 = 4.0 / 3.0;

/// A PC that plays a tone.
struct Pc {
    queue: Producer<'static, i16, QUEUE>,
    /// How much faster its clock runs.
    ppm: f64,
    hz: f64,
    packet: u32,
    offset_ms: f64,
    /// Packets come up to this much late.
    late_ms: f64,
    arrives_ms: f64,
    random: Random,
}

struct Rig {
    pc: Pc,
    player: PcAudio,
    input: pico_piano_core::spsc_queue::Consumer<'static, i16, QUEUE>,
    session: u32,
    now_ms: f64,
    audio: Vec<i32>,
    longest: usize,
}

impl Pc {
    fn send_until(&mut self, now_ms: f64) {
        while self.arrives_ms <= now_ms {
            for i in 0..48 {
                let t = f64::from(self.packet * 48 + i) / 48_000.0;
                assert!(self.queue.push((20_000.0 * (TAU * self.hz * t).sin()).round() as i16));
            }
            self.packet += 1;
            self.plan();
        }
    }
    fn plan(&mut self) {
        let late = self.late_ms * f64::from(self.random.below(1000)) / 1000.0;
        self.arrives_ms = self.offset_ms + f64::from(self.packet) / (1.0 + self.ppm / 1e6) + late;
    }
    /// Silence on the wire for this long.
    fn pause(&mut self, ms: f64) {
        self.offset_ms += ms;
        self.arrives_ms += ms;
    }
}

impl Rig {
    fn new(ppm: f64, hz: f64, late_ms: f64) -> Self {
        let (queue, input) = Box::leak(Box::new(SpscQueue::new())).split();
        let mut pc =
            Pc { queue, ppm, hz, packet: 0, offset_ms: 0.37, late_ms, arrives_ms: 0.0, random: Random(7) };
        pc.plan();
        Self { pc, player: PcAudio::new(), input, session: 1, now_ms: 0.0, audio: Vec::new(), longest: 0 }
    }
    fn block(&mut self) -> bool {
        self.now_ms += BLOCK_MS;
        self.pc.send_until(self.now_ms);
        let mut out: Bus = [0; BLOCK_FRAMES];
        let playing = self.player.render(&mut self.input, self.session, &mut out);
        self.longest = self.longest.max(self.input.waiting());
        self.audio.extend(out);
        playing
    }
    fn run(&mut self, seconds: f64) {
        for _ in 0..(seconds * 750.0) as usize {
            self.block();
        }
    }
}

/// What is left of a tone once the tone itself is taken out, relative to it, in dB.
fn noise(audio: &[i32]) -> f64 {
    // The best fit of x[n+1] + x[n-1] = c x[n]: exact for any one steady tone.
    let sums = audio.windows(3).fold((0.0, 0.0), |(a, b), w| {
        let (l, m, r) = (f64::from(w[0]), f64::from(w[1]), f64::from(w[2]));
        (a + (l + r) * m, b + m * m)
    });
    let c = sums.0 / sums.1;
    let rest: f64 =
        audio.windows(3).map(|w| (f64::from(w[0]) + f64::from(w[2]) - c * f64::from(w[1])).powi(2)).sum();
    10.0 * (rest / sums.1).log10()
}

#[test]
fn clocks_that_disagree_never_break_the_sound() {
    for ppm in [-500.0, -80.0, 0.0, 3.0, 120.0, 500.0] {
        let mut r = Rig::new(ppm, 1000.0, 0.2);
        r.run(120.0);
        assert!(r.player.playing() && r.player.gaps() == 0, "{ppm}");
        assert!((f64::from(r.player.drift_ppm()) - ppm).abs() < 60.0, "{ppm}: {}", r.player.drift_ppm());
        // 1.3 ms for a block, 1 ms in reserve, and what does not line up.
        assert!((60..190).contains(&r.player.delay()), "{ppm}: {}", r.player.delay());
        // In a second near the end nothing jumps, and the level is what the PC sent.
        let end = &r.audio[r.audio.len() - 48_000..];
        let steps = end.windows(2).map(|w| (w[1] - w[0]).abs()).max().unwrap();
        assert!(steps < 2_640, "{ppm}: {steps}");
        assert!((level_at(end, 1000.0 * (1.0 + ppm / 1e6)) - 20_000.0).abs() < 60.0, "{ppm}");
        assert!(noise(end) < -76.0, "{ppm}: {}", noise(end));
    }
}

#[test]
fn high_notes_stay_clean() {
    // Halfway between two samples is the hardest place.
    for (hz, loss) in [(4_000.0, 20.0), (10_000.0, 200.0), (15_000.0, 2_000.0)] {
        let mut r = Rig::new(200.0, hz, 0.0);
        r.run(30.0);
        let end = &r.audio[r.audio.len() - 2_400..];
        let level = level_at(end, hz * (1.0 + 200.0 / 1e6));
        assert!((level - 20_000.0).abs() < loss, "{hz}: {level}");
    }
}

#[test]
fn starts_and_stops_without_a_click() {
    let mut r = Rig::new(0.0, 100.0, 0.0);
    r.run(0.5);
    r.pc.pause(1e9);
    r.run(0.1);
    assert!(!r.player.playing());
    let (at, steps) =
        r.audio.windows(2).map(|w| (w[1] - w[0]).abs()).enumerate().max_by_key(|x| x.1).unwrap();
    assert!(steps < 700, "{steps} at {at}: {:?}", &r.audio[at.saturating_sub(12)..at + 12]);
    assert!(r.audio[r.audio.len() - 1000..].iter().all(|&s| s == 0));
}

#[test]
fn a_new_stream_is_no_fault_but_a_break_is() {
    let mut r = Rig::new(50.0, 440.0, 0.1);
    r.run(20.0);
    let before = r.player.delay();
    r.pc.pause(20.0);
    r.run(0.01);
    r.session += 2; // closed and opened
    r.run(5.0);
    assert!(r.player.playing());
    assert_eq!(r.player.gaps(), 0);
    r.pc.pause(1_000.0); // a program that pauses without closing
    r.run(5.0);
    assert_eq!(r.player.gaps(), 0);
    // A PC that is late now and then gets more time, until it no longer matters.
    for _ in 0..12 {
        r.pc.pause(4.0);
        r.run(0.1);
        r.pc.pause(-4.0);
        r.run(4.0);
    }
    assert!((1..12).contains(&r.player.gaps()), "{}", r.player.gaps());
    let gaps = r.player.gaps();
    r.run(20.0);
    for _ in 0..5 {
        r.pc.pause(4.0);
        r.run(0.1);
        r.pc.pause(-4.0);
        r.run(4.0);
    }
    assert_eq!(r.player.gaps(), gaps);
    assert!(r.player.delay() > before && r.player.delay() < before + 260, "{}", r.player.delay());
    // The next stream gets a fresh start, and pauses that nothing could cover do not lengthen the queue.
    r.pc.pause(20.0);
    r.run(0.02);
    r.session += 2;
    r.run(10.0);
    for _ in 0..5 {
        r.pc.pause(30.0);
        r.run(8.0);
    }
    assert_eq!(r.player.gaps(), gaps + 5);
    assert!(r.player.delay() < before + 30, "{} {before}", r.player.delay());
}

#[test]
fn a_burst_does_not_leave_the_sound_behind() {
    let mut r = Rig::new(0.0, 440.0, 0.0);
    r.run(5.0);
    let before = r.player.delay();
    r.pc.pause(-3.0); // 3 ms too much at once
    r.run(8.0);
    assert!(r.player.gaps() == 0 && r.player.delay() < before + 40, "{} {before}", r.player.delay());
    r.pc.pause(-9.0); // too much to work off
    r.run(1.0);
    assert!(r.player.playing() && r.longest < QUEUE);
    assert!(r.player.delay() < before + 60, "{} {before}", r.player.delay());
}

#[test]
fn random_streams_never_confuse_it() {
    let mut random = Random(3);
    for round in 0..200 {
        let mut r =
            Rig::new(f64::from(random.below(1000)) - 500.0, 440.0, f64::from(random.below(30)) / 10.0);
        for _ in 0..40 {
            r.run(f64::from(random.below(200)) / 1000.0);
            r.pc.pause(f64::from(random.below(9)));
            r.session += random.below(2);
            assert!(r.audio.iter().all(|s| s.abs() < 27_000), "{round}");
            r.audio.clear();
        }
        r.pc.late_ms = 0.0;
        r.run(3.0);
        assert!(r.player.playing(), "{round}");
        assert!(r.player.delay() < 460, "{round}: {}", r.player.delay());
    }
}

#[test]
fn goes_through_volume_and_limiter_like_the_rest() {
    let mut rig = common::Rig::new(Sound::Pc, 50);
    let tone = |n: usize, peak: f64| (peak * (TAU * 1000.0 * n as f64 / 48_000.0).sin()) as i32;
    let mut peaks = Vec::new();
    for (volume, level) in [(50, 20_000.0), (100, 32_000.0)] {
        rig.send(SynthEvent::Volume(volume));
        let mut peak = 0;
        for block in 0..750 {
            let line: Bus = std::array::from_fn(|i| tone(block * BLOCK_FRAMES + i, level));
            let mut out = [0; BLOCK_FRAMES];
            rig.synth.render_with(Some(&line), &mut out);
            if block > 600 {
                peak = out.iter().fold(peak, |p, s| p.max(s.abs()));
            }
        }
        peaks.push(i32::from(peak));
    }
    assert!((peaks[0] - 10_000).abs() < 200, "{peaks:?}");
    assert!(peaks[1] > 21_000 && peaks[1] <= 23_000, "{peaks:?}");
}
