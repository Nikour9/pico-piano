# Board details: YD-RP2040

Reference for the board inside the piano. Written 2026-12-29.

Each fact is marked by where it comes from:

- **[measured]** read from, or tested on, this very board
- **[code]** how this project sets it up
- **[public]** from the sources at the end
- **[old notes]** from the earlier project's report, not checked again

## At a glance

| | |
|---|---|
| Board | YD-RP2040 by VCC-GND Studio, a Raspberry Pi Pico relative with USB-C. Version 1.3, 2022 [old notes] |
| Processor | RP2040, revision B2: two Cortex-M0+ cores, no floating-point unit, 264 KB RAM. The bootloader reports v3.0, which belongs to B2 [measured] |
| **Flash** | **4 MB, not the 16 MB it was bought as** [measured] |
| Clock here | 192 MHz at 1.15 V [code] |
| Crystal | 12 MHz [old notes], and the SDK assumes it |
| SDK board name | `vcc-gnd_yd-rp2040_4m` [code] |
| Logic level | 3.3 V. **The pins do not tolerate 5 V** |

## Flash: 4 MB, not 16 MB

Three independent checks agree [measured]:

1. **The chip's own ID** is `a1 40 16`. `a1` is Fudan Micro, and the last byte is the size as a power of two:
   2^0x16 = 4 MB. A 16 MB chip answers `18`. The firmware asks at every start.
2. **The contents repeat every 4 MB.** The first 64 KB were compared with the 64 KB further along:

   | Compared at | Equal words |
   |---|---|
   | 1 MB | 0 of 16,384 |
   | 2 MB | 0 of 16,384 |
   | 4 MB | 16,384 of 16,384 |
   | 8 MB | 16,384 of 16,384 |

3. **An 11.2 MB file wrapped around** and overwrote its own beginning and the firmware.

The old notes say the chip is marked "Winbond 25Q128JVSGQ" (16 MB). That does not fit these tests. Either the note came from
a listing or another board, or the chip is relabelled. To settle it, read the 8-pin chip next to the processor:
`25Q32` is 4 MB, `25Q128` is 16 MB. If it does say `25Q128`, believe the tests.

The board is sold with 4, 8 or 16 MB [public], so it may simply be the wrong variant.

**Never select a 16 MB board** in the SDK or the Arduino IDE for this one. That setting is not checked against the chip:
small programs run fine, and anything stored past 4 MB silently overwrites what is at the start.

To check again, run `scripts\serial.ps1 -Send i` and look for `flash=4096KB`.

### What is stored where [code]

| Offset | Size | Contents |
|---|---|---|
| `0x000000` | 256 KB reserved, about 79 KB used | Firmware |
| `0x040000` | 3,776 KB reserved, 3,237 KB used | Piano sample bank, checked by CRC at every start |
| `0x3F0000` | 64 KB | Saved settings |

About 539 KB of the sample area is free. Flashing the firmware leaves the samples and settings alone.

### Rules for using it
- **The flash cannot be read while it is written or erased.** Everything runs from RAM, so only the piano samples are
  affected. A save waits until no sample is playing.
- **Writing clears bits only.** Setting them again means erasing a whole 4 KB sector, so that is done only at start-up.
- **Wear:** about 100,000 erases per sector is typical for this kind of chip. No data sheet for this exact part was found.
- **Speed:** the bus runs at half the processor clock, 96 MHz, and has been reliable here.

## Pins

### Used by the piano [code]

| Pins | Use |
|---|---|
| GP21, 20, 1, 2, 0, 4, 3, 5, 6 | Keybed rows 1 to 9, driven low one at a time |
| GP22, 16, 17, 15, 14, 12 | Keybed columns for rows 1 to 3 |
| GP7, 8, 9, 10, 11, 12 | Keybed columns for rows 4 to 9 |
| GP13 | Button to ground, internal pull-up |
| GP18, GP19 | Distance sensor SDA and SCL, I2C1 at 100 kHz, address `0x29` |
| GP26, GP27, GP28 | Amplifier BCLK, LRC and DIN |

GP12 really is a column in both groups. That was measured by pressing every key ([capture](../data/matrix-capture.txt)).
Row 9 has a single key, the top C. The diodes conduct from column to row, so rows must be driven and columns read.

### Free

| Pin | Notes |
|---|---|
| GP23 | RGB LED (WS2812), usable only after bridging a small pad marked "RGB", "R58" or similar [public] |
| GP24 | USR button on the board [public] |
| GP25 | Blue LED on the board. The piano does not use it |
| GP29 | On the header, unlike on a Pico [public, forum]. The only analogue input left, as GP26 to 28 carry audio |

A volume knob would have to go on GP29. Check that pin with a meter first.

There is no spare serial port for debugging, because GP0 and GP1 are keybed rows. Use the USB console, or the SWD pads
(3V3, SWDIO, SWCLK, GND) [old notes].

### Not a drop-in Pico
The board is slightly larger than a Pico, and some header pins differ [public, forum]: there is no 3V3_EN pin, and GP23 and GP29 are
brought out. **Follow the labels printed on this board, not a Pico diagram.**

## Power

- USB-C supplies 5 V, and a linear regulator makes 3.3 V. One forum post rates it at 350 mA; treat that as a hint.
- The amplifier belongs on 5 V, not on the 3.3 V regulator, because its peaks could disturb the processor.
- **Not recorded:** which pins feed the amplifier and the sensor in this build. Add it here next time the case is open.
- Unplug USB before touching any wiring. See also [fixing a speaker buzz](speaker-buzz.md).

## How the firmware sets the chip up [code]

| Setting | Value | Why |
|---|---|---|
| Clock | 192 MHz | Exactly 4,000 cycles per sample at 48 kHz, so the audio clock has no jitter |
| Core voltage | 1.15 V | Required above 133 MHz. Raspberry Pi certifies the RP2040 to 200 MHz at this voltage [public] |
| Program | Copied to RAM at start | Reading flash can never delay audio or keys |
| Crystal start-up time | 64 times the SDK's basic delay | A safe margin for a slow-starting crystal |
| Core 0 | Keys, button, sensor, USB, settings, watchdog | |
| Core 1 | Audio only | |
| Watchdog | 0.5 s | Restarts the board if either core hangs |

In use: PIO0 (one state machine), two DMA channels, I2C1, and PWM slice 7 as the key-scan timer. The firmware reserves
about 172 KB of the 264 KB RAM.

## Measured on this board

| | |
|---|---|
| Start-up check of the piano samples | 224 ms |
| Audio core with 16 piano notes / 16 Prisoner notes | 32% / 72% |
| Longest wait from a key event to its audio being rendered | about 1.3 ms |
| Pause of the main loop to save settings | 0.2 ms |
| Distance readings | 59 per second |
| Sound back after a hang of either core | about 1.3 s |

Not tested yet: unplugging the sensor while playing, and a run of several hours.

## Flashing and recovery

| Situation | What to do |
|---|---|
| Normal update | `scripts\build.ps1 firmware`, then `scripts\flash.ps1`. No button needed |
| Board does not respond | Hold BOOT while plugging in USB. A drive called `RPI-RP2` appears. Run `scripts\flash.ps1` again |
| Piano sound missing (`bank=missing`) | `scripts\flash.ps1 build\piano\rich.uf2` |
| Wiping everything with `flash_nuke.uf2` | Works, but also erases the samples and settings. Flash the firmware **and** `rich.uf2` afterwards |

The bootloader is in the processor's permanent memory, so bad firmware cannot destroy it.

Over USB the piano is device `1209:0001`, with a MIDI port and a serial console. In the bootloader it is a Raspberry Pi
device, `2E8A:0003`.

## If you replace the board
- **Same board with 4 MB:** nothing to change. Flash the firmware and `rich.uf2`.
- **Same board with 8 or 16 MB:** works as it is. To use the extra space, change `PICO_BOARD` in `CMakePresets.json` to
  `vcc-gnd_yd-rp2040_8m` or `_16m`, then move the limits in `tools/piano/bank.py`, `piano_bank.cpp` and
  `saved_settings.cpp` together. Confirm the size first with `flash=` in the status.
- **Raspberry Pi Pico:** the pins used here have the same numbers, but its flash is only 2 MB. The piano samples do not fit.
- **RP2350 boards (Pico 2):** not tested. They need a different SDK platform and a new check of the audio timing.

## Corrections to the old notes

The earlier project's `board_details.md` should not be relied on for these points:

| It says | In fact |
|---|---|
| 16 MB Winbond flash | 4 MB, and the chip identifies itself as Fudan Micro |
| Always select "Waveshare RP2040-Plus (16MB)" | That setting is wrong for this chip. This project uses the 4 MB YD-RP2040 definition |
| Potentiometers can go on GP26 to 28 | Those pins carry the audio |
| Up to 133 MHz | Certified to 200 MHz at 1.15 V since SDK 2.1.1 |

## Sources
- Pico SDK 2.3.1, `boards/vcc-gnd_yd-rp2040_4m.h`: pins, RGB pad and the 4, 8 and 16 MB variants
- [CircuitPython: YD-RP2040](https://circuitpython.org/board/vcc_gnd_yd_rp2040) and
  [notes by probonopd](https://gist.github.com/probonopd/2a1e8ce64142fdefe20a89d0d540ab0d): differences from the Pico, RGB pad
- [The Back Shed forum](https://www.thebackshed.com/forum/ViewTopic.php?TID=14823): header pins and regulator (users' reports)
- [CNX Software](https://www.cnx-software.com/2025/02/20/raspberry-pi-pico-sdk-2-1-1-release-adds-200mhz-clock-option-for-rp2040/):
  200 MHz certification
