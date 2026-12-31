//! Core 0: keys, button, USB-MIDI, console, watchdog. Core 1 is all audio.
#![no_std]
#![no_main]

mod audio_out;
mod console;
mod hand_sensor;
mod key_scanner;
mod piano;
mod piano_bank;
mod saved_settings;

use core::{pin::pin, sync::atomic::Ordering::Relaxed};

use audio_out::{Audio, STATS};
use chip::{crash::Kind, gpio, time, usb::Usb, watchdog::Watchdog};
use console::Console;
use hand_sensor::I2cBus;
use key_scanner::KeyScanner;
use piano::{Piano, StartReport};
use pico_piano_core::{board::BUTTON_PIN, vl53l0x::Vl53l0x};
use saved_settings::SavedSettings;

const WATCHDOG_MS: u32 = 500;
const AUDIO_STALL_US: u32 = 100_000;
const AUDIO_STALL_MARK: u32 = 0xA0D1_0BAD;

fn reset_reason(watchdog: &mut Watchdog) -> &'static str {
    let reason = match (watchdog.caused_restart(), watchdog.note()) {
        (true, AUDIO_STALL_MARK) => "audio-core-stall",
        (true, _) => match watchdog.crash().map(|crash| crash.kind) {
            Some(Kind::Panic) => "panic",
            Some(Kind::Fault) => "fault",
            _ => "main-loop-stall",
        },
        (false, _) => "power-on",
    };
    watchdog.set_note(0);
    reason
}

/// Sees whether core 1 still makes progress.
struct AudioWatch {
    blocks: u32,
    since_us: u32,
}

impl AudioWatch {
    fn stalled(&mut self, now_us: u32) -> bool {
        let blocks = STATS.blocks.load(Relaxed);
        if blocks != self.blocks {
            *self = Self { blocks, since_us: now_us };
        }
        now_us.wrapping_sub(self.since_us) > AUDIO_STALL_US
    }
}

#[unsafe(no_mangle)]
extern "C" fn main() -> ! {
    let mut chip = chip::start();
    let reset_reason = reset_reason(&mut chip.watchdog);
    gpio::input_pull_up(BUTTON_PIN);
    let keys = KeyScanner::start(chip.pwm);
    let sensor = Vl53l0x::new(I2cBus::new(chip.i2c1));
    let mut sensor_script = pin!(sensor.script());

    let serial_number = chip.flash.unique_id;
    let flash_bytes = chip.flash.size;
    chip.watchdog.feed();
    // The settings first: they may have to clear a part of the flash, which nobody may read meanwhile.
    let bank_area = piano_bank::area(&chip.flash);
    let settings = SavedSettings::open(chip.flash, flash_bytes);
    let (bank, bank_check) = piano_bank::open(bank_area);
    let has_piano = bank.is_some();
    let usb = Usb::start(chip.usb, serial_number);
    let audio = Audio::start(
        audio_out::Parts { dma: chip.dma, pio: chip.pio0, ppb: chip.ppb, psm: chip.psm, sio: chip.sio },
        bank,
    );
    let report = StartReport { reset_reason, flash_bytes, has_piano, bank_check };
    let mut piano = Piano::new(audio, usb, keys, settings, &sensor, chip.watchdog, report);
    let mut console = Console::new();
    piano.watchdog.start(WATCHDOG_MS);

    key_scanner::main_loop_lives();
    let mut last_us = time::now_us();
    let mut audio_watch = AudioWatch { blocks: 0, since_us: last_us };
    loop {
        let now_us = time::now_us();
        piano.now_us = now_us;
        key_scanner::main_loop_lives();
        piano.max_loop_us = piano.max_loop_us.max(now_us.wrapping_sub(last_us));
        last_us = now_us;

        piano.poll_keys();
        sensor.update(sensor_script.as_mut(), now_us);
        piano.poll_hand(sensor.take());
        piano.poll_midi();
        piano.poll_pc_sound();
        console.poll(&mut piano);
        piano.poll_bank_check();
        piano.poll_settings();
        piano.usb.poll();
        // Fed only while both cores make progress, so a stall in either one restarts the board.
        if audio_watch.stalled(now_us) {
            piano.watchdog.set_note(AUDIO_STALL_MARK);
        } else {
            piano.watchdog.set_note(0); // it may have recovered
            piano.watchdog.feed();
        }
    }
}
