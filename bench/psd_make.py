"""Writes Photoshop files with layers, for the tests: groups, masks, outlines, clipped layers, adjustments and effects, in
every kind of colours and packing. It shares no code with the converter.

Numbers run from 0 to 1, and 1 is all light or no ink, as the file holds them. Pictures are arrays of rows, dots and numbers.
"""
import struct
import zlib
from dataclasses import dataclass, field

import numpy as np

MODES = {"grey": (1, 1), "rgb": (3, 3), "cmyk": (4, 4), "lab": (9, 3)}
HIDDEN, LOCKED = 2, 1


@dataclass
class Layer:
    name: str
    dots: np.ndarray | None = None
    cover: np.ndarray | None = None
    left: int = 0
    top: int = 0
    opacity: int = 255
    fill: int | None = None
    blend: str = "norm"
    hidden: bool = False
    locked: bool = False
    is_background: bool = False
    clipped: bool = False
    # Dots of the mask, its left and top, and what it is around them.
    mask: tuple | None = None
    # Paths, each a way of adding it (0 either, 1 add, 2 subtract, 3 intersect) and knots of three (x, y) in dots.
    outline: list | None = None
    ranges: bytes | None = None
    tags: dict = field(default_factory=dict)
    # Of a group, the lowest first.
    layers: list | None = None


def numbers(array, bits):
    if bits == 32:
        return np.asarray(array).astype(">f4").tobytes()
    most = 2**bits - 1
    return np.round(np.clip(array, 0, 1) * most).astype(f">u{bits // 8}").tobytes()


def run_lengths(line):
    out, at = bytearray(), 0
    while at < len(line):
        same = 1
        while at + same < len(line) and same < 128 and line[at + same] == line[at]:
            same += 1
        if same > 1:
            out += bytes((257 - same, line[at]))
            at += same
            continue
        end = at + 1
        while end < len(line) and end - at < 128 and (end + 1 >= len(line) or line[end] != line[end + 1]):
            end += 1
        out += bytes((end - at - 1,)) + line[at:end]
        at = end
    return bytes(out)


def packed(plane, bits, way, big):
    """One channel, with the two bytes that tell how it is packed."""
    data, height = numbers(plane, bits), len(plane)
    line = len(data) // max(height, 1)
    if way == 1:
        rows = [run_lengths(data[at * line:(at + 1) * line]) for at in range(height)]
        data = b"".join([struct.pack(">I" if big else ">H", len(row)) for row in rows] + rows)
    elif way == 2:
        data = zlib.compress(data)
    elif way == 3:
        if bits == 32:
            rows = np.frombuffer(data, np.uint8).reshape(height, -1, 4).swapaxes(1, 2).reshape(height, -1)
        else:
            rows = np.frombuffer(data, f">u{bits // 8}").reshape(height, -1).astype(np.int64)
        apart = np.diff(rows.astype(np.int64), axis=1, prepend=0)
        data = zlib.compress(apart.astype(np.uint8 if bits == 32 else f">u{bits // 8}").tobytes())
    return struct.pack(">H", way) + data


def tag(name, body, big=False):
    body += b"\0" * (-len(body) % 4)
    wide = big and name in ("LMsk", "Lr16", "Lr32", "Layr", "Mt16", "Mt32", "Mtrn", "Alph", "FMsk", "lnk2")
    return b"8BIM" + name.encode() + struct.pack(">Q" if wide else ">I", len(body)) + body


def text(words):
    return struct.pack(">I", len(words) + 1) + words.encode("utf-16-be") + b"\0\0"


def name_of(word):
    return struct.pack(">I", 0) + word.encode() if len(word) == 4 else struct.pack(">I", len(word)) + word.encode()


def value(what):
    """A named value: numbers, `(unit, number)`, words, lists, and objects as `(class, {name: value})`."""
    if isinstance(what, bool):
        return b"bool" + bytes((what,))
    if isinstance(what, bytes):
        return b"tdta" + struct.pack(">I", len(what)) + what
    if isinstance(what, int):
        return b"long" + struct.pack(">i", what)
    if isinstance(what, float):
        return b"doub" + struct.pack(">d", what)
    if isinstance(what, str):
        return b"TEXT" + text(what)
    if isinstance(what, list):
        return b"VlLs" + struct.pack(">I", len(what)) + b"".join(map(value, what))
    first, second = what
    if isinstance(second, dict):
        return b"Objc" + described(first, second)
    if isinstance(second, str):
        return b"enum" + name_of(first) + name_of(second)
    return b"UntF" + first.encode() + struct.pack(">d", second)


def described(kind, values):
    return text("") + name_of(kind) + struct.pack(">I", len(values)) + b"".join(name_of(n) + value(v) for n, v in values.items())


def color(rgb):
    return "RGBC", {"Rd  ": float(rgb[0]), "Grn ": float(rgb[1]), "Bl  ": float(rgb[2])}


def gradient(stops, solids=((0, 100.0), (4096, 100.0))):
    colors = [("Clrt", {"Clr ": color(rgb), "Type": ("Clry", "UsrS"), "Lctn": at, "Mdpn": 50}) for at, rgb in stops]
    solid = [("TrnS", {"Opct": ("#Prc", part), "Lctn": at, "Mdpn": 50}) for at, part in solids]
    return "Grdn", {"Nm  ": "own", "GrdF": ("GrdF", "CstS"), "Intr": 0.0, "Clrs": colors, "Trns": solid}


def descriptor(kind, values):
    return struct.pack(">I", 16) + described(kind, values)


def single_colour(rgb):
    return {"SoCo": descriptor("null", {"Clr ": color(rgb)})}


def gradient_fill(stops, angle=0.0, kind="Lnr ", **more):
    values = {"Angl": ("#Ang", angle), "Type": ("GrdT", kind), "Scl ": ("#Prc", 100.0), "Grad": gradient(stops), **more}
    return {"GdFl": descriptor("null", values)}


def effects(**named):
    values = {"Scl ": ("#Prc", 100.0), "masterFXSwitch": True, **{name.ljust(4): made for name, made in named.items()}}
    return {"lfx2": struct.pack(">I", 0) + descriptor("null", values)}


def shadow(rgb=(0, 0, 0), opacity=60.0, far=8.0, blur=6.0, angle=135.0, blend="Mltp"):
    return "DrSh", {"enab": True, "Md  ": ("BlnM", blend), "Clr ": color(rgb), "Opct": ("#Prc", opacity), "uglg": False,
                    "lagl": ("#Ang", angle), "Dstn": ("#Pxl", far), "Ckmt": ("#Pxl", 0.0), "blur": ("#Pxl", blur)}


def colour_over(rgb, opacity=100.0, blend="Nrml"):
    return "SoFi", {"enab": True, "Md  ": ("BlnM", blend), "Opct": ("#Prc", opacity), "Clr ": color(rgb)}


def stroke(rgb, size=4.0, side="OutF", opacity=100.0):
    return "FrFX", {"enab": True, "Styl": ("FStl", side), "PntT": ("FrFl", "SClr"), "Md  ": ("BlnM", "Nrml"),
                    "Opct": ("#Prc", opacity), "Sz  ": ("#Pxl", size), "Clr ": color(rgb)}


def straight(points):
    return {"Nm  ": "own", "Crv ": [("CrPt", {"Hrzn": float(at), "Vrtc": float(to)}) for at, to in points]}


def satin(far, blur, angle=0.0, turned=False):
    return "ChFX", {"enab": True, "Md  ": ("BlnM", "normal"), "Clr ": color((0, 0, 0)), "Invr": turned, "Opct": ("#Prc", 100.0),
                    "lagl": ("#Ang", angle), "Dstn": ("#Pxl", far), "blur": ("#Pxl", blur)}


def bevel(size, way="PrBL", side="InrB", angle=120.0, height=30.0, **more):
    """White light and black shadow, both all solid."""
    return "ebbl", {"enab": True, "hglM": ("BlnM", "normal"), "hglC": color((255, 255, 255)), "hglO": ("#Prc", 100.0),
                    "sdwM": ("BlnM", "normal"), "sdwC": color((0, 0, 0)), "sdwO": ("#Prc", 100.0), "bvlT": ("bvlT", way),
                    "bvlS": ("BESl", side), "uglg": False, "lagl": ("#Ang", angle), "Lald": ("#Ang", height),
                    "srgR": ("#Prc", 100.0), "blur": ("#Pxl", size), "bvlD": ("BESs", "In  "), "Sftn": ("#Pxl", 0.0), **more}


def letters(words, font, size, room=None, side=0, at=(0, 0)):
    """What Photoshop tells of text in one look. `room` is the width and height of its box; without it the text begins at a point."""
    string = lambda word: b"<FEFF" + word.encode("utf-16-be").hex().encode() + b">"
    count = len(words) + 1
    shape = f"/ShapeType 1 /BoxBounds [ 0.0 0.0 {float(room[0])} {float(room[1])} ]" if room else "/ShapeType 0"
    script = b"<< /EngineDict << /Editor << /Text " + string(words + chr(13)) + f""" >>
 /ParagraphRun << /RunArray [ << /ParagraphSheet << /DefaultStyleSheet 0 /Properties << /Justification {side} /AutoLeading 1.2 >> >> >> ]
 /RunLengthArray [ {count} ] >>
 /StyleRun << /RunArray [ << /StyleSheet << /StyleSheetData << /Font 0 /FontSize {float(size)} /AutoLeading true >> >> >> ]
 /RunLengthArray [ {count} ] >>
 /Rendered << /Shapes << /Children [ << /Cookie << /Photoshop << {shape} >> >> >> ] >> >> >>
 /ResourceDict << /TheNormalStyleSheet 0 /FontSet [ << /Name """.encode() + string(font) + b" >> ] >> >>"
    about = described("TxLr", {"Txt ": words, "Ornt": ("Ornt", "Hrzn"), "EngineData": script})
    straight = described("warp", {"warpStyle": ("warpStyle", "warpNone")})
    place = struct.pack(">H6d", 1, 1.0, 0.0, 0.0, 1.0, *map(float, at))
    return {"TySh": place + struct.pack(">HI", 50, 16) + about + struct.pack(">HI", 1, 16) + straight + bytes(16)}


def outline_records(paths, width, height):
    """The body of `vmsk`: paths of knots (x, y) in dots, a knot being one point or three."""
    fixed = lambda number: struct.pack(">i", round(number * (1 << 24)))
    out = struct.pack(">II", 3, 0) + struct.pack(">H24x", 6) + struct.pack(">HH22x", 8, 0)
    for way, knots in paths:
        out += struct.pack(">HHhHHH14x", 0, len(knots), way, 1, 0, 0)
        for knot in knots:
            three = knot if isinstance(knot[0], tuple) else (knot, knot, knot)
            out += struct.pack(">H", 2) + b"".join(fixed(y / height) + fixed(x / width) for x, y in three)
    return out


def box(left, top, right, bottom):
    return [(left, top), (right, top), (right, bottom), (left, bottom)]


def ellipse(x, y, across, down):
    k = 0.5522847498
    return [
        ((x - k * across, y - down), (x, y - down), (x + k * across, y - down)),
        ((x + across, y - k * down), (x + across, y), (x + across, y + k * down)),
        ((x + k * across, y + down), (x, y + down), (x - k * across, y + down)),
        ((x - across, y + k * down), (x - across, y), (x - across, y - k * down)),
    ]


def record(layer, size, bits, count, way, big, number):
    """What the list of layers tells of one, and its channels."""
    channels, place = [], (0, 0, 0, 0)
    if layer.dots is not None:
        dots = np.atleast_3d(np.asarray(layer.dots, float))
        height, width = dots.shape[:2]
        place = (layer.top, layer.left, layer.top + height, layer.left + width)
        cover = np.ones((height, width)) if layer.cover is None else layer.cover
        # The background of a picture cannot be clear anywhere.
        solid = [] if layer.is_background else [(-1, packed(cover, bits, way, big))]
        channels = solid + [(at, packed(dots[..., at], bits, way, big)) for at in range(count)]
    else:
        channels = [(at, struct.pack(">H", 0)) for at in range(-1, count)]
    mask = b""
    if layer.mask is not None:
        dots, left, top, outside = layer.mask
        channels.append((-2, packed(np.asarray(dots, float), bits, way, big)))
        mask = struct.pack(">4iBB2x", top, left, top + len(dots), left + len(dots[0]), round(outside * 255), 0)
    tags = {"luni": text(layer.name)[:-2], "lyid": struct.pack(">I", number)}
    if layer.fill is not None:
        tags["iOpa"] = bytes((layer.fill, 0, 0, 0))
    if layer.locked:
        tags["lspf"] = struct.pack(">I", 1 << 31)
    if layer.outline is not None:
        tags["vmsk"] = outline_records(layer.outline, *size)
    tags |= layer.tags
    extra = struct.pack(">I", len(mask)) + mask
    ranges = layer.ranges or bytes((0, 0, 255, 255)) * 2 * (count + 1)
    short = layer.name.encode("latin-1", "replace")[:255]
    extra += struct.pack(">I", len(ranges)) + ranges + bytes((len(short),)) + short + b"\0" * (-(len(short) + 1) % 4)
    extra += b"".join(tag(name, body, big) for name, body in tags.items())
    head = struct.pack(">4iH", *place, len(channels))
    head += b"".join(struct.pack(">hQ" if big else ">hI", channel, len(data)) for channel, data in channels)
    head += b"8BIM" + layer.blend.encode() + bytes((layer.opacity, layer.clipped, HIDDEN * layer.hidden, 0))
    return head + struct.pack(">I", len(extra)) + extra, b"".join(data for _, data in channels)


def in_a_row(layers):
    """Groups between marks, as a file holds them."""
    for layer in layers:
        if layer.layers is None:
            yield layer
            continue
        yield Layer("</Layer group>", tags={"lsct": struct.pack(">I", 3)})
        yield from in_a_row(layer.layers)
        mark = struct.pack(">I", 1) + b"8BIM" + layer.blend.encode()
        blend = "norm" if layer.blend == "pass" else layer.blend
        yield Layer(**{**vars(layer), "blend": blend, "layers": None, "dots": None, "tags": {"lsct": mark} | layer.tags})


def write_psd(path, size, layers, mode="rgb", bits=8, finished=None, way=1, big=False, dots_an_inch=72, profile=b"", blocks=b""):
    """`finished` is the picture of all layers together. Without it the file says that it is not there, and holds white."""
    width, height = size
    kind, count = MODES[mode]
    rows = list(in_a_row(layers))
    made = [record(layer, size, bits, count, way, big, number + 1) for number, layer in enumerate(rows)]
    body = struct.pack(">h", len(rows)) + b"".join(head for head, _ in made) + b"".join(data for _, data in made)
    body += b"\0" * (-len(body) % 4)
    long = ">Q" if big else ">I"
    if bits == 8:
        section = struct.pack(long, len(body)) + body + struct.pack(">I", 0)
    else:
        section = struct.pack(long, 0) + struct.pack(">I", 0) + tag({16: "Lr16", 32: "Lr32"}[bits], body, big)
    section = section + blocks if rows else b""
    piece = lambda number, body: b"8BIM" + struct.pack(">HHI", number, 0, len(body)) + body + b"\0" * (len(body) % 2)
    resources = piece(1005, struct.pack(">IHHIHH", dots_an_inch << 16, 1, 1, dots_an_inch << 16, 1, 1))
    resources += piece(1057, struct.pack(">IB", 1, finished is not None) + text("test") + text("test") + struct.pack(">I", 1))
    if profile:
        resources += piece(1039, profile)
    picture = np.ones((height, width, count)) if finished is None else np.atleast_3d(finished)
    dots = b"".join(numbers(picture[..., at], bits) for at in range(picture.shape[2]))
    head = struct.pack(">4sH6xHIIHH", b"8BPS", 2 if big else 1, picture.shape[2], height, width, bits, kind)
    out = [head, struct.pack(">II", 0, len(resources)), resources, struct.pack(long, len(section)), section, struct.pack(">H", 0), dots]
    with open(path, "wb") as file:
        file.write(b"".join(out))
