"""Writes small JPEG XL files without a loss, since no program here can: one group, one prefix code, each dot told by its left neighbour."""
import struct

import numpy as np

RGB, GREY = 0, 1
SCREEN, WIDE = 1, 11
USUAL, BRIGHT = 13, 16
LARGEST = 1024


class Bits:
    """The lowest bit of a byte comes first."""

    def __init__(self):
        self.parts = []

    def add(self, value: int, count: int):
        self.parts.append((int(value), count))

    def choose(self, which: int, value: int = 0, count: int = 0):
        """One of four ways to write a number, and what that way still needs."""
        self.add(which, 2)
        self.add(value, count)

    def name(self, number: int):
        """The number of a colour space, of its corners or of its steps."""
        if number < 2:
            self.choose(number)
        elif number < 18:
            self.choose(2, number - 2, 4)
        else:
            self.choose(3, number - 18, 6)

    def done(self) -> bytes:
        whole = "".join(format(value, f"0{count}b")[::-1] for value, count in self.parts if count)
        whole += "0" * (-len(whole) % 8)
        return bytes(int(whole[at:at + 8][::-1], 2) for at in range(0, len(whole), 8))


def add_number(bits: Bits, value: int):
    """How long the number is, as one of 32 words of five bits, and then its bits below the highest."""
    length = value.bit_length()
    bits.add(int(format(length, "05b")[::-1], 2), 5)
    if length > 1:
        bits.add(value - (1 << length - 1), length - 1)


def add_code(bits: Bits, contexts: int):
    """The prefix code of `add_number`, for all contexts."""
    bits.add(0, 1)
    if contexts > 1:
        bits.add(1, 1)
        bits.add(0, 2)
    bits.add(1, 1)
    bits.add(0, 4)
    # 32 words.
    bits.add(1, 1)
    bits.add(4, 4)
    bits.add(15, 4)
    # Every one has five bits.
    bits.add(0, 2)
    for length in (1, 2, 3, 4, 0, 5, 17, 6, 16, 7, 8, 9, 10, 11, 12, 13, 14, 15):
        bits.add(1 if length == 5 else 0, 2)


def add_depth(bits: Bits, depth: int):
    bits.add(0, 1)
    bits.choose(0) if depth == 8 else bits.choose(3, depth - 1, 6)


def of_frame(picture: np.ndarray, extra: int, duration: int | None, is_last: bool) -> bytes:
    head = Bits()
    for value, count in ((0, 1), (0, 2), (1, 1), (0, 2), (0, 1), (0, 2), (0, 2 * extra), (3, 2), (0, 2), (0, 1), (0, 2), (0, 2 * extra)):
        head.add(value, count)
    if duration is not None:
        head.choose(2, duration, 8)
    head.add(is_last, 1)
    if not is_last:
        head.add(0, 2)
    # No name, nothing that softens it, nothing more; and one part that stands in its place.
    for value, count in ((0, 2), (0, 1), (0, 1), (0, 2), (0, 2), (0, 2), (0, 1)):
        head.add(value, count)

    body = Bits()
    body.add(1, 1)
    body.add(1, 1)
    add_code(body, 6)
    for number in (0, 1, 0, 0, 0):
        add_number(body, number)
    add_code(body, 1)
    body.add(1, 1)
    body.add(1, 1)
    body.add(0, 2)
    for channel in np.moveaxis(picture.astype(np.int64), -1, 0):
        before = np.empty_like(channel)
        before[:, 1:] = channel[:, :-1]
        before[1:, 0] = channel[:-1, 0]
        before[0, 0] = 0
        far = channel - before
        for number in np.where(far >= 0, far * 2, -far * 2 - 1).ravel():
            add_number(body, int(number))
    body = body.done()
    size = Bits()
    ways = ((0, 10), (1024, 14), (17408, 22), (4211712, 30))
    which = max(at for at, (least, _) in enumerate(ways) if len(body) >= least)
    size.choose(which, len(body) - ways[which][0], ways[which][1])
    return head.done() + size.done() + body


def jxl(pictures, seconds=None, plays=0, corners=SCREEN, steps=USUAL, turn=1, exif=None) -> bytes:
    """`pictures` are arrays of dots with one, two, three or four numbers each, in one or two bytes."""
    first = pictures[0]
    height, width, channels = first.shape
    assert max(height, width) <= LARGEST
    depth, extra = first.dtype.itemsize * 8, (channels + 1) % 2
    bits = Bits()
    bits.add(0, 1)
    bits.choose(1, height - 1, 13)
    bits.add(0, 3)
    bits.choose(1, width - 1, 13)
    bits.add(0, 1)
    bits.add(1, 1)
    for value, count in ((turn - 1, 3), (0, 1), (0, 1), (seconds is not None, 1)):
        bits.add(value, count)
    if seconds is not None:
        # In hundredths.
        bits.choose(0)
        bits.choose(0)
        bits.choose(2, plays, 16)
        bits.add(0, 1)
    add_depth(bits, depth)
    bits.add(depth == 8, 1)
    bits.choose(extra)
    if extra:
        bits.add(0, 1)
        bits.name(0)
        add_depth(bits, depth)
        bits.choose(0)
        bits.choose(0)
        bits.add(0, 1)
    bits.add(0, 1)
    bits.add(0, 1)
    bits.add(0, 1)
    bits.name(GREY if channels < 3 else RGB)
    bits.name(1)
    if channels > 2:
        bits.name(corners)
    bits.add(0, 1)
    bits.name(steps)
    bits.name(1)
    # The usual light, nothing more, and the usual way to change its size.
    bits.add(1, 1)
    bits.add(0, 2)
    bits.add(1, 1)
    out = b"\xff\x0a" + bits.done()
    for at, picture in enumerate(pictures):
        duration = None if seconds is None else round(seconds[at] * 100)
        out += of_frame(picture, extra, duration, at + 1 == len(pictures))
    if exif is None:
        return out

    def box(name: bytes, body: bytes) -> bytes:
        return struct.pack(">I", len(body) + 8) + name + body

    return (box(b"JXL ", b"\r\n\x87\n") + box(b"ftyp", b"jxl \0\0\0\0jxl ") + box(b"Exif", b"\0\0\0\0" + exif) + box(b"jxlc", out))
