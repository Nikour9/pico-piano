//! Plays the same random music, hands, button presses, power cycles and sensor faults to the original C++
//! core and to the Rust one, and stops at the first difference.
//!
//! `cargo run --release -p parity [seconds] [first seed]`

use std::cell::RefCell;
use std::ffi::c_void;
use std::fmt::Debug;
use std::time::{Duration, Instant};

use pico_piano_core::board::MATRIX_PINS;
use pico_piano_core::contact_probe::ContactProbe;
use pico_piano_core::debounce::{Button, ButtonEvent, Edge, KeyDebouncer};
use pico_piano_core::hand_pedal::HandPedal;
use pico_piano_core::hand_tracker::HandTracker;
use pico_piano_core::midi_out::MidiOut;
use pico_piano_core::sample_bank::{LOOP_OVERRUN, SampleBank, SampleBankHeader};
use pico_piano_core::settings::{Flash, RecordBytes, SECTOR_BYTES, Settings, SettingsStore};
use pico_piano_core::space::Space;
use pico_piano_core::synth::{BLOCK_FRAMES, Sound, Synth, SynthEvent};
use pico_piano_core::theremin::{Bend, Theremin};
use pico_piano_core::vl53l0x::{Bus, BusState, DistanceReading, MAX_TRANSFER, Vl53l0x};

type Block = [i16; BLOCK_FRAMES];

#[repr(C)]
struct CppFlash {
    bytes: [u8; 65536],
    worn_from: i32,
    worn_to: i32,
}
#[repr(C)]
struct CppWire {
    context: *mut c_void,
    start: extern "C" fn(*mut c_void, *const u8, usize, usize),
    poll: extern "C" fn(*mut c_void, *mut u8) -> i32,
    unjam: extern "C" fn(*mut c_void),
}

unsafe extern "C" {
    fn synth_new(bank: *const u32, bytes: usize) -> *mut c_void;
    fn synth_free(s: *mut c_void);
    fn synth_handle(s: *mut c_void, kind: u8, value: u8, source: u8);
    fn synth_render(s: *mut c_void, bend: u32, out: *mut Block);
    fn synth_state(s: *mut c_void) -> u32;
    fn player_new() -> *mut c_void;
    fn player_free(p: *mut c_void);
    fn player_reading(p: *mut c_void, now: u32, mm: u16, valid: bool);
    fn player_key(p: *mut c_void, note: u8, down: bool, now: u32);
    fn player_command(p: *mut c_void, command: i32, value: u16);
    fn player_update(p: *mut c_void, now: u32, low: bool, out: *mut [u32; 12]);
    fn player_midi(p: *mut c_void, room: usize, out: *mut [u8; 4]) -> usize;
    fn settings_session(flash: *mut CppFlash, saves: *const u8, count: usize, out: *mut [u32; 4]);
    fn sensor_new(wire: CppWire) -> *mut c_void;
    fn sensor_free(d: *mut c_void);
    fn sensor_update(d: *mut c_void, now: u32, out: *mut [u32; 8]) -> bool;
    fn probe_new() -> *mut c_void;
    fn probe_free(p: *mut c_void);
    fn probe_update(p: *mut c_void, frame: *const u32, now: u32, out: *mut u32) -> i32;
}

/// Repeatable random numbers (SplitMix64).
#[derive(Clone)]
struct Random(u64);

impl Random {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 32) as u32
    }
    fn below(&mut self, limit: u32) -> u32 {
        self.next() % limit
    }
    fn one_in(&mut self, n: u32) -> bool {
        self.below(n) == 0
    }
}

#[track_caller]
fn same<T: PartialEq + Debug>(what: &str, seed: u64, step: usize, cpp: T, rust: T) {
    if cpp != rust {
        println!("DIFFERENT: {what}, seed {seed}, step {step}\n  C++  {cpp:?}\n  Rust {rust:?}");
        std::process::exit(1);
    }
}

/// Seventeen zones as in the real bank, filled with decaying tones and noise.
fn made_up_bank(random: &mut Random) -> &'static [u32] {
    let mut zones = Vec::new();
    let mut audio: Vec<i16> = Vec::new();
    for zone in 0..17u32 {
        let (loop_start, loop_frames) = (2_000 + random.below(9_000), 200 + random.below(3_000));
        let low = if zone == 0 { 0 } else { 36 + 3 * zone };
        let high = if zone == 16 { 127 } else { 38 + 3 * zone };
        zones.push(low | high << 8 | (37 + 3 * zone) << 16 | (1 + random.below(2)) << 24);
        let (tail, release) = (32_600 + random.below(168), 30_000 + random.below(2_000));
        zones.extend([audio.len() as u32, loop_start, loop_frames, tail, release]);
        let pitch = 0.02 + f64::from(zone) * 0.01;
        for i in 0..loop_start + loop_frames + LOOP_OVERRUN as u32 {
            let level = 28_000.0 * (-f64::from(i) / 6_000.0).exp();
            audio.push(((f64::from(i) * pitch).sin() * level) as i16 + random.below(400) as i16);
        }
    }
    audio.resize(audio.len().next_multiple_of(2), 0);
    let mut words = vec![SampleBankHeader::MAGIC, (16 + zones.len() * 4 + audio.len() * 2) as u32, 0, 17];
    words.extend(zones);
    words.extend(
        audio.as_chunks::<2>().0.iter().map(|&[a, b]| u32::from(a as u16) | u32::from(b as u16) << 16),
    );
    words.leak()
}

/// Returns blocks compared.
fn compare_synth(seed: u64, bank: &'static [u32]) -> usize {
    let mut random = Random(seed);
    let mut space = Space::new();
    let mut rust = Synth::new(&mut space);
    rust.set_piano(SampleBank::open(bank).expect("a good bank"));
    // SAFETY: `cpp` is used only here and freed below; the bank lives for ever.
    let cpp = unsafe { synth_new(bank.as_ptr(), size_of_val(bank)) };
    let (mut bend, mut moving) = (Bend::default(), false);
    let busy = 2 + random.below(60); // from frantic to calm
    let narrow = random.one_in(2);
    const BLOCKS: usize = 6_000; // 8 seconds
    for step in 0..BLOCKS {
        while random.one_in(busy) {
            let note = if narrow { 55 + random.below(20) } else { random.below(128) } as u8;
            let source = [1, 1, 1, 2, 4][random.below(5) as usize];
            let (kind, value, event) = match random.below(40) {
                0..=17 => (0, note, SynthEvent::NoteOn { note, source }),
                18..=33 => (1, note, SynthEvent::NoteOff { note, source }),
                34 if random.one_in(6) => (2, 0, SynthEvent::AllOff),
                35 => (3, note, SynthEvent::Chime(note)),
                36 => {
                    let volume = random.below(101) as u8;
                    (4, volume, SynthEvent::Volume(volume))
                }
                37 => {
                    let sound = Sound::ALL[random.below(4) as usize];
                    (5, sound as u8, SynthEvent::SelectSound(sound))
                }
                38 => {
                    let down = random.one_in(2);
                    (6, u8::from(down), SynthEvent::Pedal(down))
                }
                _ => continue,
            };
            rust.handle(event);
            // SAFETY: `cpp` is alive.
            unsafe { synth_handle(cpp, kind, value, source) };
        }
        moving ^= random.one_in(200);
        if moving && random.one_in(12) {
            bend = Bend {
                up: random.below(3073) as u16,
                vibrato: random.below(181) as u8,
                steady: random.one_in(3),
            };
        }
        let (mut a, mut b) = ([0; BLOCK_FRAMES], [0; BLOCK_FRAMES]);
        rust.set_bend(bend);
        rust.render(&mut b);
        // SAFETY: `cpp` is alive and `a` is a block.
        let state = unsafe {
            synth_render(cpp, bend.pack(), &mut a);
            synth_state(cpp)
        };
        same("audio", seed, step, a, b);
        let mine = rust.active_voices() as u32
            | u32::from(rust.reads_samples()) << 8
            | u32::from(rust.space().resting()) << 9;
        same("voices", seed, step, state, mine);
    }
    // SAFETY: not used again.
    unsafe { synth_free(cpp) };
    BLOCKS
}

fn compare_player(seed: u64) -> usize {
    let mut random = Random(seed);
    let (mut hand, mut theremin) = (HandTracker::default(), Theremin::new());
    let (mut pedal, mut midi) = (HandPedal::default(), MidiOut::new());
    let (mut key, mut button) = (KeyDebouncer::new(), Button::default());
    // SAFETY: `cpp` is used only here and freed below.
    let cpp = unsafe { player_new() };
    let mut now = random.next();
    let (mut mm, mut low) = (300i32, false);
    const STEPS: usize = 20_000;
    for step in 0..STEPS {
        now = now.wrapping_add(500 + random.below(2_000));
        if random.one_in(8) {
            mm = if random.one_in(40) { random.below(700) as i32 } else { mm + random.below(31) as i32 - 15 };
            mm = mm.clamp(0, 700);
            let valid = !random.one_in(20) && step / 3_000 % 3 != 2;
            hand.update(&DistanceReading { time_us: now, mm: mm as u16, valid, status: 0, signal: 0 });
            // SAFETY: `cpp` is alive.
            unsafe { player_reading(cpp, now, mm as u16, valid) };
        }
        if random.one_in(10) {
            let (note, down) = (36 + random.below(12) as u8 * 4, random.one_in(2));
            theremin.key(note, down, now);
            midi.note(note, down);
            // SAFETY: `cpp` is alive.
            unsafe { player_key(cpp, note, down, now) };
        }
        if random.one_in(30) {
            let (command, value) = (random.below(7) as i32, random.below(16_384) as u16);
            if command != 1 || random.one_in(8) {
                match command {
                    0 => theremin.release_keys(),
                    1 => {
                        theremin.panic();
                        pedal.panic();
                        midi.panic();
                    }
                    2 => midi.bend(value),
                    3 => midi.pedal(value & 1 != 0),
                    4 => midi.restate_range(),
                    5 => pedal.lift(),
                    _ => button.use_as_shift(),
                }
                // SAFETY: `cpp` is alive.
                unsafe { player_command(cpp, command, value) };
            }
        }
        low ^= random.one_in(if step / 2_000 % 2 == 0 { 4 } else { 900 });
        let mut theirs = [0; 12];
        // SAFETY: `cpp` is alive and `theirs` has room.
        unsafe { player_update(cpp, now, low, &mut theirs) };
        hand.tick(now);
        theremin.update(&hand, now);
        let mut words = [0u32; 4];
        theremin.notes().iter().for_each(|note| words[usize::from(note / 32)] |= 1 << (note % 32));
        let mine = [
            hand.mm().to_bits(),
            hand.speed().to_bits(),
            u32::from(hand.present()),
            theremin.bend().pack(),
            words[0],
            words[1],
            words[2],
            words[3],
            u32::from(pedal.update(&hand)),
            match key.update(low) {
                None => 0,
                Some(Edge::Press) => 1,
                Some(Edge::Release) => 2,
            },
            match button.update(low, now) {
                None => 0,
                Some(ButtonEvent::Tap) => 1,
                Some(ButtonEvent::Hold) => 2,
            },
            u32::from(button.pressed()),
        ];
        same("hand, keys and button", seed, step, theirs, mine);
        if random.one_in(5) {
            let room = random.below(6) as usize;
            let mut theirs = [[0; 4]; 8];
            // SAFETY: `cpp` is alive and at most `room` packets are written.
            let count = unsafe { player_midi(cpp, room, theirs.as_mut_ptr()) };
            let mut mine = Vec::new();
            midi.flush(|p| {
                let taken = mine.len() < room;
                if taken {
                    mine.push(p);
                }
                taken
            });
            same("MIDI", seed, step, theirs[..count].to_vec(), mine);
        }
    }
    // SAFETY: not used again.
    unsafe { player_free(cpp) };
    STEPS
}

struct RustFlash<'a>(&'a mut CppFlash);

impl Flash for RustFlash<'_> {
    fn read(&self, offset: u32) -> RecordBytes {
        self.0.bytes[offset as usize..][..16].try_into().unwrap()
    }
    fn program(&mut self, offset: u32, bytes: &RecordBytes) {
        for (at, &byte) in (offset as usize..).zip(bytes) {
            if !(self.0.worn_from as usize..self.0.worn_to as usize).contains(&at) {
                self.0.bytes[at] &= byte;
            }
        }
    }
    fn erase(&mut self, offset: u32) {
        self.0.bytes[offset as usize..][..SECTOR_BYTES as usize].fill(0xFF);
    }
}

/// Each firmware keeps its own chip; both must hold the same bytes after every power cycle.
fn compare_settings(seed: u64) -> usize {
    let mut random = Random(seed);
    let blank = || Box::new(CppFlash { bytes: [0xFF; 65536], worn_from: 0, worn_to: 0 });
    let (mut a, mut b) = (blank(), blank());
    const SESSIONS: usize = 60;
    for step in 0..SESSIONS {
        if random.one_in(8) {
            // Damage, as from a power cut or wear.
            let (at, value) = (random.below(65536) as usize, random.next() as u8);
            (a.bytes[at], b.bytes[at]) = (value, value);
        }
        if random.one_in(8) {
            let from = random.below(65536) as i32;
            for f in [&mut a, &mut b] {
                (f.worn_from, f.worn_to) = (from, from + 40);
            }
        }
        let most = [5, 300, 4200][random.below(3) as usize];
        let count = random.below(most) as usize;
        let saves: Vec<u8> =
            (0..count).flat_map(|_| [random.below(101) as u8, random.below(4) as u8]).collect();
        let mut theirs = [0; 4];
        // SAFETY: the pointers cover what their lengths say.
        unsafe { settings_session(&mut *a, saves.as_ptr(), count, &mut theirs) };
        let mut store = SettingsStore::new(RustFlash(&mut b));
        let found = store.open();
        let mut saved = 0;
        for &[volume, sound] in saves.as_chunks::<2>().0 {
            saved += u32::from(store.save(Settings { volume, sound: Sound::from_number(sound).unwrap() }));
        }
        let found = found.map_or(0, |s| 1 << 16 | u32::from(s.volume) << 8 | s.sound as u32);
        same("settings", seed, step, theirs, [found, saved, store.saves(), store.room()]);
        same("settings flash", seed, step, crc(&a.bytes), crc(&b.bytes));
    }
    SESSIONS
}

fn crc(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xCBF2_9CE4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01B3))
}

/// A wire whose answers are random but plausible. Both drivers get one with the same seed, and everything
/// that they send is written down.
struct WildSensor {
    random: Random,
    log: Vec<u8>,
    reg: u8,
    count: usize,
    wait: u32,
    fault: u32,
}

/// One end of it.
struct Wire<'a>(&'a RefCell<WildSensor>);

impl Bus for Wire<'_> {
    fn start(&mut self, out: &[u8], in_count: usize) {
        let s = &mut *self.0.borrow_mut();
        s.log.push(out.len() as u8);
        s.log.extend(out);
        s.log.push(in_count as u8);
        (s.reg, s.count) = (out[0], in_count);
        s.wait = if s.random.one_in(s.fault) { 1_000 } else { s.random.below(5) };
    }
    fn poll(&mut self, input: &mut [u8; MAX_TRANSFER]) -> BusState {
        let s = &mut *self.0.borrow_mut();
        if s.wait > 0 {
            s.wait -= 1;
            return BusState::Busy;
        }
        if s.random.one_in(s.fault) {
            return BusState::Failed;
        }
        for byte in &mut input[..s.count] {
            *byte = s.random.next() as u8;
        }
        match s.reg {
            0xC0 if !s.random.one_in(50) => input[0] = 0xEE,
            0x50 | 0x70 => input[0] &= 7,
            0x46 => input[0] &= 31,
            0x51 => input[0] &= 3,
            _ => {}
        }
        BusState::Done
    }
    fn unjam(&mut self) {
        self.0.borrow_mut().log.push(0xEE);
    }
}

extern "C" fn wire_start(context: *mut c_void, out: *const u8, count: usize, in_count: usize) {
    // SAFETY: `context` is the RefCell given to `sensor_new`, and `out` holds `count` bytes.
    let (sensor, out) = unsafe { (&*context.cast(), std::slice::from_raw_parts(out, count)) };
    Wire(sensor).start(out, in_count);
}
extern "C" fn wire_poll(context: *mut c_void, input: *mut u8) -> i32 {
    // SAFETY: as above; `input` is the driver's buffer of MAX_TRANSFER bytes.
    let (sensor, input) = unsafe { (&*context.cast(), &mut *input.cast()) };
    match Wire(sensor).poll(input) {
        BusState::Busy => 0,
        BusState::Done => 1,
        BusState::Failed => 2,
    }
}
extern "C" fn wire_unjam(context: *mut c_void) {
    // SAFETY: as above.
    Wire(unsafe { &*context.cast() }).unjam();
}

fn compare_sensor(seed: u64) -> usize {
    let mut random = Random(seed);
    let fault = [100_000, 3_000, 200][random.below(3) as usize];
    let wild = || {
        RefCell::new(WildSensor {
            random: Random(seed ^ 1),
            log: Vec::new(),
            reg: 0,
            count: 0,
            wait: 0,
            fault,
        })
    };
    let (theirs, mine) = (wild(), wild());
    let wire = CppWire {
        context: (&raw const theirs).cast_mut().cast(),
        start: wire_start,
        poll: wire_poll,
        unjam: wire_unjam,
    };
    // SAFETY: `theirs` outlives `cpp`, which is freed below.
    let cpp = unsafe { sensor_new(wire) };
    let rust = Vl53l0x::new(Wire(&mine));
    let mut script = std::pin::pin!(rust.script());
    let mut now = random.next();
    const STEPS: usize = 60_000;
    for step in 0..STEPS {
        now = now.wrapping_add(50 + random.below(200));
        let mut a = [0; 8];
        // SAFETY: `cpp` is alive and `a` has room.
        let fresh = unsafe { sensor_update(cpp, now, &mut a) };
        rust.update(script.as_mut(), now);
        let reading = rust.take();
        same("sensor reading", seed, step, fresh, reading.is_some());
        let r = reading.unwrap_or_default();
        let b = [u32::from(rust.ready()), rust.errors(), rust.restarts(), r.time_us];
        let c = [u32::from(r.mm), u32::from(r.valid), u32::from(r.status), u32::from(r.signal)];
        same("sensor", seed, step, a.to_vec(), [b, c].concat());
        same("sensor wire", seed, step, theirs.borrow().log.as_slice(), mine.borrow().log.as_slice());
        theirs.borrow_mut().log.clear();
        mine.borrow_mut().log.clear();
    }
    // SAFETY: not used again.
    unsafe { sensor_free(cpp) };
    STEPS
}

fn compare_probe(seed: u64) -> usize {
    let mut random = Random(seed);
    let mut rust = ContactProbe::new();
    // SAFETY: `cpp` is used only here and freed below.
    let cpp = unsafe { probe_new() };
    let mut frame = [0u32; MATRIX_PINS.len()];
    let mut now = random.next();
    const STEPS: usize = 20_000;
    for step in 0..STEPS {
        now = now.wrapping_add(600);
        if random.one_in(6) {
            frame[random.below(20) as usize] ^= 1 << MATRIX_PINS[random.below(20) as usize];
        }
        if random.one_in(60) {
            frame = [0; 20];
        }
        let quiet = step / 100 % 2 == 1;
        let seen = if quiet { [0; 20] } else { frame };
        let mut theirs = [0; 3 + 3 * 12];
        // SAFETY: `cpp` is alive, and an episode fits `theirs`.
        let count = unsafe { probe_update(cpp, seen.as_ptr(), now, theirs.as_mut_ptr()) };
        let mine = rust.update(&seen, now).map(|e| {
            let mut all = vec![u32::from(e.overflow), e.start_us, e.duration_us];
            all.extend(e.contacts().iter().flat_map(|c| [c.driven.into(), c.sensed.into(), c.delay_us]));
            all
        });
        let theirs = (count >= 0).then(|| theirs[..3 + 3 * count as usize].to_vec());
        same("probe", seed, step, theirs, mine);
    }
    // SAFETY: not used again.
    unsafe { probe_free(cpp) };
    STEPS
}

fn main() {
    let mut args = std::env::args().skip(1).map(|a| a.parse::<u64>().expect("a number"));
    let time = Duration::from_secs(args.next().unwrap_or(30));
    let first = args.next().unwrap_or(1);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()) as u64;
    let start = Instant::now();
    let totals: Vec<[usize; 5]> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|worker| {
                scope.spawn(move || {
                    let bank = made_up_bank(&mut Random(first + worker));
                    let mut total = [0; 5];
                    for seed in (first + worker..).step_by(threads as usize) {
                        if start.elapsed() > time {
                            break;
                        }
                        total[0] += compare_synth(seed, bank);
                        total[1] += compare_player(seed);
                        total[2] += compare_settings(seed);
                        total[3] += compare_sensor(seed);
                        total[4] += compare_probe(seed);
                    }
                    total
                })
            })
            .collect();
        workers.into_iter().map(|w| w.join().expect("no worker panics")).collect()
    });
    let sum = |i: usize| totals.iter().map(|t| t[i]).sum::<usize>();
    println!("identical: {:.1} hours of audio, every sample", sum(0) as f64 / 750.0 / 3600.0);
    println!("identical: {} steps of hand, keys, button and MIDI", sum(1));
    println!("identical: {} power cycles of saved settings, every byte", sum(2));
    println!("identical: {} steps of the sensor driver, every byte on the wire", sum(3));
    println!("identical: {} scans of the contact probe", sum(4));
}
