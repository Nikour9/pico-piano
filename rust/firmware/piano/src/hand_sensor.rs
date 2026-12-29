//! The wire to the distance sensor. The sensor's own language is in the core.
use chip::{CPU_HZ, gpio, pac, time};
use pico_piano_core::{
    board::{SCL_PIN, SDA_PIN},
    vl53l0x::{Bus, BusState, MAX_TRANSFER},
};

const ADDRESS: u16 = 0x29;
const BUS_HZ: u32 = 100_000;

/// Whole transfers fit the controller's 16-entry queues, so one call hands over all the work and
/// no interrupt or DMA is needed.
pub struct I2cBus {
    i2c: pac::I2C1,
    in_count: usize,
}

impl I2cBus {
    pub fn new(i2c: pac::I2C1) -> Self {
        let mut bus = Self { i2c, in_count: 0 };
        bus.begin();
        bus
    }

    fn begin(&mut self) {
        const PERIOD: u32 = CPU_HZ / BUS_HZ;
        const LOW: u32 = PERIOD * 3 / 5;
        const HOLD: u32 = CPU_HZ / 10_000_000 * 3 + 1; // 300 ns
        // SAFETY: only this controller's bit. Interrupts and the other core leave resets alone.
        let resets = unsafe { &*pac::RESETS::ptr() };
        resets.reset().modify(|_, w| w.i2c1().set_bit());
        resets.reset().modify(|_, w| w.i2c1().clear_bit());
        while resets.reset_done().read().i2c1().bit_is_clear() {}

        let i2c = &self.i2c;
        i2c.ic_enable().write(|w| w.enable().clear_bit());
        i2c.ic_con().write(|w| {
            w.speed().fast().master_mode().enabled().ic_slave_disable().slave_disabled();
            w.ic_restart_en().enabled().tx_empty_ctrl().enabled()
        });
        // SAFETY: timing values within their registers' ranges, worked out as in the Pico SDK.
        unsafe {
            i2c.ic_fs_scl_hcnt().write(|w| w.bits(PERIOD - LOW));
            i2c.ic_fs_scl_lcnt().write(|w| w.bits(LOW));
            i2c.ic_fs_spklen().write(|w| w.bits(LOW / 16));
            i2c.ic_sda_hold().modify(|_, w| w.ic_sda_tx_hold().bits(HOLD as u16));
            i2c.ic_tar().write(|w| w.ic_tar().bits(ADDRESS));
        }
        i2c.ic_enable().write(|w| w.enable().set_bit());
        for pin in [SDA_PIN, SCL_PIN] {
            gpio::set_function(pin, gpio::Function::I2c);
            gpio::pull_up(pin);
        }
    }
}

impl Bus for I2cBus {
    fn start(&mut self, out: &[u8], in_count: usize) {
        let i2c = &self.i2c;
        let _ = i2c.ic_clr_intr().read();
        while i2c.ic_rxflr().read().bits() != 0 {
            let _ = i2c.ic_data_cmd().read();
        }
        self.in_count = in_count;
        for (i, &byte) in out.iter().enumerate() {
            let last = in_count == 0 && i + 1 == out.len();
            // SAFETY: any byte may be sent.
            i2c.ic_data_cmd().write(|w| unsafe { w.dat().bits(byte) }.stop().bit(last));
        }
        for i in 0..in_count {
            i2c.ic_data_cmd().write(|w| w.cmd().read().restart().bit(i == 0).stop().bit(i + 1 == in_count));
        }
    }

    fn poll(&mut self, input: &mut [u8; MAX_TRANSFER]) -> BusState {
        let flags = self.i2c.ic_raw_intr_stat().read();
        if flags.tx_abrt().bit() {
            let _ = self.i2c.ic_clr_tx_abrt().read();
            return BusState::Failed;
        }
        if !flags.stop_det().bit() {
            return BusState::Busy;
        }
        if self.i2c.ic_rxflr().read().bits() as usize != self.in_count {
            return BusState::Failed;
        }
        for byte in &mut input[..self.in_count] {
            *byte = self.i2c.ic_data_cmd().read().dat().bits();
        }
        BusState::Done
    }

    /// A sensor cut off in the middle of a byte can hold the data wire low. Clocking it nine
    /// times lets it finish. Takes about 0.1 ms and only happens after an error.
    fn unjam(&mut self) {
        let pull_low_briefly = |pin| {
            gpio::drive(pin);
            time::wait_us(5);
            gpio::release(pin);
        };
        gpio::input_pull_up(SDA_PIN);
        gpio::input_pull_up(SCL_PIN);
        for _ in 0..9 {
            pull_low_briefly(SCL_PIN);
            time::wait_us(5);
        }
        pull_low_briefly(SDA_PIN); // and a stop condition
        self.begin();
    }
}
