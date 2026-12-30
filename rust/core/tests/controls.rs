//! Keys, button, MIDI output and the queue between the cores.

mod common;

use pico_piano_core::debounce::{Button, ButtonEvent, Edge, KeyDebouncer};
use pico_piano_core::midi_in::BendIn;
use pico_piano_core::midi_out::{MidiOut, Packet};
use pico_piano_core::spsc_queue::SpscQueue;

#[test]
fn key_press_is_fast_and_release_is_clean() {
    let mut k = KeyDebouncer::new();
    assert_eq!(k.update(true), None);
    assert_eq!(k.update(true), Some(Edge::Press));
    assert!((0..1000).all(|_| k.update(true).is_none()));
    assert!((0..31).all(|_| k.update(false).is_none()));
    assert_eq!(k.update(true), None); // bounce restarts the wait
    assert!((0..31).all(|_| k.update(false).is_none()));
    assert_eq!(k.update(false), Some(Edge::Release));
}

#[test]
fn key_ignores_single_scan_spikes() {
    let mut k = KeyDebouncer::new();
    assert!((0..200).all(|i| k.update(i % 2 == 0).is_none()));
    while !k.down() {
        k.update(true);
    }
    while k.down() {
        k.update(false);
    }
    assert!(k.update(true).is_none()); // nor right after a release
}

struct ButtonRig {
    button: Button,
    now: u32,
    taps: u32,
    holds: u32,
}

impl ButtonRig {
    fn unsettled() -> Self {
        // Crosses the timer wrap early on.
        Self { button: Button::default(), now: 0xFFFF_0000, taps: 0, holds: 0 }
    }
    fn new() -> Self {
        let mut rig = Self::unsettled();
        rig.run(false, 100);
        rig
    }
    fn run(&mut self, low: bool, ms: u32) {
        for _ in 0..ms {
            match self.button.update(low, self.now) {
                Some(ButtonEvent::Tap) => self.taps += 1,
                Some(ButtonEvent::Hold) => self.holds += 1,
                None => {}
            }
            self.now = self.now.wrapping_add(1000);
        }
    }
    /// Taps and holds after pressing (true) and letting go (false) for so many milliseconds.
    fn after(mut self, steps: &[(bool, u32)]) -> (u32, u32) {
        steps.iter().for_each(|&(low, ms)| self.run(low, ms));
        (self.taps, self.holds)
    }
}

#[test]
fn button_behaviour() {
    let (down, up) = (true, false);
    assert_eq!(ButtonRig::new().after(&[(down, 1), (up, 200), (down, 20), (up, 200)]), (0, 0));
    assert_eq!(ButtonRig::new().after(&[(down, 120)]), (0, 0));
    assert_eq!(ButtonRig::new().after(&[(down, 120), (up, 100)]), (1, 0));
    let bouncing = [(down, 3), (up, 2), (down, 100), (up, 3), (down, 2), (up, 100)];
    assert_eq!(ButtonRig::new().after(&bouncing), (1, 0));
    assert_eq!(ButtonRig::new().after(&[(down, 1005)]), (0, 1));
    assert_eq!(ButtonRig::new().after(&[(down, 4005), (up, 100)]), (0, 1));
    assert_eq!(ButtonRig::new().after(&[(down, 600), (up, 1), (down, 600)]).1, 0);
    assert_eq!(ButtonRig::new().after(&[(down, 80), (up, 80)].repeat(9)), (9, 0));
}

#[test]
fn button_held_at_power_on_is_ignored() {
    assert_eq!(ButtonRig::unsettled().after(&[(true, 3000), (false, 100)]), (0, 0));
    assert_eq!(
        ButtonRig::unsettled().after(&[(true, 3000), (false, 100), (true, 100), (false, 100)]),
        (1, 0)
    );
}

#[test]
fn button_as_shift_does_nothing_itself() {
    let mut r = ButtonRig::new();
    assert!(!r.button.pressed());
    r.run(true, 200);
    assert!(r.button.pressed());
    r.button.use_as_shift();
    r.run(true, 3000);
    r.run(false, 100);
    assert!((r.taps, r.holds) == (0, 0) && !r.button.pressed());
    r.run(true, 100);
    r.run(false, 100);
    assert_eq!(r.taps, 1);
}

/// What a host that is listening receives.
fn flush(midi: &mut MidiOut) -> Vec<Packet> {
    let mut sent = Vec::new();
    midi.flush(|p| {
        sent.push(p);
        true
    });
    sent
}

#[test]
fn midi_recovers_when_host_stalls() {
    let mut midi = MidiOut::new();
    midi.note(60, true);
    assert_eq!(flush(&mut midi), [[0x09, 0x90, 60, 100]]);
    assert!(flush(&mut midi).is_empty());
    midi.note(60, false);
    midi.flush(|_| false);
    midi.note(72, true);
    midi.flush(|_| false);
    assert_eq!(flush(&mut midi), [[0x08, 0x80, 60, 0], [0x09, 0x90, 72, 100]]);
}

/// However small the host's bites, it ends up with the same messages in the same order.
#[test]
fn midi_can_stall_anywhere() {
    let busy = || {
        let mut midi = MidiOut::new();
        midi.note(40, true);
        flush(&mut midi);
        midi.panic();
        midi.bend(12_000);
        midi.pedal(true);
        midi.note(50, true);
        midi.note(90, true);
        midi
    };
    let all = flush(&mut busy());
    assert_eq!(all.len(), 1 + 1 + 4 + 5 + 1 + 2);
    for bite in 1..all.len() {
        let (mut midi, mut sent) = (busy(), Vec::new());
        for _ in 0..all.len() {
            let mut room = bite;
            midi.flush(|p| {
                let taken = room > 0;
                if taken {
                    sent.push(p);
                    room -= 1;
                }
                taken
            });
        }
        assert_eq!(sent, all);
    }
}

#[test]
fn midi_panic_order() {
    let mut midi = MidiOut::new();
    midi.note(36, true);
    midi.note(84, true);
    flush(&mut midi);
    midi.panic();
    midi.note(50, true); // played right after the panic: must survive it
    let sent = flush(&mut midi);
    assert_eq!(sent.len(), 7);
    assert!(sent[0][1] == 0x80 && sent[1][1] == 0x80 && sent[3][2] == 123);
    assert_eq!(sent[6][1..3], [0x90, 50]);
    midi.note(36, false); // the held key is released later: nothing more to send
    assert!(flush(&mut midi).is_empty());

    midi.pedal(true);
    flush(&mut midi);
    midi.panic(); // lets go of the pedal too, and does not press it again
    let sent = flush(&mut midi);
    assert!(sent.len() == 5 && sent.iter().all(|p| p[1..] != [0xB0, 64, 127]));
}

#[test]
fn bend_comes_before_the_note() {
    let mut midi = MidiOut::new();
    assert!(flush(&mut midi).is_empty()); // nothing until it is used
    midi.bend(12_000);
    midi.note(60, true);
    let sent = flush(&mut midi);
    assert!(sent.len() == 7 && sent[2][3] == 12);
    assert_eq!((sent[5][1], u16::from(sent[5][2]) | u16::from(sent[5][3]) << 7), (0xE0, 12_000));
    assert_eq!(sent[6][1], 0x90);
    midi.bend(9000);
    assert_eq!(flush(&mut midi).len(), 1);
    midi.panic();
    let sent = flush(&mut midi);
    assert!(sent.len() == 5 && sent[4][1] == 0xE0 && sent[4][3] == 0x40); // centred once
}

#[test]
fn pedal_goes_out_before_note_offs() {
    let mut midi = MidiOut::new();
    midi.note(60, true);
    flush(&mut midi);
    midi.pedal(true);
    midi.note(60, false);
    assert_eq!(flush(&mut midi), [[0x0B, 0xB0, 64, 127], [0x08, 0x80, 60, 0]]);
    midi.pedal(false);
    assert_eq!(flush(&mut midi), [[0x0B, 0xB0, 64, 0]]);
}

#[test]
fn queue_wraps_and_reports_full() {
    let queue = SpscQueue::<i32, 8>::new();
    let (mut tx, mut rx) = queue.split();
    for _ in 0..100 {
        assert_eq!(tx.room(), 8);
        assert!((0..8).all(|i| tx.push(i)));
        assert_eq!(tx.room(), 0);
        assert!(!tx.push(99));
        assert!((0..8).all(|i| rx.pop() == Some(i)));
        assert_eq!(rx.pop(), None);
    }
}

#[test]
fn queue_works_between_threads() {
    // Large items, so that taking one before it is all there would show.
    static QUEUE: SpscQueue<[u32; 64], 2> = SpscQueue::new();
    let (mut tx, mut rx) = QUEUE.split();
    let sender = std::thread::spawn(move || {
        for i in 0..200_000 {
            while !tx.push([i; 64]) {
                std::thread::yield_now();
            }
        }
    });
    for i in 0..200_000 {
        let got = loop {
            match rx.pop() {
                Some(x) => break x,
                None => std::thread::yield_now(),
            }
        };
        assert_eq!(got, [i; 64]);
    }
    sender.join().unwrap();
}

#[test]
#[should_panic(expected = "already in use")]
fn queue_has_only_two_ends() {
    let queue = SpscQueue::<u8, 2>::new();
    let _ends = queue.split();
    queue.split();
}

/// Random playing for a PC that stalls at random. Once it has caught up it knows exactly what sounds.
#[test]
fn midi_always_catches_up() {
    #[derive(Debug, PartialEq, Clone, Default)]
    struct Pc(std::collections::BTreeSet<u8>, bool, u16);
    impl Pc {
        fn hear(&mut self, [_, status, a, b]: Packet) {
            match (status, a) {
                (0x90, _) => _ = self.0.insert(a),
                (0x80, _) => _ = self.0.remove(&a),
                (0xB0, 64) => self.1 = b >= 64,
                (0xB0, 120 | 123) => self.0.clear(),
                (0xE0, _) => self.2 = u16::from(a) | u16::from(b) << 7,
                _ => {}
            }
        }
    }
    let mut random = common::Random(3);
    for _story in 0..20_000 {
        let quiet = Pc(Default::default(), false, MidiOut::BEND_CENTRE);
        let (mut midi, mut pc, mut truth) = (MidiOut::new(), quiet.clone(), quiet.clone());
        for _ in 0..12 {
            let note = 60 + random.below(4) as u8;
            match random.below(8) {
                0 | 1 => {
                    midi.note(note, true);
                    truth.0.insert(note);
                }
                2 => {
                    midi.note(note, false);
                    truth.0.remove(&note);
                }
                3 => {
                    truth.1 = random.below(2) == 1;
                    midi.pedal(truth.1);
                }
                4 => {
                    truth.2 = 8192 + random.below(3) as u16 * 1000;
                    midi.bend(truth.2);
                }
                5 => {
                    midi.panic();
                    truth = quiet.clone();
                }
                _ => {
                    let mut room = random.below(8);
                    midi.flush(|p| {
                        let taken = room > 0;
                        if taken {
                            pc.hear(p);
                            room -= 1;
                        }
                        taken
                    });
                }
            }
        }
        flush(&mut midi).into_iter().for_each(|p| pc.hear(p));
        assert_eq!(pc, truth);
    }
}

#[test]
fn a_new_pc_is_told_what_sounds() {
    let mut midi = MidiOut::new();
    midi.note(60, true);
    midi.pedal(true);
    flush(&mut midi);
    midi.new_pc();
    assert_eq!(flush(&mut midi), [[0x0B, 0xB0, 64, 127], [0x09, 0x90, 60, 100]]);
    midi.pedal(false);
    midi.note(60, false);
    flush(&mut midi);
    midi.new_pc();
    assert!(flush(&mut midi).is_empty()); // nothing sounds: nothing to say
}

#[test]
fn bend_range_from_the_pc() {
    let mut bend = BendIn::new();
    assert_eq!(bend.wheel(127, 127), 512); // 2 semitones
    for (number, value) in [(101, 0), (100, 0), (6, 12), (101, 127), (100, 127), (6, 3)] {
        bend.controller(number, value);
    }
    assert_eq!((bend.wheel(0, 0), bend.wheel(127, 95), bend.wheel(0, 64)), (-3072, 1536, 0));
    bend.wheel(127, 127);
    assert_eq!(bend.controller(121, 0), Some(0));
}
