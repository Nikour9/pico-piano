"""Writes the listening-test score: an original phrase that exposes a piano's character."""
import sys

lines, t = [], 0.3


def play(start, notes, length, roll=0.0):
    for i, n in enumerate(notes):
        lines.append((start + i * roll, "on", n))
        lines.append((start + length, "off", n))


# 1. Slow ballad in three: bass note, then two soft-landing chords, pedalled per bar.
beat = 0.62
bars = [(41, (57, 60, 65)), (38, (57, 62, 65)), (46, (58, 62, 65)), (36, (55, 58, 64)),
        (41, (60, 65, 69)), (45, (60, 64, 69)), (46, (58, 62, 70)), (36, (60, 64, 67))]
melody = [(72, 77), (74,), (70, 74), (72,), (77, 81), (76,), (74, 70), (72,)]
for (bass, chord), top in zip(bars, melody):
    lines.append((t, "pedal", 0))
    play(t, [bass], beat * 2.8)
    lines.append((t + 0.08, "pedal", 1))
    play(t + beat, chord, beat * 0.8, 0.012)
    play(t + 2 * beat, chord, beat * 0.8, 0.012)
    for i, n in enumerate(top):
        play(t + i * beat * 1.5, [n], beat * 1.4)
    t += 3 * beat
# 2. One big low chord left to ring.
lines.append((t, "pedal", 0))
play(t, (41, 48, 53, 57, 60, 65), 1.0, 0.02)
lines.append((t + 0.1, "pedal", 1))
t += 6
lines.append((t, "pedal", 0))
t += 1
# 3. Bare single notes, low to high, without pedal.
for n in (36, 43, 48, 53, 60, 65, 72, 77, 84):
    play(t, [n], 0.9)
    t += 1.05
# 4. A quick run and repeated notes.
for i, n in enumerate((60, 62, 64, 65, 67, 69, 71, 72, 71, 69, 67, 65, 64, 62, 60, 60, 60, 60, 60)):
    play(t + i * 0.13, [n], 0.11)
t += 19 * 0.13 + 1
lines.append((t, "end", 0))
with open(sys.argv[1], "w") as f:
    f.writelines(f"{time:.3f} {what} {value}\n" for time, what, value in sorted(lines))
