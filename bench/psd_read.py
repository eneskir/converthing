"""Small PSD/PSB reader used only to judge results.

It shares no code with the engines under test, so an engine cannot pass because its own
library reads back its own mistake.
"""
import struct
import zlib
from dataclasses import dataclass, field

import numpy as np

LONG_LENGTH_KEYS = {b"LMsk", b"Lr16", b"Lr32", b"Layr", b"Mt16", b"Mt32", b"Mtrn", b"Alph",
                    b"FMsk", b"lnk2", b"FEid", b"FXid", b"PxSD"}


class PsdError(ValueError):
    pass


@dataclass
class Layer:
    name: str
    kind: str  # "layer" or "group"
    rect: tuple  # top, left, bottom, right
    blend: str
    opacity: int
    clipped: bool
    visible: bool
    tags: dict = field(default_factory=dict, repr=False)
    channels: dict = field(default_factory=dict, repr=False)  # channel id -> uint8 array
    mask_rect: tuple | None = None
    mask_default: int = 0
    mask_disabled: bool = False
    children: list = field(default_factory=list)  # bottom to top


@dataclass
class Psd:
    width: int
    height: int
    depth: int
    mode: int
    channels: int
    resources: dict
    layers: list  # bottom to top
    composite: np.ndarray | None


class Cursor:
    def __init__(self, data):
        self.data, self.at = memoryview(data), 0

    def take(self, count):
        if count < 0 or self.at + count > len(self.data):
            raise PsdError(f"block of {count} bytes at {self.at} runs past the end ({len(self.data)})")
        piece = self.data[self.at:self.at + count]
        self.at += count
        return piece

    def read(self, layout):
        values = struct.unpack(">" + layout, self.take(struct.calcsize(">" + layout)))
        return values[0] if len(values) == 1 else values


def unpack_bits(source, length):
    out = bytearray()
    at, end = 0, len(source)
    while at < end and len(out) < length:
        head = source[at]
        at += 1
        if head < 128:
            out += source[at:at + head + 1]
            at += head + 1
        elif head > 128:
            out += bytes(source[at:at + 1]) * (257 - head)
            at += 1
    if len(out) != length:
        raise PsdError(f"RLE row gave {len(out)} bytes, expected {length}")
    return bytes(out)


def decode_plane(cursor, width, height, depth, big, compression, counts=None):
    row = (width * depth + 7) // 8
    if compression == 0:
        raw = bytes(cursor.take(row * height))
    elif compression == 1:
        if counts is None:
            counts = [cursor.read("I" if big else "H") for _ in range(height)]
        raw = b"".join(unpack_bits(cursor.take(count), row) for count in counts)
    elif compression in (2, 3):
        raw = zlib.decompress(bytes(cursor.take(len(cursor.data) - cursor.at)))
        if len(raw) != row * height:
            raise PsdError("zip channel has the wrong size")
    else:
        raise PsdError(f"unknown compression {compression}")
    if depth == 8:
        plane = np.frombuffer(raw, np.uint8).reshape(height, width)
        return np.cumsum(plane, axis=1, dtype=np.uint8) if compression == 3 else plane
    if depth == 16:
        plane = np.frombuffer(raw, ">u2").reshape(height, width)
        if compression == 3:
            plane = np.cumsum(plane, axis=1, dtype=np.uint16)
        return (plane >> 8).astype(np.uint8)
    raise PsdError(f"{depth}-bit channels are not judged")


def read_tags(cursor, big, align=2):
    tags = {}
    while cursor.at + 12 <= len(cursor.data):
        if bytes(cursor.take(4)) not in (b"8BIM", b"8B64"):
            raise PsdError(f"bad tagged block signature at {cursor.at - 4}")
        key = bytes(cursor.take(4))
        size = cursor.read("Q" if big and key in LONG_LENGTH_KEYS else "I")
        tags[key.decode("latin-1")] = bytes(cursor.take(size))
        cursor.at += min(-size % align, len(cursor.data) - cursor.at)
    return tags


def read_record(cursor, big):
    rect = cursor.read("iiii")
    channel_sizes = [cursor.read("hQ" if big else "hI") for _ in range(cursor.read("H"))]
    if bytes(cursor.take(4)) != b"8BIM":
        raise PsdError("bad blend signature")
    blend = bytes(cursor.take(4)).decode("latin-1")
    opacity, clipping, flags, _ = cursor.read("BBBB")
    extra = Cursor(cursor.take(cursor.read("I")))
    layer = Layer("", "layer", rect, blend, opacity, bool(clipping), not flags & 2)
    mask = Cursor(extra.take(extra.read("I")))
    if len(mask.data) >= 18:
        layer.mask_rect = mask.read("iiii")
        layer.mask_default, mask_flags = mask.read("BB")
        layer.mask_disabled = bool(mask_flags & 2)
    extra.take(extra.read("I"))
    size = extra.read("B")
    layer.name = bytes(extra.take(size)).decode("mac_roman")
    extra.at += -(size + 1) % 4
    layer.tags = read_tags(extra, big)
    if "luni" in layer.tags:
        count = struct.unpack(">I", layer.tags["luni"][:4])[0]
        layer.name = layer.tags["luni"][4:4 + 2 * count].decode("utf-16-be").rstrip("\0")
    return layer, channel_sizes


def nest(records):
    """Turns the flat bottom-to-top list with its section dividers into a tree."""
    stack = [[]]
    for layer in records:
        divider = layer.tags.get("lsct") or layer.tags.get("lsdk")
        kind = struct.unpack(">I", divider[:4])[0] if divider else 0
        if kind == 3:
            stack.append([])
        elif kind in (1, 2):
            if len(stack) < 2:
                raise PsdError(f"group {layer.name!r} has no start")
            layer.kind, layer.children = "group", stack.pop()
            if divider and len(divider) >= 12:
                layer.blend = divider[8:12].decode("latin-1")
            stack[-1].append(layer)
        else:
            stack[-1].append(layer)
    if len(stack) != 1:
        raise PsdError("a group is never closed")
    return stack[0]


def read_layer_info(cursor, big, depth, pixels):
    count = abs(cursor.read("h"))
    records = [read_record(cursor, big) for _ in range(count)]
    for layer, sizes in records:
        for channel, size in sizes:
            data = Cursor(cursor.take(size))
            top, left, bottom, right = layer.mask_rect if channel <= -2 and layer.mask_rect else layer.rect
            if pixels and channel != -3 and size > 2 and bottom > top and right > left:
                compression = data.read("H")
                layer.channels[channel] = decode_plane(data, right - left, bottom - top, depth, big, compression)
    return nest([layer for layer, _ in records])


def read_psd(path, pixels=True):
    with open(path, "rb") as file:
        cursor = Cursor(file.read())
    if bytes(cursor.take(4)) != b"8BPS":
        raise PsdError("not a PSD")
    version = cursor.read("H")
    if version not in (1, 2):
        raise PsdError(f"unknown version {version}")
    big = version == 2
    cursor.take(6)
    channels, height, width, depth, mode = cursor.read("HIIHH")
    cursor.take(cursor.read("I"))
    block, resources = Cursor(cursor.take(cursor.read("I"))), {}
    while block.at + 12 <= len(block.data):
        if bytes(block.take(4)) not in (b"8BIM", b"MeSa", b"AgHg", b"PHUT", b"DCSR"):
            raise PsdError("bad resource signature")
        number = block.read("H")
        name = block.read("B")
        block.take(name + (name + 1) % 2)
        size = block.read("I")
        resources[number] = bytes(block.take(size))
        block.at += size % 2
    layers = []
    section = Cursor(cursor.take(cursor.read("Q" if big else "I")))
    if len(section.data):
        size = section.read("Q" if big else "I")
        if size:
            layers = read_layer_info(Cursor(section.take(size)), big, depth, pixels)
        elif len(section.data) - section.at >= 4:
            section.take(section.read("I"))
            for key, body in read_tags(section, big, align=4).items():
                if key in ("Lr16", "Lr32", "Layr") and body:
                    layers = read_layer_info(Cursor(body), big, depth, pixels)
    composite = None
    if pixels and depth in (8, 16) and cursor.at + 2 <= len(cursor.data):
        compression = cursor.read("H")
        if compression == 1:
            rows = [cursor.read("I" if big else "H") for _ in range(height * channels)]
            planes = [decode_plane(cursor, width, height, depth, big, 1, rows[i * height:(i + 1) * height])
                      for i in range(channels)]
        elif compression == 0:
            planes = [decode_plane(cursor, width, height, depth, big, 0) for _ in range(channels)]
        else:
            raise PsdError(f"composite compression {compression} is not judged")
        composite = np.stack(planes, axis=-1)
    return Psd(width, height, depth, mode, channels, resources, layers, composite)


def walk(layers, path=()):
    """Yields (path, layer) top to bottom, the order a person reads the layer panel."""
    for layer in reversed(layers):
        yield path + (layer.name,), layer
        yield from walk(layer.children, path + (layer.name,))
