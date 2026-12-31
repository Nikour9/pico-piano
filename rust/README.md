# pico-piano in Rust

The firmware of [pico-piano](../README.md). It was ported from the original C++ and has since moved ahead: it is quicker, plays
twice as many notes at once and has fewer faults. Ordinary playing still sounds the same, sample for sample. It reads the
same saved settings and piano samples and shows up as the same USB device, plus a speaker. [What is different](../docs/rust-comparison.md).

It runs directly on the hardware, without an operating system or async framework, as the C++ does.

Only this version has the [PC mode](../README.md#playing-the-pc), and with it a USB speaker.

## Building
Install [rustup](https://rustup.rs). It fetches the right compiler by itself, and the firmware needs nothing else: no Pico
SDK, no Arm toolchain. The PC tools and tests also need a linker. On Windows, rustup's installer offers Microsoft's; to
use the MinGW-w64 that the C++ version needs anyway, choose the `x86_64-pc-windows-gnu` host there.

| Windows | Elsewhere, in this folder | What it does |
|---|---|---|
| `scripts\build.ps1 rust` | `cargo test`, `cargo firmware`, then the `uf2` tool below | Test and build |
| `scripts\flash.ps1 rust\target\piano.uf2` | copy it to the board's `RPI-RP2` drive | Flash it |

```sh
cargo run --release -p uf2 -- target/thumbv6m-none-eabi/release/piano target/piano.uf2
```

Going back is the same step with the [C++ firmware](../README.md#the-original-c-version), once built: `scripts\flash.ps1`. Neither touches the piano samples or the settings.

## Checking
The scripts that test the connected board (`midi_check.ps1`, `settings_check.ps1`) work with either version. Without a
board:

| Command | What it does |
|---|---|
| `cargo test` | The PC tests, stopping on any arithmetic overflow |
| `cargo run --release -p parity 60` | Plays random but ordinary music to the C++ and the Rust core and compares every sample. Needs a C++ compiler |
| `node emulator/check.mjs b2.bin target/piano.uf2` | Runs the finished firmware on an emulated board: keys, sensor, USB, faults, restarts |
| `node emulator/compare.mjs b2.bin a.uf2 b.uf2` | Compares what two firmwares send to the amplifier, for changes that should not be heard |
| `node emulator/loops.mjs b2.bin target/loops.uf2` | Runs the synth's assembly loops against the plain Rust ones on random and extreme numbers. Takes a minute |
| `node emulator/cpu.mjs` | Tests the emulated processor's fast path. Run it after changing `cpu.mjs` |

The emulator needs Node 22, `npm ci` in `emulator/`, and `b2.bin`, the
[RP2040's boot ROM](https://github.com/raspberrypi/pico-bootrom-rp2040/releases). `check.mjs` takes about two minutes on four
processor cores. Name parts after the firmware to run only those, such as `keys usb`.

It also reports what the real chip would not forgive, such as reading the flash while it is written, a misaligned access or a
stack overflow. It cannot judge what depends on real electronics: the wiring, Windows' own USB driver, or exact timing. For
one thing, it reads the piano samples without delay, so its busiest block with 16 piano notes is 35%, against 42% on the board.

`loops.uf2` is built like the piano:

```sh
cargo build --release --target thumbv6m-none-eabi -p loops
cargo run --release -p uf2 -- target/thumbv6m-none-eabi/release/loops target/loops.uf2
```

| Folder | Contents |
|---|---|
| `core/` | Portable code: synth, sound from the PC, key map, hand tracking, sensor driver, MIDI, saved settings |
| `firmware/chip/` | Start-up, clocks, flash, watchdog and USB of the RP2040 |
| `firmware/piano/`, `firmware/probe/` | The instrument, and the key-matrix tool |
| `firmware/loops/` | The test of the assembly loops. It also runs on the board: `i` on the console prints the result |
| `tools/` | `parity`, `render` (plays a score into a WAV) and `uf2` |
| `emulator/` | The emulated board, based on [rp2040js](https://github.com/wokwi/rp2040js) |

The tools that make the piano samples stay in Python, in [`tools/piano`](../tools/piano).
