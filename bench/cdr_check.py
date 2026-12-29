"""Check a CDR file our writer made: against itself, and against a file CorelDRAW saved for version 17 (X7).

Usage: python -I -X utf8 cdr_check.py <ours.cdr or folder> --reference <saved by CorelDRAW for X7.cdr>

This does not prove that CorelDRAW opens the file. It finds the differences from a file CorelDRAW made itself.
"""

import argparse
import json
import math
import struct
import sys
import xml.etree.ElementTree as ElementTree
from collections import Counter, defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from cdr_read import CdrError, Package, loda  # noqa: E402

# The places in the other records that hold a drawing's own values. The rest has to match the reference.
OWN_PLACES = {
    "mcfg": {
        "page size": (12, 20),
        "paper and direction": (20, 24),
        "bleed, a setting of the user": (42, 46),
        "ruler origin": (670, 678),
        "web folder, a setting of the user": (1495, 1523),
        "name of the drawing profile": (7795, 7823),
    },
    "font": {
        "number and character set": (0, 4),
        "PANOSE, given for installed fonts": (8, 18),
        "name": (18, 82),
        "character set and its name": (86, 110),
        "embedded": (156, 160),
        "PostScript name": (164, 228),
    },
    "fild": {"number": (0, 4), "colour model": (27, 29), "colour": (35, 39), "palette id": (44, 60), "memory": (65, 73)},
    "outl": {
        "number": (0, 4),
        "colour model": (29, 31),
        "colour": (37, 41),
        "palette id": (46, 62),
        "line, cap, join, width": (75, 85),
        "colour model again": (139, 141),
        "colour again": (147, 151),
        "memory": (151, 159),
    },
    "trfd": {"matrix": (40, 88)},
    "txtj": {"memory": (170, 312), "memory after the second table": (356, 420), "memory at the end": (440, 528)},
}

FILL, OUTLINE, COORDINATES, OBJECT, STYLE, NONZERO = 20, 10, 30, 100, 201, 14001
CLIP_CONTENTS, TRANSPARENCY, CLIP, GRADIENT_ENDS = 3500, 8000, 8005, 12010
# The kind of a gradient.
LINEAR = 1
CURVE, TEXT, PICTURE = 3, 4, 5
# Records that hold the drawing's own values and nothing else, so a comparison byte by byte says nothing.
OWN_VALUES = {"bbox", "obbx", "ptrt", "usdn", "spnd", "pref", "txsm", "stlt", "bmp "}


def ints(data, at=0, count=None):
    return struct.unpack_from(f"<{count or (len(data) - at) // 4}i", data, at)


def style(value):
    kind, length = struct.unpack_from("<2I", value)
    if kind != 1 or len(value) != 8 + length:
        raise CdrError("a style text has a wrong length")
    return json.loads(value[8:])


def key_tree(value):
    return {name: key_tree(child) for name, child in value.items()} if isinstance(value, dict) else None


def text_record(data):
    """The fields of an artistic text record, layout 1700."""
    out = {"head": data[:41], "frames": struct.unpack_from("<I", data, 41)[0], "number": struct.unpack_from("<I", data, 45)[0]}
    out["matrix"] = struct.unpack_from("<6d", data, 49)
    at = 97 + 12
    paragraphs = struct.unpack_from("<I", data, at)[0]
    at += 4
    out["paragraphs"] = []
    for _ in range(paragraphs):
        look = struct.unpack_from("<I", data, at)[0]
        at += 6
        length = struct.unpack_from("<I", data, at)[0]
        look_text = json.loads(data[at + 4 : at + 4 + length])
        at += 4 + length
        runs = []
        count = struct.unpack_from("<I", data, at)[0]
        at += 4
        for _ in range(count):
            letters, members, flags = struct.unpack_from("<3H", data, at)
            at += 6
            if flags & 4:
                at += 4 + 2 * struct.unpack_from("<I", data, at)[0]
            length = struct.unpack_from("<I", data, at)[0]
            runs.append((letters, members, json.loads(data[at + 4 : at + 4 + length])))
            at += 4 + length
        count = struct.unpack_from("<I", data, at)[0]
        wide = [data[at + 4 + 8 * i] & 1 for i in range(count)]
        at += 4 + 8 * count
        length = struct.unpack_from("<I", data, at)[0]
        at += 4
        end = at + length
        letters = []
        for is_wide in wide:
            step = 2 if is_wide else 1
            letters.append(int.from_bytes(data[at : at + step], "little"))
            at += step
        if at != end or data[at] != 0:
            raise CdrError("the letters of a text do not fill their field")
        at += 1
        text = b"".join(struct.pack("<H", letter) for letter in letters).decode("utf-16-le")
        out["paragraphs"].append({"look": look, "style": look_text, "runs": runs, "text": text})
    if at != len(data):
        raise CdrError(f"{len(data) - at} stray bytes after a text")
    return out


def text_styles(data):
    """The style table: (styles, {fill, outline, font and style ids it names}). Its length has to come out exactly."""
    count, at = struct.unpack_from("<I", data)[0], 4
    if count == 0:
        return 0, {}
    # Bytes of an entry after its own number: fills, outlines, fonts, alignments, spacing, decoration lines, then
    # tab stops, bullets, indents, hyphenation and drop caps, whose entries differ in size, then one more.
    sizes = [("fill", 56), ("outline", 8), ("font", 56), ("align", 8), ("space", 48), ("line", 148)]
    entries, named, rooms = {}, defaultdict(set), {}
    for name, size in sizes + [(None, 0)] * 5 + [("last", 8)]:
        amount = struct.unpack_from("<I", data, at)[0]
        at += 4
        if name is None and amount:
            raise CdrError("a text style has tab stops, bullets, indents, hyphenation or drop caps: not read here")
        for _ in range(amount):
            number = struct.unpack_from("<I", data, at)[0]
            if number in entries:
                raise CdrError(f"text style entry {number} is there twice")
            entries[number] = name
            if name in ("fill", "outline"):
                named[name].add(struct.unpack_from("<I", data, at + 8)[0])
            if name == "space":
                rooms[number] = struct.unpack_from("<3i", data, at + 12)[::2]
            if name == "font":
                named[name].update(struct.unpack_from("<6H", data, at + 24)[::2])
            at += 4 + size
    for _ in range(count):
        fields = struct.unpack_from("<13I", data, at)
        if [entries.get(n) for n in fields[6:]] != ["fill", "outline", "font", "align", "space", "line", "last"]:
            raise CdrError(f"text style {fields[1]} names entries of another kind")
        named["style"].add(fields[1])
        named["room"].add((fields[1], *rooms[fields[10]]))
        at += 52
    if at != len(data):
        raise CdrError(f"{len(data) - at} stray bytes after the text styles")
    return count, named


def subpaths(value):
    count = struct.unpack_from("<I", value)[0]
    if len(value) != 4 + 9 * count:
        raise CdrError("the nodes do not fill their field")
    places = list(struct.iter_unpack("<2i", value[4 : 4 + 8 * count]))
    kinds = value[4 + 8 * count :]
    parts = []
    for place, kind in zip(places, kinds, strict=True):
        if kind >> 6 == 0:
            parts.append([])
        parts[-1].append((place, kind))
    return parts


COLOR_MODELS = {2: ("CMYK", 4), 17: ("CMYK100", 4), 5: ("RGB255", 3)}


def color_text(record):
    """The 12-byte colour record as style texts write it, without what follows the values."""
    name, parts = COLOR_MODELS[struct.unpack_from("<H", record)[0]]
    values = record[8 : 8 + parts]
    return f"{name},USER," + ",".join(str(value) for value in (values[::-1] if name == "RGB255" else values))


def fountain(data):
    """A gradient's fill record: its kind, its stops [(percent, colour text)], its place in the object's box, and its edge pad."""
    kind, layout, length = struct.unpack_from("<H2I", data, 12)
    if kind != 2 or layout != 1300:
        raise CdrError("a gradient's fill record is of another kind")
    pad, angle = struct.unpack_from("<Hi", data, 22 + 18)
    count = struct.unpack_from("<H", data, 22 + 40)[0]
    if length != 42 + 45 * count:
        raise CdrError("a gradient's stops do not fill their field")
    stops = [data[22 + 42 + 45 * i : 22 + 42 + 45 * (i + 1)] for i in range(count)]
    stops = [(struct.unpack_from("<H", stop, 43)[0], color_text(stop[5:17])) for stop in stops]
    at = 22 + length
    layout, length = struct.unpack_from("<2I", data, at)
    if layout != 1700 or length != 80 + 5 * count or len(data) != at + 8 + length + 16:
        raise CdrError("a gradient's place does not fill its field")
    return {"kind": data[22], "stops": stops, "place": struct.unpack_from("<8d", data, at + 8), "pad": pad, "angle": angle / 1e6}


def pixels(data):
    """A picture's record: width, height, channels and rows from the bottom, then the same for how solid it is."""
    head = struct.unpack_from("<10I", data)
    if head[1:3] != (1, 0x4955) or head[3] != len(data) - 8:
        raise CdrError("a picture's record has a wrong head or length")
    blocks = []
    for place in (32, head[6]):
        if place == 0:
            continue
        mark, length, _, start = struct.unpack_from("<H3I", data, place + 8)
        model, _, width, height, _, bits, row, size = struct.unpack_from("<8I", data, place + 8 + 14)
        channels = {1: 3, 3: 4, 99: 1}[model]
        if mark != 0x4952 or bits != 8 * channels or row != -(-width * channels // 4) * 4 or size != row * height:
            raise CdrError("a picture's rows do not fit its size")
        if length != start + size or place + 8 + length > len(data):
            raise CdrError("a picture's block has a wrong length")
        begin = place + 8 + start
        blocks.append((width, height, channels, row, data[begin : begin + size]))
    if len(blocks) == 2 and blocks[0][:2] != blocks[1][:2]:
        raise CdrError("a picture and its see-through part differ in size")
    return blocks


def objects(package):
    for node in package.root.walk():
        if node.name in ("obj ", "grp ") and node.is_list:
            kind, arguments = loda(node.child("lgob").child("loda").data)
            yield node, kind, arguments


def placed(place, matrix):
    x, y = place
    a, c, e, b, d, f = matrix
    return a * x + c * y + e, b * x + d * y + f


def package_faults(package):
    out = []
    first = package.zip.infolist()[0]
    if first.filename != "mimetype" or first.compress_type != 0:
        out.append("the package does not start with a plain mimetype")
    if broken := package.zip.testzip():
        out.append(f"package member {broken} is damaged")
    for name in package.zip.namelist():
        if name.endswith(".xml"):
            ElementTree.fromstring(package.zip.read(name))
    container = ElementTree.fromstring(package.zip.read("META-INF/container.xml"))
    listed = {f.get("full-path") for f in container.iter("{urn:oasis:names:tc:opendocument:xmlns:container}rootfile")}
    if missing := listed - set(package.zip.namelist()):
        out.append(f"the container lists members that are not there: {sorted(missing)}")
    return out


def own_faults(package):
    """Faults that need no other file to see.

    CorelDRAW's own files hold filled open subpaths, which it does not paint, and segments of no length. Ours may not.
    """
    root, out = package.root, package_faults(package)
    fills = {ints(c.data)[0] for c in root.all("fild")}
    outlines = {ints(c.data)[0] for c in root.all("outl")}
    if len(fills) != len(root.all("fild")) or len(outlines) != len(root.all("outl")):
        out.append("a fill or outline number is used twice")
    _, named = text_styles(root.all("stlt")[0].data)
    looks = named.get("style", set())
    fonts = {struct.unpack_from("<H", c.data)[0] for c in root.all("font")}
    if not named.get("fill", set()) <= fills or not named.get("outline", set()) <= outlines:
        out.append("a text style names a fill or outline that is not in the table")
    if not named.get("font", set()) <= fonts:
        out.append("a text style names a font that is not in the table")
    for name in ("usdn", "spnd"):
        twice = [n for n, count in Counter(c.data for c in root.all(name)).items() if count > 1]
        if twice:
            out.append(f"{name} numbers used twice: {len(twice)}")
    records = {ints(c.data)[0]: c.data for c in root.all("fild")}
    images = {ints(c.data)[0]: pixels(c.data) for c in root.all("bmp ")}
    if len(images) != len(root.all("bmp ")):
        out.append("a picture number is used twice")
    out += clip_faults(root)
    for node, kind, arguments in objects(package):
        box = ints(node.child("bbox").data)
        if box[0] > box[2] or box[1] < box[3]:
            out.append(f"the box {box} is inside out")
        if node.name == "grp ":
            boxes = [ints(c.child("bbox").data) for c in node.children if c.name in ("obj ", "grp ")]
            around = (min(b[0] for b in boxes), max(b[1] for b in boxes), max(b[2] for b in boxes), min(b[3] for b in boxes))
            if around != box:
                out.append(f"a group's box {box} is not around its objects {around}")
            continue
        if ints(arguments[FILL])[0] not in fills or ints(arguments[OUTLINE])[0] not in outlines:
            out.append("an object names a fill or outline that is not in the table")
        look = style(arguments[STYLE])
        if (look["fill"].get("winding") == "1") != (NONZERO in arguments):
            out.append("the two fill rules of an object differ")
        matrix = struct.unpack_from("<6d", node.child("lgob").child("trfl").children[0].data, 40)
        if look["fill"]["type"] == "2":
            out += gradient_faults(look["fill"], fountain(records[ints(arguments[FILL])[0]]), arguments, matrix, box)
        out += transparency_faults(node, look["transparency"], arguments, records)
        if kind == PICTURE:
            value = arguments[COORDINATES]
            width, height, _, number = struct.unpack_from("<4I", value, 36)
            if number not in images or images[number][0][:2] != (width, height):
                out.append("a picture object names a picture that is not in the table, or gives it another size")
            outline = subpaths(value[72:-4])
            if len(outline) != 1 or outline[0][0][0] != outline[0][-1][0]:
                out.append("a picture's outline is not one closed path")
        if kind == CURVE:
            for part in subpaths(arguments[COORDINATES]):
                closed = bool(part[0][1] & 8)
                if closed and (part[-1][0] != part[0][0] or not part[-1][1] & 8 or part[-1][1] & 4):
                    out.append("a closed subpath does not end on its first node")
                if not closed and look["fill"]["type"] != "0":
                    out.append("an open subpath is filled")
                knots = [place for place, kind_ in part if kind_ >> 6 != 3]
                if len(part) < 2 or any(a == b for a, b in zip(knots, knots[1:]) if len(knots) == len(part)):
                    out.append("a subpath or segment has no length")
                for x, y in (placed(knot, matrix) for knot in knots):
                    if not (box[0] - 1 <= x <= box[2] + 1 and box[3] - 1 <= y <= box[1] + 1):
                        out.append("a node lies outside its object's box")
        if kind == TEXT:
            text = text_record(node.child("txsm").data)
            if text["number"] != ints(node.child("spnd").data)[0]:
                out.append("a text's frame number is not the object's: CorelDRAW hangs on this")
            if text["matrix"] != matrix:
                out.append("a text's two matrices differ")
            for paragraph in text["paragraphs"]:
                units = len(paragraph["text"].encode("utf-16-le")) // 2
                if units == 0 or sum(run[0] for run in paragraph["runs"]) != units + 1:
                    out.append("a text's runs do not count its letters: CorelDRAW hangs on this")
                if paragraph["look"] not in looks:
                    out.append("a text names a look that is not in the table")
                if int(paragraph["style"]["character"]["latin"]["weight"]).bit_length() % 2 == 0:
                    out.append("a text's weight is that of an italic: CorelDRAW adds the slant itself and shows another weight")
                room = [int(paragraph["style"]["paragraph"][name]) for name in ("interCharSpacing", "interWordSpacing")]
                if (paragraph["look"], *room) not in named["room"]:
                    out.append("a text's spacing is not that of its look in the table")
    return out


def clip_faults(root):
    out = []
    contents = {}
    lists = root.all("clpt")
    for group in [child for part in lists for child in part.children]:
        number = ints(group.child("spnd").data)[0]
        _, arguments = loda(group.child("lgob").child("loda").data)
        contents[number] = group
        if ints(arguments[CLIP_CONTENTS])[0] != number + 1:
            out.append("a clip's contents do not hold their number plus one")
        inside = [node for child in group.children if child.name in ("obj ", "grp ") for node in child.walk()]
        if not inside or any(node.name == "usdn" for node in inside):
            out.append("a clip has no contents, or an object in it has a number of the page")
    numbers = [ints(c.data)[0] for c in root.all("spnd")]
    if any(number + 1 in numbers for number in contents):
        out.append("the number after a clip's own belongs to another object")
    named = []
    for node in root.walk():
        if node.name == "obj ":
            _, arguments = loda(node.child("lgob").child("loda").data)
            if CLIP in arguments:
                named.append(ints(arguments[CLIP])[0])
            if (CLIP in arguments) != bool(node.child("flgs").data[2] & 0x10):
                out.append("an object's flag and arguments differ on whether it is a clipping frame")
    if sorted(named) != sorted(contents):
        out.append(f"clipping frames {sorted(named)} and contents {sorted(contents)} do not pair up")
    return out


def gradient_faults(look, record, arguments, matrix, box):
    out = []
    between = [stop.split(":")[:2] for stop in look["intermediateColors"]]
    told = [(0, look["primaryColor"]), *((int(at), color) for at, color in between), (100, look["secondaryColor"])]
    told = [(at, color.rsplit(",", 2)[0]) for at, color in told]
    if told != record["stops"]:
        out.append(f"a gradient's two lists of colours differ: {told}, {record['stops']}")
    places = [at for at, _ in record["stops"]]
    if any(a >= b for a, b in zip(places, places[1:])) or places[0] != 0 or places[-1] != 100:
        out.append(f"a gradient's places do not rise from 0 to 100: {places}")
    kinds = {int(look.get("fountainType", LINEAR)), record["kind"], ints(arguments[GRADIENT_ENDS])[1]}
    if len(kinds) != 1:
        out.append(f"the places that say a gradient's kind differ: {sorted(kinds)}")
    x, y, a, c, _, b, d, _ = record["place"]
    # The style text has the same place as a turn and two lengths.
    angle, skew = (math.radians(float(look[name])) for name in ("angle", "skew"))
    wide, high = float(look["xScale"]), float(look["yScale"]) / math.cos(skew)
    told = (wide * math.cos(angle), wide * math.sin(angle), -high * math.sin(angle - skew), high * math.cos(angle - skew))
    told = (float(look["xCenterOffset"]) / 100, float(look["yCenterOffset"]) / 100, *told)
    if any(abs(u - v) > 1e-6 * max(1, wide, high) for u, v in zip(told, (x, y, a, b, c, d))):
        out.append(f"a gradient's two places differ: {told}, {(x, y, a, b, c, d)}")
    if matrix != (1, 0, 0, 0, 1, 0):
        return out
    width, height = box[2] - box[0], box[1] - box[3]
    middle = ((box[0] + box[2]) / 2 + x * width, (box[1] + box[3]) / 2 + y * height)
    # From end to end, or from the middle to the first ring.
    before = -0.5 if record["kind"] == LINEAR else 0
    ends = [middle[i % 2] + (before if i < 2 else 0.5) * (a * width, b * height)[i % 2] for i in range(4)]
    if any(abs(u - v) > 2 for u, v in zip(ends, struct.unpack_from("<4i", arguments[GRADIENT_ENDS], 8))):
        out.append("a gradient's place in its box does not give the ends the object names")
    return out


def transparency_faults(node, look, arguments, records):
    has = [bool(look), TRANSPARENCY in arguments, bool(node.child("flgs").data[2] & 8), node.child("lgob").child("ttil") is not None]
    if len(set(has)) != 1:
        return ["the places that say an object is see-through differ"]
    if not look:
        return []
    layout, length, amount = *struct.unpack_from("<2I", arguments[TRANSPARENCY]), struct.unpack_from("<d", arguments[TRANSPARENCY], 69)[0]
    mode, mask = struct.unpack_from("<I", arguments[TRANSPARENCY], 85)[0], struct.unpack_from("<I", arguments[TRANSPARENCY], 113)[0]
    if (layout, length, len(arguments[TRANSPARENCY])) != (1300, 117, 125) or mask not in records:
        return ["a transparency record has a wrong length or names no fill"]
    if abs(amount / 100 - float(look["uniformTransparency"])) > 1e-3 or mode != int(look["mode"]):
        return ["a transparency record and the style text differ"]
    return []


def gradient_frame(data):
    """A gradient's fill record without its own colours, places and count, to compare with other gradients."""
    count = struct.unpack_from("<H", data, 62)[0]
    head, tail = bytearray(data[:62]), data[64 + 45 * count :]
    for start, end in ((0, 4), (8, 12), (18, 22), (40, 54)):
        head[start:end] = bytes(end - start)
    stops = {data[at : at + 5] + data[at + 17 : at + 43] for at in range(64, 64 + 45 * count, 45)}
    ends = {tail[at : at + 5] for at in range(88, 88 + 5 * count, 5)}
    return bytes(head), stops, tail[:4], tail[72:88], ends, tail[88 + 5 * count :]


def signature(node):
    if node.name == "loda":
        kind, arguments = loda(node.data)
        return f"loda kind {kind}", None
    return node.name, len(node.data)


def against(package, reference):
    """Differences from what is the same in every record of that kind in the reference."""
    out = []
    known = defaultdict(list)
    for node in reference.root.walk():
        if not node.is_list:
            known[node.name].append(node.data)
    seen = set()

    def say(text):
        if text not in seen:
            seen.add(text)
            out.append(text)

    for node in package.root.walk():
        if node.is_list or node.name in OWN_VALUES or node.name == "loda":
            continue
        if node.name == "fild" and node.data[12] == 2:
            if gradient_frame(node.data) not in [gradient_frame(data) for data in known["fild"] if data[12] == 2]:
                say("a gradient has other fixed bytes than those of the reference")
            continue
        same_size = [data for data in known[node.name] if len(data) == len(node.data)]
        if not same_size:
            sizes = sorted({len(d) for d in known[node.name]})
            say(f"{node.name!r}: {len(node.data)} bytes, the reference has {sizes}")
            continue
        own = [range(*place) for place in OWN_PLACES.get(node.name, {}).values()]
        wrong = [
            at
            for at, byte in enumerate(node.data)
            if not any(at in place for place in own) and all(data[at] != byte for data in same_size)
        ]
        if wrong:
            at, end = wrong[0], wrong[-1] + 1
            theirs = {data[at:end].hex() for data in same_size}
            say(f"{node.name!r} bytes {at} to {end}: {node.data[at:end].hex()}, the reference has {sorted(theirs)[:3]}")

    # The order of children in every kind of list.
    before = defaultdict(set)
    for node in reference.root.walk():
        names = [c.name for c in node.children]
        for i, first in enumerate(names):
            before[node.name[:3]].update((first, second) for second in names[i + 1 :])
    for node in package.root.walk():
        names = [c.name for c in node.children]
        for first, second in zip(names, names[1:]):
            if (first, second) not in before[node.name[:3]]:
                say(f"LIST {node.name!r}: {first!r} before {second!r} is not in the reference")

    # Object arguments and the members of their style texts.
    arguments_of, members_of = defaultdict(set), defaultdict(list)
    layers = defaultdict(set)
    for node, kind, arguments in objects(reference):
        arguments_of[kind].add(frozenset(arguments))
        members_of[kind].append(key_tree(style(arguments[STYLE])) if STYLE in arguments else None)
    for node in reference.root.all("layr"):
        kind, arguments = loda(node.child("lgob").child("loda").data)
        layers[kind].add((frozenset(arguments), node.child("flgs").data))
    for node, kind, arguments in objects(package):
        if frozenset(arguments) not in arguments_of[kind]:
            say(f"object kind {kind}: arguments {sorted(arguments)}, the reference has {[sorted(a) for a in arguments_of[kind]][:3]}")
        if STYLE in arguments and key_tree(style(arguments[STYLE])) not in members_of[kind]:
            say(f"object kind {kind}: a style text with members the reference does not have together")
        if kind in (CURVE, TEXT) and len(arguments[COORDINATES]) < 8:
            say(f"object kind {kind}: short coordinates")
    for node in package.root.all("layr"):
        kind, arguments = loda(node.child("lgob").child("loda").data)
        if (frozenset(arguments), node.child("flgs").data) not in layers[kind]:
            say(f"layer kind {kind}: arguments {sorted(arguments)} with flags {node.child('flgs').data.hex()} are not in the reference")

    theirs = [text_record(c.data) for c in reference.root.all("txsm")]
    for chunk in package.root.all("txsm"):
        ours = text_record(chunk.data)
        if ours["head"] != theirs[0]["head"]:
            say("a text record's head differs")
        shapes = [key_tree(p["style"]) for t in theirs for p in t["paragraphs"]]
        for paragraph in ours["paragraphs"]:
            if key_tree(paragraph["style"]) not in shapes:
                say("a paragraph's style has other members than the reference")

    missing = set(reference.zip.namelist()) - set(package.zip.namelist())
    allowed = {"content/data/Bitmaps.dat", "font/fontTable.dat", "embed/embedding0"}
    if missing - allowed:
        say(f"package members missing: {sorted(missing - allowed)}")
    sheets = [json.loads(p.zip.read("styles/document.cdss")) for p in (package, reference)]
    for name, member in compare(sheets[0], sheets[1]):
        say(f"style sheet {name}: {member}")
    return out


def compare(ours, theirs, path=""):
    if isinstance(ours, dict) and isinstance(theirs, dict):
        for name in sorted(ours.keys() | theirs.keys()):
            if name not in ours or name not in theirs:
                yield f"{path}/{name}", "only in ours" if name in ours else "missing"
            else:
                yield from compare(ours[name], theirs[name], f"{path}/{name}")
    elif ours != theirs:
        yield path, f"{ours!r}, the reference has {theirs!r}"


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("ours", type=Path)
    parser.add_argument("--reference", type=Path, required=True)
    options = parser.parse_args()
    files = sorted(options.ours.glob("*.cdr")) if options.ours.is_dir() else [options.ours]
    if not files:
        sys.exit("no .cdr files")
    reference = Package(options.reference)
    failed = False
    for file in files:
        package = Package(file)
        faults, differences = own_faults(package), against(package, reference)
        failed |= bool(faults)
        print(f"{file.name}: {len(list(objects(package)))} objects, {len(faults)} faults, {len(differences)} differences")
        for line in faults:
            print("  FAULT", line)
        for line in differences:
            print("  differs:", line)
    sys.exit(failed)


if __name__ == "__main__":
    main()
