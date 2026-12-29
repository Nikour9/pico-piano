//! Scans the keys from a timer interrupt: all 49 of them, 4000 times a second.
use core::{
    cell::UnsafeCell,
    sync::atomic::{AtomicU32, Ordering::Relaxed, Ordering::SeqCst, compiler_fence},
};

use chip::{CPU_HZ, cortex_m::peripheral::NVIC, gpio, pac, time};
use pico_piano_core::{
    board::{KEY_COUNT, MATRIX_PINS},
    debounce::{Edge, KeyDebouncer},
    keymap::{self, COLUMNS, ROWS},
    spsc_queue::{Consumer, Producer, SpscQueue},
};

const SCAN_HZ: u32 = 4000;
const TIMER: usize = 7; // a PWM slice used only as a timer; its pins stay with other functions
const TICK_CYCLES: u32 = CPU_HZ / (SCAN_HZ * ROWS.len() as u32);
const QUEUE: usize = 128;

#[derive(Clone, Copy)]
pub struct KeyEvent {
    pub time_us: u32,
    pub note: u8,
    pub down: bool,
}

static EVENTS: SpscQueue<KeyEvent, QUEUE> = SpscQueue::new();
static SCANS: AtomicU32 = AtomicU32::new(0);
static LOST: AtomicU32 = AtomicU32::new(0);

struct Scanner {
    keys: [KeyDebouncer; KEY_COUNT],
    row: usize,
    events: Producer<'static, KeyEvent, QUEUE>,
}

/// Belongs to the interrupt from the moment it is enabled.
struct ForInterrupt(UnsafeCell<Option<Scanner>>);
// SAFETY: `KeyScanner::start` fills it before the interrupt is on, and never touches it again.
unsafe impl Sync for ForInterrupt {}
static SCANNER: ForInterrupt = ForInterrupt(UnsafeCell::new(None));

/// The main loop's end.
pub struct KeyScanner {
    events: Consumer<'static, KeyEvent, QUEUE>,
}

impl KeyScanner {
    pub fn start(pwm: pac::PWM) -> Self {
        // Rows only ever pull low or let go, so no two outputs can fight.
        for pin in MATRIX_PINS {
            gpio::input_pull_up(pin);
        }
        gpio::drive(ROWS[0]);

        let (producer, consumer) = EVENTS.split();
        // SAFETY: the interrupt is still off, and `pwm` proves that this runs once.
        unsafe {
            *SCANNER.0.get() =
                Some(Scanner { keys: [KeyDebouncer::new(); KEY_COUNT], row: 0, events: producer })
        };

        let timer = pwm.ch(TIMER);
        timer.csr().reset();
        timer.ctr().reset();
        const { assert!(TICK_CYCLES <= 1 << 16) };
        // SAFETY: within the register's 16 bits, as just checked.
        timer.top().write(|w| unsafe { w.bits(TICK_CYCLES - 1) });
        timer.div().reset(); // undivided
        compiler_fence(SeqCst); // the scanner is in place before its interrupt can come
        // SAFETY: clears and enables this timer's interrupt; the handler is in the table.
        unsafe {
            pwm.intr().write(|w| w.bits(1 << TIMER));
            pwm.inte().write(|w| w.bits(1 << TIMER));
            NVIC::unmask(pac::Interrupt::PWM_IRQ_WRAP);
        }
        timer.csr().write(|w| w.en().set_bit());
        Self { events: consumer }
    }

    pub fn pop(&mut self) -> Option<KeyEvent> {
        self.events.pop()
    }
    pub fn scans(&self) -> u32 {
        SCANS.load(Relaxed)
    }
    pub fn lost(&self) -> u32 {
        LOST.load(Relaxed)
    }
}

core::arch::global_asm!(
    ".section .text.PWM_IRQ_WRAP, \"ax\"",
    ".global PWM_IRQ_WRAP",
    ".thumb_func",
    "PWM_IRQ_WRAP:",
    "mrs r0, msp", // what it interrupted: see `chip::crash`
    "ldr r1, ={}",
    "bx r1",
    ".pool",
    ".text",
    sym tick,
);

/// Ticks since the main loop last came round. Starts past the limit: starting up may take longer.
static QUIET_TICKS: AtomicU32 = AtomicU32::new(u32::MAX / 2);
const HANG_TICKS: u32 = SCAN_HZ * ROWS.len() as u32 * 2 / 5; // 0.4 s: just before the watchdog

/// Call from every turn of the main loop.
pub fn main_loop_lives() {
    QUIET_TICKS.store(0, Relaxed);
}

/// Each call reads the row selected last time, then selects the next one. The lines get a full
/// 27 us to settle and the CPU never waits for them.
extern "C" fn tick(frame: &[u32; 8]) {
    let quiet = QUIET_TICKS.load(Relaxed);
    if quiet == HANG_TICKS {
        chip::crash::note_hang(frame);
    }
    QUIET_TICKS.store(quiet + 1, Relaxed);
    // SAFETY: `intr` is this interrupt's own, and only the bit written is cleared.
    unsafe { (*pac::PWM::ptr()).intr().write(|w| w.bits(1 << TIMER)) };
    // SAFETY: see `ForInterrupt`. An interrupt does not interrupt itself.
    let Some(scanner) = (unsafe { &mut *SCANNER.0.get() }) else { return };
    let pins = gpio::read_all();
    let row = scanner.row;
    gpio::release(ROWS[row]);
    scanner.row = if row + 1 == ROWS.len() { 0 } else { row + 1 };
    gpio::drive(ROWS[scanner.row]);

    for key in row * COLUMNS..((row + 1) * COLUMNS).min(KEY_COUNT) {
        let closed = pins & 1 << keymap::position(key).col == 0;
        let Some(edge) = scanner.keys[key].update(closed) else { continue };
        let event = KeyEvent { time_us: time::now_us(), note: keymap::note(key), down: edge == Edge::Press };
        if !scanner.events.push(event) {
            LOST.store(LOST.load(Relaxed) + 1, Relaxed);
        }
    }
    if row + 1 == ROWS.len() {
        SCANS.store(SCANS.load(Relaxed).wrapping_add(1), Relaxed);
    }
}
