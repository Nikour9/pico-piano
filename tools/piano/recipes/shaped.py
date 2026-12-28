"""The Kawai's soft layer, equalised and sustained towards the target sound."""
import numpy as np

from bank import recorded_note
from recipes.natural import balance, release_time  # noqa: F401
from shaping import filtered, peak_eq, steady_decay


def tone(freq):
    return (peak_eq(freq, 110, 2, 0.8) * peak_eq(freq, 700, -4, 0.8) * peak_eq(freq, 1900, -6, 1.4)
            * peak_eq(freq, 3300, 10, 1.4) / np.sqrt(1 + (freq / 6000) ** 4))


def make(note):
    audio, flat_from = recorded_note(note, "L", -3)
    return steady_decay(filtered(audio, tone), 3.5 + 0.16 * (note - 36), 12), flat_from
