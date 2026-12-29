# The Rust version against the C++ one

The firmware exists twice: the original in C++ and a full port in [`rust/`](../rust). This compares them.

**In short:** they sound the same, sample for sample, and behave the same to the player. The Rust version fixes a
few faults and is safer to change. The C++ version uses less of the audio core for three of the four sounds, is a
quarter smaller, and has been played for longer.

## Sound and behaviour

| Compared | Result |
|---|---|
| Synth, 5.9 hours of random music with all sounds, hand and pedal | Every sample identical |
| What each finished firmware sends to the amplifier, from power-on, all four sounds | Every sample identical |
| Hand tracking, keys, button and MIDI, 53 million steps | Identical |
| Saved settings, 160,000 simulated power cuts | Every byte identical |
| Traffic to the distance sensor, faults included | Every byte identical |
| USB description, console commands and replies | Identical |

The comparison of the finished firmwares used a made-up piano bank, because the real one is not in the repository.

## On the real board
The Rust version passes all 15 checks of `midi_check.ps1` and all 10 of `settings_check.ps1`, as the C++ version does.
Played by hand, with 186 key presses, it sounded right and lost nothing. The longest wait from a key to its sound being rendered
was 1.3 ms.

| Busiest block, 16 notes started at once | C++ | Rust |
|---|---|---|
| Prisoner | 75% | 75% |
| Piano | 33% | 42% |
| Theremin | 27% | 34% |
| Organ | 26% | 33% |
| Missed blocks | 0 | 0 |
| Pause for saving settings | 0.2 ms | 0.2 ms |
| Sound back after a hang of either core | 1.3 s | 1.3 s |

## Figures from the emulated board

| | C++ | Rust |
|---|---|---|
| Audio core with 16 notes: Organ | 19.8% | 26.4% |
| Piano | 18.3% | 25.6% |
| Theremin | 20.5% | 27.1% |
| Prisoner, the heaviest | 63.2% | 63.6% |
| Prisoner, block in which all 16 notes start | 72.6% | 72.9% |
| Longest turn of the main loop under load | 25 us | 13-21 us |
| Program in flash | 79 KB | 108 KB |
| RAM for program and data | 176 KB | 177 KB |

The gap on the lighter sounds comes from the compiler: LLVM makes less use of half of this processor's registers than GCC.
It costs nothing audible, as the deadline is 100% and the heaviest case is level.

## What the Rust version does better
- **Settings are saved once, a second after the last change.** The C++ version means to do this, but notes the time of the
  change slightly later than the time it compares with, so the wait ends at once and every step of the volume is
  written to flash.
- **A flood of notes from the PC cannot make the sound late.** It takes in at most 32 events per 1.3 ms block, and
  the PC waits while too many are queued, so none are lost either. The C++ version missed its deadline with 120 events on
  top of 16 Prisoner notes.
- **The console recovers when the PC sets up the USB device again** without resetting it. In the emulator the C++ version lost a
  packet there.
- **The compiler checks what C++ leaves to care:** who may use which peripheral, what the two cores share, and reading outside
  an array. Direct hardware access is confined to small `unsafe` blocks.
- **The audio core's stack has a guard,** so an overflow restarts the board instead of corrupting memory.
- It builds with one tool, without the Pico SDK or an Arm toolchain.

## What the C++ version does better
- It has been played by hand on the real board for longer.
- It needs less of the audio core for Organ, Piano and Theremin, and is smaller.
- It rests on Raspberry Pi's own SDK and on TinyUSB, which far more people use than the Rust equivalents.

## Small differences
- USB appears after the check of the piano samples, about 0.2 s later than in the C++ version. The sound does not wait.
- The key-matrix probe shows the piano's USB name, and a MIDI port that stays silent.
- `render` on a PC now matches the board exactly. The C++ tool was off by one step in three entries of the sine table,
  because PCs round differently.

## A weakness both share
If a data wire to the distance sensor drops out for a moment during its set-up, while the sensor keeps its power, both versions
can fail to find it again until the power is cut. Unplugging the whole sensor is fine. Everything else keeps playing.

## Still to be checked on the real board
Unplugging the sensor while playing, and a run of several hours. To go back to the C++ version, run
`scripts\flash.ps1`.
