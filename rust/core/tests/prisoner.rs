//! The Prisoner's instrument: tone, slides, chords, fading, and the room around it.

mod common;

use std::f64::consts::TAU;

use common::{Rig, hz, level_at};
use pico_piano_core::space::Space;
use pico_piano_core::synth::{FROM_USB, Sound, Synth, SynthEvent};
use pico_piano_core::theremin::Bend;

fn rig() -> Rig {
    Rig::new(Sound::Prisoner, 50)
}

/// Level in dB around a note just now, over a window short enough for the vibrato to stand still.
fn level(r: &Rig, note: u8) -> f64 {
    let window = &r.audio[r.audio.len() - 3360..]; // 70 ms
    let loudest = (-30..=30)
        .step_by(10)
        .map(|cents| level_at(window, hz(f64::from(note) + f64::from(cents) / 100.0)))
        .fold(0.0, f64::max);
    20.0 * (loudest + 0.01).log10()
}

/// How far the pitch strays from a note over the last `seconds`, in cents, either way.
fn stray(r: &Rig, note: u8, seconds: f64) -> f64 {
    const WINDOW: usize = 960;
    const HOP: usize = 240;
    let w = TAU * hz(f64::from(note)) / 48_000.0;
    let from = r.audio.len() - (seconds * 48_000.0) as usize;
    let angles: Vec<f64> = (from..=r.audio.len() - WINDOW)
        .step_by(HOP)
        .map(|at| {
            let (mut re, mut im) = (0.0, 0.0);
            for i in 0..WINDOW {
                let hann = 1.0 - (TAU * i as f64 / WINDOW as f64).cos();
                let (sin, cos) = (w * (at + i) as f64).sin_cos();
                re += f64::from(r.audio[at + i]) * hann * cos;
                im -= f64::from(r.audio[at + i]) * hann * sin;
            }
            im.atan2(re)
        })
        .collect();
    let turn = |a: f64| a - TAU * (a / TAU).round();
    let worst = angles.windows(2).map(|a| turn(a[1] - a[0]).abs()).fold(0.0, f64::max);
    1200.0 * (1.0 + worst / HOP as f64 / w).log2()
}

fn hand(up: u16, steady: bool) -> Bend {
    Bend { up, vibrato: 0, steady }
}

#[test]
fn second_partial_matches_the_recording() {
    let measured = [
        (67, -3.7),
        (69, -3.7),
        (71, -5.9),
        (72, -5.6),
        (74, -23.7),
        (76, -21.2),
        (79, -33.0),
        (81, -31.7),
        (86, -29.1),
    ];
    for (note, db) in measured {
        let mut r = rig();
        r.on(note);
        r.run(1.0);
        let off = level(&r, note + 12) - level(&r, note) - db;
        assert!(off.abs() < 4.0, "note {note}: {off:.1} dB off");
    }
}

#[test]
fn a_replaced_note_slides_and_leaves_only_an_echo() {
    let mut r = rig();
    r.on(76);
    r.run(1.0);
    let held = level(&r, 76);
    r.on(74);
    r.run(0.02);
    r.off(76);
    r.run(0.04);
    assert_eq!(r.synth.active_voices(), 2);
    r.run(0.5);
    let echo = level(&r, 76) - held;
    println!("echo of the replaced note: {echo:.0} dB");
    assert!(echo < -12.0 && echo > -32.0);
    assert_eq!(r.synth.active_voices(), 1);
    assert!((level(&r, 74) - held).abs() < 3.0);
}

#[test]
fn vibrato_fades_out_in_the_far_zone_only() {
    let mut r = rig();
    r.on(76);
    r.run(1.0);
    let without_hand = stray(&r, 76, 0.5);
    r.synth.set_bend(hand(0, true));
    r.run(0.7);
    let far = stray(&r, 76, 0.5); // the room still holds a little of the old vibrato
    r.run(1.0);
    let settled = stray(&r, 76, 0.5);
    r.on(74); // sliding to another note stays steady
    r.run(0.02);
    r.off(76);
    r.run(1.2);
    let slid = stray(&r, 74, 0.3);
    r.off(74); // and so does letting go
    r.synth.set_bend(hand(0, false));
    r.run(0.4);
    let released = stray(&r, 74, 0.3);
    r.on(79); // no longer in the zone
    r.run(1.0);
    let back = stray(&r, 79, 0.5);
    println!("pitch strays, in cents: no hand {without_hand:.1}, far zone {far:.1} then {settled:.1},");
    println!("slid {slid:.1}, released {released:.1}, zone left {back:.1}");
    // 20 cents by design; the echo of the moment before adds to the worst instant.
    assert!(without_hand > 15.0 && without_hand < 32.0 && back > 15.0 && back < 32.0);
    assert!(far < 3.0 && settled < 0.5 && slid < 1.0 && released < 2.0);

    let mut usb = rig(); // notes from the PC never follow the hand
    usb.synth.set_bend(hand(0, true));
    usb.send(SynthEvent::NoteOn { note: 76, source: FROM_USB });
    usb.run(1.0);
    assert!(stray(&usb, 76, 0.5) > 15.0);
}

#[test]
fn a_chord_rings_until_the_next_note() {
    let mut r = rig();
    for note in [60, 64, 67] {
        r.on(note);
        r.run(0.015);
    }
    r.run(0.8);
    let before = [60, 64, 67].map(|note| level(&r, note));
    for note in [64, 60, 67] {
        r.off(note); // uneven fingers
        r.run(0.03);
    }
    r.run(0.4);
    let after = [60, 64, 67].map(|note| level(&r, note));
    assert!((0..3).all(|i| before[i] - after[i] < 20.0)); // fading, but still there
    assert_eq!(r.synth.active_voices(), 3);
    r.on(72);
    r.run(0.5);
    assert_eq!(r.synth.active_voices(), 1);
}

#[test]
fn adding_a_note_keeps_the_held_ones() {
    let mut r = rig();
    r.on(60);
    r.run(0.5);
    let before = level(&r, 60);
    r.on(67);
    r.run(0.6);
    assert!((level(&r, 60) - before).abs() < 4.0);
    assert!(level(&r, 67) > before - 8.0);
}

#[test]
fn everything_fades_to_true_silence() {
    let mut r = rig();
    [60, 64, 67, 71].into_iter().for_each(|note| r.on(note));
    r.run(1.0);
    [60, 64, 67, 71].into_iter().for_each(|note| r.off(note));
    r.run(14.0);
    r.audio.clear();
    r.run(0.5);
    assert_eq!((r.peak(), r.synth.active_voices()), (0, 0));
    assert!(r.space().resting());
}

#[test]
fn panic_does_not_wait_for_the_long_fade() {
    let mut r = rig();
    r.on(60);
    r.run(0.5);
    r.send(SynthEvent::AllOff);
    r.run(0.5);
    assert_eq!(r.synth.active_voices(), 0);
}

#[test]
fn slides_come_from_the_newest_note() {
    let mut r = rig();
    r.on(48);
    r.run(0.3);
    r.on(74);
    r.run(0.5);
    r.audio.clear();
    r.on(76);
    r.run(0.1);
    let passed = r.audio.chunks(960).map(|part| level_at(part, hz(68.0))).fold(0.0, f64::max);
    println!("on the way from the oldest note: {passed:.0}");
    assert!(passed < 400.0);
}

#[test]
fn full_load_is_limited_and_smooth() {
    let mut r = Rig::new(Sound::Prisoner, 100);
    (0..16).for_each(|i| r.on(36 + i * 3));
    r.run(6.0);
    assert!(r.peak() <= Synth::CEILING);
    println!("loudest value in the room: {} of {}", r.space().loudest(), Space::SAFE);
    assert!(r.space().loudest() < Space::SAFE);

    let mut steady = rig();
    steady.synth.set_bend(hand(12 * 256, false));
    steady.on(69);
    steady.on(72);
    steady.run(2.0);
    let mut moving = rig();
    for i in 0..150u32 {
        moving.synth.set_bend(hand((i * 977 % 3072) as u16, false));
        let note = 60 + (i * 5 % 13) as u8;
        moving.on(note);
        moving.run(0.05);
        moving.off(note);
        moving.run(if i % 3 == 0 { 0.03 } else { 0.0 });
    }
    println!("largest step: steady {}, playing fast {}", steady.max_step(), moving.max_step());
    assert!(moving.max_step() <= steady.max_step() * 3 / 2);
}

#[test]
fn room_holds_for_the_worst_pitch() {
    let mut room = Space::new();
    let mut out = [0; 64];
    let mut t: f64 = 0.0;
    for block in 0..750 * 8 {
        // A full-scale sweep, slow enough to excite every resonance.
        let input = std::array::from_fn(|_| {
            let x = (160_000.0 * t.sin()) as i32;
            t += (60.0 + f64::from(block) * 0.02) * TAU / 48_000.0;
            x
        });
        room.process(&input, &mut out);
    }
    println!("sweep: loudest {} of {}", room.loudest(), Space::SAFE);
    assert!(room.loudest() < Space::SAFE);
}

#[test]
fn the_room_dies_out_smoothly_and_darkly() {
    let tail = |hz: f64| {
        let mut room = Space::new();
        let (mut audio, mut t) = (Vec::new(), 0.0f64);
        for block in 0..750 * 9 {
            let input = std::array::from_fn(|_| {
                t += hz * TAU / 48_000.0;
                if block < 375 { (40_000.0 * t.sin()) as i32 } else { 0 }
            });
            let mut out = [0; 64];
            room.process(&input, &mut out);
            audio.extend(out);
        }
        assert!(room.resting());
        audio
    };
    let peak = |audio: &[i32], from: f64| common::peak(&audio[(from * 48_000.0) as usize..][..4_800]);
    let (low, high) = (tail(200.0), tail(5_000.0));
    let last = low.iter().rposition(|&s| s != 0).unwrap();
    println!("silent after {:.1} s, from {}", last as f64 / 48_000.0 - 0.5, common::peak(&low[last - 500..]));
    assert!(common::peak(&low[last - 500..]) < 10); // not cut off
    assert!(peak(&low, 1.5) > peak(&low, 0.5) / 100 && peak(&high, 1.5) < peak(&high, 0.5) / 1000);
    // Smooth, although it works at half the sample rate.
    let bend = low.windows(3).map(|w| (w[2] - 2 * w[1] + w[0]).abs()).max().unwrap();
    println!("loudest {}, bends by {bend}", common::peak(&low));
    assert!(bend < common::peak(&low) / 50);
}
