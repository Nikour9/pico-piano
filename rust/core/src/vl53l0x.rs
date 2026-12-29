//! VL53L0X distance sensor driver that never waits.
//!
//! The whole conversation with the sensor is one `async` function, so it reads top to bottom, but each
//! step only starts a short bus transfer and returns. A missing, stuck or unplugged sensor therefore
//! costs the caller nothing: the driver resets the bus and tries again. There is no executor:
//! `update()` polls the script when its transfer or pause is over.
//!
//! The start-up sequence and its unexplained register values are ST's, as published in their API and in
//! Pololu's VL53L0X library. Their terms are in THIRD-PARTY-NOTICES.md.

use core::cell::{Cell, RefCell};
use core::future::poll_fn;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BusState {
    Busy,
    Done,
    Failed,
}

/// Transfers are at most `MAX_TRANSFER` bytes in total.
pub trait Bus {
    fn start(&mut self, out: &[u8], in_count: usize);
    /// Fills `input` when it returns `Done`.
    fn poll(&mut self, input: &mut [u8; MAX_TRANSFER]) -> BusState;
    /// Abort, free the wires, be ready for `start()`.
    fn unjam(&mut self);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct DistanceReading {
    pub time_us: u32,
    pub mm: u16,
    /// The sensor trusts this distance.
    pub valid: bool,
    /// Its reason; 11 is good.
    pub status: u8,
    /// Returned light, 1/128 million counts per second.
    pub signal: u16,
}

pub const MAX_TRANSFER: usize = 14;
const BUDGET_US: u32 = 20_000; // time per measurement, the sensor's minimum
const TRANSFER_US: u32 = 10_000; // no transfer may take longer
const SILENCE_US: u32 = 150_000; // longest gap between measurements
const RETRY_US: u32 = 500_000;
const MAX_ERRORS_IN_ROW: u32 = 3;

type Settings = [(u8, u8)];
const OPEN_STOP: &Settings = &[(0x88, 0x00), (0x80, 0x01), (0xFF, 0x01), (0x00, 0x00)];
const CLOSE_STOP: &Settings = &[(0x00, 0x01), (0xFF, 0x00), (0x80, 0x00)];
const OPEN_SPAD: &Settings = &[(0x80, 0x01), (0xFF, 0x01), (0x00, 0x00), (0xFF, 0x06)];
const ASK_SPAD: &Settings = &[(0xFF, 0x07), (0x81, 0x01), (0x80, 0x01), (0x94, 0x6B), (0x83, 0x00)];
const SPAD_SETUP: &Settings = &[(0xFF, 0x01), (0x4F, 0x00), (0x4E, 0x2C), (0xFF, 0x00), (0xB6, 0xB4)];
#[rustfmt::skip]
const TUNING: &Settings = &[
    (0xFF, 0x01), (0x00, 0x00), (0xFF, 0x00), (0x09, 0x00), (0x10, 0x00), (0x11, 0x00), (0x24, 0x01), (0x25, 0xFF),
    (0x75, 0x00), (0xFF, 0x01), (0x4E, 0x2C), (0x48, 0x00), (0x30, 0x20), (0xFF, 0x00), (0x30, 0x09), (0x54, 0x00),
    (0x31, 0x04), (0x32, 0x03), (0x40, 0x83), (0x46, 0x25), (0x60, 0x00), (0x27, 0x00), (0x50, 0x06), (0x51, 0x00),
    (0x52, 0x96), (0x56, 0x08), (0x57, 0x30), (0x61, 0x00), (0x62, 0x00), (0x64, 0x00), (0x65, 0x00), (0x66, 0xA0),
    (0xFF, 0x01), (0x22, 0x32), (0x47, 0x14), (0x49, 0xFF), (0x4A, 0x00), (0xFF, 0x00), (0x7A, 0x0A), (0x7B, 0x00),
    (0x78, 0x21), (0xFF, 0x01), (0x23, 0x34), (0x42, 0x00), (0x44, 0xFF), (0x45, 0x26), (0x46, 0x05), (0x40, 0x40),
    (0x0E, 0x06), (0x20, 0x1A), (0x43, 0x40), (0xFF, 0x00), (0x34, 0x03), (0x35, 0x44), (0xFF, 0x01), (0x31, 0x04),
    (0x4B, 0x09), (0x4C, 0x05), (0x4D, 0x04), (0xFF, 0x00), (0x44, 0x00), (0x45, 0x20), (0x47, 0x08), (0x48, 0x28),
    (0x67, 0x00), (0x70, 0x04), (0x71, 0x01), (0x72, 0xFE), (0x76, 0x00), (0x77, 0x00), (0xFF, 0x01), (0x0D, 0x01),
    (0xFF, 0x00), (0x80, 0x01), (0x01, 0xF8), (0xFF, 0x01), (0x8E, 0x01), (0x00, 0x01), (0xFF, 0x00), (0x80, 0x00)];

// The sensor counts its timeouts in periods of its laser clock.
const fn period_ns(clocks: u32) -> u32 {
    (2304 * clocks * 1655 + 500) / 1000
}
const fn to_us(periods: u32, clocks: u32) -> u32 {
    (periods.wrapping_mul(period_ns(clocks)).wrapping_add(500)) / 1000
}
const fn to_periods(us: u32, clocks: u32) -> u32 {
    (us * 1000 + period_ns(clocks) / 2) / period_ns(clocks)
}
const fn decode_timeout(v: u16) -> u32 {
    // The sensor never sends an exponent above 15; the mask only rules out a senseless shift.
    ((v as u32 & 0xFF) << (v >> 8 & 15)) + 1
}
const fn encode_timeout(periods: u32) -> u16 {
    let mut value = periods.saturating_sub(1);
    let mut shift = 0;
    while value > 0xFF {
        value >>= 1;
        shift += 1;
    }
    shift << 8 | value as u16
}

pub struct Vl53l0x<B> {
    bus: RefCell<B>,
    now: Cell<u32>,
    since: Cell<u32>,
    delay_us: Cell<u32>,
    transferring: Cell<bool>,
    failed: Cell<bool>,
    ready: Cell<bool>,
    errors: Cell<u32>,
    restarts: Cell<u32>,
    input: Cell<[u8; MAX_TRANSFER]>,
    fresh: Cell<Option<DistanceReading>>,
}

impl<B: Bus> Vl53l0x<B> {
    pub const fn new(bus: B) -> Self {
        Self {
            bus: RefCell::new(bus),
            now: Cell::new(0),
            since: Cell::new(0),
            delay_us: Cell::new(0),
            transferring: Cell::new(false),
            failed: Cell::new(false),
            ready: Cell::new(false),
            errors: Cell::new(0),
            restarts: Cell::new(0),
            input: Cell::new([0; MAX_TRANSFER]),
            fresh: Cell::new(None),
        }
    }

    /// Call often, always with the same pinned `script()`. Takes microseconds.
    pub fn update<S: Future<Output = ()> + ?Sized>(&self, script: Pin<&mut S>, now_us: u32) {
        self.now.set(now_us);
        let waited = now_us.wrapping_sub(self.since.get());
        if self.transferring.get() {
            let mut input = self.input.get();
            let mut bus = self.bus.borrow_mut();
            let state = bus.poll(&mut input);
            if state == BusState::Busy {
                if waited < TRANSFER_US {
                    return;
                }
                bus.unjam();
            }
            self.input.set(input);
            self.transferring.set(false);
            if state != BusState::Done {
                self.failed.set(true);
                self.errors.set(self.errors.get().wrapping_add(1));
            }
        } else if waited < self.delay_us.get() {
            return;
        }
        // The script never ends, so the result is always "pending".
        let _ = script.poll(&mut Context::from_waker(Waker::noop()));
    }

    /// The newest measurement, once.
    pub fn take(&self) -> Option<DistanceReading> {
        self.fresh.take()
    }
    pub fn ready(&self) -> bool {
        self.ready.get()
    }
    pub fn errors(&self) -> u32 {
        self.errors.get()
    }
    pub fn restarts(&self) -> u32 {
        self.restarts.get()
    }

    // After a failure every further transfer is skipped, so the script only has to check `failed` at the
    // points where it matters.
    async fn transfer(&self, out: &[u8], in_count: usize) {
        if self.failed.get() {
            return;
        }
        self.transferring.set(true);
        self.since.set(self.now.get());
        self.bus.borrow_mut().start(out, in_count);
        until_resumed().await;
    }
    async fn sleep(&self, us: u32) {
        self.since.set(self.now.get());
        self.delay_us.set(us);
        until_resumed().await;
    }
    async fn write(&self, reg: u8, value: u8) {
        self.transfer(&[reg, value], 0).await;
    }
    async fn write16(&self, reg: u8, value: u16) {
        let [hi, lo] = value.to_be_bytes();
        self.transfer(&[reg, hi, lo], 0).await;
    }
    async fn write_all(&self, settings: &Settings) {
        for &(reg, value) in settings {
            self.write(reg, value).await;
        }
    }
    /// What came back, or what an earlier transfer left if this one failed.
    async fn read(&self, reg: u8, count: usize) -> [u8; MAX_TRANSFER] {
        self.transfer(&[reg], count).await;
        self.input.get()
    }
    async fn read_byte(&self, reg: u8) -> u8 {
        self.read(reg, 1).await[0]
    }
    fn fail_if(&self, wrong: bool) {
        if wrong {
            self.failed.set(true);
        }
    }
    /// Reads `reg` once a millisecond until one of the bits in `mask` is set.
    async fn wait_for(&self, reg: u8, mask: u8) {
        for _ in 0..100 {
            if self.failed.get() {
                return;
            }
            self.sleep(1_000).await;
            if self.read_byte(reg).await & mask != 0 && !self.failed.get() {
                return;
            }
        }
        self.failed.set(true);
        self.sleep(1_000).await;
    }

    /// The conversation. Pin it and hand it to `update()`.
    pub async fn script(&self) {
        loop {
            self.failed.set(false);
            self.set_up().await;
            self.ready.set(!self.failed.get());
            if self.ready.get() {
                self.measure().await;
            }
            self.ready.set(false);
            self.restarts.set(self.restarts.get().wrapping_add(1));
            self.bus.borrow_mut().unjam();
            self.sleep(RETRY_US).await;
        }
    }

    async fn set_up(&self) {
        // Back to the ordinary registers, in case a fault or a restart of this board came while others were
        // switched in. On those, neither the reset nor the ID below would work.
        self.write_all(&[(0xFF, 0x00), (0x80, 0x00)]).await;
        // Reset, in case it was still measuring.
        self.write(0xBF, 0x00).await;
        self.sleep(2_000).await;
        self.write(0xBF, 0x01).await;
        self.sleep(5_000).await;
        let id = self.read_byte(0xC0).await;
        self.fail_if(id != 0xEE); // some other chip

        let v = self.read_byte(0x89).await; // 2.8 V bus levels
        self.write(0x89, v | 0x01).await;
        self.write_all(OPEN_STOP).await;
        let stop_value = self.read_byte(0x91).await;
        self.write_all(CLOSE_STOP).await;
        let v = self.read_byte(0x60).await;
        self.write(0x60, v | 0x12).await;
        self.write16(0x44, 32).await; // least signal accepted: 0.25 million counts per second
        self.write(0x01, 0xFF).await;

        // Which of its detector cells are the good ones.
        self.write_all(OPEN_SPAD).await;
        let v = self.read_byte(0x83).await;
        self.write(0x83, v | 0x04).await;
        self.write_all(ASK_SPAD).await;
        self.wait_for(0x83, 0xFF).await;
        self.write(0x83, 0x01).await;
        let v = self.read_byte(0x92).await;
        let cells_wanted = v & 0x7F;
        let first_cell = if v & 0x80 != 0 { 12 } else { 0 };
        self.write(0x81, 0x00).await;
        self.write(0xFF, 0x06).await;
        let v = self.read_byte(0x83).await;
        self.write(0x83, v & !0x04).await;
        self.write(0xFF, 0x01).await;
        self.write_all(CLOSE_STOP).await;

        let good = self.read(0xB0, 6).await;
        let mut cells = [0xB0, 0, 0, 0, 0, 0, 0];
        let mut enabled = 0;
        for i in first_cell..48 {
            let bit = 1 << (i % 8);
            if enabled < cells_wanted && good[i / 8] & bit != 0 {
                cells[1 + i / 8] |= bit;
                enabled += 1;
            }
        }
        self.write_all(SPAD_SETUP).await;
        self.transfer(&cells, 0).await;

        self.write_all(TUNING).await;
        self.write(0x0A, 0x04).await; // flag every new measurement
        let v = self.read_byte(0x84).await;
        self.write(0x84, v & !0x10).await;
        self.write(0x0B, 0x01).await;
        self.write(0x01, 0xE8).await; // skip the two optional checks

        // Give the main measurement whatever the other steps leave of the time budget.
        let pre_clocks = (u32::from(self.read_byte(0x50).await) + 1) * 2;
        let final_clocks = (u32::from(self.read_byte(0x70).await) + 1) * 2;
        let check_us = to_us(u32::from(self.read_byte(0x46).await) + 1, pre_clocks);
        let v = self.read(0x51, 2).await;
        let pre_periods = decode_timeout(u16::from_be_bytes([v[0], v[1]]));
        let used_us = 1910 + 960 + 2 * (check_us + 690) + to_us(pre_periods, pre_clocks) + 660 + 550;
        self.fail_if(used_us >= BUDGET_US);
        if !self.failed.get() {
            self.write16(0x71, encode_timeout(to_periods(BUDGET_US - used_us, final_clocks) + pre_periods))
                .await;
        }

        // Two self-calibrations.
        for (step, start) in [(0x01, 0x41), (0x02, 0x01)] {
            self.write(0x01, step).await;
            self.write(0x00, start).await;
            self.wait_for(0x13, 7).await;
            self.write(0x0B, 0x01).await;
            self.write(0x00, 0x00).await;
        }
        self.write(0x01, 0xE8).await;

        // Measure continuously.
        self.write_all(&[(0x80, 0x01), (0xFF, 0x01), (0x00, 0x00), (0x91, stop_value)]).await;
        self.write_all(CLOSE_STOP).await;
        self.write(0x00, 0x02).await;
    }

    /// Returns when the sensor has to be set up again.
    async fn measure(&self) {
        let mut last_us = self.now.get();
        let mut errors = 0;
        loop {
            let v = self.read(0x13, 13).await; // "new" flag and the whole result together
            if !self.failed.get() && v[0] & 7 != 0 {
                let mm = u16::from_be_bytes([v[11], v[12]]);
                let status = v[1] >> 3 & 0x0F;
                self.fresh.set(Some(DistanceReading {
                    time_us: self.now.get(),
                    mm,
                    valid: status == 11 && mm < 8000,
                    status,
                    signal: u16::from_be_bytes([v[7], v[8]]),
                }));
                last_us = self.now.get();
                errors = 0;
                self.write(0x0B, 0x01).await;
                self.sleep(BUDGET_US * 3 / 4).await;
            } else {
                self.sleep(1_000).await;
            }
            if self.failed.get() {
                self.failed.set(false);
                self.bus.borrow_mut().unjam();
                errors += 1;
                if errors >= MAX_ERRORS_IN_ROW {
                    return;
                }
            }
            if self.now.get().wrapping_sub(last_us) > SILENCE_US {
                return;
            }
        }
    }
}

/// Gives way once: `update()` decides when to go on.
async fn until_resumed() {
    let mut started = false;
    poll_fn(|_| if core::mem::replace(&mut started, true) { Poll::Ready(()) } else { Poll::Pending }).await;
}
