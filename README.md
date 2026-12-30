# pico-piano, the original C++ version

> [!NOTE]
> This branch keeps the firmware as it was before it was rewritten in Rust. It works, but is no longer developed.
> The current version is on [`main`](https://github.com/Nikour9/pico-piano), which also says
> [what is different](https://github.com/Nikour9/pico-piano/blob/main/docs/rust-comparison.md).

New firmware that turns the keyboard of a 1980s Casio MT-68 into a standalone instrument and USB-MIDI
controller, using a Raspberry Pi RP2040 board. Written in C++20 on the Pico SDK, with two goals: it must
never crackle, hang or leave a note stuck, and it must respond at once.

- **49 keys, 16 notes at once**, with keys scanned 2,000 times a second
- **Four sounds:** Piano (samples built from a string model and real hammer noise), Theremin, Prisoner (after the
  Prisoner's instrument in *Outer Wilds: Echoes of the Eye*) and Organ
- **A hand in the air as a controller:** a distance sensor is the Piano's sustain pedal and slides the
  Theremin's and Prisoner's notes and chords by up to an octave
- **USB-MIDI both ways**, including sustain pedal and pitch bend
- **Remembers its volume and sound** without power, and a power cut while saving cannot lose them
- **Recovers by itself:** a watchdog covers both cores, and a missing or faulty sensor never stops the music

| Measured on the board | |
|---|---|
| 16 piano notes at once | 32% of the audio core |
| 16 Prisoner notes at once, with reverb | 72% of the audio core |
| Missed audio blocks under that load | 0 |
| Longest wait from a key event to its audio being rendered | about 1.3 ms |
| Distance readings | 59 per second |
| Pause of the main loop for saving settings | 0.2 ms |
| Sound back after a hang of either core, forced on purpose | about 1.3 s, with volume and sound restored |

**Status:** all four sounds, hand control and saved settings work. Still to be tested on the board: unplugging the sensor
while playing, and a run of several hours.

## Playing it

**GP13 button**

| Action | Result |
|---|---|
| Tap | Next sound: Piano, Theremin, Prisoner, Organ. Each has its own chime |
| Hold, and press the top key | Volume up |
| Hold, and press the key just below it | Volume down |
| Hold for 1 s | Panic: silence everything |

Volume and sound are saved one second after you last change them, once no piano note is sounding. After a volume of
less than 10, the next start is at 10, so the instrument never seems dead.

**Piano.** A hand closer than 25 cm holds the sustain pedal down. It comes up beyond 30 cm, or when the hand leaves.

**Theremin**
- Every held key sounds, with or without a hand. A hand slides them all up together, by an octave at 6 cm.
- From 36 cm out to the edge at 42-44 cm they play exactly as they are, without vibrato.
- A hand without keys plays the last note or chord again. Before any key, that is middle C.
- Holding the hand still brings in a gentle vibrato. Taking it away fades out whatever no key is holding.
- Over USB it is the held notes plus pitch bend, with the bend range set to 12 semitones.

**Prisoner**
- The hand works as in Theremin.
- Each new note slides from the one still held. Let go before pressing the next for a separate note.
- The vibrato is on all the time, except with a hand in the far zone, from 36 cm outwards. Notes fade into a large room.
- It is synthesised in code from measurements of the game's music. No audio from the game is used or included.

## Hardware

| Part | Connection |
|---|---|
| YD-RP2040 board | 4 MB flash. Check yours: this one was described as 16 MB, but its chip (Fudan Micro, ID `a1 40 16`) is 4 MB |
| MT-68 keybed, 9 x 12 matrix with diodes | Rows GP21, 20, 1, 2, 0, 4, 3, 5, 6. Columns GP22, 16, 17, 15, 14, 12 for the first three rows, GP7-12 for the rest |
| MAX98357A I2S amplifier and the original speaker | BCLK GP26, LRC GP27, DIN GP28 |
| VL53L0X distance sensor | SDA GP18, SCL GP19 |
| Button to ground | GP13 |

The keys have one contact each, so they cannot sense how hard they are pressed.

## Building

The scripts are for Windows PowerShell. You need Git, CMake, Ninja, Python 3 and a recent MinGW-w64 `g++` on the PATH.
The RP2040 tools go into `.tools/`, which is not tracked:

1. Get the Pico SDK with TinyUSB:
   ```powershell
   git clone --branch 2.3.1 --depth 1 https://github.com/raspberrypi/pico-sdk .tools/pico-sdk
   git -C .tools/pico-sdk submodule update --init --depth 1 lib/tinyusb
   ```
2. Unpack the [Arm GNU Toolchain](https://developer.arm.com/downloads/-/arm-gnu-toolchain-downloads) 14.2.rel1
   (`arm-none-eabi`) into `.tools/arm`, so that `.tools/arm/bin/arm-none-eabi-gcc.exe` exists.

| Command | What it does |
|---|---|
| `scripts\build.ps1 host` | Build and run the PC tests |
| `scripts\build.ps1 firmware` | Build the firmware |
| `scripts\flash.ps1` | Flash it over USB, no BOOT button needed |
| `scripts\midi_check.ps1` | Test keys, pedal, theremin and USB-MIDI on the connected board |
| `scripts\settings_check.ps1` | Test on the board that volume and sound survive restarts and hangs of either core |
| `scripts\buzz_test.ps1` | Play test chords from the PC to locate a buzz |
| `scripts\serial.ps1 -Send i` | Send a console command and print the reply |

The first time, or if the board stops responding, hold BOOT while plugging it in, then run the flash script.

### The piano samples
The piano needs its own sample bank, flashed once. Without it the instrument still works, with the other three sounds.
Building it also needs numpy and ffmpeg. Unpack the
[FreePats Upright Piano KW](https://freepats.zenvoid.org/Piano/acoustic-grand-piano.html) (SFZ+FLAC, CC0) into
`.tools/samples/kw/`, then:

```powershell
python tools/piano/bank.py rich build/piano/rich.bin
scripts\flash.ps1 build\piano\rich.uf2
```

`tools/piano/recipes/` holds the variants that were compared; `rich` was picked by ear. `tools/piano/measure.py` compares
a bank with the [target sound](docs/piano-target.md), and `tools/render` plays a score through the real synth engine into
a WAV, so a sound can be judged on the PC:

```powershell
python tools/piano/demo_score.py build/piano/demo.txt
build\host\tools\render\render.exe build/piano/rich.bin build/piano/demo.txt build/piano/demo.wav 55
```

## How it works

- **Core 1 only renders audio**, at 48 kHz in blocks of 64 samples. Two DMA channels feed the I2S output without interrupts.
- **Core 0 does everything else:** keys, button, sensor, USB, console and watchdog. The cores talk through a lock-free queue.
- **Everything runs from RAM**, with no heap use after start-up. Only the piano samples are read from flash.
- **The sensor driver never waits.** It is one coroutine that starts each transfer and returns, and it resets the bus and
  retries after a fault.
- **Saving never disturbs the sound.** The flash cannot be read while it is written, so a save waits until the audio core
  confirms that it is playing no recording. It takes about 0.2 ms. The slow erasing happens only at power-on.
- **MIDI out sends the difference** between what should sound and what the PC was told, so a stalled PC cannot leave a note stuck.

| Folder | Contents |
|---|---|
| `core/` | Portable code: synth, key map, hand tracking, sensor driver, MIDI, saved settings. Tested on the PC |
| `firmware/piano/` | The instrument |
| `firmware/probe/` | A tool that records key contacts, used to work out the key matrix |
| `tests/` | PC tests, built to stop on any arithmetic overflow |
| `tools/` | Piano sample tools and the offline renderer |
| `data/` | Key presses recorded from the real keybed; a test checks the key map against them |
| `docs/` | [Target piano sound](docs/piano-target.md), [fixing a speaker buzz](docs/speaker-buzz.md) |

| Flash offset | Contents |
|---|---|
| 0 | Firmware |
| 256 KB | Piano sample bank, up to 3.7 MB, checked by CRC at every start |
| 4032 KB | Settings: a log of 16-byte records with checksums (64 KB) |

### Console
The board also shows up as a serial port. Send these with `scripts\serial.ps1 -Send <command>`.

| Command | What it does | Command | What it does |
|---|---|---|---|
| `i` | Status | `l` | Load test: 16 notes for 1 s |
| `r` | Reset peak figures | `d100` | Print 100 sensor readings |
| `v0` to `v100` | Volume | `x210` | Pretend a hand is at 210 mm for 1 s |
| `k60 64 67` | Press those keys briefly | `p` | Panic |
| `s` | Next sound | `W` | Hang the main loop on purpose, to test the watchdog |
| `h1`, `h0` | Sustain pedal down, up | `B` | Bootloader |
| `m` | Remember this volume and sound | `R` | Restart |
| `A` | Hang the audio core on purpose, likewise | | |

Changes made from the console last until the next start, unless you send `m`.

The key-matrix probe (`scripts\flash.ps1 probe`) has its own: `i` status, `d` dump presses, `c` clear, `z` ignore contacts
closed right now, `B` bootloader.

## Licence
[MIT](LICENSE). The distance sensor's start-up sequence keeps its original terms, in
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

## Credits
- Hammer noise in the piano samples: [FreePats](https://freepats.zenvoid.org/) Upright Piano KW, CC0.
- VL53L0X start-up sequence: STMicroelectronics' API, as published in
  [Pololu's VL53L0X library](https://github.com/pololu/vl53l0x-arduino).
- [Raspberry Pi Pico SDK](https://github.com/raspberrypi/pico-sdk) and [TinyUSB](https://github.com/hathach/tinyusb).

The USB ID 1209:0001 is a [pid.codes](https://pid.codes/) test ID. It is fine for a one-off, but a product needs its own.
