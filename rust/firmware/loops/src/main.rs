//! Runs the synth's inner loops in assembly and in plain Rust on the same random and extreme numbers, for
//! ever, and compares every result. `i` on the console prints what it has found so far.
//!
//! `emulator/loops.mjs` runs it without a board.
#![no_std]
#![no_main]

use core::{arch::naked_asm, ffi::c_void, hint::black_box, iter::zip};

use chip::{
    TakeOnce,
    cortex_m::{Peripherals, peripheral::SYST, peripheral::syst::SystClkSource},
    usb::Usb,
};
use pico_piano_core::{
    loops::{
        Bus, ChorusRun, DELAY_SIZE, FilterRun, MAX_SAMPLE_STEP, PartialsRun, SampleRun, TableRun, WINDOW,
        plain, thumb,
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
        ((self.next() >> 16) * n) >> 16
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
const NAMES: [&str; 6] = ["table", "sample", "partials", "chorus", "filter", "space"];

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
    noise: [i32; 256],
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

/// As `cycles`, or `None` if the work spoils one of the registers that a function must hand back unchanged.
fn clean_cycles<F: FnOnce()>(work: F) -> Option<u32> {
    unsafe extern "C" fn run<F: FnOnce()>(work: *mut c_void) {
        // SAFETY: points to the `Some` below, which nothing else uses meanwhile.
        if let Some(work) = unsafe { (*work.cast::<Option<F>>()).take() } {
            work();
        }
    }
    let mut work = Some(work);
    let mut clean = false;
    // SAFETY: `run` gets the pointer it expects.
    let taken = cycles(|| clean = unsafe { keeps_registers((&raw mut work).cast(), run::<F>) });
    clean.then_some(taken)
}

/// Fills r4 to r11 with their own numbers, calls `run(work)`, and sees whether they are still there.
#[unsafe(naked)]
unsafe extern "C" fn keeps_registers(work: *mut c_void, run: unsafe extern "C" fn(*mut c_void)) -> bool {
    naked_asm!(
        "push {{r4, r5, r6, r7, lr}}",
        "mov r4, r8",
        "mov r5, r9",
        "mov r6, r10",
        "mov r7, r11",
        "push {{r4, r5, r6, r7}}",
        ".irp n, 8, 9, 10, 11",
        "movs r4, #\\n",
        "mov r\\n, r4",
        ".endr",
        ".irp n, 4, 5, 6, 7",
        "movs r\\n, #\\n",
        ".endr",
        "blx r1",
        "movs r0, #0",
        ".irp n, 4, 5, 6, 7",
        "subs r\\n, #\\n",
        "orrs r0, r\\n",
        ".endr",
        ".irp n, 8, 9, 10, 11",
        "mov r4, r\\n",
        "subs r4, #\\n",
        "orrs r0, r4",
        ".endr",
        "rsbs r1, r0, #0", // 1 if r0 is 0, else 0
        "adcs r0, r1",
        "pop {{r4, r5, r6, r7}}",
        "mov r8, r4",
        "mov r9, r5",
        "mov r10, r6",
        "mov r11, r7",
        "pop {{r4, r5, r6, r7, pc}}",
    )
}

/// Something to write to, between numbers that must stay as they are.
#[derive(Clone, Copy)]
struct Fenced<T, const N: usize> {
    before: [i32; 2],
    inner: [T; N],
    after: [i32; 2],
}

impl<T: Copy + PartialEq, const N: usize> Fenced<T, N> {
    /// Two of the same: for the assembly, and for plain Rust.
    fn pair(inner: [T; N]) -> [Self; 2] {
        [Self { before: [0x1234_5678; 2], inner, after: [0x1234_5678; 2] }; 2]
    }
    fn same_as(&self, other: &Self) -> bool {
        same(&self.before, &other.before)
            && same(&self.inner, &other.inner)
            && same(&self.after, &other.after)
    }
}

fn same<T: PartialEq>(a: &[T], b: &[T]) -> bool {
    zip(a, b).all(|(a, b)| a == b)
}

impl Bench {
    fn record(&mut self, name: usize, same: bool, fast: Option<u32>, plain: u32) {
        let tally = &mut self.tallies[name];
        if same && fast.is_some() {
            tally.same += 1;
        } else {
            tally.different += 1;
        }
        for (most, now) in zip(&mut tally.cycles, [fast.unwrap_or(0), plain]) {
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
        let (mut runs, mut buses) = ([run; 2], Fenced::pair(bus));
        let a = clean_cycles(|| thumb::table(&mut runs[0], fast, &mut buses[0].inner));
        let b = cycles(|| plain::table(&mut runs[1], slow, &mut buses[1].inner));
        self.record(0, runs[0] == runs[1] && buses[0].same_as(&buses[1]), a, b);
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
        let (mut runs, mut buses) = ([run; 2], Fenced::pair(bus));
        let a = clean_cycles(|| thumb::sample(&mut runs[0], &self.window, &mut buses[0].inner));
        let b = cycles(|| plain::sample(&mut runs[1], &self.window, &mut buses[1].inner));
        self.record(1, runs[0] == runs[1] && buses[0].same_as(&buses[1]), a, b);
    }

    fn partials(&mut self) {
        let r = &mut self.random;
        let (step, step_slope) = r.step();
        let levels = [r.level(1 << 27), r.level(1 << 27), r.level(1 << 27)];
        let (level, slope) = (levels.map(|l| l.0), levels.map(|l| l.1));
        let run = PartialsRun { phase: r.phase(), step, step_slope, level, slope, last: 0 };
        let bus = self.bus();
        let (mut runs, mut buses) = ([run; 2], Fenced::pair(bus));
        let a = clean_cycles(|| thumb::partials(&mut runs[0], &mut buses[0].inner));
        let b = cycles(|| plain::partials(&mut runs[1], &mut buses[1].inner));
        self.record(2, runs[0] == runs[1] && buses[0].same_as(&buses[1]), a, b);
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
        let (mut runs, mut buses, mut delays) = ([run; 2], Fenced::pair(bus), Fenced::pair(self.delay));
        let a =
            clean_cycles(|| thumb::chorus(&mut runs[0], &mut delays[0].inner, &input, &mut buses[0].inner));
        let b = cycles(|| plain::chorus(&mut runs[1], &mut delays[1].inner, &input, &mut buses[1].inner));
        let same = runs[0] == runs[1] && buses[0].same_as(&buses[1]) && delays[0].same_as(&delays[1]);
        self.record(3, same, a, b);
        self.delay = delays[1].inner;
    }

    fn filter(&mut self) {
        let r = &mut self.random;
        let (volume, slope) = r.level(1 << 25);
        let low = if r.below(4) == 0 { [r.any(), r.any()] } else { [r.within(1 << 26), r.within(1 << 26)] };
        let run = FilterRun { volume, slope, low, highest: 0, lowest: 0 };
        let shift = r.below(32);
        let bus = self.bus().map(|x| x >> shift);
        let (mut runs, mut buses) = ([run; 2], Fenced::pair(bus));
        let a = clean_cycles(|| thumb::filter(&mut runs[0], &mut buses[0].inner));
        let b = cycles(|| plain::filter(&mut runs[1], &mut buses[1].inner));
        self.record(4, runs[0] == runs[1] && buses[0].same_as(&buses[1]), a, b);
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
        let mut outs = Fenced::pair(out);
        let [fast, slow] = &mut self.rooms;
        let resting = fast.resting() && level == 0;
        let a = clean_cycles(|| fast.process(&input, &mut outs[0].inner));
        let b = cycles(|| slow.process_plain(&input, &mut outs[1].inner));
        let mut same = outs[0].same_as(&outs[1]) && fast.resting() == slow.resting();
        // A wrong number in a line stays there for at least 34 blocks.
        self.room_blocks += 1;
        if self.room_blocks.is_multiple_of(32) {
            same &= fast.same_as(slow);
        }
        if !resting || !same {
            let ours = N == BLOCK_FRAMES;
            self.record(5, same, a.map(|a| if ours { a } else { 0 }), if ours { b } else { 0 });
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
        for test in [Bench::table, Bench::sample, Bench::partials, Bench::chorus, Bench::filter, Bench::space]
        {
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
