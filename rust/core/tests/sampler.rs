//! Sample playback, checked with a small made-up bank. Overflow checks are on.

mod common;

use common::{Rig, peak};
use pico_piano_core::sample_bank::{LOOP_OVERRUN, SampleBank, SampleBankHeader};
use pico_piano_core::synth::{FROM_KEYS, FROM_USB, Sound, Synth, SynthEvent, VOICE_COUNT};

const LOOP_START: u32 = 24_000;
const LOOP_FRAMES: u32 = 4_800; // whole cycles of 200 Hz

/// Two zones of a 200 Hz sine. Frames after the stored ones are poison: reading them is a bug.
fn fake_bank(rate_divider: u8) -> Vec<u32> {
    let frames = LOOP_START + LOOP_FRAMES + LOOP_OVERRUN as u32;
    let bytes = 16 + 2 * 24 + 2 * frames * 2;
    let mut words = vec![SampleBankHeader::MAGIC, bytes, 0, 2];
    for (low, high, root, divider, start) in [(0, 60, 60, rate_divider, 0), (61, 127, 72, 0, frames)] {
        words.push(u32::from_le_bytes([low, high, root, divider]));
        words.extend([start, LOOP_START, LOOP_FRAMES, 32_700, 30_000]);
    }
    let sample = |i: u32| {
        let t = f64::from(i % frames) / 48_000.0;
        (20_000.0 * (std::f64::consts::TAU * 200.0 * t).sin()).round() as i16 as u16
    };
    words.extend((0..frames).map(|i| u32::from(sample(2 * i)) | u32::from(sample(2 * i + 1)) << 16));
    words.extend([0x7FFF_7FFF; 4096]);
    words
}

fn rig_with(rate_divider: u8) -> Rig {
    let mut r = Rig::new(Sound::Organ, 50);
    r.synth.set_piano(SampleBank::open(fake_bank(rate_divider).leak()).unwrap());
    r.send(SynthEvent::SelectSound(Sound::Piano));
    r.audio.clear();
    r
}
fn rig() -> Rig {
    rig_with(0)
}

fn pitch(r: &Rig) -> f64 {
    r.audio[..19_200].windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count() as f64 / 0.4
}

#[test]
fn loop_is_seamless_and_fades() {
    let mut r = rig();
    r.on(60);
    r.blocks(300);
    let before = r.max_step();
    r.blocks(4000); // many times round the loop
    assert!(r.max_step() <= before + 2);
    assert!(peak(&r.audio[r.audio.len() - 4800..]) < peak(&r.audio[..4800]) / 50);
    r.blocks(2500);
    assert_eq!(r.synth.active_voices(), 0); // fades to nothing by itself
}

#[test]
fn neighbours_are_pitched() {
    let mut r = rig();
    r.on(59);
    r.blocks(300);
    assert!((pitch(&r) - 200.0 * (-1.0f64 / 12.0).exp2()).abs() < 3.0);
    // Between the recorded points it draws straight lines, not steps.
    let bend = r.audio.windows(3).map(|w| (w[2] - 2 * w[1] + w[0]).abs()).max().unwrap();
    assert!(bend * 5 < r.max_step(), "bends by {bend}, moves by {}", r.max_step());
}

#[test]
fn half_rate_zones_play_at_pitch() {
    let mut r = rig_with(2);
    r.on(60);
    r.blocks(300);
    assert!((pitch(&r) - 100.0).abs() < 3.0); // the 200 Hz test tone, read at half speed
}

#[test]
fn pedal_holds_and_drops() {
    let mut r = rig();
    r.send(SynthEvent::Pedal(true));
    r.on(60);
    r.blocks(20);
    r.off(60);
    r.blocks(200);
    assert_eq!(r.synth.active_voices(), 1);
    r.on(62);
    r.blocks(5);
    r.send(SynthEvent::Pedal(false));
    r.blocks(200);
    assert_eq!(r.synth.active_voices(), 1); // the key still held keeps sounding
    r.off(62);
    r.blocks(200);
    assert_eq!(r.synth.active_voices(), 0);
}

#[test]
fn key_and_pc_can_hold_the_same_note() {
    let mut r = rig();
    r.on(60);
    r.blocks(20);
    r.send(SynthEvent::NoteOn { note: 60, source: FROM_USB }); // strikes it again
    r.blocks(20);
    r.send(SynthEvent::NoteOff { note: 60, source: FROM_USB });
    r.blocks(200);
    assert_eq!(r.synth.active_voices(), 1); // the finger is still there
    r.off(60);
    r.blocks(200);
    assert_eq!(r.synth.active_voices(), 0);
}

#[test]
fn a_held_key_outlives_pedalled_notes() {
    let mut r = rig();
    r.send(SynthEvent::Pedal(true));
    r.on(48); // the oldest note, but a finger is on it
    r.blocks(3);
    for i in 0..40 {
        r.on(52 + i % 24);
        r.blocks(2);
        r.off(52 + i % 24);
        r.blocks(1);
    }
    assert_eq!(r.synth.active_voices(), VOICE_COUNT);
    r.send(SynthEvent::Pedal(false));
    r.blocks(200);
    assert_eq!(r.synth.active_voices(), 1);
}

#[test]
fn stealing_and_repeats_do_not_click() {
    let mut r = rig();
    r.send(SynthEvent::Pedal(true));
    (45..61).for_each(|note| r.on(note));
    r.blocks(100);
    let before = r.max_step();
    r.audio.clear();
    for i in 0..60 {
        r.on(45 + (i * 7 % 28) as u8);
        r.blocks(3);
    }
    assert_eq!(r.synth.active_voices(), VOICE_COUNT);
    assert!(r.max_step() <= before * 3 / 2);
}

#[test]
fn far_notes_never_read_past_the_audio() {
    let mut r = rig();
    for note in 0..128 {
        r.send(SynthEvent::NoteOn { note, source: FROM_USB });
        r.blocks(600);
        r.send(SynthEvent::NoteOff { note, source: FROM_USB });
        r.blocks(40);
    }
    assert!(r.peak() < 9_000); // poison would be louder
}

#[test]
fn changing_sound_keeps_held_notes() {
    let mut r = rig();
    r.on(60);
    r.blocks(10);
    r.send(SynthEvent::SelectSound(Sound::Organ));
    r.on(64);
    r.blocks(10);
    assert!(r.synth.active_voices() == 2 && r.synth.reads_samples());
    r.off(60);
    r.off(64);
    r.blocks(300);
    assert!(r.synth.active_voices() == 0 && !r.synth.reads_samples());
}

#[test]
fn bad_banks_are_refused() {
    let words: &'static mut [u32] = fake_bank(0).leak();
    let words = &*words;
    assert!(SampleBank::open(words).is_some());
    assert!(SampleBank::open(&[]).is_none());
    assert!(SampleBank::open(&words[..250]).is_none());
    let exact = words[1] as usize / 4;
    assert!(SampleBank::open(&words[..exact]).is_some() && SampleBank::open(&words[..exact - 1]).is_none());
    for (at, bad) in [(0, u32::MAX), (1, 20), (3, 0), (3, 129)] {
        let mut copy = words.to_vec(); // e.g. erased flash
        copy[at] = bad;
        assert!(SampleBank::open(copy.leak()).is_none());
    }
    let mut synth = Synth::new(Box::leak(Box::default()));
    synth.handle(SynthEvent::SelectSound(Sound::Piano));
    synth.handle(SynthEvent::NoteOn { note: 60, source: FROM_KEYS });
    assert_eq!(synth.active_voices(), 1); // still the organ
}

/// Zones that point outside the bank fall silent. They cannot make the synth read other memory.
/// A bass note, and then more notes than there are voices, all under one pedal.
#[test]
fn the_pedal_keeps_the_bass() {
    let mut r = rig();
    r.send(SynthEvent::Pedal(true));
    let tap = |r: &mut Rig, note: u8| {
        r.on(note);
        r.blocks(20);
        r.off(note);
        r.blocks(20);
    };
    tap(&mut r, 36);
    r.audio.clear();
    r.run(0.2);
    let before = r.level_at(50.0); // the recording is 200 Hz at note 60
    (37..85).for_each(|note| tap(&mut r, note));
    r.audio.clear();
    r.run(0.2);
    println!("bass {before:.0}, later {:.0}", r.level_at(50.0));
    assert!(before > 500.0 && r.level_at(50.0) > before / 5.0); // it fades by itself too
}

#[test]
fn a_note_that_ends_at_once_is_still_struck() {
    let mut r = rig();
    r.on(60);
    r.off(60);
    r.blocks(20);
    assert!(r.peak() > 1000);
}

#[test]
fn an_unplayable_note_takes_no_voice() {
    let mut r = rig();
    (0..VOICE_COUNT as u8).for_each(|i| r.on(40 + i));
    r.blocks(5);
    r.on(127); // far above the highest recording
    r.blocks(5);
    assert_eq!(r.synth.active_voices(), VOICE_COUNT);
}

#[test]
fn a_bank_with_wrong_zones_is_silent() {
    for (at, bad) in [(5, u32::MAX), (5, 60_000), (6, 200_000)] {
        let mut words = fake_bank(0);
        words[at] = bad;
        let mut r = Rig::new(Sound::Organ, 50);
        r.synth.set_piano(SampleBank::open(words.leak()).unwrap());
        r.send(SynthEvent::SelectSound(Sound::Piano));
        r.on(60);
        r.blocks(2000);
        assert!(r.peak() < 9_000);
        assert_eq!(r.synth.active_voices(), 0);
    }
}

#[test]
fn notes_from_the_pc_have_dynamics_and_no_echo() {
    let play = |events: &[SynthEvent]| {
        let mut r = rig();
        events.iter().for_each(|&event| r.send(event));
        r.run(0.05);
        (r.peak(), r.synth.active_voices())
    };
    let key = SynthEvent::NoteOn { note: 60, source: FROM_KEYS };
    let pc = |velocity| SynthEvent::UsbNote { note: 60, velocity };
    let (by_hand, _) = play(&[key]);
    assert_eq!(play(&[pc(100)]).0, by_hand);
    for (velocity, share) in [(127, 1.44), (64, 0.525), (32, 0.211), (1, 0.005)] {
        let got = f64::from(play(&[pc(velocity)]).0) / f64::from(by_hand);
        assert!((got - share).abs() < 0.01, "velocity {velocity}: {got}");
    }
    assert_eq!(play(&[key, pc(100)]), (by_hand, 1)); // sent straight back: one strike
}
