"""The string model with what a real piano has and the plain model lacks: strings that interact,
notes that differ from each other, a clearer hammer, and the brighter tone of the song's
louder band entrance (docs/piano-target.md) instead of its quiet intro."""
import numpy as np

from audio import RATE
from bank import recorded_note
from recipes.model import seconds
from recipes.natural import balance, release_time  # noqa: F401
from shaping import TONE_DB, band_pass, modelled_note

BRIGHTER = np.array(TONE_DB) + [0, 0, 0, 0.5, 1, 3, 6, 8, 9, 11, 13, 15]


def make(note):
    audio = modelled_note(note, seconds(note), liveliness=0.45, tone_db=BRIGHTER, seed=note)
    knock = band_pass(recorded_note(note, "L", 0)[0][: RATE // 2], 250, 7000)[: int(0.06 * RATE)]
    knock = knock * np.cos(np.linspace(0, np.pi / 2, len(knock))) ** 2
    audio[: len(knock)] += knock / np.abs(knock).max() * np.abs(audio).max() * 0.2
    return audio, None
