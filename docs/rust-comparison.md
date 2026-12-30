# The Rust version against the C++ one

The firmware exists twice: the original in C++, in the branch
[`cpp-original`](https://github.com/Nikour9/pico-piano/tree/cpp-original), and the current one in [`rust/`](../rust), which began as an
exact port and has since moved on. This says what is different, and why.

**In short:** a key is heard sooner, twice as many notes can sound at once for about the same work, and the faults found
in a thorough review are fixed in the Rust version only. Ordinary playing still sounds the same, sample for sample. The
C++ version is smaller and has been played for longer.

## Figures

| | C++ | Rust |
|---|---|---|
| Key to sound, average (emulated) | 2.9 ms | 1.7 ms |
| Key to sound, worst of 100 (emulated) | 3.7 ms | 2.6 ms, with 25 other notes held |
| Keys scanned per second | 2,000 | 4,000 |
| Notes at once | 16 | 32 |
| Audio core, 16 Organ, Piano, Theremin, Prisoner notes (emulated) | 20, 18, 21, 63% | 16, 17, 18, 35% |
| Audio core, 32 notes | - | 31, 32, 34, 65% |
| Program in flash | 75 KB | 150 KB |
| Sound back after a hang of either core (real board) | 1.3 s | 0.8 s |

Busiest block on the real board, with all notes started at once:

| | C++, 16 notes | Rust, 32 notes |
|---|---|---|
| Prisoner | 75% | 61% |
| Piano | 33% | 40% |
| Theremin | 27% | 28% |
| Organ | 26% | 27% |
| Missed blocks | 0 | 0 |

"Emulated" means the finished firmware on the emulated RP2040 in [`rust/emulator`](../rust/emulator). It reads the piano
samples without delay, so the piano takes a little more on the real board.

## What the player notices
- **A key is heard sooner.** The audio core starts on each block as late as its load allows, so it hears newer keys, and the
  keys are scanned twice as often.
- **Bass notes keep ringing under the pedal.** When all voices are in use, the one that is missed least ends early: the
  quietest, with the lowest ringing note counted double. The C++ version ends the oldest, which is often the bass.
- **Loud held chords no longer growl.** The limiter used to come up and drop again several times a second between the beats of
  a chord. Below about volume 75 nothing changes.
- **Piano notes from the PC are as loud as they are played.** Velocity 100 sounds as before.
- **Keys keep playing while the button is held,** apart from the two that set the volume.
- **It can be the PC's speaker.** In the PC mode the keys play a program on the PC, and its sound comes out of the instrument.
- **It is ready almost at once.** The piano samples are checked while everything else already runs.

## What it does right
- **The PC and the player no longer disturb each other.** All notes off, or a PC that sleeps or leaves, ends only the PC's own
  notes. A PC that is connected again is told what sounds, and gets no backlog of old notes. A program that sends the player's notes
  straight back does not strike the string twice.
- **Pitch bend from the PC works** for Theremin and Prisoner.
- **A note never starts with an old bend of the hand,** and a chord lifted unevenly under a hand no longer stops and starts.
- **The sensor recovers from a fault at any moment of its set-up.** The C++ version can fail to find it again until the power
  is cut.
- **Settings are saved once, a second after the last change.** The C++ version means to do this, but writes every step of the
  volume to flash.
- **A flood of notes from the PC cannot make the sound late,** and none are lost: the PC waits while too many are queued. The C++
  version missed its deadline with 120 events on top of 16 Prisoner notes.
- **A crash restarts the board at once,** and `i` on the console shows where it was. The audio core's stack has a guard, so an
  overflow does this too instead of corrupting memory. The watchdog covers the start as well.
- **The console recovers when the PC sets up the USB device again** without resetting it.
- **The compiler checks what C++ leaves to care:** who may use which peripheral, what the two cores share, and reading outside
  an array. Direct hardware access is confined to small `unsafe` blocks.
- It builds with one tool, without the Pico SDK or an Arm toolchain.

## What the C++ version does better
- It has been played by hand on the real board for longer, and is half the size.
- It rests on Raspberry Pi's own SDK and on TinyUSB, which far more people use than the Rust equivalents.
- Its synth is all plain C++. The Rust version's inner loops are hand-written assembly, which is why it is so much faster. The
  same loops in plain Rust stay next to them, run on a PC, and are the reference in the tests.

## How it was checked

| Checked | Result |
|---|---|
| Synth against the C++ one, 3.7 hours of random ordinary playing in all sounds | Every sample identical |
| Hand tracking, button and MIDI against C++, 33 million steps | Identical |
| Saved settings against C++, 100,000 simulated power cuts | Every byte identical |
| Each assembly loop against plain Rust, on the emulated chip, over 10,000 blocks | Identical |
| The finished firmware on the emulated board | All 134 checks |
| Six kinds of crash, forced on the real board | It restarted each time and named the place |

"Ordinary" is what the changes above leave alone: at most 16 notes at once, not too loud, and played on the keys.
