//! Runs the synth's inner loops in assembly and in plain Rust on the same random and extreme numbers, for
//! ever, and compares every result. `i` on the console prints what it has found so far.
//!
//! `emulator/loops.mjs` runs it without a board.
#![no_std]
#![no_main]

use core::{hint::black_box, iter::zip};

use chip::{
    TakeOnce,
    cortex_m::{Peripherals, peripheral::SYST, peripheral::syst::SystClkSource},
    usb::Usb,
};
use pico_piano_core::{
    loops::{
        Bus, ChorusRun, DELAY_SIZE, FilterRun, LimitRun, MAX_SAMPLE_STEP, PartialsRun, SampleRun, TableRun,
        WINDOW, plain, thumb,
    },
    space::Space,
    synth::BLOCK_FRAMES,
    tables::{NOTE_STEP, TABLE_BITS},
};

struct Random(u32);

impl Random {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }

    /// Below `n`, which must be small.
    fn below(&mut self, n: u32) -> u32 {
        (self.next() >> 16) * n >> 16
    }

    /// Any number, but often a small one, an extreme one, or one next to a power of two.
    fn any(&mut self) -> i32 {
        let x = self.next() as i32;
        match self.below(4) {
            0 => x,
            1 => x >> self.below(32),
            2 => (1i32 << self.below(32)).wrapping_add(self.below(5) as i32 - 2),
            _ => (-1i32 << self.below(32)).wrapping_add(self.below(5) as i32 - 2),
        }
    }

    /// From -limit to limit.
    fn within(&mut self, limit: i32) -> i32 {
        self.any() % (limit + 1)
    }

    /// Often close to where one table entry ends and the next begins.
    fn phase(&mut self) -> u32 {
        match self.below(3) {
            0 => self.next(),
            _ => (self.next() >> TABLE_BITS << (32 - TABLE_BITS)).wrapping_add(self.within(100) as u32),
        }
    }

    /// Phase step and its slope: a note, a glide, or anything.
    fn step(&mut self) -> (u32, u32) {
        let note = NOTE_STEP[self.below(128) as usize];
        match self.below(3) {
            0 => (note, 0),
            1 => (note, self.within(1 << 20) as u32),
            _ => (self.any() as u32, self.any() as u32),
        }
    }

    /// A level and its slope: over one block, to or from silence, or anything.
    fn level(&mut self, most: i32) -> (i32, i32) {
        let full = self.within(most);
        match self.below(4) {
            0 => (full, 0),
            1 => (full, -full / BLOCK_FRAMES as i32),
            2 => (0, full / BLOCK_FRAMES as i32),
            _ => (self.any(), self.any()),
        }
    }
}

/// The loops under test.
const NAMES: [&str; 7] = ["table", "sample", "partials", "chorus", "filter", "limit", "space"];

#[derive(Clone, Copy)]
struct Tally {
    same: u32,
    different: u32,
    /// Most cycles one block took: assembly, plain.
    cycles: [u32; 2],
}

struct Bench {
    random: Random,
    tallies: [Tally; NAMES.len()],
    /// Random numbers to mix into. New ones would take longer than the loops.
    noise: [i32; 4 * BLOCK_FRAMES],
    delay: [i32; DELAY_SIZE],
    window: [i16; WINDOW],
    rooms: [&'static mut Space; 2],
    room_blocks: u32,
    /// How loud the room's input is, and for how many more blocks.
    room_level: i32,
    room_left: u32,
}

fn cycles(work: impl FnOnce()) -> u32 {
    let start = SYST::get_current();
    work();
    start.wrapping_sub(SYST::get_current()) & 0x00FF_FFFF // it counts down
}

fn same<T: PartialEq>(a: &[T], b: &[T]) -> bool {
    zip(a, b).all(|(a, b)| a == b)
}

impl Bench {
    fn record(&mut self, name: usize, same: bool, cycles: [u32; 2]) {
        let tally = &mut self.tallies[name];
        if same {
            tally.same += 1;
        } else {
            tally.different += 1;
        }
        for (most, now) in zip(&mut tally.cycles, cycles) {
            *most = now.max(*most);
        }
    }

    fn bus(&mut self) -> Bus {
        let from = self.random.below(self.noise.len() as u32 - BLOCK_FRAMES as u32) as usize;
        self.noise[from] = self.random.any();
        *self.noise[from..].first_chunk().expect("the noise is longer than a block")
    }

    fn table(&mut self) {
        let r = &mut self.random;
        let (step, step_slope) = r.step();
        let (amp, slope) = r.level(1 << 24);
        let run = TableRun { phase: r.phase(), step, step_slope, amp, slope, last: 0 };
        let (fast, slow) = match r.below(3) {
            0 => (&thumb::SINE, &plain::SINE),
            1 => (&thumb::ORGAN, &plain::ORGAN),
            _ => (&thumb::THEREMIN, &plain::THEREMIN),
        };
        let bus = self.bus();
        let (mut runs, mut buses) = ([run; 2], [bus; 2]);
        let a = cycles(|| thumb::table(&mut runs[0], fast, &mut buses[0]));
        let b = cycles(|| plain::table(&mut runs[1], slow, &mut buses[1]));
        self.record(0, runs[0] == runs[1] && same(&buses[0], &buses[1]), [a, b]);
    }

    fn sample(&mut self) {
        let r = &mut self.random;
        for _ in 0..4 {
            self.window[r.below(WINDOW as u32) as usize] = r.any() as i16;
        }
        let step = match r.below(4) {
            0 => MAX_SAMPLE_STEP - r.below(3),
            1 => r.below(3),
            _ => r.next() % (MAX_SAMPLE_STEP + 1),
        };
        let offset = if r.below(4) == 0 { 0xFFFF - r.below(5) } else { r.next() & 0xFFFF };
        let (amp, slope) = r.level(1 << 24);
        let run = SampleRun { offset, step, amp, slope, last: 0 };
        let bus = self.bus();
        let (mut runs, mut buses) = ([run; 2], [bus; 2]);
        let a = cycles(|| thumb::sample(&mut runs[0], &self.window, &mut buses[0]));
        let b = cycles(|| plain::sample(&mut runs[1], &self.window, &mut buses[1]));
        self.record(1, runs[0] == runs[1] && same(&buses[0], &buses[1]), [a, b]);
    }

    fn partials(&mut self) {
        let r = &mut self.random;
        let (step, step_slope) = r.step();
        let levels = [r.level(1 << 27), r.level(1 << 27), r.level(1 << 27)];
        let (level, slope) = (levels.map(|l| l.0), levels.map(|l| l.1));
        let run = PartialsRun { phase: r.phase(), step, step_slope, level, slope, last: 0 };
        let bus = self.bus();
        let (mut runs, mut buses) = ([run; 2], [bus; 2]);
        let a = cycles(|| thumb::partials(&mut runs[0], &mut buses[0]));
        let b = cycles(|| plain::partials(&mut runs[1], &mut buses[1]));
        self.record(2, runs[0] == runs[1] && same(&buses[0], &buses[1]), [a, b]);
    }

    fn chorus(&mut self) {
        let r = &mut self.random;
        // 60 to 84 samples of delay, or anything.
        let (time, slope) = match r.below(3) {
            0 => (r.any(), r.any()),
            _ => ((72 << 16) + r.within(12 << 16), r.within(1 << 12)),
        };
        let run = ChorusRun { position: r.next(), time, slope };
        let (input, bus) = (self.bus(), self.bus());
        let (mut runs, mut buses, mut delays) = ([run; 2], [bus; 2], [self.delay; 2]);
        let a = cycles(|| thumb::chorus(&mut runs[0], &mut delays[0], &input, &mut buses[0]));
        let b = cycles(|| plain::chorus(&mut runs[1], &mut delays[1], &input, &mut buses[1]));
        let same = runs[0] == runs[1] && same(&buses[0], &buses[1]) && same(&delays[0], &delays[1]);
        self.record(3, same, [a, b]);
        self.delay = delays[1];
    }

    fn filter(&mut self) {
        let r = &mut self.random;
        let (volume, slope) = r.level(1 << 25);
        let low = if r.below(4) == 0 { [r.any(), r.any()] } else { [r.within(1 << 26), r.within(1 << 26)] };
        let run = FilterRun { volume, slope, low, highest: 0, lowest: 0 };
        let shift = r.below(32);
        let bus = self.bus().map(|x| x >> shift);
        let (mut runs, mut buses) = ([run; 2], [bus; 2]);
        let a = cycles(|| thumb::filter(&mut runs[0], &mut buses[0]));
        let b = cycles(|| plain::filter(&mut runs[1], &mut buses[1]));
        self.record(4, runs[0] == runs[1] && same(&buses[0], &buses[1]), [a, b]);
    }

    fn limit(&mut self) {
        let r = &mut self.random;
        let (gain, slope) = r.level(1 << 24);
        let run = LimitRun { gain, slope };
        let shift = r.below(32);
        let bus = self.bus().map(|x| x >> shift);
        let mut outs = [[0; BLOCK_FRAMES]; 2];
        let a = cycles(|| thumb::limit(&run, &bus, &mut outs[0]));
        let b = cycles(|| plain::limit(&run, &bus, &mut outs[1]));
        self.record(5, same(&outs[0], &outs[1]), [a, b]);
    }

    /// The two rooms are never reset: they get the same music, with pauses that let them fall silent.
    fn space(&mut self) {
        if self.room_left == 0 {
            let r = &mut self.random;
            (self.room_level, self.room_left) = match r.below(4) {
                0 => (r.any() | 1, 1 + r.below(30)),
                1 => (1 + r.below(300) as i32, 1 + r.below(30)),
                _ => (0, r.below(400)),
            };
        }
        self.room_left = self.room_left.saturating_sub(1);
        let level = self.room_level;
        // Other lengths than a block come now and then.
        match self.random.below(16) {
            0 => self.room_block::<2>(level),
            1 => self.room_block::<50>(level),
            2 => self.room_block::<130>(level),
            _ => self.room_block::<BLOCK_FRAMES>(level),
        }
    }

    fn room_block<const N: usize>(&mut self, level: i32) {
        let input: [i32; N] = core::array::from_fn(|i| match level {
            0 => 0,
            _ => self.noise[i].wrapping_rem(level).wrapping_mul(1 + (self.noise[i + 100] & 3)),
        });
        let out: [i32; N] = core::array::from_fn(|i| self.noise[i]);
        let mut outs = [out; 2];
        let [fast, slow] = &mut self.rooms;
        let resting = fast.resting() && level == 0;
        let a = cycles(|| fast.process(&input, &mut outs[0]));
        let b = cycles(|| slow.process_plain(&input, &mut outs[1]));
        let mut same = same(&outs[0], &outs[1]) && fast.resting() == slow.resting();
        // A wrong number in a line stays there for at least 34 blocks.
        self.room_blocks += 1;
        if self.room_blocks.is_multiple_of(32) {
            same &= fast.same_as(slow);
        }
        if !resting || !same {
            self.record(6, same, if N == BLOCK_FRAMES { [a, b] } else { [0; 2] });
        }
        self.bus(); // stirs the noise
    }

    fn report(&self, usb: &mut Usb) {
        for (name, Tally { same, different, cycles: [fast, plain] }) in zip(NAMES, self.tallies) {
            usb.print(format_args!(
                "{name} same={same} different={different} cycles={fast} plain={plain}\r\n"
            ));
        }
        usb.print(format_args!("END\r\n"));
    }
}

#[unsafe(no_mangle)]
extern "C" fn main() -> ! {
    static ROOMS: TakeOnce<[Space; 2]> = TakeOnce::new([const { Space::new() }; 2]);

    let chip = chip::start();
    let serial_number = chip.flash.unique_id;
    let mut usb = Usb::start(chip.usb, serial_number);
    let mut counter = Peripherals::take().expect("started once").SYST;
    counter.set_clock_source(SystClkSource::Core);
    counter.set_reload(0x00FF_FFFF);
    counter.clear_current();
    counter.enable_counter();

    let mut random = Random(0x2545_F491);
    let mut bench = Bench {
        tallies: [Tally { same: 0, different: 0, cycles: [0; 2] }; NAMES.len()],
        noise: core::array::from_fn(|_| random.any()),
        delay: core::array::from_fn(|_| random.within(1 << 22)),
        window: core::array::from_fn(|_| random.next() as i16),
        rooms: ROOMS.take().each_mut(),
        room_blocks: 0,
        room_level: 0,
        room_left: 0,
        random,
    };
    loop {
        for test in [
            Bench::table,
            Bench::sample,
            Bench::partials,
            Bench::chorus,
            Bench::filter,
            Bench::limit,
            Bench::space,
        ] {
            test(black_box(&mut bench));
            usb.poll();
        }
        let mut commands = [0; 64];
        for &command in usb.read_console(&mut commands) {
            match command {
                b'i' => bench.report(&mut usb),
                b'B' => chip::bootloader(),
                _ => {}
            }
        }
    }
}

/// The interrupt table wants a handler for the piano's key scanner. Never enabled here.
#[unsafe(no_mangle)]
extern "C" fn PWM_IRQ_WRAP() {}
