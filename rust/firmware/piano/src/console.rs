//! Commands over the USB serial port, one per line. The scripts depend on the exact wording.
use core::sync::atomic::Ordering::Relaxed;

use chip::{crash::Crash, time};
use pico_piano_core::{
    synth::{FROM_TEST, Sound, VOICE_COUNT},
    theremin::NoteSet,
};

use crate::{
    audio_out::{CYCLES_PER_BLOCK, STATS},
    piano::Piano,
};

const SECOND_US: u64 = 1_000_000;

fn after(us: u64) -> u64 {
    time::uptime_us() + us
}

fn sound_name(sound: Sound) -> &'static str {
    match sound {
        Sound::Organ => "organ",
        Sound::Piano => "piano",
        Sound::Theremin => "theremin",
        Sound::Prisoner => "prisoner",
        Sound::Pc => "pc",
    }
}

/// The number at the start of the text, after any spaces, and what follows it.
fn parse_number(text: &[u8]) -> Option<(i32, &[u8])> {
    let text = text.trim_ascii_start();
    let (sign, digits) = match text {
        [b'-', rest @ ..] => (-1, rest),
        [b'+', rest @ ..] => (1, rest),
        _ => (1, text),
    };
    let count = digits.iter().take_while(|c| c.is_ascii_digit()).count();
    let (digits, rest) = digits.split_at(count);
    let add = |n: i32, c: &u8| n.saturating_mul(10).saturating_add(i32::from(c - b'0'));
    (count > 0).then(|| (sign * digits.iter().fold(0, add), rest))
}

pub struct Console {
    line: [u8; 31],
    length: usize,
    /// Scripted key presses, and when to let go.
    pressed: Option<(NoteSet, u64)>,
    load_until: Option<u64>,
}

impl Console {
    pub fn new() -> Self {
        Self { line: [0; 31], length: 0, pressed: None, load_until: None }
    }

    pub fn poll(&mut self, piano: &mut Piano) {
        let mut buffer = [0; 64];
        for &byte in piano.usb.read_console(&mut buffer) {
            if byte == b'\n' || byte == b'\r' {
                let line = self.line;
                if let [command, rest @ ..] = &line[..self.length] {
                    self.run(*command, rest, piano);
                }
                self.length = 0;
            } else if self.length < self.line.len() {
                self.line[self.length] = byte;
                self.length += 1;
            }
        }
        if let Some((notes, _)) = self.pressed.take_if(|(_, until)| time::uptime_us() >= *until) {
            for note in notes.iter() {
                piano.play_key(note, false, 0);
            }
        }
        if self.load_until.take_if(|until| time::uptime_us() >= *until).is_some() {
            set_load(piano, false);
        }
    }

    fn run(&mut self, command: u8, rest: &[u8], piano: &mut Piano) {
        // Commands that stop the music must stand alone: other programs try serial ports with "AT" and the like.
        if matches!(command, b'R' | b'W' | b'A' | b'B') && !rest.is_empty() {
            return;
        }
        let value = parse_number(rest).map_or(0, |(value, _)| value);
        match command {
            b'i' => print_status(piano),
            b'r' => {
                STATS.reset_peaks.store(true, Relaxed);
                piano.max_loop_us = 0;
                (piano.answer.last_us, piano.answer.longest_us) = (0, 0);
                piano.missing = 0;
                piano.usb.print(format_args!("peaks reset\n"));
            }
            b'v' => {
                piano.set_volume(value);
                piano.usb.print(format_args!("volume {}\n", piano.volume));
            }
            b'k' => self.press_keys(rest, piano),
            b'l' => {
                set_load(piano, true);
                self.load_until = Some(after(SECOND_US));
                piano.usb.print(format_args!("{VOICE_COUNT} voices for 1 s\n"));
            }
            b's' => {
                piano.next_sound();
                piano.usb.print(format_args!("sound {}\n", sound_name(piano.sound)));
            }
            b'h' => {
                piano.set_usb_pedal(value != 0);
                piano.usb.print(format_args!("pedal {}\n", u8::from(value != 0)));
            }
            b'd' => piano.show_readings = value,
            b'x' => {
                piano.pretend_hand = (value > 0).then(|| (value as u16, after(SECOND_US)));
                piano.usb.print(format_args!("pretend hand at {value} mm for 1 s\n"));
            }
            b'm' => {
                piano.remember_volume();
                piano.remember_sound();
                piano.usb.print(format_args!("will remember {} {}\n", piano.volume, sound_name(piano.sound)));
            }
            b'R' => {
                piano.usb.print(format_args!("restarting\n"));
                piano.watchdog.restart(50);
                loop {
                    piano.usb.poll();
                }
            }
            b'p' => {
                piano.panic();
                piano.usb.print(format_args!("panic\n"));
            }
            b'W' => {
                piano.usb.print(format_args!("hanging core 0\n"));
                let begin = time::now_us();
                while time::now_us().wrapping_sub(begin) < 2_000 {
                    piano.usb.poll(); // lets the text out
                }
                loop {
                    chip::cortex_m::asm::nop();
                }
            }
            b'A' => {
                piano.usb.print(format_args!("hanging the audio core\n"));
                piano.audio.freeze_for_test();
            }
            b'B' => chip::bootloader(),
            _ => {}
        }
    }

    /// One or more notes, going through the same path as real keys.
    fn press_keys(&mut self, mut rest: &[u8], piano: &mut Piano) {
        if self.pressed.is_some() {
            return;
        }
        let mut notes = NoteSet::EMPTY;
        while let Some((number, more)) = parse_number(rest) {
            if let Ok(note @ 0..128) = u8::try_from(number) {
                notes.add(note);
            }
            rest = more;
        }
        if !notes.is_empty() {
            self.pressed = Some((notes, after(SECOND_US / 5)));
        }
        for note in notes.iter() {
            piano.play_key(note, true, time::now_us());
        }
        piano.usb.print(format_args!("keys pressed\n"));
    }
}

fn set_load(piano: &mut Piano, on: bool) {
    for i in 0..VOICE_COUNT as u8 {
        piano.note(36 + i * 2, on, FROM_TEST, 0);
    }
}

fn print_status(piano: &mut Piano) {
    let load = |cycles: u32| {
        let thousandths = cycles * 1000 / CYCLES_PER_BLOCK;
        (thousandths / 10, thousandths % 10)
    };
    let stat = |counter: &core::sync::atomic::AtomicU32| counter.load(Relaxed);
    let (now, now_tenths) = load(stat(&STATS.last_cycles));
    let (top, top_tenths) = load(stat(&STATS.max_cycles));
    let Piano { usb, report, keys, sensor, settings, .. } = piano;

    usb.print(format_args!(
        "PIANO up={}s reset={} sound={} flash={}KB bank={} check={}ms\n",
        time::uptime_us() / SECOND_US,
        report.reset_reason,
        sound_name(piano.sound),
        report.flash_bytes / 1024,
        match report.has_piano {
            _ if report.bank_check.running() => "checking",
            true => "ok",
            false => "missing",
        },
        report.bank_check.took_us / 1000,
    ));
    usb.print(format_args!(
        "audio now={now}.{now_tenths}% max={top}.{top_tenths}% missed={} blocks={} voices={} peak={} vol={} spare={}us\n",
        stat(&STATS.missed),
        stat(&STATS.blocks),
        stat(&STATS.voices),
        stat(&STATS.peak),
        piano.volume,
        stat(&STATS.least_spare) / (chip::CPU_HZ / SECOND_US as u32),
    ));
    let midi = if usb.mounted() { "on" } else { "off" };
    usb.print(format_args!(
        "keys presses={} scans={} lost={} wait_max={}us loop_max={}us midi={midi} sent={}\n",
        piano.key_presses,
        keys.scans(),
        keys.lost(),
        stat(&STATS.max_wait_us),
        piano.max_loop_us,
        usb.midi_sent(),
    ));
    usb.print(format_args!(
        "hand sensor={} errors={} restarts={} at={}mm pedal={}\n",
        if sensor.ready() { "ok" } else { "missing" },
        sensor.errors(),
        sensor.restarts(),
        if piano.hand.present() { piano.hand.mm() as i32 } else { -1 },
        if piano.pedal_down { "down" } else { "up" },
    ));
    let kept = settings.stored();
    usb.print(format_args!(
        "settings state={} kept={}/{} saves={} room={} write_max={}us\n",
        settings.state(),
        kept.volume,
        sound_name(kept.sound),
        settings.saves(),
        settings.room(),
        settings.write_max_us(),
    ));
    let pc = &STATS.pc;
    usb.print(format_args!(
        "pc speaker={} packets={} missing={} delay={}us gaps={} clock={:+}ppm answer={}us answer_max={}us\n",
        match usb.speaker_open() {
            _ if pc.playing.load(Relaxed) => "playing",
            true => "open",
            false => "closed",
        },
        piano.packets,
        piano.missing,
        stat(&pc.delay_us),
        stat(&pc.gaps),
        pc.drift_ppm.load(Relaxed),
        piano.answer.last_us,
        piano.answer.longest_us,
    ));
    if let Some(crash) = piano.watchdog.crash() {
        let Crash { core, exception, pc, lr, sp, place, .. } = crash;
        let usb = &mut piano.usb;
        usb.print(format_args!("crash core={core} exception={exception} pc={pc:#x} lr={lr:#x} sp={sp:#x}"));
        if let Some(place) = place {
            usb.print(format_args!(" {}:{}", place.file(), place.line()));
        }
        usb.print(format_args!("\n"));
    }
}
