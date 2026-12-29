//! What both firmwares need from the RP2040. Drivers own the peripherals they use, so no two
//! parts of a program can touch the same one by accident.
#![no_std]

pub mod crash;
pub mod flash;
pub mod gpio;
mod once;
mod start;
pub mod time;
pub mod usb;
pub mod watchdog;

pub use cortex_m;
pub use once::TakeOnce;
pub use rp2040_hal as hal;
pub use rp2040_hal::pac;

use hal::{
    clocks::{ClocksManager, UsbClock},
    fugit::{HertzU32, RateExtU32},
    pll::{PLLConfig, common_configs::PLL_USB_48MHZ, setup_pll_blocking},
    xosc::setup_xosc_blocking,
};

/// Exactly 4000 cycles per 48 kHz sample. The chip is certified to 200 MHz at 1.15 V.
pub const CPU_HZ: u32 = 192_000_000;
const CRYSTAL_HZ: u32 = 12_000_000;
const PLL_CPU: PLLConfig = PLLConfig { vco_freq: HertzU32::MHz(1536), refdiv: 1, post_div1: 4, post_div2: 2 };

/// Everything on the chip that a program may use, once.
pub struct Chip {
    pub flash: flash::Flash,
    pub usb: usb::UsbParts,
    pub watchdog: watchdog::Watchdog,
    pub dma: pac::DMA,
    pub i2c1: pac::I2C1,
    pub pio0: pac::PIO0,
    pub ppb: pac::PPB,
    pub psm: pac::PSM,
    pub pwm: pac::PWM,
    pub sio: hal::Sio,
}

/// Brings the chip up: peripherals reset, clocks running. Call first.
pub fn start() -> Chip {
    // A debugger's reset can leave the locks between the cores taken.
    // SAFETY: nothing runs yet that could hold one.
    unsafe { hal::sio::spinlock_reset() };
    let mut p = pac::Peripherals::take().expect("started twice");
    let watchdog = watchdog::Watchdog::new(p.WATCHDOG);
    // A known state, except for what the running clocks and the flash still need.
    p.RESETS.reset().modify(|_, w| {
        w.adc().set_bit().busctrl().set_bit().dma().set_bit().i2c0().set_bit().i2c1().set_bit();
        w.io_bank0().set_bit().jtag().set_bit().pads_bank0().set_bit().pio0().set_bit().pio1().set_bit();
        w.pwm().set_bit().rtc().set_bit().spi0().set_bit().spi1().set_bit().sysinfo().set_bit();
        w.tbman().set_bit().timer().set_bit().uart0().set_bit().uart1().set_bit()
    });
    let usb_clock =
        start_clocks(p.XOSC, p.CLOCKS, p.PLL_SYS, p.PLL_USB, &p.VREG_AND_CHIP_RESET, &mut p.RESETS);
    const ALL: u32 = 0x01FF_FFFF;
    // SAFETY: zero is a valid value: nothing is held in reset.
    p.RESETS.reset().write(|w| unsafe { w.bits(0) });
    while p.RESETS.reset_done().read().bits() & ALL != ALL {}
    // Where both cores want the same memory in the same cycle, core 0 waits: core 1 has a deadline.
    p.BUSCTRL.bus_priority().write(|w| w.proc1().set_bit().dma_r().set_bit().dma_w().set_bit());

    Chip {
        flash: flash::Flash::new(),
        usb: usb::UsbParts {
            registers: p.USBCTRL_REGS,
            memory: p.USBCTRL_DPRAM,
            clock: usb_clock,
            resets: p.RESETS,
        },
        watchdog,
        dma: p.DMA,
        i2c1: p.I2C1,
        pio0: p.PIO0,
        ppb: p.PPB,
        psm: p.PSM,
        pwm: p.PWM,
        sio: hal::Sio::new(p.SIO),
    }
}

fn start_clocks(
    xosc: pac::XOSC,
    clocks: pac::CLOCKS,
    pll_sys: pac::PLL_SYS,
    pll_usb: pac::PLL_USB,
    vreg: &pac::VREG_AND_CHIP_RESET,
    resets: &mut pac::RESETS,
) -> UsbClock {
    // Allows 64 ms for the crystal: on clone boards it is often slow to start.
    let crystal = setup_xosc_blocking(xosc, CRYSTAL_HZ.Hz()).expect("crystal");
    let mut clocks = ClocksManager::new(clocks);
    let pll_sys = setup_pll_blocking(pll_sys, CRYSTAL_HZ.Hz(), PLL_CPU, &mut clocks, resets).expect("PLL");
    let pll_usb =
        setup_pll_blocking(pll_usb, CRYSTAL_HZ.Hz(), PLL_USB_48MHZ, &mut clocks, resets).expect("PLL");
    // More voltage before more speed. The CPU still runs at 12 MHz or less.
    const VOLTS_1_15: u8 = 0b1100;
    if vreg.vreg().read().vsel().bits() < VOLTS_1_15 {
        // SAFETY: 1.15 V is within the chip's operating range.
        vreg.vreg().modify(|_, w| unsafe { w.vsel().bits(VOLTS_1_15) });
        cortex_m::asm::delay(CRYSTAL_HZ / 1000); // at least 1 ms
    }
    clocks.init_default(&crystal, &pll_sys, &pll_usb).expect("clocks");
    // Nothing runs from the ring oscillator now. A restart does not reset it, so put its divider back.
    // SAFETY: nobody else uses it.
    unsafe { (*pac::ROSC::ptr()).div().write(|w| w.bits(0xAA0 + 16)) };
    clocks.usb_clock
}

/// Restarts into the boot ROM's USB drive, ready for a new program.
pub fn bootloader() -> ! {
    watchdog::disable();
    hal::rom_data::reset_to_usb_boot(0, 0)
}
