"""Subtitles that are pictures, as discs have them, painted here."""
import struct
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFont

WIDTH, HEIGHT = 1920, 1080


def painted(text: str, font: str = "arial.ttf", size: int = 56) -> Image.Image:
    """White letters with a black edge on nothing."""
    letters = ImageFont.truetype(font, size)
    left, top, right, bottom = ImageDraw.Draw(Image.new("L", (1, 1))).multiline_textbbox((0, 0), text, letters, stroke_width=3, align="center")
    picture = Image.new("RGBA", (int(right - left) + 8, int(bottom - top) + 8))
    ImageDraw.Draw(picture).multiline_text((4 - left, 4 - top), text, "white", letters, stroke_width=3, stroke_fill="black", align="center")
    return picture


def in_colours(picture: Image.Image) -> tuple[np.ndarray, np.ndarray]:
    """Numbers of colours, 0 for nothing, and the colours."""
    dots = np.asarray(picture).astype(int)
    light = dots[..., 0] // 32
    clear = dots[..., 3] // 64
    numbers = np.where(dots[..., 3] < 16, 0, 1 + light * 4 + clear)
    table = np.zeros((33, 4), int)
    for number in range(32):
        table[number + 1] = [min(255, number // 4 * 36)] * 3 + [min(255, 32 + number % 4 * 74)]
    return numbers, table


def run_lengths(numbers: np.ndarray) -> bytes:
    """As discs pack them: a colour, or how often one comes."""
    out = bytearray()
    for row in numbers:
        ends = [*(np.flatnonzero(np.diff(row)) + 1), len(row)]
        begin = 0
        for end in ends:
            colour, count = int(row[begin]), int(end - begin)
            begin = end
            while count:
                some = min(count, 16383)
                count -= some
                if colour and some < 3:
                    out += bytes([colour]) * some
                    continue
                flag = (0x80 if colour else 0) | (0x40 if some > 63 else 0)
                out += bytes([0, flag | some >> 8, some & 255] if some > 63 else [0, flag | some])
                if colour:
                    out.append(colour)
        out += b"\0\0"
    return bytes(out)


def segment(kind: int, time: float, data: bytes) -> bytes:
    return b"PG" + struct.pack(">IIBH", round(time * 90000), 0, kind, len(data)) + data


def disc(cues: list[tuple[float, float, str]], font: str = "arial.ttf", size: int = 56) -> bytes:
    """A SUP file with these texts at the bottom of the picture."""
    out = b""
    for number, (begin, end, text) in enumerate(cues):
        numbers, table = in_colours(painted(text, font, size))
        high, wide = numbers.shape
        left, top = (WIDTH - wide) // 2, HEIGHT - 60 - high
        window = struct.pack(">BBHHHH", 1, 0, left, top, wide, high)
        light = table[:, 0]
        colours = b"".join(bytes([at, min(235, 16 + int(light[at]) * 219 // 255), 128, 128, int(table[at][3])]) for at in range(1, 33))
        packed = run_lengths(numbers)
        first = struct.pack(">HHBHBBB", WIDTH, HEIGHT, 0x10, number * 2, 0x80, 0, 0) + b"\1" + struct.pack(">HBBHH", 0, 0, 0, left, top)
        out += segment(0x16, begin, first) + segment(0x17, begin, window) + segment(0x14, begin, b"\0\0" + colours)
        body = (len(packed) + 4).to_bytes(3, "big") + struct.pack(">HH", wide, high) + packed
        for at in range(0, len(body), 65000):
            flag = (0x80 if at == 0 else 0) | (0x40 if at + 65000 >= len(body) else 0)
            out += segment(0x15, begin, struct.pack(">HBB", 0, 0, flag) + body[at:at + 65000])
        out += segment(0x80, begin, b"")
        last = struct.pack(">HHBHBBB", WIDTH, HEIGHT, 0x10, number * 2 + 1, 0, 0, 0) + b"\0"
        out += segment(0x16, end, last) + segment(0x17, end, window) + segment(0x80, end, b"")
    return out


if __name__ == "__main__":
    Path("painted.sup").write_bytes(disc([(1, 3, "Işığı kapat,\nçünkü üşüyorum!"), (4, 6, "Bu akşam ne yapıyorsun?")]))
