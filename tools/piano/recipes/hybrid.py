"""The shaped Kawai's real strike, melting into a livelier version of the modelled string."""
import numpy as np

from audio import RATE
from recipes import shaped
from recipes.model import seconds
from recipes.natural import balance, release_time  # noqa: F401
from shaping import filtered, modelled_note

HOLD, MELT = 0.05, 0.30  # seconds of pure recording, then of cross-fade


def level(signal, start, end):
    return np.sqrt(np.mean(signal[int(start * RATE): int(end * RATE)] ** 2))


def brightness(signal):
    head = signal[: int(0.05 * RATE)]
    power = np.abs(np.fft.rfft(head * np.hanning(len(head)))) ** 2
    freq = np.fft.rfftfreq(len(head), 1 / RATE)
    return 10 * np.log10(power[(freq >= 1000) & (freq < 4000)].sum() / power[(freq >= 150) & (freq < 1000)].sum())


def match_strike(real, model):
    """Lift the recording above 1 kHz until its strike is a little brighter than the string."""
    lift = 10 ** (np.clip(brightness(model) + 2 - brightness(real), 0, 12) / 20)
    return filtered(real, lambda f: np.sqrt((1 + (lift * f / 1000) ** 2) / (1 + (f / 1000) ** 2)))


def make(note):
    real, _ = shaped.make(note)
    model = modelled_note(note, seconds(note), liveliness=0.35)
    real = np.pad(real, (0, max(0, len(model) - len(real))))[: len(model)]
    if note <= 72:  # above this the fundamental itself nears 1 kHz
        real = match_strike(real, model)
    real *= level(model, 0.05, 0.35) / level(real, 0.05, 0.35)
    time = np.arange(len(model)) / RATE
    angle = np.clip((time - HOLD) / MELT, 0, 1) * np.pi / 2
    return real * np.cos(angle) + model * np.sin(angle), None
