"""Measures rendered banks against the targets in docs/piano-target.md.

Usage: python tools/piano/measure.py <bank.bin>...   (needs the host build of tools/render)
"""
import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np

from audio import RATE, db, load
from shaping import band_pass

RENDER = Path(__file__).resolve().parents[2] / "build/host/tools/render/render.exe"
CHORDS = [(41, 48, 53, 57, 60, 65), (37, 49, 57, 65), (38, 50, 57, 62, 65)]
TARGETS = [("500-1000 Hz", -9, 2), ("1000-1600 Hz", -15, 2.5), ("1600-2500 Hz", -27, 4), ("2500-4000 Hz", -37, 5),
           ("fall by 0.9 s", -5.5, 1.5), ("fall by 1.9 s", -9.5, 2), ("attack brightness", 2, 2),
           ("darkening", -2.5, 1.5)]


def power(x, low, high):
    freq = np.fft.rfftfreq(len(x), 1 / RATE)
    spectrum = np.abs(np.fft.rfft(x * np.hanning(len(x)))) ** 2
    return 10 * np.log10(spectrum[(freq >= low) & (freq < high)].sum() + 1e-12)


def metrics(x):
    middle = band_pass(x, 200, 2500)
    window = np.hanning(int(0.006 * RATE))
    level = db(np.sqrt(np.maximum(np.convolve(middle ** 2, window / window.sum(), "same"), 1e-14)) + 1e-5)
    step = RATE // 100
    start = int(np.argmax(level[step: RATE // 2] - level[: RATE // 2 - step]))
    cut = lambda a, b: x[start + int(a * RATE): start + int(b * RATE)]
    body = cut(0.05, 1.05)
    bands = [power(body, a, b) - power(body, 150, 1000) for a, b in ((500, 1000), (1000, 1600), (1600, 2500), (2500, 4000))]
    wide = band_pass(x, 100, 4000)[start:]
    at = lambda t: db(np.sqrt(np.mean(wide[int(t * RATE): int((t + 0.1) * RATE)] ** 2)))
    high = lambda y: power(y, 1000, 4000) - power(y, 150, 1000)
    return bands + [at(0.9) - at(0.1), at(1.9) - at(0.1), high(cut(0, 0.05)) - high(cut(0.2, 0.4)),
                    high(cut(0.8, 1.2)) - high(cut(0.2, 0.4))]


def measure(bank):
    results = []
    with tempfile.TemporaryDirectory() as folder:
        for chord in CHORDS:
            score, wav = Path(folder) / "chord.txt", Path(folder) / "chord.wav"
            score.write_text("".join(f"0.2 on {n}\n" for n in chord) + "3 end\n")
            subprocess.run([RENDER, bank, score, wav, "35"], check=True, capture_output=True)
            results.append(metrics(load(wav)[:, 0].astype(np.float64)))
    return np.mean(results, axis=0)


if __name__ == "__main__":
    names = [Path(b).stem for b in sys.argv[1:]]
    values = [measure(b) for b in sys.argv[1:]]
    print(f"{'':18} {'target':>12}" + "".join(f"{n:>11}" for n in names))
    for i, (label, aim, tolerance) in enumerate(TARGETS):
        cells = "".join(f"{v[i]:9.1f}{' ' if abs(v[i] - aim) <= tolerance else '*'} " for v in values)
        print(f"{label:18} {aim:6.1f} +-{tolerance:3.1f}{cells}")
    print("* outside the target range. All values in dB.")
