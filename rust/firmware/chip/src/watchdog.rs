//! Restarts the board when it hangs, and says afterwards that it did.
use crate::{
    crash::{self, Crash},
    pac,
};

/// Left in a register that survives the restart. The same value the Pico SDK uses.
const HUNG: u32 = 0x6AB7_3121;

pub struct Watchdog {
    registers: pac::WATCHDOG,
    count: u32,
    caused_restart: bool,
    crash: Option<Crash>,
}

impl Watchdog {
    /// Watches from here on, so that a hang while starting ends too. No step may take longer than the
    /// 8 s allowed until the next `feed`.
    pub(crate) fn new(registers: pac::WATCHDOG) -> Self {
        const LONGEST_MS: u32 = 8_000;
        let caused_restart =
            registers.reason().read().bits() != 0 && registers.scratch4().read().bits() == HUNG;
        let crash = crash::take().filter(|_| caused_restart);
        // One tick per microsecond, once the crystal runs. Until then the slower ring oscillator counts.
        // SAFETY: 12 fits the divider's 9 bits.
        registers.tick().write(|w| unsafe { w.cycles().bits(12).enable().set_bit() });
        let mut watchdog = Self { registers, count: 0, caused_restart, crash };
        watchdog.start(LONGEST_MS);
        watchdog
    }

    pub fn crash(&self) -> Option<Crash> {
        self.crash
    }

    /// True if the last restart came from `start` and a hang, not from `restart` or power-on.
    pub fn caused_restart(&self) -> bool {
        self.caused_restart
    }

    /// A number that survives a restart.
    pub fn note(&self) -> u32 {
        self.registers.scratch0().read().bits()
    }
    pub fn set_note(&mut self, note: u32) {
        // SAFETY: a plain storage register.
        self.registers.scratch0().write(|w| unsafe { w.bits(note) });
    }

    /// Restarts the board unless `feed` is called at least this often.
    pub fn start(&mut self, ms: u32) {
        self.arm(ms, HUNG);
    }

    /// Restarts the board on purpose, after this long.
    pub fn restart(&mut self, ms: u32) {
        self.arm(ms, 0);
    }

    pub fn feed(&mut self) {
        // SAFETY: `arm` sets the value.
        self.registers.load().write(|w| unsafe { w.bits(self.count) });
    }

    fn arm(&mut self, ms: u32, reason: u32) {
        self.registers.ctrl().modify(|_, w| w.enable().clear_bit());
        // SAFETY: plain storage; zero in the first makes the boot ROM start normally.
        self.registers.scratch4().write(|w| unsafe { w.bits(reason) });
        self.count = (ms * 2000).min(0x00FF_FFFF); // twice per tick: erratum E1
        // A restart resets everything but the oscillators.
        // SAFETY: only the watchdog uses this register.
        let psm = unsafe { &*pac::PSM::ptr() };
        psm.wdsel().write(|w| unsafe { w.bits(0x0001_FFFF) }.rosc().clear_bit().xosc().clear_bit());
        let pause = reason == HUNG;
        self.registers
            .ctrl()
            .modify(|_, w| w.pause_dbg0().bit(pause).pause_dbg1().bit(pause).pause_jtag().bit(pause));
        self.feed();
        self.registers.ctrl().modify(|_, w| w.enable().set_bit());
    }
}

/// Ends everything at once, after a crash.
pub(crate) fn restart_now() -> ! {
    // SAFETY: nothing else will run any more.
    let (watchdog, psm) = unsafe { (&*pac::WATCHDOG::ptr(), &*pac::PSM::ptr()) };
    // SAFETY: plain storage, and a reset of everything but the oscillators.
    unsafe {
        watchdog.scratch4().write(|w| w.bits(HUNG));
        psm.wdsel().write(|w| w.bits(0x0001_FFFF).rosc().clear_bit().xosc().clear_bit());
    }
    loop {
        watchdog.ctrl().modify(|_, w| w.trigger().set_bit());
    }
}

pub(crate) fn disable() {
    // SAFETY: the caller is about to leave the program.
    let watchdog = unsafe { &*pac::WATCHDOG::ptr() };
    watchdog.ctrl().modify(|_, w| w.enable().clear_bit());
}
