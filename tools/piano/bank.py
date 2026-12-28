"""Builds a piano sample bank for the instrument from the FreePats Kawai recordings.

Usage: python tools/piano/bank.py <recipe> <out.bin>
A recipe is a module in tools/piano/recipes/ with make(note), balance(note) and
release_time(note).
"""
import importlib
import re
import struct
import subprocess
import sys
import zlib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np

from audio import RATE, db, load, onset, pitch

ROOT = Path(__file__).resolve().parents[2]
SAMPLES = ROOT / ".tools/samples/kw"
BLOCK = 64              # must match kBlockFrames
OVERRUN = 160           # must match kLoopOverrun
NAMES = {0: "C", 3: "D#", 6: "F#", 9: "A"}
ROOTS = range(36, 85, 3)
DIVIDER = 2             # stored at half rate: the sound has almost nothing above 8 kHz
STORED = RATE // DIVIDER
# The board has 4 MB of flash. These must match firmware/piano/piano_bank.cpp.
BANK_OFFSET = 0x40000
MAX_BYTES = 0x3F0000 - BANK_OFFSET
FLASH_ADDRESS = 0x10000000 + BANK_OFFSET


def source_file(note, layer):
    """The recording for a note; a few exist in only one of the two layers."""
    name = f"{NAMES[note % 12]}{note // 12 - 1}v"
    for candidate in (layer, "L" if layer == "H" else "H"):
        found = list(SAMPLES.glob(f"*/samples/{name}{candidate}.flac"))
        if found:
            return found[0]
    raise FileNotFoundError(f"{name}{layer}: get the FreePats Upright Piano KW set first (see README)")


def to_mono(stereo):
    """Mix along the direction with most energy, so out-of-phase channels cannot cancel."""
    head = stereo[: RATE * 2]
    _, vectors = np.linalg.eigh(head.T @ head)
    weights = vectors[:, -1]
    return stereo @ (weights * np.sign(weights[np.argmax(np.abs(weights))]))


def retune(signal, cents):
    """Shift pitch by resampling; the change in length is under two percent."""
    rate = round(RATE * 2 ** (cents / 1200))
    done = subprocess.run(
        ["ffmpeg", "-v", "error", "-f", "f32le", "-ar", str(rate), "-ac", "1", "-i", "-",
         "-af", f"aresample={RATE}:filter_size=64", "-f", "f32le", "-"],
        input=signal.astype(np.float32).tobytes(), capture_output=True, check=True).stdout
    return np.frombuffer(done, dtype=np.float32).astype(np.float64)


def published_loop(path):
    """Seconds at which the FreePats loop starts, or None. They flattened the decay from there on."""
    text = next(SAMPLES.glob("*/*.sfz")).read_text()
    for region in text.split("<region>"):
        if path.name in region:
            found = re.search(r"loop_start=(\d+)", region)
            return int(found[1]) / 44_100 if found else None
    return None


def decay_rate(signal, start, end):
    """Natural decay between two frames in dB per second (negative)."""
    hop = STORED // 20
    span = signal[start:end]
    frames = span[: len(span) // hop * hop].reshape(-1, hop)
    level = db(np.sqrt(np.mean(frames ** 2, axis=1)))
    slope = np.polyfit(np.arange(len(level)) * hop / STORED, level, 1)[0]
    return float(np.clip(slope, -40, -5))


def make_loop(signal, flat_from):
    """Join the end of the note into a seamless loop of steady level.

    Returns (audio, loop_start, loop_frames, rate). The synth fades the loop at `rate`.
    """
    fade = int(0.12 * STORED)
    usable = int(len(signal) * 0.97)
    flat = signal.copy()
    if flat_from is not None:
        start = max(flat_from, fade)
        longest = min(int(1.5 * STORED), usable - start - fade)
        rate = decay_rate(signal, max(start - int(2.5 * STORED), start // 3), start)
        slope = 0.0
    else:
        longest = min(int(1.0 * STORED), usable // 4)
        start = usable - longest - fade
        rate = slope = decay_rate(signal, int(len(signal) * 0.4), usable)
        flat[start:] *= 10 ** (-slope * np.arange(len(signal) - start) / STORED / 20)
    shortest = min(int(0.35 * STORED), longest // 2)
    # The loop length at which the sound best matches itself.
    head = flat[start: start + fade]
    window = flat[start + shortest: start + longest + fade]
    size = 1 << int(np.ceil(np.log2(len(window) + fade)))
    match = np.fft.irfft(np.fft.rfft(window, size) * np.conj(np.fft.rfft(head, size)), size)[: longest - shortest]
    energy = np.convolve(window ** 2, np.ones(fade), "valid")[: longest - shortest]
    frames = shortest + int(np.argmax(match / np.sqrt(energy * np.sum(head ** 2) + 1e-20)))
    # Cross-fade the end of the loop into the material just before its start.
    ramp = 0.5 - 0.5 * np.cos(np.pi * np.arange(fade) / fade)
    end = start + frames
    before = signal[start - fade: start] * 10 ** (rate * np.arange(fade, 0, -1) / STORED / 20)
    flat[end - fade: end] = flat[end - fade: end] * (1 - ramp) + before * ramp
    return np.concatenate([flat[:end], flat[start: start + OVERRUN]]), start, frames, rate


def recorded_note(note, layer, tuning):
    """A Kawai note in mono and in tune. Returns (audio, frame where its decay is flattened)."""
    path = source_file(note, layer)
    mono = to_mono(load(path).astype(np.float64))
    lead_in = max(onset(mono) - int(0.002 * RATE), 0)
    mono = mono[lead_in:]
    expected = 440 * 2 ** ((note - 69) / 12)
    shift = tuning - 1200 * np.log2(pitch(mono, expected) / expected)
    loop = published_loop(path)
    flat_from = None if loop is None else int((loop * RATE - lead_in) / 2 ** (shift / 1200))
    return retune(mono, shift), flat_from


def build_zone(note, recipe):
    audio, flat_from = recipe.make(note)
    fade_in = int(0.0007 * RATE)
    audio[:fade_in] *= np.arange(fade_in) / fade_in
    return note, *make_loop(reduce_rate(audio), None if flat_from is None else flat_from // DIVIDER)


def reduce_rate(audio):
    """Keep every DIVIDER-th frame after removing what the lower rate cannot carry."""
    padded = np.concatenate([audio, np.zeros(RATE // 10)])
    padded = padded[: len(padded) // (2 * DIVIDER) * (2 * DIVIDER)]
    spectrum = np.fft.rfft(padded)
    frames = len(padded) // DIVIDER
    small = np.fft.irfft(spectrum[: frames // 2 + 1], frames) / DIVIDER
    return small[: len(audio) // DIVIDER]


def loudness(signal):
    """Level of the first 0.6 s above 150 Hz, about what the speaker can reproduce."""
    head = signal[: int(0.6 * STORED)]
    spectrum = np.abs(np.fft.rfft(head)) ** 2
    return np.sqrt(np.sum(spectrum[np.fft.rfftfreq(len(head), 1 / STORED) >= 150])) / len(head)


def build(recipe):
    with ThreadPoolExecutor(4) as pool:
        zones = list(pool.map(lambda n: build_zone(n, recipe), ROOTS))
    # Even out the keyboard, following the recipe's balance, then use the full range.
    gains = [recipe.balance(z[0]) / loudness(z[1]) for z in zones]
    top = max(g * np.abs(z[1]).max() for g, z in zip(gains, zones))
    table, audio, position = b"", [], 0
    for (note, signal, start, frames, rate), gain in zip(zones, gains):
        pcm = np.round(signal * gain / top * 32000).astype("<i2")
        per_block = 32768 * 10 ** (rate * BLOCK / RATE / 20)
        release = 32768 * 10 ** (-60 * BLOCK / RATE / recipe.release_time(note) / 20)
        table += struct.pack("<BBBBIIIii", 0 if note == ROOTS[0] else note - 1, 127 if note == ROOTS[-1] else note + 1,
                             note, DIVIDER, position, start, frames, round(per_block), round(release))
        audio.append(pcm)
        position += len(pcm)
        print(f"  note {note}: {len(pcm) / STORED:5.2f} s, tail {rate:5.1f} dB/s, "
              f"loop {frames / STORED:4.2f} s, peak {db(np.abs(pcm).max() / 32768):5.1f} dB")
    body = table + np.concatenate(audio).tobytes()
    body += b"\0" * (-len(body) % 4)
    data = struct.pack("<4sIII", b"PPB1", 16 + len(body), zlib.crc32(body), len(zones)) + body
    if len(data) > MAX_BYTES:
        raise SystemExit(f"bank is {len(data)} bytes, limit is {MAX_BYTES}")
    return data


def to_uf2(data):
    """Wrap the bank for the RP2040 bootloader, which writes only the flash it covers."""
    page = 256
    count = -(-len(data) // page)
    blocks = []
    for i in range(count):
        chunk = data[i * page: (i + 1) * page].ljust(page, b"\0")
        blocks.append(struct.pack("<8I", 0x0A324655, 0x9E5D5157, 0x2000, FLASH_ADDRESS + i * page, page, i, count,
                                  0xE48BFF56) + chunk.ljust(476, b"\0") + struct.pack("<I", 0x0AB16F30))
    return b"".join(blocks)


if __name__ == "__main__":
    sys.modules["bank"] = sys.modules["__main__"]  # recipes import helpers from here
    name, out = sys.argv[1], Path(sys.argv[2])
    data = build(importlib.import_module(f"recipes.{name}"))
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(data)
    out.with_suffix(".uf2").write_bytes(to_uf2(data))
    print(f"{out}: {len(data) / 1e6:.2f} MB")
