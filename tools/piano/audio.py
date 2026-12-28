"""Small audio helpers shared by the piano tools. Needs numpy and ffmpeg only."""
import subprocess
import wave
from pathlib import Path

import numpy as np

RATE = 48_000


def load(path, rate=RATE):
    """Decode any audio file to float32, shape (frames, channels)."""
    info = subprocess.run(
        ["ffprobe", "-v", "error", "-select_streams", "a:0", "-show_entries", "stream=channels",
         "-of", "csv=p=0", str(path)], capture_output=True, text=True, check=True)
    channels = int(info.stdout.strip().strip(","))
    raw = subprocess.run(
        ["ffmpeg", "-v", "error", "-i", str(path), "-map", "0:a:0", "-ar", str(rate), "-f", "f32le", "-"],
        capture_output=True, check=True).stdout
    return np.frombuffer(raw, dtype=np.float32).reshape(-1, channels)


def save(path, signal, rate=RATE):
    """Write mono 16-bit WAV."""
    pcm = np.clip(np.round(np.asarray(signal) * 32767), -32768, 32767).astype("<i2")
    Path(path).parent.mkdir(parents=True, exist_ok=True)
    with wave.open(str(path), "wb") as f:
        f.setnchannels(1)
        f.setsampwidth(2)
        f.setframerate(rate)
        f.writeframes(pcm.tobytes())


def db(x):
    return 20 * np.log10(np.maximum(x, 1e-9))


def onset(signal, rate=RATE, below_peak_db=-30):
    """First frame where the level passes the threshold relative to the peak."""
    level = np.abs(signal)
    return int(np.argmax(level > level.max() * 10 ** (below_peak_db / 20)))


def pitch(signal, expected_hz, rate=RATE):
    """Frequency of the strongest partial-consistent fundamental near the expected one."""
    n = min(len(signal), rate * 2)
    size = 1 << 19
    spectrum = np.abs(np.fft.rfft(signal[:n] * np.hanning(n), size))
    hz = rate / size
    cents = np.arange(-60, 60.5, 0.5)
    score = np.zeros(len(cents))
    for harmonic in range(1, 5):
        bins = expected_hz * harmonic * 2 ** (cents / 1200) / hz
        part = np.interp(bins, np.arange(len(spectrum)), spectrum)
        score += part / (part.max() + 1e-12)
    return expected_hz * 2 ** (cents[np.argmax(score)] / 1200)
