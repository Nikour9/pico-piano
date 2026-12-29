//! Overflow checks are on, so any fixed-point overflow fails the test.

mod common;

use common::{Rig, hz};
use pico_piano_core::synth::{FROM_KEYS, FROM_USB, Sound, Synth, SynthEvent, VOICE_COUNT};

fn rig() -> Rig {
    Rig::new(Sound::Organ, 100)
}

#[test]
fn idle_is_exact_silence() {
    let mut r = rig();
    r.run(0.5);
    assert_eq!(r.peak(), 0);
}

#[test]
fn every_key_is_in_tune() {
    for note in 36..=84 {
        let mut r = rig();
        r.send(SynthEvent::Chime(note));
        r.run(0.5);
        let level = |cents: &i32| r.level_at(hz(f64::from(note) + f64::from(*cents) / 100.0));
        let best = (-20..=20).step_by(2).max_by(|a, b| level(a).total_cmp(&level(b))).unwrap();
        assert!(best.abs() <= 2, "note {note} is {best} cents off");
    }
}

#[test]
fn note_starts_and_stops_without_clicks() {
    let mut r = rig();
    r.on(60);
    r.run(0.3);
    r.audio.clear();
    r.run(0.5);
    let steady = r.max_step();
    r.audio.clear();
    for _ in 0..40 {
        r.off(60);
        r.blocks(9);
        r.on(60);
        r.blocks(15);
    }
    assert!(r.max_step() <= steady * 5 / 4);
    r.off(60);
    r.run(0.4);
    assert_eq!(r.synth.active_voices(), 0);
    let last = r.audio.iter().rposition(|&s| s != 0).unwrap();
    let end = common::peak(&r.audio[last - 500..]);
    println!("fades out from {end}");
    assert!(end < 5); // not cut off
}

#[test]
fn sixteen_notes_are_limited_not_clipped() {
    let mut r = rig();
    (0..16).for_each(|i| r.on(36 + i * 3));
    r.run(1.0);
    assert_eq!(r.synth.active_voices(), 16);
    assert!(r.peak() <= Synth::CEILING);
    r.audio.clear();
    r.run(1.0);
    let at_ceiling = r.audio.iter().filter(|s| s.abs() >= Synth::CEILING).count();
    println!("16 notes: {at_ceiling} of {} samples touch the ceiling", r.audio.len());
    assert!(at_ceiling * 200 < r.audio.len());
}

#[test]
fn notes_are_equally_loud_with_headroom() {
    let energies: Vec<f64> = (36..=84)
        .map(|note| {
            let mut r = rig();
            r.on(note);
            r.run(0.7);
            assert!(r.peak() < Synth::CEILING / 2);
            r.audio.iter().map(|&s| f64::from(s).powi(2)).sum()
        })
        .collect();
    let quietest = energies.iter().copied().fold(f64::MAX, f64::min);
    let loudest = energies.iter().copied().fold(0.0, f64::max);
    let spread = 10.0 * (loudest / quietest).log10();
    println!("loudness spread {spread:.1} dB");
    assert!(spread < 4.0);
}

#[test]
fn stealing_never_sticks() {
    let mut r = rig();
    for note in 36..=84 {
        r.on(note);
        r.blocks(3);
    }
    assert_eq!(r.synth.active_voices(), VOICE_COUNT);
    (36..=84).for_each(|note| r.off(note));
    r.run(0.5);
    assert_eq!(r.synth.active_voices(), 0);
    r.audio.clear();
    r.run(0.1);
    assert_eq!(r.peak(), 0);
}

#[test]
fn two_holders_share_a_note() {
    let mut r = rig();
    r.on(60);
    r.send(SynthEvent::NoteOn { note: 60, source: FROM_USB });
    r.run(0.1);
    assert_eq!(r.synth.active_voices(), 1);
    r.send(SynthEvent::NoteOff { note: 60, source: FROM_USB });
    r.run(0.5);
    assert_eq!(r.synth.active_voices(), 1);
    r.send(SynthEvent::NoteOff { note: 60, source: FROM_KEYS });
    r.run(0.5);
    assert_eq!(r.synth.active_voices(), 0);
}

#[test]
fn a_note_pressed_again_while_it_fades_stays() {
    for sound in [Sound::Organ, Sound::Theremin, Sound::Prisoner] {
        let mut r = Rig::new(sound, 50);
        r.on(60);
        r.run(0.2);
        r.off(60);
        r.run(0.03);
        r.on(60);
        r.run(3.0);
        r.audio.clear();
        r.run(0.1);
        assert!(r.synth.active_voices() == 1 && r.peak() > 1000);
    }
}

#[test]
fn panic_silences() {
    let mut r = rig();
    (40..50).for_each(|note| r.on(note));
    r.run(0.1);
    r.send(SynthEvent::AllOff);
    r.run(0.5);
    assert_eq!(r.synth.active_voices(), 0);
    r.off(40);
    r.on(40);
    r.run(0.1);
    assert_eq!(r.synth.active_voices(), 1);
}

#[test]
fn volume_zero_is_silent() {
    let mut r = Rig::new(Sound::Organ, 0);
    r.on(60);
    r.run(0.2);
    assert_eq!(r.peak(), 0);
}

#[test]
fn the_pc_lets_go_only_of_its_own_notes() {
    let mut r = Rig::new(Sound::Organ, 50);
    r.on(60);
    r.send(SynthEvent::NoteOn { note: 64, source: FROM_USB });
    r.send(SynthEvent::NoteOn { note: 60, source: FROM_USB });
    r.send(SynthEvent::LetGo(FROM_USB));
    r.run(1.0);
    assert_eq!(r.synth.active_voices(), 1);
    r.off(60);
    r.run(1.0);
    assert_eq!(r.synth.active_voices(), 0);
}

/// Loud chords beat. The limiter must neither cut the peaks off nor pump along with them.
#[test]
fn loud_chords_stay_clean() {
    for (sound, notes) in [
        (Sound::Organ, &[48, 52, 55, 60, 64, 67][..]),
        (Sound::Theremin, &[60, 64, 67, 72]),
        (Sound::Prisoner, &[60, 64, 67, 72, 76, 79]),
    ] {
        let mut r = Rig::new(sound, 100);
        notes.iter().for_each(|&note| r.on(note));
        r.run(6.0);
        let cut = r.audio.iter().filter(|s| s.abs() >= Synth::CEILING).count();
        println!("{sound:?}: {cut} samples cut off");
        assert!(cut < 20);
    }
}

#[test]
fn volume_glides() {
    let mut r = rig();
    r.on(60);
    r.run(0.5);
    let before = r.peak();
    r.audio.clear();
    r.send(SynthEvent::Volume(0));
    r.run(0.02);
    r.audio.clear();
    r.run(0.01);
    assert!(r.peak() > before / 3);
    r.run(0.2);
    r.audio.clear();
    r.run(0.1);
    assert_eq!(r.peak(), 0);
}

#[test]
fn only_the_piano_has_a_pedal() {
    for sound in [Sound::Organ, Sound::Theremin] {
        let mut r = Rig::new(sound, 50);
        r.send(SynthEvent::Pedal(true));
        r.on(60);
        r.run(0.1);
        r.off(60);
        r.run(1.0);
        assert_eq!(r.synth.active_voices(), 0);
    }
}

/// With all voices in use a new note takes the quietest one that is ending, or else the oldest.
/// Only low notes are looked at: overtones of the others lie above them.
#[test]
fn stealing_takes_what_is_missed_least() {
    let full = || {
        let mut r = Rig::new(Sound::Theremin, 20); // below the limiter
        [36, 40, 44].into_iter().chain(60..57 + VOICE_COUNT as u8).for_each(|note| r.on(note));
        r
    };
    let levels = |r: &mut Rig, notes: [u8; 3], seconds| {
        r.audio.clear();
        r.run(seconds);
        notes.map(|note| r.level_at(hz(f64::from(note))) as i32)
    };

    let mut r = full();
    r.run(0.3);
    r.off(40);
    r.run(0.05);
    r.off(44);
    r.on(59); // takes the place of 40, which has faded further
    let left = levels(&mut r, [36, 40, 44], 0.2);
    println!("{left:?}");
    assert!(left[0] > 100 && left[1] < 10 && left[2] > 50);

    let mut r = full();
    r.off(36);
    r.run(1.0);
    r.on(38); // the newest, in the first voice
    r.run(0.3);
    r.on(59); // takes the place of 40, now the oldest
    r.run(0.3);
    let left = levels(&mut r, [38, 40, 44], 0.5);
    println!("{left:?}");
    assert!(left[0] > 100 && left[1] < 10 && left[2] > 100);
}
