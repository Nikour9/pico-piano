# Piano target: LCD Soundsystem, "New York, I Love You but You're Bringing Me Down"

What the piano on that recording sounds like in numbers, and how to build a sound with the
same character. The recording was used for measurement only; nothing from it may go into the
instrument or this repo. Nobody has listened to the builds below yet: they were compared by
numbers only.

## Short version

- The exact piano is **not documented** in anything I could find or open.
- The sound: dark, soft attack, long even sustain, tight unisons (no honky-tonk beating),
  strong low notes with stretched overtones, mono, close and dry.
- Best route: **build the notes offline with a small string model set to the measured values,
  plus a little hammer noise from the Kawai samples.** The Kawai alone can be equalised to match
  the tone, but its middle and top notes die too fast.
- Make the processed Kawai version too, and choose by ear.

## What is known about the instrument

| Claim | Status | Source |
|---|---|---|
| Morgan Wiley plays piano on this track | Documented credits, read second-hand | [Wikipedia](https://en.wikipedia.org/wiki/Sound_of_Silver), [blog](https://marchogan.blogspot.com/2011/03/you-were-there-complete-lcd-soundsystem.html) |
| Album recorded in 2006 at Long View Farm (Massachusetts) and DFA Studios (New York) | Documented; which studio for this piano is not stated | [Wikipedia](https://en.wikipedia.org/wiki/Sound_of_Silver) |
| Eric Broucek assisted recording; Murphy and Dave Sardy mixed | Second-hand | same page |
| A "Wurlitzer Acoustic" piano was played at DFA, July-Sept 2006, for "45:33" | Second-hand: seen in search results, the Discogs page refused access. Wikipedia only says "Wurlitzer piano" | [Discogs](https://www.discogs.com/release/1629028-LCD-Soundsystem-4533), [Wikipedia](https://en.wikipedia.org/wiki/45:33) |
| The band has used a Yamaha CP-60 electric piano and a Wurlitzer 200A | Second-hand; no song, date or place given | [Mixdown](https://mixdownmag.com.au/features/rig-rundown-lcd-soundsystem/) |
| In 2007 they toured with "a stringed piano", no samples | Documented interview; model not given | [Drowned in Sound](https://www.drownedinsound.org/archive-dis-meets-james-murphy-asks-about-daft-punk-gets-the-brush-off-2028629/) |
| Long View had a Baldwin baby grand in its barn studio | Documented for 1984, not for 2006 | [Gil Markle](https://www.gilmarkle.com/paradise-found) |
| DFA kept a dbx 162 compressor on the master bus and used an AKG BX-10 spring reverb | Documented, for the studio in general | [Vice](https://www.vice.com/en/article/dfa-records-has-more-gear-than-you/) |

No source was found for the microphones, tape, piano compression or tuning on this track.

**My inference:** a piano with very short bass strings: either a small acoustic (the Wurlitzer fits
the time and place) or an electric grand of the Yamaha CP type. The signal is mono, has faint mains
hum, strong lowest notes and three times the bass overtone stretch of the Kawai. That leans slightly
towards a pickup, but one close microphone could give the same. I cannot separate the two.

## What was measured

Passages without voice, in seconds: 0.70-1.75, 7.78-10.4, 10.6-11.5, 15.6-17.9, 18.2-19.9,
27.2-29.6, 29.8-30.6. The first loud chord, 39.6-40.7, also contains bass and probably drums.
The highest note seen is about F4/A4, so everything above C5 is extrapolated.

| Property | Result | Confidence |
|---|---|---|
| Tuning (fundamentals) | A3 -4, F4 -1, F3 -5, F2 -11, D2 -30, C#2 -32 cents against A440. The low notes are flat only at the fundamental; their 4th overtone is within about 10 cents | High |
| Unison beating | Clean partials (F4 at 349 Hz, its 3rd at 1049 Hz) fall in a straight line within 0.5-0.9 dB over 2 s: no audible beating | High for F4, unknown for others |
| Overtone stretch B | C#2 about 1.2e-3, D2 about 1.0e-3, F2 5.7e-4, C3 3.6e-4, A3 2.6e-4, F4 4.8e-4. Kawai near C2-F#2: 2.0-2.3e-4 | High for F2, medium for the rest |
| Tone | Flat to about 350 Hz, then about -10 dB at 700 Hz, -14 at 1 kHz, -21 at 1.4 kHz, -37 at 2.1 kHz | High to 2 kHz; above 2.5 kHz it nears the noise |
| Attack | 10-90% rise 15-60 ms for whole chords (the notes are not struck exactly together). First 50 ms only about 2 dB brighter than the sustain. No distinct knock | Medium |
| Decay | Chord falls 1.7 dB by 0.3 s, 5.5 by 0.9 s, 9.4 by 1.9 s. Single partials: 70 Hz -1, 220 Hz -7, 350 Hz -7, 700 Hz -11 to -16, 1050 Hz -11, 1400 Hz -14 dB/s | Medium to high |
| Darkening | Highs lose about 2.5 dB against the lows in the first second | Medium |
| Dynamics | Chord crest factor 14-15 dB (Kawai chords 15-18). The even decay could be compression or the piano itself. No clear saturation | Low |
| Room and stereo | Left and right are the same signal, left 1.5 dB louder. No room tail could be isolated, so reverb time is not measured | High for mono, low for room |
| Noise | About -62 dBFS overall, 27 dB below the chords; hum at 60 and 120 Hz near -72 dBFS | High |

## Which route

| | Processed Kawai | Offline string model |
|---|---|---|
| Tone match | Good on average after EQ, but brightens as it rings | Good |
| Sustain | Needs 12-24 dB of boost by 1 s on every note from F#3 up; raises noise and beating. F#5 and A5 recordings end after about 2 s | Matches, no noise |
| Bass overtones | One third of the target stretch | Matches |
| Realism | Real recording | Risk of sounding artificial: check by ear |

Its match is partly by design, because the model was set from the same measurements.

Other real recordings worth a listen:
- [Greg Sullivan E-Pianos](https://github.com/sfzinstruments/GregSullivan.E-Pianos/): Yamaha CP80, 21.5 MB, **CC BY 3.0** (credit required). The best check of the electric-grand idea.
- [VCSL Keys](https://versilian-studios.com/vcsl-keys/): Upright "Knight" and Upright "Y", 680 MB, **CC0**.

## Recipe B: string model (recommended)

Per zone, offline. `m` is the MIDI note, `n` the partial number.

1. Frequencies: `f(n) = n * f0 * sqrt(1 + B n^2)`. B by note, interpolated on a log scale:
   36: 1.3e-3, 38: 1.0e-3, 41: 5.7e-4, 48: 3.6e-4, 53: 2.8e-4, 57: 2.6e-4, 62: 4.0e-4, 65: 4.8e-4,
   72: 9e-4, 84: 2.5e-3 (the last two are guesses).
2. Tuning: put partial 4 (below C3), partial 2 (C3 to B3) or partial 1 (C4 up) 3 cents under equal temperament.
3. Level by frequency, interpolated on a log scale: 60 Hz -9, 130 0, 350 0, 500 -5, 700 -10, 1050 -12.5,
   1400 -17, 1750 -24, 2100 -29, 3000 -38, 4500 -50, 8000 -72 dB.
4. Fixed random offset per partial number, 2.5 dB standard deviation, the same for every note.
   Partials near multiples of 8.2: -14 dB (hammer position).
5. Decay in dB/s: fundamental 65 Hz 1.2, 90 1.8, 130 4.5, 220 6.5, 350 7.2, 700 10, 1100 14; plus 4.5 per kHz
   above the fundamental. Extra 35% level at the start, fading with a 70 ms time constant.
6. Attack: raised cosine of 14 ms at 60 Hz, 9 at 300, 5 at 1000, 3 at 4000.
7. Hammer noise: Kawai soft layer, 250-3500 Hz, first 45 ms, peak 20 dB below the note's peak.
8. One string per note: no detune, saturation, compression or baked room.
9. Level every zone to the same 150-1000 Hz loudness. In the loop, fade at the fundamental's rate.

## Recipe A: processed Kawai (comparison version)

1. Soft layer (`vL`): complete at all roots, and already closer in tone. The hard layer has no A2 or C4.
2. Mix to mono. Tune A3 and up to -3 cents; below that, align partial 2 or 4.
3. EQ (peaks): 110 Hz +2 dB Q 0.8; 700 Hz -4 dB Q 0.8; 1900 Hz -6 dB Q 1.4; 3300 Hz +10 dB Q 1.4;
   then a 12 dB/octave low-pass at 6 kHz.
4. Decay: from 80 ms on, ride the gain so the 100-4000 Hz level (120 ms smoothing) falls at
   `3.5 + 0.16 * (m - 36)` dB/s. Limit the boost to 12 dB, or noise and beating take over.
5. No saturation or added detune.

Result: metrics 1-6 pass. Metrics 7 and 8 fail: the Kawai chord gets about 7 dB brighter in the
first second instead of 2.5 dB darker, because its low partials die first.

## Live settings to start from (not tested on the device)

- Low-pass per voice: open by default. A one-pole filter near 1.5 kHz gives roughly the darker intro tone.
- Damper release: 60 dB in 0.35 s at C2, falling to 0.15 s at C6.
- Reverb: off, or about 0.7 s at -24 dB. Tremolo, chorus and detune: off.
- Do not boost below 100 Hz: the 90 Hz high-pass and the small speaker cannot use it.

## Target metrics

Render three chords at 44.1 kHz, equal strike, all notes together: F = 41 48 53 57 60 65,
C# = 37 49 57 65, D = 38 50 57 62 65. Time 0 is the steepest rise of the 200-2500 Hz level.
Band levels are power sums over 0.05-1.05 s, relative to 150-1000 Hz. Compare the mean of the chords.

| # | Metric | Intro | Aim for | Tolerance | Recipe B | Recipe A |
|---|---|---|---|---|---|---|
| 1 | 500-1000 Hz | -10.1 dB | -9 | 2 | -7.8 | -7.9 |
| 2 | 1000-1600 Hz | -17.4 dB | -15 | 2.5 | -14.4 | -16.5 |
| 3 | 1600-2500 Hz | -33.0 dB | -27 | 4 | -26.3 | -24.2 |
| 4 | 2500-4000 Hz | -41.6 dB | -37 | 5 | -39.0 | -37.7 |
| 5 | Level at 0.9 s against 0.1 s (100-4000 Hz, 0.1 s windows) | -5.5 dB | -5.5 | 1.5 | -4.9 | -5.8 |
| 6 | Same at 1.9 s | -9.4 dB | -9.5 | 2 | -8.8 | -11.3 |
| 7 | High ratio (1-4 kHz over 150-1000 Hz), 0-50 ms minus 200-400 ms | +2.0 dB | +2 | 2 | +3.2 | -1.0 |
| 8 | High ratio, 0.8-1.2 s minus 200-400 ms | -2.3 dB | -2.5 | 1.5 | -2.9 | +7.0 |
| 9 | F4 alone: ripple of partial 1 around a straight line, 0.15-2.2 s | 0.7 dB | under 1 | - | 0.1 | not run |
| 10 | B at F2 (fit over partials 1-12) | 5.7e-4 | 5.7e-4 | 20% | set by design | about 2e-4 |

"Aim for" is a little brighter than the intro on purpose. The louder band entrance measures
-8.4, -12.4, -18.8 and -27.1 dB for metrics 1-4 (with other instruments in it), and a small
speaker needs some upper overtones.

## Still open

- Which piano, which studio, how it was miked, and whether it was compressed.
- Real attack of a single note, and anything above C5.
- Reverb time.
- Whether the string model sounds natural. That needs ears.
