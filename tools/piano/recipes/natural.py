"""The Kawai as recorded, only tuned and evened out."""
from bank import recorded_note


def make(note):
    stretch = -4 * max(0, 60 - note) / 24 + 3 * max(0, note - 60) / 24  # cents, as on a real piano
    return recorded_note(note, "H", stretch)


def balance(note):
    return 10 ** (-3 * max(0, note - 60) / 24 / 20)


def release_time(note):
    """Seconds for the damper to silence the string by 60 dB; bass strings take longer."""
    return 0.35 - 0.20 * (note - 36) / 48
