//! Core 1: renders the synth and feeds the I2S amplifier.
use core::{
    mem::MaybeUninit,
    sync::atomic::{
        AtomicBool, AtomicI32, AtomicU32,
        Ordering::{Acquire, Relaxed, Release},
    },
};

use chip::{
    CPU_HZ, TakeOnce,
    cortex_m::{Peripherals, asm, peripheral::SYST, peripheral::syst::SystClkSource},
    gpio,
    hal::multicore::{Multicore, Stack},
    pac, time,
};
use pico_piano_core::{
    board::{BCLK_PIN, DATA_PIN},
    loops::Bus,
    pc_audio::{self, PcAudio, frames_to_us},
    sample_bank::SampleBank,
    space::Space,
    spsc_queue::{Consumer, Producer, SpscQueue},
    synth::{BLOCK_FRAMES, Master, PIECE_FRAMES, PIECES, SAMPLE_RATE, Synth, SynthEvent, VOICE_COUNT},
    theremin::Bend,
};

pub const CYCLES_PER_BLOCK: u32 = CPU_HZ / SAMPLE_RATE * BLOCK_FRAMES as u32;
const QUEUE: usize = 128;

/// What core 1 tells about itself. Only core 1 writes these, apart from `reset_peaks`.
pub struct Stats {
    pub blocks: AtomicU32, // heartbeat, 750 per second
    pub missed: AtomicU32, // blocks not ready in time
    pub last_cycles: AtomicU32,
    pub max_cycles: AtomicU32,
    pub max_wait_us: AtomicU32, // key event to start of rendering
    pub least_spare: AtomicU32, // cycles between a block being ready and its turn
    pub peak: AtomicU32,
    pub voices: AtomicU32,
    pub reset_peaks: AtomicBool,
    pub pc: PcStats,
}

/// The sound from the PC.
pub struct PcStats {
    pub playing: AtomicBool,
    /// From the arrival of a sample to its turn at the amplifier.
    pub delay_us: AtomicU32,
    pub gaps: AtomicU32,
    /// How much faster its clock runs, in millionths.
    pub drift_ppm: AtomicI32,
}

pub static STATS: Stats = Stats {
    blocks: AtomicU32::new(0),
    missed: AtomicU32::new(0),
    last_cycles: AtomicU32::new(0),
    max_cycles: AtomicU32::new(0),
    max_wait_us: AtomicU32::new(0),
    least_spare: AtomicU32::new(CYCLES_PER_BLOCK),
    peak: AtomicU32::new(0),
    voices: AtomicU32::new(0),
    reset_peaks: AtomicBool::new(false),
    pc: PcStats {
        playing: AtomicBool::new(false),
        delay_us: AtomicU32::new(0),
        gaps: AtomicU32::new(0),
        drift_ppm: AtomicI32::new(0),
    },
};

/// An event, and when its key moved. Zero: not worth measuring.
#[derive(Clone, Copy)]
struct Timed {
    time_us: u32,
    event: SynthEvent,
}

static EVENTS: SpscQueue<Timed, QUEUE> = SpscQueue::new();
type PcSound = Consumer<'static, i16, { pc_audio::QUEUE }>;
static PC_SOUND: SpscQueue<i16, { pc_audio::QUEUE }> = SpscQueue::new();
/// Changes whenever the PC's sound may stop or start for a good reason.
static PC_SESSION: AtomicU32 = AtomicU32::new(0);
static PC_HEARD: AtomicBool = AtomicBool::new(false);
static LOST_EVENT: AtomicBool = AtomicBool::new(false);
static BEND: AtomicU32 = AtomicU32::new(0);
/// Events carried out, up to and including the last block.
static FINISHED: AtomicU32 = AtomicU32::new(0);
static READS_SAMPLES: AtomicBool = AtomicBool::new(false);
static FREEZE: AtomicBool = AtomicBool::new(false);

/// What the second core is started with.
pub struct Parts {
    pub dma: pac::DMA,
    pub pio: pac::PIO0,
    pub ppb: pac::PPB,
    pub psm: pac::PSM,
    pub sio: chip::hal::Sio,
}

/// Core 0's end.
pub struct Audio {
    events: Producer<'static, Timed, QUEUE>,
    pc_sound: Producer<'static, i16, { pc_audio::QUEUE }>,
    sent: u32,
}

impl Audio {
    pub fn start(parts: Parts, piano: Option<SampleBank>) -> Self {
        static SPACE: TakeOnce<Space> = TakeOnce::new(Space::new());
        static SYNTH: TakeOnce<MaybeUninit<Synth>> = TakeOnce::new(MaybeUninit::uninit());
        static PC: TakeOnce<PcAudio> = TakeOnce::new(PcAudio::new());
        static STACK: Stack<1024> = Stack::new();

        let synth = SYNTH.take().write(Synth::new(SPACE.take()));
        if let Some(bank) = piano {
            synth.set_piano(bank);
        }
        let (producer, consumer) = EVENTS.split();
        let (pc_producer, pc_sound) = PC_SOUND.split();
        let Parts { dma, pio, mut ppb, mut psm, mut sio } = parts;
        let core1 =
            Core1 { synth, events: consumer, taken: 0, usual: CYCLES_PER_BLOCK, fetcher: Fetcher::new(&dma) };
        Multicore::new(&mut psm, &mut ppb, &mut sio.fifo).cores()[1]
            .spawn(STACK.take().expect("one audio core"), move || core1.run(PC.take(), pc_sound, &dma, &pio))
            .expect("the second core answers");
        Self { events: producer, pc_sound: pc_producer, sent: 0 }
    }

    pub fn send(&mut self, event: SynthEvent) {
        self.send_timed(event, 0);
    }

    /// Queues an event for the synth. If the queue is ever full, all notes are released instead,
    /// because a lost note-off would drone forever.
    pub fn send_timed(&mut self, event: SynthEvent, time_us: u32) {
        if self.events.push(Timed { time_us, event }) {
            self.sent = self.sent.wrapping_add(1);
        } else {
            LOST_EVENT.store(true, Release);
        }
    }

    /// Room for more events from the PC. The rest of the queue is kept for what the player does.
    pub fn has_room(&self) -> bool {
        self.events.room() > QUEUE / 2
    }

    /// True if core 1 has carried out every event sent so far and is playing no recording. It
    /// then leaves the flash alone until the next `send`, so core 0 may write to it.
    pub fn flash_is_free(&self) -> bool {
        FINISHED.load(Acquire) == self.sent && !READS_SAMPLES.load(Relaxed)
    }

    /// The theremin notes follow the newest bend. Set it before starting a note.
    pub fn set_bend(&mut self, bend: Bend) {
        BEND.store(bend.pack(), Relaxed);
    }

    /// Sound from the PC, one channel. The whole packet is dropped if the queue is full, which only happens
    /// while core 1 does not play.
    pub fn send_pc_sound(&mut self, samples: &[i16]) {
        if self.pc_sound.room() >= samples.len() {
            for &sample in samples {
                self.pc_sound.push(sample);
            }
        }
    }

    /// Whatever the PC's sound does next, it is on purpose.
    pub fn new_pc_session(&mut self, heard: bool) {
        PC_HEARD.store(heard, Relaxed);
        PC_SESSION.store(PC_SESSION.load(Relaxed).wrapping_add(1), Relaxed);
    }

    /// Hangs core 1 for good, to test that the watchdog notices.
    pub fn freeze_for_test(&mut self) {
        FREEZE.store(true, Relaxed);
    }
}

fn raise(peak: &AtomicU32, value: u32) {
    if value > peak.load(Relaxed) {
        peak.store(value, Relaxed);
    }
}

struct Core1 {
    synth: &'static mut Synth<'static>,
    events: Consumer<'static, Timed, QUEUE>,
    taken: u32,
    /// What the last block took, in cycles.
    usual: u32,
    fetcher: Fetcher,
}

// Cycles, measured on the emulated board and rounded up.
/// A new Prisoner note when all voices are in use, in the place of a cheaper one.
const NEW_VOICE: u32 = 8_000;
/// Any other event.
const EVENT: u32 = 2_500;
/// The room waking up (10,500), and what the emulated board cannot know.
const RESERVE: u32 = 20_000;
/// Rendering starts so late that this many new notes still fit.
const NEW_NOTES: u32 = 5;
/// Frames before its turn that a piece of the PC's sound is made. It must cover the longest step of
/// `Synth::mix`, or an event, then the piece itself, and something to spare.
const PIECE_LEAD: u32 = 10;

impl Core1 {
    fn run(mut self, pc: &'static mut PcAudio, mut pc_sound: PcSound, dma: &pac::DMA, pio: &pac::PIO0) -> ! {
        // SAFETY: each core has its own; this one is core 1's, and nothing else here uses it.
        let mut counter = unsafe { Peripherals::steal() }.SYST;
        counter.set_clock_source(SystClkSource::Core);
        counter.set_reload(0x00FF_FFFF);
        counter.clear_current();
        counter.enable_counter(); // free-running, no interrupt

        let mut output = Output::start(dma, pio);
        loop {
            if PC_HEARD.load(Relaxed) {
                self.play_pc(pc, &mut pc_sound, &mut output);
            }
            let block = output.wait();
            // The later it starts, the newer the keys it hears.
            let known = self.usual + self.usual / 8 + RESERVE;
            let left = output.wait_until_left(block, known + NEW_NOTES * NEW_VOICE);
            self.render(output.block(block), left.saturating_sub(known));
            output.check_in_time(block);
        }
    }

    fn reset_peaks() {
        if STATS.reset_peaks.load(Relaxed) {
            for peak in [&STATS.max_cycles, &STATS.max_wait_us, &STATS.peak] {
                peak.store(0, Relaxed);
            }
            STATS.least_spare.store(CYCLES_PER_BLOCK, Relaxed);
            STATS.reset_peaks.store(false, Relaxed);
        }
    }

    /// Carries out what has been asked of the synth. `spare`: cycles for whatever is new.
    #[inline(always)]
    fn hear(&mut self, mut spare: u32, mut between: impl FnMut(&mut Master)) {
        // A flood from the PC is spread over several blocks, so that the sound is never late.
        const MOST_EVENTS: usize = 32;
        let mut drained = false;
        for i in 0..MOST_EVENTS {
            if i != 0 && spare < NEW_VOICE {
                break; // the rest goes into the next block
            }
            let Some(Timed { time_us, event }) = self.events.pop() else {
                drained = true;
                break;
            };
            if time_us != 0 {
                raise(&STATS.max_wait_us, time::now_us().wrapping_sub(time_us));
            }
            // A new note depends on it, and core 0 sets it before it sends the note.
            self.synth.set_bend(Bend::unpack(BEND.load(Relaxed)));
            let costly = matches!(
                event,
                SynthEvent::NoteOn { .. }
                    | SynthEvent::UsbNote { .. }
                    | SynthEvent::Chime(_)
                    | SynthEvent::LetGo(_)
            );
            spare = spare.saturating_sub(if costly { NEW_VOICE } else { EVENT });
            self.synth.handle(event);
            self.taken = self.taken.wrapping_add(1);
            between(self.synth.master());
        }
        // Only after the last one: a waiting note could have lost its end.
        if drained && LOST_EVENT.load(Acquire) {
            LOST_EVENT.store(false, Release);
            self.synth.handle(SynthEvent::AllOff);
        }
        self.synth.set_bend(Bend::unpack(BEND.load(Relaxed)));
    }

    fn report(&mut self, cycles: u32) {
        self.usual = cycles;
        STATS.last_cycles.store(cycles, Relaxed);
        raise(&STATS.max_cycles, cycles);
        STATS.voices.store(self.synth.active_voices() as u32, Relaxed);
        READS_SAMPLES.store(self.synth.reads_samples(), Relaxed);
        FINISHED.store(self.taken, Release); // last: vouches for the line above
        STATS.blocks.store(STATS.blocks.load(Relaxed).wrapping_add(1), Relaxed);
    }

    /// `spare`: cycles for whatever is new.
    fn render(&mut self, block: &mut [u32; BLOCK_FRAMES], spare: u32) {
        while FREEZE.load(Relaxed) {
            asm::nop();
        }
        let begin = SYST::get_current();
        Self::reset_peaks();
        self.hear(spare, |_| {});

        let mut samples = [0i16; BLOCK_FRAMES];
        self.fetcher.start(self.synth.upcoming());
        self.synth.render(&mut samples);
        self.fetcher.wait(); // before the flash can count as free
        let mut peak = 0;
        for (out, sample) in block.iter_mut().zip(samples) {
            let bits = u32::from(sample as u16);
            *out = bits << 16 | bits; // same signal left and right
            peak = peak.max(sample.unsigned_abs());
        }

        let cycles = begin.wrapping_sub(SYST::get_current()) & 0x00FF_FFFF; // it counts down
        raise(&STATS.peak, peak.into());
        self.report(cycles);
    }

    /// Plays the PC's sound for as long as it is wanted. It is made a piece at a time, just before its turn,
    /// while the synth's part, the chimes, is ready a whole block ahead.
    fn play_pc(&mut self, pc: &mut PcAudio, sound: &mut PcSound, output: &mut Output) {
        // The block before has been filled already. During its turn the synth gets ahead.
        let block = 1 - output.wait();
        let mut player = Pieces { pc, sound, output, block, done: PIECES, rested: 0 };
        let mut now: Bus = [0; BLOCK_FRAMES];
        loop {
            while FREEZE.load(Relaxed) {
                asm::nop();
            }
            let begin = SYST::get_current();
            Self::reset_peaks();
            player.rested = 0;
            let mut next: Bus = [0; BLOCK_FRAMES];
            self.mix(&mut next, |master| player.play_if_due(&now, master));
            while player.done < PIECES {
                player.rest();
                player.play_if_due(&now, self.synth.master());
            }
            self.report((begin.wrapping_sub(SYST::get_current()) & 0x00FF_FFFF) - player.rested);
            player.report();
            now = next;
            (player.block, player.done) = (1 - player.block, 0);
            if !PC_HEARD.load(Relaxed) && !player.pc.playing() {
                break;
            }
        }
        while player.done < PIECES {
            player.play(&now, self.synth.master());
            player.done += 1;
        }
        player.output.forget();
        player.report();
    }

    /// The synth alone, before the volume.
    fn mix(&mut self, dry: &mut Bus, mut between: impl FnMut(&mut Master)) {
        let known = self.usual + self.usual / 8 + RESERVE;
        self.hear(CYCLES_PER_BLOCK.saturating_sub(known), &mut between);
        self.fetcher.start(self.synth.upcoming());
        self.synth.mix(dry, between);
        self.fetcher.wait(); // before the flash can count as free
    }
}

/// The PC's sound on its way to the amplifier.
struct Pieces<'a, 'b> {
    pc: &'a mut PcAudio,
    sound: &'a mut PcSound,
    output: &'a mut Output<'b>,
    /// The block being filled, and how many of its pieces are.
    block: usize,
    done: usize,
    /// Cycles spent waiting.
    rested: u32,
}

impl Pieces<'_, '_> {
    /// Frames until the next piece is needed. More than a block: it is late.
    fn due(&self) -> u32 {
        self.output.frames_until(self.block * BLOCK_FRAMES + self.done * PIECE_FRAMES)
    }
    fn is_due(&self) -> bool {
        !(PIECE_LEAD + 1..=BLOCK_FRAMES as u32).contains(&self.due())
    }

    fn rest(&mut self) {
        let begin = SYST::get_current();
        while !self.is_due() {}
        self.rested += begin.wrapping_sub(SYST::get_current()) & 0x00FF_FFFF;
    }

    #[inline(never)]
    fn play_if_due(&mut self, synth: &Bus, master: &mut Master) {
        if self.done < PIECES && self.is_due() {
            self.play(synth, master);
            let left = self.due();
            self.done += 1;
            if left > PIECE_LEAD {
                self.output.count_late();
            } else {
                let left = left * (CPU_HZ / SAMPLE_RATE);
                STATS.least_spare.store(STATS.least_spare.load(Relaxed).min(left), Relaxed);
            }
        }
    }

    #[inline(never)]
    fn play(&mut self, synth: &Bus, master: &mut Master) {
        let mut line = [0; PIECE_FRAMES];
        self.pc.render(self.sound, PC_SESSION.load(Relaxed), &mut line);
        let at = self.done * PIECE_FRAMES;
        for (l, s) in line.iter_mut().zip(&synth[at..]) {
            *l += s;
        }
        let mut samples = [0; PIECE_FRAMES];
        master.piece(&mut line, &mut samples);
        let mut peak = 0;
        for (out, sample) in self.output.block(self.block)[at..].iter_mut().zip(samples) {
            let bits = u32::from(sample as u16);
            *out = bits << 16 | bits; // same signal left and right
            peak = peak.max(sample.unsigned_abs());
        }
        raise(&STATS.peak, peak.into());
        self.output.written(self.block);
    }

    fn report(&self) {
        let playing = self.pc.playing();
        let delay_us = frames_to_us(self.pc.delay() + PIECE_LEAD as usize);
        STATS.pc.playing.store(playing, Relaxed);
        STATS.pc.delay_us.store(if playing { delay_us } else { 0 }, Relaxed);
        STATS.pc.gaps.store(self.pc.gaps(), Relaxed);
        STATS.pc.drift_ppm.store(self.pc.drift_ppm(), Relaxed);
    }
}

/// Reads the recordings into the flash's cache just before the processor needs them, so it does not have
/// to wait for the flash. If it is ever late, or wrong, only time is lost.
struct Fetcher {
    list: &'static mut [[u32; 2]; VOICE_COUNT + 1],
}

impl Fetcher {
    const LISTER: usize = 2; // hands the next stretch to the other
    const READER: usize = 3;

    fn new(dma: &pac::DMA) -> Self {
        static LIST: TakeOnce<[[u32; 2]; VOICE_COUNT + 1]> = TakeOnce::new([[0; 2]; VOICE_COUNT + 1]);
        static SINK: AtomicU32 = AtomicU32::new(0);
        let (lister, reader) = (dma.ch(Self::LISTER), dma.ch(Self::READER));
        // SAFETY: the reader writes to `SINK` only, and the lister to the reader's last two registers.
        unsafe {
            reader.ch_write_addr().write(|w| w.bits(SINK.as_ptr() as u32));
            reader.ch_al1_ctrl().write_with_zero(|w| {
                // on, words, reading on; then the lister again; as fast as it goes
                w.bits(1 | 2 << 2 | 1 << 4 | (Self::LISTER as u32) << 11 | 0x3F << 15 | 1 << 21)
            });
            lister.ch_write_addr().write(|w| w.bits(reader.ch_al3_trans_count().as_ptr() as u32));
            lister.ch_trans_count().write(|w| w.bits(2));
            lister.ch_al1_ctrl().write_with_zero(|w| {
                // on, words, both on, round after two words written; then nothing
                w.bits(
                    1 | 2 << 2
                        | 3 << 4
                        | 3 << 6
                        | 1 << 10
                        | (Self::LISTER as u32) << 11
                        | 0x3F << 15
                        | 1 << 21,
                )
            });
        }
        Self { list: LIST.take() }
    }

    fn channels() -> (&'static pac::dma::CH, &'static pac::dma::CH) {
        // SAFETY: these two channels belong to this struct.
        let dma = unsafe { &*pac::DMA::ptr() };
        (dma.ch(Self::LISTER), dma.ch(Self::READER))
    }

    fn start(&mut self, stretches: impl Iterator<Item = &'static [i16]>) {
        let mut count = 0;
        for (entry, stretch) in self.list.iter_mut().zip(stretches) {
            let from = stretch.as_ptr() as u32 & !3;
            let words = (stretch.as_ptr() as u32 + 2 * stretch.len() as u32 - from).div_ceil(4);
            *entry = [words, from];
            count += 1;
        }
        if count == 0 {
            return;
        }
        self.list[count] = [0, 0]; // an address of zero ends it
        core::hint::black_box(&mut *self.list);
        // SAFETY: the list lasts forever.
        Self::channels().0.ch_al3_read_addr_trig().write(|w| unsafe { w.bits(self.list.as_ptr() as u32) });
    }

    fn wait(&self) {
        let (lister, reader) = Self::channels();
        while lister.ch_ctrl_trig().read().busy().bit() || reader.ch_ctrl_trig().read().busy().bit() {}
    }
}

/// Aligned to its size, as the hardware needs to loop over it.
#[repr(C, align(256))]
struct Block([u32; BLOCK_FRAMES]);
const RING_BITS: u8 = 8;
const _: () = assert!(size_of::<Block>() == 1 << RING_BITS);

/// Two blocks. Each DMA channel loops over its own block and then starts the other, so the
/// hardware plays forever without any interrupt.
struct Output<'a> {
    blocks: &'static mut [Block; 2],
    dma: &'a pac::DMA,
}

const BOTH: u32 = 0b11;

impl<'a> Output<'a> {
    fn start(dma: &'a pac::DMA, pio: &pac::PIO0) -> Self {
        static BLOCKS: TakeOnce<[Block; 2]> = TakeOnce::new([const { Block([0; BLOCK_FRAMES]) }; 2]);
        const DREQ_PIO0_TX0: u8 = 0;

        let blocks = BLOCKS.take();
        load_i2s(pio);
        for (i, block) in blocks.iter().enumerate() {
            let channel = dma.ch(i);
            // SAFETY: the channel only reads inside `block`, which lasts forever, and writes to
            // the transmitter's queue.
            unsafe {
                channel.ch_read_addr().write(|w| w.bits(block.0.as_ptr() as u32));
                channel.ch_write_addr().write(|w| w.bits(pio.txf(0).as_ptr() as u32));
                channel.ch_trans_count().write(|w| w.bits(BLOCK_FRAMES as u32));
                channel.ch_al1_ctrl().write_with_zero(|w| {
                    // The fields of `ch_ctrl_trig`, which has the same layout but starts at once.
                    const EN: u32 = 1;
                    const HIGH_PRIORITY: u32 = 1 << 1;
                    const WORDS: u32 = 2 << 2;
                    const INCR_READ: u32 = 1 << 4;
                    const RING: u32 = (RING_BITS as u32) << 6;
                    let chain_to = (1 - i as u32) << 11;
                    w.bits(
                        EN | HIGH_PRIORITY
                            | WORDS
                            | INCR_READ
                            | RING
                            | chain_to
                            | u32::from(DREQ_PIO0_TX0) << 15,
                    )
                });
            }
        }
        // SAFETY: old flags off, first channel on, then the transmitter.
        unsafe {
            dma.intr().write(|w| w.bits(BOTH));
            dma.multi_chan_trigger().write(|w| w.bits(1));
            pio.ctrl().modify(|_, w| w.sm_enable().bits(1));
        }
        Self { blocks, dma }
    }

    /// Waits until a block has been played, and says which one to fill.
    fn wait(&mut self) -> usize {
        let done = loop {
            let done = self.dma.intr().read().bits() & BOTH;
            if done != 0 {
                break done;
            }
        };
        // SAFETY: clears just these flags.
        self.dma.intr().write(|w| unsafe { w.bits(done) });
        if done == BOTH {
            self.count_late();
        }
        // Ask the hardware which block is playing rather than counting, so a late block can
        // never leave the two sides out of step.
        usize::from(self.dma.ch(0).ch_ctrl_trig().read().busy().bit())
    }

    /// How many cycles the other block has still to play.
    fn left(&self, block: usize) -> u32 {
        self.dma.ch(1 - block).ch_trans_count().read().bits() * (CPU_HZ / SAMPLE_RATE)
    }

    /// Waits until the other block has at most this many cycles to play, and says how many it has.
    fn wait_until_left(&self, block: usize, cycles: u32) -> u32 {
        loop {
            let left = self.left(block);
            if left <= cycles {
                return left;
            }
        }
    }

    /// Frames until the hardware comes to this place in the two blocks.
    fn frames_until(&self, place: usize) -> u32 {
        const FRAMES: u32 = BLOCK_FRAMES as u32;
        let playing = || usize::from(!self.dma.ch(0).ch_ctrl_trig().read().busy().bit());
        loop {
            let block = playing();
            let left = self.dma.ch(block).ch_trans_count().read().bits();
            // Not at the very moment when one block hands over to the other.
            if left != 0 && playing() == block {
                let at = (block as u32 + 1) * FRAMES - left;
                return (place as u32).wrapping_sub(at) % (2 * FRAMES);
            }
        }
    }

    /// The hardware will read it, whatever the compiler thinks.
    fn written(&mut self, block: usize) {
        core::hint::black_box(&mut self.blocks[block]);
    }

    /// The next `wait` is for the block playing now.
    fn forget(&self) {
        // SAFETY: clears just these flags.
        self.dma.intr().write(|w| unsafe { w.bits(BOTH) });
    }

    fn block(&mut self, index: usize) -> &mut [u32; BLOCK_FRAMES] {
        &mut self.blocks[index].0
    }

    fn count_late(&self) {
        STATS.missed.store(STATS.missed.load(Relaxed) + 1, Relaxed);
        STATS.least_spare.store(0, Relaxed);
    }

    /// Call when `block` is filled.
    fn check_in_time(&mut self, block: usize) {
        // The hardware reads it next: everything must have been written.
        core::hint::black_box(&mut self.blocks[block]);
        // If the other block has finished meanwhile, this one was needed before it was ready.
        if self.dma.intr().read().bits() & 1 << (1 - block) != 0 {
            self.count_late();
        } else {
            STATS.least_spare.store(STATS.least_spare.load(Relaxed).min(self.left(block)), Relaxed);
        }
    }
}

const CYCLES_PER_BIT: u32 = 5;

/// Loads the I2S transmitter, 16 bits per channel, into the first state machine.
fn load_i2s(pio: &pac::PIO0) {
    // Side-set bit 0 is BCLK (GP26), bit 1 is LRCLK (GP27). Data changes while BCLK is low and
    // the amplifier samples it on the rising edge.
    let program = pio::pio_asm!(
        ".side_set 2",
        ".origin 0",
        "left_loop:",
        "    out pins, 1             side 0b00 [2]",
        "    jmp x-- left_loop       side 0b01 [1]",
        "    out pins, 1             side 0b10 [2]", // LRCLK changes one bit early, as I2S requires
        "    set x, 14               side 0b11 [1]",
        "right_loop:",
        "    out pins, 1             side 0b10 [2]",
        "    jmp x-- right_loop      side 0b11 [1]",
        "    out pins, 1             side 0b00 [2]",
        "public entry:",
        "    set x, 14               side 0b01 [1]",
    );
    const PIO_HZ: u32 = SAMPLE_RATE * 32 * CYCLES_PER_BIT;
    const { assert!(CPU_HZ.is_multiple_of(PIO_HZ)) }; // whole divider: no clock jitter
    // Instructions that are run once, by hand: set this pin low, and make it an output.
    const SET_PIN_LOW: u32 = 0xE000;
    const SET_PIN_OUTPUT: u32 = 0xE081;
    const JUMP: u32 = 0x0000;

    let machine = pio.sm(0);
    // SAFETY: values within their fields. The state machine is off until all is in place.
    unsafe {
        for (i, &instruction) in program.program.code.iter().enumerate() {
            pio.instr_mem(i).write(|w| w.bits(instruction.into()));
        }
        for pin in [BCLK_PIN, BCLK_PIN + 1, DATA_PIN] {
            machine.sm_pinctrl().write(|w| w.set_base().bits(pin).set_count().bits(1));
            machine.sm_instr().write(|w| w.bits(SET_PIN_LOW));
            machine.sm_instr().write(|w| w.bits(SET_PIN_OUTPUT));
            gpio::set_function(pin, gpio::Function::Pio0);
        }
        machine.sm_clkdiv().write(|w| w.int().bits((CPU_HZ / PIO_HZ) as u16));
        machine.sm_execctrl().write(|w| {
            w.wrap_top().bits(program.program.wrap.source).wrap_bottom().bits(program.program.wrap.target)
        });
        machine.sm_shiftctrl().write(|w| {
            // Highest bit first, a new word after 32 bits.
            w.out_shiftdir().clear_bit().autopull().set_bit().pull_thresh().bits(0)
        });
        machine.sm_pinctrl().write(|w| {
            w.out_base()
                .bits(DATA_PIN)
                .out_count()
                .bits(1)
                .sideset_base()
                .bits(BCLK_PIN)
                .sideset_count()
                .bits(2)
        });
        pio.ctrl().modify(|_, w| w.sm_restart().bits(1).clkdiv_restart().bits(1));
        machine.sm_instr().write(|w| w.bits(JUMP | program.public_defines.entry as u32));
    }
}
