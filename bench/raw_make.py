"""Makes a DNG as a camera would: a sensor that sees one colour at each dot, and beside it the picture that the camera shows."""

from __future__ import annotations

import io
import struct

import numpy as np
from PIL import Image

# From XYZ (D65) to the red, green and blue of a screen. The sensor of this camera sees exactly those, but with less red and blue.
SCREEN = [[3.2406, -1.5372, -0.4986], [-0.9689, 1.8758, 0.0415], [0.0557, -0.2040, 1.0570]]
NEUTRAL = [0.5, 1.0, 0.7]
WHITE = 16383


def light(shown: np.ndarray) -> np.ndarray:
    return np.where(shown <= 0.04045, shown / 12.92, ((shown + 0.055) / 1.055) ** 2.4)


def scene(width: int = 480, height: int = 320) -> np.ndarray:
    """Squares of many colours, from 0 to 1 as a screen shows them."""
    colours = np.array([[0.75, 0.3, 0.25], [0.3, 0.65, 0.3], [0.25, 0.35, 0.75], [0.8, 0.75, 0.3], [0.7, 0.4, 0.7], [0.3, 0.7, 0.75],
                        [0.15, 0.15, 0.15], [0.35, 0.35, 0.35], [0.55, 0.55, 0.55], [0.75, 0.75, 0.75], [0.9, 0.9, 0.9], [0.6, 0.45, 0.35]])
    rows = colours.reshape(3, 4, 3)
    return rows[np.arange(height) * 3 // height][:, np.arange(width) * 4 // width]


def preview(shown: np.ndarray, power: float = 1.0) -> bytes:
    out = io.BytesIO()
    Image.fromarray((shown**power * 255).round().astype(np.uint8)).save(out, "JPEG", quality=95, subsampling=0)
    return out.getvalue()


def dng(shown: np.ndarray, beside: bytes | None = None, turn: int = 1, dark: float = 0.5) -> bytes:
    """`dark`: how much of the light arrives."""
    height, width, _ = shown.shape
    seen = light(shown) * NEUTRAL * dark * WHITE
    sensor = np.zeros((height, width))
    for row, column, part in ((0, 0, 0), (0, 1, 1), (1, 0, 1), (1, 1, 2)):
        sensor[row::2, column::2] = seen[row::2, column::2, part]
    data = sensor.round().astype("<u2").tobytes()

    def shares(values: list[float], signed: bool) -> bytes:
        return b"".join(struct.pack("<ii" if signed else "<II", round(value * 10000), 10000) for value in values)

    def notes(entries: list[tuple[int, int, int, bytes]], at: int, after: int = 0) -> bytes:
        entries = sorted(entries)
        head, extra = struct.pack("<H", len(entries)), b""
        end = at + 2 + len(entries) * 12 + 4
        for tag, kind, count, value in entries:
            if len(value) > 4:
                place = struct.pack("<I", end + len(extra))
                extra += value + bytes(len(value) % 2)
            else:
                place = value.ljust(4, b"\0")
            head += struct.pack("<HHI", tag, kind, count) + place
        return head + struct.pack("<I", after) + extra

    def short(*values: int) -> bytes:
        return struct.pack(f"<{len(values)}H", *values)

    def long(value: int) -> bytes:
        return struct.pack("<I", value)

    def text(value: str) -> tuple[int, bytes]:
        return len(value) + 1, value.encode() + b"\0"

    begin = 8
    of_sensor = begin + len(data)
    raw = [(254, 4, 1, long(0)), (256, 4, 1, long(width)), (257, 4, 1, long(height)), (258, 3, 1, short(16)), (259, 3, 1, short(1)),
           (262, 3, 1, short(32803)), (273, 4, 1, long(begin)), (277, 3, 1, short(1)), (278, 4, 1, long(height)), (279, 4, 1, long(len(data))),
           (33421, 3, 2, short(2, 2)), (33422, 1, 4, bytes((0, 1, 1, 2))), (50717, 4, 1, long(WHITE))]
    sensor_notes = notes(raw, of_sensor)
    at = of_sensor + len(sensor_notes)
    picture = beside or b""
    first = [(271, 2, *text("Benchmaker")), (272, 2, *text("Bench One")), (274, 3, 1, short(turn)), (306, 2, *text("2026:12:28 10:11:12")),
             (330, 4, 1, long(of_sensor)), (50706, 1, 4, bytes((1, 4, 0, 0))), (50708, 2, *text("Benchmaker Bench One")),
             (50721, 10, 9, shares([value for row in SCREEN for value in row], True)), (50728, 5, 3, shares(NEUTRAL, False)),
             (50778, 3, 1, short(21)), (254, 4, 1, long(1))]
    if beside:
        with Image.open(io.BytesIO(beside)) as shape:
            wide, high = shape.size
        first += [(256, 4, 1, long(wide)), (257, 4, 1, long(high)), (258, 3, 3, short(8, 8, 8)), (259, 3, 1, short(7)), (262, 3, 1, short(6)),
                  (273, 4, 1, long(at)), (277, 3, 1, short(3)), (278, 4, 1, long(high)), (279, 4, 1, long(len(beside)))]
    place = at + len(picture) + len(picture) % 2
    return b"II*\0" + long(place) + data + sensor_notes + picture.ljust(place - at, b"\0") + notes(first, place)
