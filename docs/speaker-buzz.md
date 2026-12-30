# Slight buzz on loud chords

**Status:** open, not urgent. Noted 2026-12-28.

Loud chords buzz slightly; quiet ones do not. The cause is after the Pico: the speaker,
the case or the amplifier's power. A rattle or a tired speaker is the most likely.

## Why it is not the code
- The loudest peak while playing was 9,718. The limiter starts at 23,000, so nothing clipped.
- No audio blocks were missed.
- A chord equals the sum of its single notes, apart from rounding noise near -85 dBFS.
- In `scripts\buzz_test.ps1`, which plays chords with no keys pressed, only the louder sounds buzzed.

Chords send the speaker roughly 0.15 W at their peaks (an estimate from typical amplifier
figures, not a measurement). Its rating is about 1-2 W, so a healthy one should cope easily.

## Fixes, in order
**Unplug USB before opening the case or touching any wiring.**
After each step, run `scripts\buzz_test.ps1` again and compare sounds 2 to 5.

- [ ] **1. Find a rattle (free).** While a loud chord plays, press on the case, the speaker
      grille and any loose panels. If the buzz changes, tighten the screws there and put foam
      or felt tape between the touching parts. Check that no wire rests against the cone.
- [ ] **2. Check the speaker mounting (free).** It should sit tight and flat, with no gap
      around the rim. A thin foam ring helps seal it.
- [ ] **3. Check the cone (free).** Look for tears, a crumbling edge or a loose dust cap. With
      the power off, press the cone in gently and evenly. Scraping means the voice coil is
      rubbing and the speaker needs replacing.
- [ ] **4. Try another speaker (best single test).** Connect any 4-8 ohm speaker temporarily.
      If the buzz disappears, the original is at fault. Connect it only to the amplifier's two
      speaker outputs, and never connect either one to ground.
- [ ] **5. Improve the amplifier's power (cheap).** Put a 470 uF capacitor, 10 V or higher,
      across its VIN and GND, close to the board, stripe to GND. Keep those wires short, and
      try a different USB cable or port.

## Fallback in code
Raise the high-pass filter (`filter` in `rust/core/src/loops/`, both `plain.rs` and `thumb.rs`, about 90 Hz now) so the
speaker gets less bass. This hides the problem rather than fixing it, and the lowest octave
will sound thinner.
