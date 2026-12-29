//! Hand tracking, the playing rules, the voice, and the hand as a pedal.

mod common;

use common::{Random, Rig, hz};
use pico_piano_core::hand_pedal::HandPedal;
use pico_piano_core::hand_tracker::HandTracker;
use pico_piano_core::synth::{FROM_KEYS, FROM_USB, Sound, SynthEvent};
use pico_piano_core::theremin::{Bend, NoteSet, Theremin};
use pico_piano_core::vl53l0x::DistanceReading;

const READING_US: u32 = 16_850; // as measured on the board

struct Hand {
    tracker: HandTracker,
    now: u32,
}

impl Hand {
    fn new() -> Self {
        Self { tracker: HandTracker::default(), now: 1_000_000 }
    }
    fn reading(&mut self, mm: u16, valid: bool, status: u8, signal: u16) {
        self.now += READING_US;
        self.tracker.update(&DistanceReading { time_us: self.now, mm, valid, status, signal });
        self.tracker.tick(self.now);
    }
    fn see(&mut self, mm: f64) {
        self.reading(mm.round() as u16, true, 11, 500);
    }
    fn miss(&mut self) {
        self.reading(8190, false, 6, 30);
    }
    fn hold(&mut self, mm: f64, readings: u32) {
        (0..readings).for_each(|_| self.see(mm));
    }
    fn mm(&self) -> f64 {
        f64::from(self.tracker.mm())
    }
}

#[test]
fn still_hand_is_calm_and_moving_hand_is_not_late() {
    let mut h = Hand::new();
    let mut random = Random(1);
    h.hold(250.0, 60);
    let mut sum = 0.0;
    for _ in 0..600 {
        h.see(250.0 + 4.0 * random.normal());
        sum += (h.mm() - 250.0).powi(2);
    }
    let wobble_cents = (sum / 600.0).sqrt() / 300.0 * 1200.0;
    // A quick move: 200 mm in 0.4 s, then stop.
    let (mut worst, mut position) = (0.0f64, 350.0);
    h.hold(350.0, 60);
    while position > 150.0 {
        h.see(position);
        worst = worst.max((h.mm() - position).abs());
        position -= 500.0 * f64::from(READING_US) * 1e-6;
    }
    let lag_ms = worst / 500.0 * 1000.0;
    let mut settle = 0;
    while (h.mm() - 150.0).abs() > 7.5 && settle < 100 {
        h.see(150.0);
        settle += 1;
    }
    let settle_us = settle * READING_US;
    println!("still hand: {wobble_cents:.1} cents rms from 4 mm noise.");
    println!("moving: {lag_ms:.0} ms behind, settles in {settle_us} us");
    assert!(wobble_cents < 7.0 && lag_ms < 60.0 && settle_us < 150_000);
}

#[test]
fn glitches_and_edges() {
    let mut h = Hand::new();
    h.see(200.0);
    assert!(!h.tracker.present()); // one reading proves nothing
    h.see(205.0);
    assert!(h.tracker.present());
    h.hold(200.0, 30);
    let before = h.mm();
    h.see(400.0); // one wild reading
    assert!(h.tracker.present() && (h.mm() - before).abs() < 1.0);
    h.hold(200.0, 3);
    h.miss();
    assert!(h.tracker.present()); // one dropout
    h.see(200.0);
    h.hold(330.0, 2); // a real jump is believed on the second reading
    assert!((h.mm() - 330.0).abs() < 1.0);
    h.miss();
    h.miss();
    assert!(!h.tracker.present());
    h.hold(200.0, 5);
    h.tracker.tick(h.now + 150_000); // the sensor went quiet
    assert!(!h.tracker.present());
}

#[test]
fn a_hand_is_only_believed_or_lost_twice_in_a_row() {
    let mut h = Hand::new();
    h.see(200.0);
    h.miss();
    h.see(200.0);
    assert!(!h.tracker.present());
    h.hold(200.0, 30);
    for _ in 0..5 {
        h.miss();
        h.see(200.0);
        h.see(330.0); // wild, but never twice running
        h.see(200.0);
        h.see(330.0);
        h.see(200.0);
    }
    assert!(h.tracker.present() && (h.mm() - 200.0).abs() < 1.0);
    h.tracker.tick(h.now + 90_000); // late, but not yet gone
    assert!(h.tracker.present());
    (0..10u8).for_each(|step| h.see(200.0 + 20.0 * f64::from(step)));
    assert!(h.tracker.speed() > 500.0);
    h.hold(100.0, 2); // another hand, or the same after a jump: no speed yet
    assert!(h.mm() == 100.0 && h.tracker.speed() == 0.0);
}

struct Player {
    hand: Hand,
    t: Theremin,
}

impl Player {
    fn new() -> Self {
        Self { hand: Hand::new(), t: Theremin::new() }
    }
    fn key(&mut self, note: u8, down: bool) {
        self.t.key(note, down, self.hand.now);
    }
    fn wait(&mut self, seconds: f64) {
        self.hand.now += (seconds * 1e6) as u32;
    }
    fn playing(&mut self) -> Vec<u8> {
        self.t.update(&self.hand.tracker, self.hand.now);
        self.t.notes().iter().collect()
    }
    fn up(&mut self) -> f64 {
        self.t.update(&self.hand.tracker, self.hand.now);
        f64::from(self.t.bend().up) / 256.0
    }
}

fn survives_packing(bend: Bend) -> bool {
    Bend::unpack(bend.pack()) == bend
}

#[test]
fn note_sets_list_their_notes_in_order() {
    let notes = [0, 1, 31, 32, 63, 64, 95, 96, 126, 127];
    let mut set = NoteSet::of(&notes);
    assert_eq!(set.iter().collect::<Vec<_>>(), notes);
    set.remove(64);
    assert!(!set.has(64) && set.has(63) && !set.is_empty());
    assert_eq!(NoteSet::of(&notes).without(set).iter().collect::<Vec<_>>(), [64]);
}

#[test]
fn every_held_key_sounds_and_bends() {
    let mut p = Player::new();
    assert!(p.playing().is_empty());
    [60, 64, 67].into_iter().for_each(|note| p.key(note, true));
    assert!(p.playing() == [60, 64, 67] && p.up() == 0.0 && !p.t.bend().steady); // no hand needed
    for mm in [419.0, 435.0, 400.0, 370.0] {
        // Anywhere in the far zone: exact, no vibrato.
        p.hand.hold(mm, 60);
        assert!(p.playing() == [60, 64, 67] && p.up() == 0.0 && p.t.bend().vibrato == 0);
        assert!(p.t.bend().steady && survives_packing(p.t.bend()));
    }
    p.hand.hold(210.0, 80);
    p.playing();
    assert!(!p.t.bend().steady && survives_packing(p.t.bend()));
    assert!((p.up() - 6.0).abs() < 0.05);
    p.hand.hold(40.0, 80);
    assert_eq!(p.up(), 12.0);
    p.wait(0.2);
    p.key(64, false); // one finger up: only that note ends, a moment later
    assert_eq!(p.playing(), [60, 64, 67]);
    p.wait(0.06);
    assert_eq!(p.playing(), [60, 67]);
    p.key(65, true);
    assert_eq!(p.playing(), [60, 65, 67]);
}

#[test]
fn hand_alone_keeps_the_last_chord() {
    let mut p = Player::new();
    p.hand.hold(200.0, 3);
    assert_eq!(p.playing(), [60]); // before any key: middle C
    [57, 60, 64].into_iter().for_each(|note| p.key(note, true));
    assert_eq!(p.playing(), [57, 60, 64]);
    p.wait(0.5);
    for note in [60, 57, 64] {
        p.key(note, false); // fingers lift unevenly
        assert_eq!(p.playing(), [57, 60, 64]); // and no note stops in between
        p.wait(0.03);
        assert_eq!(p.playing(), [57, 60, 64]);
    }
    p.hand.hold(200.0, 3);
    assert_eq!(p.playing(), [57, 60, 64]);
    p.key(50, true); // a new key starts afresh
    assert_eq!(p.playing(), [50]);
    // Playing a line with overlapping keys leaves only its last note.
    p.wait(0.3);
    p.key(52, true);
    p.wait(0.1);
    p.key(50, false);
    assert_eq!(p.playing(), [52]); // the replaced note ends at once
    p.wait(0.4);
    p.key(52, false);
    assert_eq!(p.playing(), [52]);
    let before = p.up();
    p.hand.miss();
    p.hand.miss();
    assert!(p.playing().is_empty() && p.up() == before); // fades at the pitch it had
}

#[test]
fn panic_waits_for_hands_off() {
    let mut p = Player::new();
    p.hand.hold(200.0, 10);
    p.key(60, true);
    assert!(!p.playing().is_empty());
    p.t.panic();
    p.hand.hold(200.0, 10);
    assert!(p.playing().is_empty());
    p.key(60, false);
    assert!(p.playing().is_empty());
    p.hand.miss();
    p.hand.miss();
    assert!(p.playing().is_empty());
    p.hand.hold(200.0, 10);
    assert!(!p.playing().is_empty());
}

#[test]
fn a_panic_with_a_held_key_needs_no_hand() {
    let mut p = Player::new();
    p.key(60, true);
    p.t.panic();
    assert!(p.playing().is_empty() && p.playing().is_empty());
    p.key(60, false);
    p.playing();
    p.key(62, true);
    assert_eq!(p.playing(), [62]);
    p.t.release_keys(); // as when another sound is chosen
    assert!(p.playing().is_empty());
}

#[test]
fn only_what_was_let_go_together_stays_together() {
    let mut p = Player::new();
    p.wait(1.0);
    [60, 62].into_iter().for_each(|note| p.key(note, true));
    p.key(60, false);
    p.wait(0.02);
    p.key(64, true); // the melody went on: 60 is over
    p.key(62, false);
    p.key(64, false);
    p.key(50, false); // never pressed, e.g. held since before a panic
    p.hand.hold(200.0, 3);
    assert_eq!(p.playing(), [62, 64]);
}

#[test]
fn a_hand_on_the_edge_of_the_far_zone_does_not_flicker() {
    let mut p = Player::new();
    for (mm, steady) in [(365.0, true), (355.0, true), (345.0, false), (355.0, false), (365.0, true)] {
        p.hand.hold(mm, 60);
        p.playing();
        assert_eq!(p.t.bend().steady, steady, "at {mm} mm");
    }
}

#[test]
fn vibrato_only_when_still() {
    let mut p = Player::new();
    for step in 0..75 {
        p.hand.see(f64::from(400 - 4 * step));
        p.up();
        assert_eq!(p.t.bend().vibrato, 0);
    }
    let mut depths = Vec::new();
    for _ in 0..120 {
        p.hand.see(100.0);
        p.up();
        depths.push(p.t.bend().vibrato);
    }
    assert!(p.t.bend().vibrato > 150);
    assert!(depths.windows(2).all(|d| d[1] - d[0] < 10)); // comes gently
}

fn run(v: &mut Rig, semitones_up: f64, vibrato: u8, blocks: usize) {
    v.synth.set_bend(Bend { up: (semitones_up * 256.0).round() as u16, vibrato, steady: false });
    v.blocks(blocks);
}
fn voice() -> Rig {
    Rig::new(Sound::Theremin, 50)
}
fn level(v: &Rig, note: f64) -> f64 {
    v.level_at(hz(note))
}

#[test]
fn whole_chord_moves_in_tune() {
    for up in [0.0, 3.5, 7.25, 12.0] {
        let mut v = voice();
        [60, 64, 67].into_iter().for_each(|note| v.on(note));
        run(&mut v, up, 0, 200);
        v.audio.clear();
        run(&mut v, up, 0, 750);
        for note in [60.0, 64.0, 67.0] {
            let at = |cents: &i32| level(&v, note + up + f64::from(*cents) / 100.0);
            let best = (-20..=20).max_by(|a, b| at(a).total_cmp(&at(b))).unwrap();
            assert!(at(&best) > 1000.0 && best.abs() <= 2);
        }
        assert!(level(&v, 62.5 + up) < 20.0); // and nothing in between
    }
}

#[test]
fn released_and_usb_notes_stay_put() {
    let mut v = voice();
    v.send(SynthEvent::NoteOn { note: 60, source: FROM_USB });
    v.send(SynthEvent::NoteOn { note: 67, source: FROM_KEYS });
    run(&mut v, 12.0, 0, 200);
    v.audio.clear();
    run(&mut v, 12.0, 0, 500);
    assert!(level(&v, 60.0) > 1000.0 && level(&v, 79.0) > 1000.0);
    v.off(67);
    v.on(72); // starts unbent while the old note is still fading
    v.audio.clear();
    run(&mut v, 0.0, 0, 60);
    assert!(level(&v, 79.0) > 5.0 * level(&v, 67.0));
}

/// Not at the pitch that the hand had when it was last heard.
#[test]
fn a_note_after_silence_starts_where_the_hand_is() {
    let [moved, waiting] = [12.0, 5.0].map(|before| {
        let mut v = voice();
        run(&mut v, before, 0, 100);
        v.on(60);
        run(&mut v, 5.0, 0, 100);
        v.audio
    });
    assert!(moved == waiting && moved.iter().any(|&s| s != 0));
}

#[test]
fn slides_and_edges_are_clean() {
    let mut steady = voice();
    [60, 64, 67].into_iter().for_each(|note| steady.on(note));
    run(&mut steady, 12.0, 0, 1500);
    let mut v = voice();
    for i in 0..200u32 {
        for note in [60u8, 64, 67] {
            if (i + u32::from(note)) % 7 < 5 { v.on(note) } else { v.off(note) }
        }
        run(&mut v, f64::from(i * 977 % 3072) / 256.0, 180, 13);
    }
    println!("largest step: steady chord {}, sliding and restarting {}", steady.max_step(), v.max_step());
    assert!(v.max_step() <= steady.max_step() * 11 / 10);
    [60, 64, 67].into_iter().for_each(|note| v.off(note));
    run(&mut v, 0.0, 0, 750);
    v.audio.clear();
    run(&mut v, 0.0, 0, 10);
    assert_eq!((v.max_step(), v.synth.active_voices()), (0, 0));
}

#[test]
fn hand_works_the_pedal() {
    let mut h = Hand::new();
    let mut pedal = HandPedal::default();
    assert!(!pedal.update(&h.tracker));
    h.hold(400.0, 20);
    assert!(!pedal.update(&h.tracker));
    let mut random = Random(2);
    let (mut changes, mut was) = (0, false);
    for rest in [250.0, 300.0, 275.0, 250.0] {
        // Resting on the thresholds themselves.
        for _ in 0..300 {
            h.see(rest + 5.0 * random.normal());
            let down = pedal.update(&h.tracker);
            changes += u32::from(down != was);
            was = down;
        }
    }
    println!("pedal changed {changes} times in 20 s on the thresholds");
    assert!(changes <= 4);
    h.hold(150.0, 30);
    assert!(pedal.update(&h.tracker));
    let mut readings = 0;
    while pedal.update(&h.tracker) && readings < 50 {
        h.see((150.0 + 12.0 * f64::from(readings)).min(400.0));
        readings += 1;
    }
    println!("pedal up {readings} readings after a quick lift begins");
    assert!(readings < 18);
    h.hold(150.0, 30);
    assert!(pedal.update(&h.tracker));
    pedal.panic();
    h.hold(270.0, 30);
    assert!(!pedal.update(&h.tracker)); // panic holds until the hand has gone
    h.hold(150.0, 30);
    assert!(!pedal.update(&h.tracker));
    h.hold(380.0, 30);
    pedal.update(&h.tracker);
    h.hold(150.0, 30);
    assert!(pedal.update(&h.tracker));
    h.hold(270.0, 60);
    assert!(pedal.update(&h.tracker));
    pedal.lift(); // as when another sound is chosen
    assert!(!pedal.update(&h.tracker)); // 270 mm holds it, but does not press it
    h.hold(150.0, 30);
    assert!(pedal.update(&h.tracker));
    h.tracker.tick(h.now + 150_000); // sensor lost
    assert!(!pedal.update(&h.tracker));
}

#[test]
fn notes_of_the_pc_never_sway_with_the_hand() {
    let mut v = voice();
    v.send(SynthEvent::NoteOn { note: 69, source: FROM_USB });
    run(&mut v, 0.0, 255, 400);
    v.audio.clear();
    run(&mut v, 0.0, 255, 100);
    let held = level(&v, 69.0) / f64::from(v.peak());
    v.send(SynthEvent::NoteOff { note: 69, source: FROM_USB });
    let mut still = voice();
    still.send(SynthEvent::NoteOn { note: 69, source: FROM_USB });
    run(&mut still, 0.0, 0, 500);
    still.send(SynthEvent::NoteOff { note: 69, source: FROM_USB });
    v.audio.clear();
    still.audio.clear();
    run(&mut v, 0.0, 255, 200);
    run(&mut still, 0.0, 0, 200);
    assert!(held > 0.5 && v.audio == still.audio); // also while it fades
}

/// Played again while it still fades where the hand had bent it, a note starts at its own pitch at once.
/// Notes from the PC follow only its own pitch bend.
#[test]
fn a_bend_does_not_stick_to_the_note() {
    for (event, wheel, note) in [
        (SynthEvent::NoteOn { note: 60, source: FROM_KEYS }, 0, 60.0),
        (SynthEvent::NoteOn { note: 60, source: FROM_USB }, 0, 60.0),
        (SynthEvent::NoteOn { note: 60, source: FROM_USB }, 3 * 256, 63.0),
    ] {
        let mut v = voice();
        v.on(60);
        run(&mut v, 6.0, 0, 200);
        v.off(60);
        run(&mut v, 6.0, 0, 20);
        v.synth.set_bend(Bend::default());
        v.send(SynthEvent::UsbBend(wheel));
        v.send(event);
        run(&mut v, 0.0, 0, 500); // the old note is gone
        v.audio.clear();
        run(&mut v, 0.0, 0, 200);
        assert!(level(&v, note) > 1000.0 && level(&v, 66.0) < 50.0);
    }
}
