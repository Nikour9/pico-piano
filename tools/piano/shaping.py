"""Offline sound shaping shared by the piano recipes. See docs/piano-target.md for the numbers."""
import numpy as np

from audio import RATE, db


def filtered(signal, response):
    """Apply a zero-phase magnitude response given as a function of frequency."""
    size = 1 << int(np.ceil(np.log2(len(signal) + 8192)))
    freq = np.fft.rfftfreq(size, 1 / RATE)
    return np.fft.irfft(np.fft.rfft(signal, size) * response(freq), size)[: len(signal)]


def band_pass(signal, low, high):
    return filtered(signal, lambda f: 1 / np.sqrt((1 + (low / np.maximum(f, 1e-3)) ** 12) * (1 + (f / high) ** 12)))


def peak_eq(freq, centre, gain_db, q):
    """Magnitude of the usual peaking equaliser."""
    a = 10 ** (gain_db / 40)
    w0 = 2 * np.pi * centre / RATE
    alpha = np.sin(w0) / (2 * q)
    z = np.exp(-2j * np.pi * freq / RATE)
    middle = -2 * np.cos(w0) * z
    return np.abs((1 + alpha * a + middle + (1 - alpha * a) * z * z) / (1 + alpha / a + middle + (1 - alpha / a) * z * z))


def smooth_level(signal, seconds):
    window = np.hanning(int(seconds * RATE))
    return db(np.sqrt(np.maximum(np.convolve(signal * signal, window / window.sum(), "same"), 1e-14)))


def steady_decay(signal, db_per_second, max_boost, start=0.08):
    """Ride the gain so the 100-4000 Hz level falls in a straight line after `start` seconds."""
    level = smooth_level(band_pass(signal, 100, 4000), 0.12)
    first = int(start * RATE)
    time = np.arange(len(signal)) / RATE
    gain = np.clip(level[first] - db_per_second * (time - start) - level, -6, max_boost)
    gain[:first] = 0
    window = np.hanning(int(0.12 * RATE))
    gain = np.convolve(np.pad(gain, len(window) // 2, "edge"), window / window.sum(), "same")
    gain = gain[len(window) // 2: len(window) // 2 + len(signal)]
    return signal * 10 ** (gain / 20)


# ---- String model ---------------------------------------------------------------------

STRETCH_NOTES = [36, 38, 41, 48, 53, 57, 62, 65, 72, 84]
STRETCH = [1.3e-3, 1.0e-3, 5.7e-4, 3.6e-4, 2.8e-4, 2.6e-4, 4.0e-4, 4.8e-4, 9e-4, 2.5e-3]
TONE_HZ = [60, 130, 350, 500, 700, 1050, 1400, 1750, 2100, 3000, 4500, 8000]
TONE_DB = [-9, 0, 0, -5, -10, -12.5, -17, -24, -29, -38, -50, -72]
DECAY_HZ = [65, 90, 130, 220, 350, 700, 1100]
DECAY_DB = [1.2, 1.8, 4.5, 6.5, 7.2, 10, 14]


def modelled_note(note, seconds, liveliness=0.0, tone_db=TONE_DB, seed=7):
    """One piano string as a sum of stretched, separately decaying partials.

    liveliness 0 gives perfectly straight decays. Above 0, each partial gets a weaker twin a
    fraction of a hertz away that dies faster, as the two directions of a real string do.
    The seed picks the small level and phase differences that give a note its own character.
    """
    count = np.arange(1, 80)
    stretch = np.exp(np.interp(note, STRETCH_NOTES, np.log(STRETCH)))
    aligned = 4 if note < 48 else 2 if note < 60 else 1  # the partial the ear tunes by
    f0 = 440 * 2 ** ((note - 69) / 12 - 3 / 1200) / np.sqrt(1 + stretch * aligned ** 2)
    freq = count * f0 * np.sqrt(1 + stretch * count ** 2)
    count, freq = count[freq < 9000], freq[freq < 9000]
    rng = np.random.default_rng(seed)
    level = np.interp(np.log(freq), np.log(TONE_HZ), tone_db)
    level = level + np.where(count > 1, rng.normal(0, 2.5, 79)[: len(freq)], 0)
    level = level - 14 * (np.abs(np.sin(np.pi * count / 8.2)) < 0.12)  # where the hammer strikes
    decay = np.interp(f0, DECAY_HZ, DECAY_DB) + np.maximum(freq - f0, 0) * 0.0045
    phase = rng.uniform(0, 2 * np.pi, 79)
    twin = rng.uniform(0.15, 0.6, 79)
    time = np.arange(int(seconds * RATE)) / RATE
    out = np.zeros(len(time))
    for i, hz in enumerate(freq):
        rise = np.interp(hz, [60, 300, 1000, 4000], [0.014, 0.009, 0.005, 0.003])
        envelope = 10 ** ((level[i] - decay[i] * time) / 20) * (1 + 0.6 * np.exp(-time / 0.2))
        early = int(rise * RATE)
        envelope[:early] *= 0.5 - 0.5 * np.cos(np.pi * np.arange(early) / early)
        out += envelope * np.sin(2 * np.pi * hz * time + phase[i])
        if liveliness:
            out += liveliness * envelope * 10 ** (-1.5 * decay[i] * time / 20) * np.sin(
                2 * np.pi * (hz + twin[i]) * time + phase[i])
    return out
