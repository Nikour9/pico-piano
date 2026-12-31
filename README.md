# pico-piano

New firmware that turns the keyboard of a 1980s Casio MT-68 into a standalone instrument and USB-MIDI
controller, using a Raspberry Pi RP2040 board. Written in Rust, directly on the hardware, with two goals: it must
never crackle, hang or leave a note stuck, and it must respond at once.

- **49 keys, 32 notes at once**, with keys scanned 4,000 times a second
- **Four sounds:** Piano (samples built from a string model and real hammer noise), Theremin, Prisoner (after the
  Prisoner's instrument in *Outer Wilds: Echoes of the Eye*) and Organ
- **A speaker and keyboard for the PC:** in the PC mode the keys play a program on the PC, and its sound comes out of the
  instrument's own speaker, about 10 ms after the key
- **A hand in the air as a controller:** a distance sensor is the Piano's sustain pedal and slides the
  Theremin's and Prisoner's notes and chords by up to an octave
- **USB-MIDI both ways**, including sustain pedal, pitch bend and, for piano notes from the PC, how hard they are played
- **Remembers its volume and sound** without power, and a power cut while saving cannot lose them
- **Recovers by itself:** a watchdog covers both cores, a crash restarts the board at once and leaves a record, and a missing
  or faulty sensor never stops the music

| Measured on the board | |
|---|---|
| 32 piano notes started at once | 40% of the audio core |
| 32 Prisoner notes started at once, with reverb | 61% of the audio core |
| Missed audio blocks under that load | 0 |
| Longest wait from a key event to its audio being rendered | about 1.3 ms |
| [PC mode](#playing-the-pc), from key to sound through the PC, with a buffer of 5 ms | 10 ms on average, 12.5 ms at most |
| Distance readings | 59 per second |
| Pause of the main loop for saving settings | 0.2 ms |
| Sound back after a hang of either core, forced on purpose | about 0.8 s, with volume and sound restored |

On the emulated board, a key was heard 1.7 ms after it closed on average, and 2.6 ms at most.

**Status:** all four sounds, the PC mode, hand control and saved settings work. Still to be tested on the board: unplugging
the sensor while playing, a run of several hours, and MIDI notes played right after plugging in, before a program on the PC
listens.

The firmware began in C++ and was then rewritten in Rust. The [original](#the-original-c-version) has its own branch.

## Playing it

**GP13 button**

| Action | Result |
|---|---|
| Tap | Next sound: Piano, Theremin, Prisoner, PC, Organ. Each has its own chime |
| Hold, and press the top key | Volume up |
| Hold, and press the key just below it | Volume down |
| Hold for 1 s | Panic: silence everything |

All other keys keep playing while the button is held.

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

**PC.** The keys play a program on the PC, and the instrument is its speaker. See below.

## Playing the PC
In the PC mode the instrument makes no sound of its own, apart from its chimes. The keys go to the PC over USB-MIDI, along with
the hand as a sustain pedal. Whatever the PC plays to **MT-68 Speaker** comes out of the instrument. The button and the top two
keys still set the volume. In the other modes the PC's sound is ignored. No driver is needed.

How soon you hear a key depends on the way the sound takes through Windows:

| Way | From key to sound, on one PC |
|---|---|
| The usual one, which browsers take too | 80 ms or more |
| ASIO or "WASAPI exclusive", buffer of 5 ms | 10 ms, of which the board needs about 3 |

**With ASIO,** for programs on the PC such as Surge XT:
1. Install [ASIO4ALL](https://asio4all.org/). Close browsers and whatever else plays sound, as it needs the speaker to itself.
2. In the program's audio settings choose *ASIO4ALL v2*, and open its control panel from there.
3. In the panel switch on *MT-68 Speaker* and nothing else, select it, and set the buffer to 256 samples.
4. Back in the program, choose 48000 Hz, tick the speaker as output, and tick *MT-68 Piano* as MIDI input. Some programs call
   that input *MT-68 Speaker* too.
5. If it crackles, take a larger buffer. If not, try a smaller one.

**In a browser,** such as BandLab: make *MT-68 Speaker* the output of Windows, and allow the page to use MIDI. ASIO does not work
there.

**If something is wrong**
- *No sound from the keys:* no program is answering. Check its MIDI input and its output.
- *The PC has fallen silent:* Windows may make a newly found speaker its default. Choose your usual one again in the sound
  settings. Windows remembers that.
- *It crackles, or feels slow:* send `i` to the [console](#console) and look at its last line. `answer` is the time from key to
  sound in microseconds, for keys pressed after a moment of silence. `missing` counts the milliseconds in which the PC sent
  nothing, and `gaps` the holes this left. Holes of up to 5 ms are filled, so most go by unnoticed. If neither grows, the sound
  was already broken when it left the PC. `r` starts these figures afresh.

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

The scripts are for Windows PowerShell. You need Git and [rustup](https://rustup.rs), which fetches the right Rust compiler by
itself. [More on this](rust/README.md#building), also for other systems.

| Command | What it does |
|---|---|
| `scripts\build.ps1 rust` | Run the PC tests and build the firmware |
| `scripts\flash.ps1 rust\target\piano.uf2` | Flash it over USB, no BOOT button needed |
| `scripts\midi_check.ps1` | Test keys, pedal, theremin and USB-MIDI on the connected board |
| `scripts\speaker_check.ps1` | Play a tone from the PC through the instrument and check that nothing breaks off |
| `scripts\settings_check.ps1` | Test on the board that volume and sound survive restarts and hangs of either core |
| `scripts\buzz_test.ps1` | Play test chords from the PC to locate a buzz |
| `scripts\serial.ps1 -Send i` | Send a console command and print the reply |

The first time, or if the board stops responding, hold BOOT while plugging it in, then run the flash script. Name the file
when flashing: without one, `flash.ps1` looks for the C++ version.

The firmware can also be tested [without a board](rust/README.md#checking), on an emulated one.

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
a bank with the [target sound](docs/piano-target.md), and `rust/tools/render` plays a score through the real synth engine
into a WAV, so a sound can be judged on the PC:

```powershell
python tools/piano/demo_score.py build/piano/demo.txt
cd rust
cargo run --release -p render -- ../build/piano/rich.bin ../build/piano/demo.txt ../build/piano/demo.wav 55
```

## How it works

- **Core 1 only renders audio**, at 48 kHz in blocks of 64 samples. Two DMA channels feed the I2S output without interrupts.
  It starts each block as late as its load allows, so it hears the newest keys. The innermost loops are in assembly.
- **Core 0 does everything else:** keys, button, sensor, USB, console and watchdog. The cores talk through a lock-free queue.
- **Everything runs from RAM**, without a heap. Only the piano samples are read from flash.
- **The sensor driver never waits.** It is one `async` function that starts each transfer and returns, and it resets the bus
  and retries after a fault.
- **Saving never disturbs the sound.** The flash cannot be read while it is written, so a save waits until the audio core
  confirms that it is playing no recording. It takes about 0.2 ms. The slow erasing happens only at power-on.
- **The PC's sound cannot drift away.** The clocks of PC and board never agree exactly, so the board reads the sound a few
  millionths faster or slower than it comes, and calculates the samples in between. That holds the delay from the USB port to the
  amplifier at about 2 ms for as long as it plays. The sound is made in pieces of 16 samples, each 0.2 ms before its turn.
- **A PC that skips a few milliseconds is covered for.** The board fills the hole with the sound just before it. If that happens
  often, the queue grows by a millisecond at a time until it no longer matters, and shrinks again after two quiet minutes.
- **MIDI out sends the difference** between what should sound and what the PC was told, so a stalled PC cannot leave a note stuck.

| Folder | Contents |
|---|---|
| `rust/` | [The firmware](rust/README.md), its tests and tools, and the emulated board |
| `scripts/` | Building, flashing and testing on Windows |
| `tools/piano/` | The tools that make the piano samples, in Python |
| `data/` | Key presses recorded from the real keybed; a test checks the key map against them |
| `docs/` | [Rust against C++](docs/rust-comparison.md), [target piano sound](docs/piano-target.md), [fixing a speaker buzz](docs/speaker-buzz.md) |
| `core/`, `firmware/`, `tests/`, `tools/render/` | The original C++ version |

| Flash offset | Contents |
|---|---|
| 0 | Firmware |
| 256 KB | Piano sample bank, up to 3.7 MB, checked by CRC at every start while everything else already runs |
| 4032 KB | Settings: a log of 16-byte records with checksums (64 KB) |

### Console
The board also shows up as a serial port. Send these with `scripts\serial.ps1 -Send <command>`.

| Command | What it does | Command | What it does |
|---|---|---|---|
| `i` | Status, and where the last crash was | `l` | Load test: 32 notes for 1 s |
| `r` | Reset peak figures | `d100` | Print 100 sensor readings |
| `v0` to `v100` | Volume | `x210` | Pretend a hand is at 210 mm for 1 s |
| `k60 64 67` | Press those keys briefly | `p` | Panic |
| `s` | Next sound | `W` | Hang the main loop on purpose, to test the watchdog |
| `h1`, `h0` | Sustain pedal down, up | `B` | Bootloader |
| `m` | Remember this volume and sound | `R` | Restart |
| `A` | Hang the audio core on purpose, likewise | | |

Changes made from the console last until the next start, unless you send `m`. `W`, `A`, `B` and `R` must stand alone on their line.

The key-matrix probe (`scripts\flash.ps1 rust\target\probe.uf2`) has its own: `i` status, `d` dump presses, `c` clear, `z` ignore contacts
closed right now, `B` bootloader.

## The original C++ version
The branch [`cpp-original`](https://github.com/Nikour9/pico-piano/tree/cpp-original) holds the firmware as it was before Rust, with
instructions for building it. It works and is no longer developed. [What is different](docs/rust-comparison.md).

Its sources are also kept here, because one test plays the same music to both versions and compares every sample.
`scripts\build.ps1 firmware` builds it and `scripts\flash.ps1` flashes it. Neither version touches the piano samples or the
settings of the other.

## Licence
[MIT](LICENSE). The distance sensor's start-up sequence keeps its original terms, in
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).

## Credits
- Hammer noise in the piano samples: [FreePats](https://freepats.zenvoid.org/) Upright Piano KW, CC0.
- VL53L0X start-up sequence: STMicroelectronics' API, as published in
  [Pololu's VL53L0X library](https://github.com/pololu/vl53l0x-arduino).
- [rp-hal](https://github.com/rp-rs/rp-hal) and [usb-device](https://github.com/rust-embedded-community/usb-device) for the RP2040 in
  Rust, and [rp2040js](https://github.com/wokwi/rp2040js) for the emulated board.
- For the C++ version, the [Raspberry Pi Pico SDK](https://github.com/raspberrypi/pico-sdk) and
  [TinyUSB](https://github.com/hathach/tinyusb).

The USB ID 1209:0001 is a [pid.codes](https://pid.codes/) test ID. It is fine for a one-off, but a product needs its own.
