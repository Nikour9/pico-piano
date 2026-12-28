"""A modelled string set to the target's measured values, plus a little Kawai hammer noise."""
import numpy as np

from audio import RATE
from bank import recorded_note
from recipes.natural import balance, release_time  # noqa: F401
from shaping import band_pass, modelled_note


def seconds(note):
    return 6.9 - 4.2 * (note - 36) / 48  # as long as 4 MB of flash allows; the loop carries on from there


def hammer(note, length=0.045):
    noise = band_pass(recorded_note(note, "L", 0)[0][: RATE // 2], 250, 3500)[: int(length * RATE)]
    noise = noise * np.cos(np.linspace(0, np.pi / 2, len(noise))) ** 2
    return noise / np.abs(noise).max()


def make(note):
    audio = modelled_note(note, seconds(note))
    knock = hammer(note)
    audio[: len(knock)] += knock * np.abs(audio).max() * 0.1
    return audio, None
