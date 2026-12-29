//! Key-matrix probe. Finds out how the keybed is really wired.
//!
//! Each matrix pin in turn is pulled low while the other 19 are read. Pins are only ever driven
//! low, or driven high while nothing else is driven, so no key combination can short two outputs
//! together.
//!
//! Episodes are kept in RAM, so keys can be pressed with no serial monitor open.
#![no_std]
#![no_main]

use core::fmt;

use chip::{TakeOnce, gpio, time, usb::Usb};
use pico_piano_core::{
    board::{BUTTON_PIN, LED_PIN, MATRIX_MASK, MATRIX_PINS},
    contact_probe::{ContactFrame, ContactProbe, Episode},
};

const SETTLE_US: u32 = 15;
const LOG_SIZE: usize = 256;

fn scan() -> ContactFrame {
    MATRIX_PINS.map(|pin| {
        gpio::set(pin, false);
        gpio::drive(pin);
        time::wait_us(SETTLE_US);
        let low = !gpio::read_all() & MATRIX_MASK & !(1 << pin);
        gpio::set(pin, true); // recharge the line quickly, then let go
        time::wait_us(1);
        gpio::release(pin);
        time::wait_us(SETTLE_US);
        low
    })
}

/// Prints without losing anything, as long as somebody reads.
struct Printer {
    usb: Usb,
}

impl Printer {
    /// `line` must be shorter than the console's queue of 1024 bytes.
    fn print(&mut self, line: fmt::Arguments) {
        const ENOUGH: usize = 512;
        const PATIENCE_US: u32 = 500_000;
        let start = time::now_us();
        while self.usb.console_room() < ENOUGH
            && self.usb.console_open()
            && time::now_us().wrapping_sub(start) < PATIENCE_US
        {
            self.usb.poll();
        }
        self.usb.print(line);
    }

    fn frame(&mut self, label: &str, frame: &ContactFrame) {
        self.print(format_args!("{label}"));
        for (driven, sensed) in MATRIX_PINS.iter().zip(frame) {
            for pin in MATRIX_PINS.iter().filter(|&&pin| sensed >> pin & 1 != 0) {
                self.print(format_args!(" {driven}>{pin}"));
            }
        }
        let any = frame.iter().any(|sensed| *sensed != 0);
        self.print(format_args!("{}\r\n", if any { "" } else { " none" }));
    }

    /// `EP <n> t=<ms> dur=<ms> : driven>sensed@delay_us ...`
    fn episode(&mut self, number: usize, episode: &Episode) {
        let Episode { start_us, duration_us, overflow, .. } = episode;
        self.print(format_args!("EP {number} t={} dur={} :", start_us / 1000, duration_us / 1000));
        for contact in episode.contacts() {
            self.print(format_args!(" {}>{}@{}", contact.driven, contact.sensed, contact.delay_us));
        }
        self.print(format_args!("{}\r\n", if *overflow { " OVERFLOW" } else { "" }));
    }
}

struct Log {
    episodes: &'static mut [Option<Episode>; LOG_SIZE],
    count: usize,
    dropped: u32,
}

#[unsafe(no_mangle)]
extern "C" fn main() -> ! {
    static EPISODES: TakeOnce<[Option<Episode>; LOG_SIZE]> = TakeOnce::new([None; LOG_SIZE]);

    let mut chip = chip::start();
    for pin in MATRIX_PINS {
        gpio::input_pull_up(pin);
    }
    gpio::input_pull_up(BUTTON_PIN);
    gpio::set_function(LED_PIN, gpio::Function::Sio);
    gpio::set(LED_PIN, false);
    gpio::drive(LED_PIN);

    let serial_number = chip.flash.unique_id();
    let mut out = Printer { usb: Usb::start(chip.usb, serial_number) };
    let mut log = Log { episodes: EPISODES.take(), count: 0, dropped: 0 };
    let mut probe = ContactProbe::new();
    let start = time::now_us();
    while time::now_us().wrapping_sub(start) < 50_000 {
        out.usb.poll();
    }
    probe.set_baseline(scan());

    loop {
        let start = time::now_us();
        let frame = scan();
        let scan_us = time::now_us().wrapping_sub(start);

        if let Some(episode) = probe.update(&frame, start) {
            if let Some(entry) = log.episodes.get_mut(log.count) {
                *entry = Some(episode);
                log.count += 1;
                out.episode(log.count, &episode);
            } else {
                log.dropped += 1;
            }
        }
        gpio::set(LED_PIN, probe.active());
        out.usb.poll();
        let mut commands = [0; 64];
        for &command in out.usb.read_console(&mut commands) {
            run_command(command, &mut out, &mut log, &mut probe, scan_us);
        }
    }
}

fn run_command(command: u8, out: &mut Printer, log: &mut Log, probe: &mut ContactProbe, scan_us: u32) {
    match command {
        b'i' => {
            let button = if gpio::is_low(BUTTON_PIN) { "down" } else { "up" };
            let Log { count, dropped, .. } = log;
            out.print(format_args!(
                "PROBE v1 episodes={count} dropped={dropped} scan_us={scan_us} button={button}\r\n"
            ));
            out.frame("BASELINE", probe.baseline());
            out.frame("NOW", &scan());
        }
        b'd' => {
            for (i, episode) in log.episodes[..log.count].iter().flatten().enumerate() {
                out.episode(i + 1, episode);
            }
            out.print(format_args!("END {}\r\n", log.count));
        }
        b'c' => {
            log.count = 0;
            log.dropped = 0;
            out.print(format_args!("CLEARED\r\n"));
        }
        b'z' => {
            probe.set_baseline(scan());
            out.frame("BASELINE", probe.baseline());
        }
        b'B' => chip::bootloader(),
        _ => {}
    }
}

/// The interrupt table wants a handler for the piano's key scanner. Never enabled here.
#[unsafe(no_mangle)]
extern "C" fn PWM_IRQ_WRAP() {}
