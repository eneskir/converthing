"""Converts TIFF, Photoshop and PNG files that hold their dots in every way there is: numbers of any length, fractions, tiles,
Lab, tables, selections, half clear places, and profiles for greys and for the lights of a camera.

Needs ffmpeg and ffprobe on the PATH.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
import io
import struct
import subprocess
import sys
import tempfile
import unittest
import zlib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
import pymupdf
from PIL import Image, ImageCms
from skimage.color import deltaE_ciede2000, rgb2lab

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402

WIDTH, HEIGHT = 240, 120
DOWN, ACROSS = np.mgrid[:HEIGHT, :WIDTH]
COLOURS = np.dstack([ACROSS / (WIDTH - 1), DOWN / (HEIGHT - 1), 1 - ACROSS / (WIDTH - 1)])
GREY = ACROSS / (WIDTH - 1)
SEEN = np.clip((ACROSS - 40) / 100, 0, 1)
SELECTION = np.where(ACROSS < 60, 0.0, 1.0)
CHESS = ((ACROSS // 9 + DOWN // 9) % 2).astype(float)
TABLE = np.random.default_rng(3).integers(0, 256, (256, 3)).astype(np.uint8)
PLACES = (ACROSS // 30 + DOWN // 30 * 8) % 32
# In CIEDE2000, where 1 is hardly seen.
UNSEEN = 1.5
LAYERS = "its layers became one picture"


def light(number):
    return np.where(number <= 0.04045, number / 12.92, ((number + 0.055) / 1.055) ** 2.4)


def lab():
    """The colours as light, red and yellow under the white of paper (D50)."""
    lights = np.array([[0.4360747, 0.3850649, 0.1430804], [0.2225045, 0.7168786, 0.0606169], [0.0139322, 0.0971045, 0.7141733]])
    parts = light(COLOURS) @ lights.T / [0.9642, 1.0, 0.8249]
    parts = np.where(parts > (6 / 29) ** 3, np.cbrt(parts), parts * 841 / 108 + 4 / 29)
    x, y, z = np.moveaxis(parts, 2, 0)
    return np.dstack([116 * y - 16, 500 * (x - y), 200 * (y - z)])


def three(plane):
    return np.repeat(plane[..., None], 3, 2)


def packed(planes, bits, end=">"):
    """Whole numbers of any length, close together in each line."""
    dots = np.dstack(planes)
    values = np.round(dots * (2.0**bits - 1)).astype(np.uint64)
    if bits in (8, 16, 32):
        return values.astype(f"{end}u{bits // 8}").tobytes()
    lines = (values.reshape(len(dots), -1)[..., None] >> np.arange(bits - 1, -1, -1, dtype=np.uint64)) & np.uint64(1)
    return np.packbits(lines.reshape(len(dots), -1).astype(np.uint8), axis=1).tobytes()


def fractions(planes, bits, end=">"):
    return np.dstack(planes).astype(f"{end}f{bits // 8}").tobytes()


def differences(data, step, lines):
    """Each byte told from the one `step` before."""
    rows = np.frombuffer(data, np.uint8).reshape(lines, -1)
    out = rows.copy()
    out[:, step:] = rows[:, step:] - rows[:, :-step]
    return out.tobytes()


def bytes_apart(data, size, lines):
    """The highest bytes of all numbers of a line first."""
    return np.frombuffer(data, np.uint8).reshape(lines, -1, size).swapaxes(1, 2).tobytes()


def tiff(parts, tags, end="<", is_big=False):
    """A TIFF of these parts; `is_big` is the kind for files over 4 GB."""
    sizes = {2: "B", 3: "H", 4: "I", 7: "B", 16: "Q"}
    place = 16 if is_big else 8
    places, data = [], b""
    for part in parts:
        places.append(place + len(data))
        data += part + bytes(len(part) % 2)
    kind = 16 if is_big else 4
    is_tiled = 322 in tags
    tags = {256: (4, [WIDTH]), 257: (4, [HEIGHT]), 259: (3, [1]), 277: (3, [1])} | tags
    tags |= {324 if is_tiled else 273: (kind, places), 325 if is_tiled else 279: (kind, [len(part) for part in parts])}
    if not is_tiled:
        tags.setdefault(278, (4, [HEIGHT]))
    first = place + len(data)
    entry, room = (20, 8) if is_big else (12, 4)
    behind = first + (8 if is_big else 2) + entry * len(tags) + room
    entries, later = b"", b""
    for name, (size, numbers) in sorted(tags.items()):
        body = struct.pack(f"{end}{len(numbers)}{sizes[size]}", *numbers)
        entries += struct.pack(f"{end}HH{'Q' if is_big else 'I'}", name, size, len(numbers))
        entries += body.ljust(room, b"\0") if len(body) <= room else struct.pack(f"{end}{'Q' if is_big else 'I'}", behind + len(later))
        later += b"" if len(body) <= room else body + bytes(len(body) % 2)
    mark = b"II" if end == "<" else b"MM"
    if is_big:
        return mark + struct.pack(f"{end}HHHQ", 43, 8, 0, first) + data + struct.pack(f"{end}Q", len(tags)) + entries + bytes(8) + later
    return mark + struct.pack(f"{end}HI", 42, first) + data + struct.pack(f"{end}H", len(tags)) + entries + bytes(4) + later


def tiles(planes, side, pack):
    """The picture in squares, each filled up with its last dots."""
    dots = np.pad(np.dstack(planes), ((0, -HEIGHT % side), (0, -WIDTH % side), (0, 0)), mode="edge")
    corners = [(y, x) for y in range(0, len(dots), side) for x in range(0, dots.shape[1], side)]
    return [pack([dots[y : y + side, x : x + side]]) for y, x in corners]


def tiffs():
    """Of each name: the file, what it should look like, and how much of it can be seen."""
    colours = [COLOURS[..., i] for i in range(3)]
    out = {}

    def add(name, parts, kind, count, bits, wanted, seen=None, more=None, **options):
        tags = {258: (3, [bits] * count), 262: (3, [kind]), 277: (3, [count])}
        out[f"{name}.tif"] = (tiff(parts, tags | (more or {}), **options), wanted, seen)

    def steps(wanted, bits):
        return np.round(wanted * (2.0**bits - 1)) / (2.0**bits - 1)

    for bits in (1, 2, 4, 6, 8, 10, 12, 14, 16, 32):
        add(f"grey-{bits}", [packed([GREY], bits, "<")], 1, 1, bits, steps(three(GREY), bits))
        if bits > 2:
            add(f"colours-{bits}", [packed(colours, bits, "<")], 2, 3, bits, steps(COLOURS, bits))
    for bits in (16, 32, 64):
        form = {339: (3, [3] * 3)}
        add(f"light-{bits}", [fractions([light(plane) for plane in colours], bits, "<")], 2, 3, bits, COLOURS, more=form)
        add(f"grey-light-{bits}", [fractions([light(GREY)], bits)], 1, 1, bits, three(GREY), more={339: (3, [3])}, end=">")
    add("measured", [fractions([GREY * 900 + 100], 32, "<")], 1, 1, 32, three(GREY), more={339: (3, [3])})
    told = zlib.compress(differences(bytes_apart(fractions([light(plane) for plane in colours], 32), 4, HEIGHT), 3, HEIGHT))
    add("light-differences", [told], 2, 3, 32, COLOURS, more={339: (3, [3] * 3), 317: (3, [3]), 259: (3, [8])})
    add("white-0", [packed([1 - GREY], 8)], 0, 1, 8, three(GREY))
    add("big-end", [packed(colours, 16)], 2, 3, 16, COLOURS, end=">")
    add("planes", [packed([plane], 16, "<") for plane in colours], 2, 3, 16, COLOURS, more={284: (3, [2])})
    add("tiles", tiles(colours, 64, lambda dots: packed(dots, 8)), 2, 3, 8, COLOURS, more={322: (4, [64]), 323: (4, [64])})
    add("tiles-1-bit", tiles([CHESS], 64, lambda dots: packed(dots, 1)), 1, 1, 1, three(CHESS), more={322: (4, [64]), 323: (4, [64])})
    add("big", [packed(colours, 8)], 2, 3, 8, COLOURS, is_big=True)
    add("big-tiles", tiles(colours, 64, lambda dots: packed(dots, 16)), 2, 3, 16, COLOURS, more={322: (4, [64]), 323: (4, [64])}, end=">", is_big=True)
    table = {320: (3, [int(value) * 257 for value in TABLE.T.ravel()])}
    add("table", [PLACES.astype(np.uint8).tobytes()], 3, 1, 8, TABLE[PLACES] / 255, more=table)
    add("table-tiles", tiles([PLACES / 255], 32, lambda dots: packed(dots, 8)), 3, 1, 8, TABLE[PLACES] / 255, more=table | {322: (4, [32]), 323: (4, [32])})
    for bits in (8, 16):
        thinned = [plane * SEEN for plane in colours]
        add(f"clear-{bits}", [packed(colours + [SEEN], bits, "<")], 2, 4, bits, COLOURS, SEEN, {338: (3, [2])})
        add(f"thinned-{bits}", [packed(thinned + [SEEN], bits, "<")], 2, 4, bits, COLOURS, SEEN, {338: (3, [1])})
        add(f"selection-{bits}", [packed(colours + [SELECTION], bits, "<")], 2, 4, bits, COLOURS, None, {338: (3, [0])})
        add(f"clear-selection-{bits}", [packed(colours + [SEEN, SELECTION], bits, "<")], 2, 5, bits, COLOURS, SEEN, {338: (3, [2, 0])})
        add(f"grey-clear-{bits}", [packed([GREY, SEEN], bits, "<")], 1, 2, bits, three(GREY), SEEN, {338: (3, [2])})
        for kind in (8, 9):
            shift = 0 if kind == 8 else 128
            step, whole = (1, 255) if bits == 8 else (256, 65535)
            values = np.dstack([lab()[..., 0] / 100 * whole, (lab()[..., 1:] + shift) * step])
            dots = (np.round(values).astype(np.int64) % (whole + 1)).astype(f"<u{bits // 8}").tobytes()
            add(f"lab-{kind}-{bits}", [dots], kind, 3, bits, COLOURS)
    # Red, green and blue as a JPEG in each tile, apart from the light and not.
    for kind in (2, 6):
        def jpeg(dots):
            file = io.BytesIO()
            picture = Image.fromarray(np.round(dots[0] * 255).astype(np.uint8))
            picture.save(file, "JPEG", quality=98, subsampling=0, **({"keep_rgb": True} if kind == 2 else {}))
            return file.getvalue()

        add(f"jpeg-{kind}", tiles(colours, 64, jpeg), kind, 3, 8, COLOURS, more={322: (4, [64]), 323: (4, [64]), 259: (3, [7])})
    return out


def photoshop(mode, planes, bits=8, clear=None, selection=None, table=b"", is_large=False, way=0, has_picture=True, has_layers=True):
    """A file of one layer and the picture of all of them; half clear dots are mixed with white there."""
    planes = list(planes)
    if clear is not None:
        white = [1, 128 / 255, 128 / 255] if mode == 9 else [1] * 3
        planes = [plane * clear + white[i] * (1 - clear) for i, plane in enumerate(planes)] + [clear]
    if selection is not None:
        planes.append(selection)
    long = ">Q" if is_large else ">I"
    layer = struct.pack(">h4iH", -1 if clear is not None else 1, 0, 0, 0, 0, 0) + b"8BIMnorm" + bytes([255, 0, 0, 0]) + struct.pack(">I", 12) + bytes(12)
    layer += bytes(-len(layer) % 4)
    if mode in (0, 2) or not has_layers:
        layers = b""
    elif bits > 8:
        layers = struct.pack(long, 0) + bytes(4) + b"8BIMLr%d" % bits + struct.pack(long, len(layer)) + layer
    else:
        layers = struct.pack(long, len(layer)) + layer + bytes(4)
    version = b"8BIM" + struct.pack(">HHI", 1057, 0, 6) + struct.pack(">IBB", 1, has_picture, 0)
    head = b"8BPS" + struct.pack(">H6xHIIHH", 1 + is_large, len(planes), HEIGHT, WIDTH, bits, mode)
    head += struct.pack(">I", len(table)) + table + struct.pack(">I", len(version)) + version + struct.pack(long, len(layers)) + layers
    pack = fractions if bits == 32 else packed
    lines = [pack([plane], bits) for plane in planes]
    if way in (2, 3):
        if way == 3:
            size = bits // 8
            if bits == 32:
                lines = [differences(bytes_apart(plane, 4, HEIGHT), 1, HEIGHT) for plane in lines]
            else:
                kind = f">u{size}"
                rows = [np.frombuffer(plane, kind).reshape(HEIGHT, -1) for plane in lines]
                lines = [np.diff(plane, axis=1, prepend=plane[:, :1] * 0).astype(kind).tobytes() for plane in rows]
        return head + struct.pack(">H", way) + zlib.compress(b"".join(lines))
    return head + b"\0\0" + b"".join(lines)


def photoshops():
    colours = [COLOURS[..., i] for i in range(3)]
    lights = [light(plane) for plane in colours]
    parts = [lab()[..., 0] / 100, (lab()[..., 1] + 128) / 255, (lab()[..., 2] + 128) / 255]
    fine = [parts[0], (lab()[..., 1] + 128) * 256 / 65535, (lab()[..., 2] + 128) * 256 / 65535]
    out = {
        "bits.psd": (photoshop(0, [1 - CHESS], 1), three(CHESS), None),
        "table.psd": (photoshop(2, [PLACES / 255], table=TABLE.T.tobytes()), TABLE[PLACES] / 255, None),
        "duotone.psd": (photoshop(8, [GREY], table=bytes(552)), three(GREY), None),
        "light.psd": (photoshop(3, lights, 32), COLOURS, None),
        "light-grey.psd": (photoshop(1, [light(GREY)], 32), three(GREY), None),
        "light-packed.psd": (photoshop(3, lights, 32, way=3), COLOURS, None),
        "packed.psd": (photoshop(3, colours, way=2), COLOURS, None),
        "packed-differences.psd": (photoshop(3, colours, way=3), COLOURS, None),
        "packed-differences-16.psd": (photoshop(3, colours, 16, way=3), COLOURS, None),
        "lab.psd": (photoshop(9, parts), COLOURS, None),
        "lab-16.psd": (photoshop(9, fine, 16), COLOURS, None),
        "lab-clear.psd": (photoshop(9, parts, clear=SEEN), COLOURS, SEEN),
    }
    for is_large in (False, True):
        for bits in (8, 16):
            end = f"{bits}.{'psb' if is_large else 'psd'}"
            out |= {
                f"colours-{end}": (photoshop(3, colours, bits, is_large=is_large), COLOURS, None),
                f"clear-{end}": (photoshop(3, colours, bits, SEEN, is_large=is_large), COLOURS, SEEN),
                f"selection-{end}": (photoshop(3, colours, bits, selection=SELECTION, is_large=is_large), COLOURS, None),
                f"grey-{end}": (photoshop(1, [GREY], bits, is_large=is_large), three(GREY), None),
                f"grey-clear-{end}": (photoshop(1, [GREY], bits, SEEN, is_large=is_large), three(GREY), SEEN),
                f"grey-selection-{end}": (photoshop(1, [GREY], bits, selection=SELECTION, is_large=is_large), three(GREY), None),
            }
    return out


def grey_for_print():
    """A profile for greys that become darker on paper, as Photoshop has them for print."""
    ink = 1 - np.linspace(0, 1, 256)
    steps = np.round((1 - (ink + 0.8 * ink * (1 - ink)) * 0.97) * 65535).astype(">u2").tobytes()
    white = struct.pack(">3i", 63190, 65536, 54061)
    parts = {
        b"desc": b"desc" + bytes(4) + struct.pack(">I", 5) + b"Grey\0" + bytes(79),
        b"cprt": b"text" + bytes(4) + b"none",
        b"wtpt": b"XYZ " + bytes(4) + white,
        b"kTRC": b"curv" + bytes(4) + struct.pack(">I", 256) + steps,
    }
    at, table, body = 132 + 12 * len(parts), struct.pack(">I", len(parts)), b""
    for name, part in parts.items():
        table += name + struct.pack(">II", at + len(body), len(part))
        body += part + bytes(-len(part) % 4)
    head = struct.pack(">I4sI4s4s4s6H4s", at + len(body), b"none", 0x02400000, b"mntr", b"GRAY", b"XYZ ", 2026, 1, 1, 0, 0, 0, b"acsp")
    return head.ljust(68, b"\0") + white + bytes(48) + table + body


def through(profile, picture):
    """What LittleCMS makes of it."""
    way = ImageCms.buildTransform(
        ImageCms.ImageCmsProfile(io.BytesIO(profile)), ImageCms.createProfile("sRGB"), picture.mode, "RGB", 1, 0x140 | 0x2000
    )
    return np.asarray(ImageCms.applyTransform(picture, way)) / 255


def png(planes, colours, more):
    lines = b"".join(b"\0" + line.tobytes() for line in np.round(np.dstack(planes) * 65535).astype(">u2"))

    def piece(name, body):
        return struct.pack(">I", len(body)) + name + body + struct.pack(">I", zlib.crc32(name + body))

    head = piece(b"IHDR", struct.pack(">IIBBBBB", WIDTH, HEIGHT, 16, colours, 0, 0, 0))
    told = b"".join(piece(name, body) for name, body in more.items())
    return b"\x89PNG\r\n\x1a\n" + head + told + piece(b"IDAT", zlib.compress(lines)) + piece(b"IEND", b"")


def matching(numbers, power, corners):
    """Numbers for lights of other corners that look like `COLOURS` where they can."""
    def lights(corners):
        whole = np.array([[x / y, 1, (1 - x - y) / y] for x, y in corners[1:]]).T
        x, y = corners[0]
        return whole * np.linalg.solve(whole, [x / y, 1, (1 - x - y) / y])

    screen = lights([(0.3127, 0.329), (0.64, 0.33), (0.3, 0.6), (0.15, 0.06)])
    mixed = light(numbers) @ np.linalg.solve(lights(corners), screen).T
    return np.clip(mixed, 0, 1) ** (1 / power)


ADOBE = [(0.3127, 0.329), (0.64, 0.33), (0.21, 0.71), (0.15, 0.06)]


def camera_of_adobe():
    """The notes of a camera that was set to Adobe RGB. It names the colours there and nowhere else."""
    def entries(at, *all):
        return struct.pack("<H", len(all)) + b"".join(struct.pack("<HHI", name, size, count) + body for name, size, count, body in all) + bytes(4)

    first = 8
    notes = first + 2 + 12 + 4
    rules = notes + 2 + 24 + 4
    return (
        b"Exif\0\0II*\0" + struct.pack("<I", first)
        + entries(first, (34665, 4, 1, struct.pack("<I", notes)))
        + entries(notes, (40961, 3, 1, struct.pack("<I", 65535)), (40965, 4, 1, struct.pack("<I", rules)))
        + entries(rules, (1, 2, 4, b"R03\0"))
    )


def told_lights():
    """Pictures that tell what their colours are, but not in the usual way."""
    grey = Image.fromarray(np.round(GREY * 255).astype(np.uint8))
    profile = grey_for_print()
    wanted = through(profile, grey)
    out = {}
    for ending, kind in (("jpg", "JPEG"), ("png", "PNG"), ("tif", "TIFF")):
        file = io.BytesIO()
        grey.save(file, kind, icc_profile=profile, **({"quality": 98} if ending == "jpg" else {}))
        out[f"for-print.{ending}"] = (file.getvalue(), wanted, None)
    file = io.BytesIO()
    grey.putalpha(Image.fromarray(np.round(SEEN * 255).astype(np.uint8)))
    grey.save(file, "PNG", icc_profile=profile)
    out["for-print-clear.png"] = (file.getvalue(), wanted, SEEN)
    colours = [COLOURS[..., i] for i in range(3)]
    corners = struct.pack(">8I", *(round(number * 100000) for corner in ADOBE for number in corner))
    adobe = matching(COLOURS, 2.2, ADOBE)
    out["linear.png"] = (png([light(plane) for plane in colours], 2, {b"gAMA": struct.pack(">I", 100000)}), COLOURS, None)
    out["linear-grey.png"] = (png([light(GREY)], 0, {b"gAMA": struct.pack(">I", 100000)}), three(GREY), None)
    out["corners.png"] = (png(list(np.moveaxis(adobe, 2, 0)), 2, {b"gAMA": struct.pack(">I", 45455), b"cHRM": corners}), COLOURS, None)
    out["usual.png"] = (png(colours, 2, {b"gAMA": struct.pack(">I", 45455)}), COLOURS, None)
    file = io.BytesIO()
    Image.fromarray(np.round(adobe * 255).astype(np.uint8)).save(file, "JPEG", quality=98, subsampling=0, exif=camera_of_adobe())
    out["camera.jpg"] = (file.getvalue(), COLOURS, None)
    return out


class DotsOfEveryKind(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.exe = build()
        cls.place = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        cls.folder = Path(cls.place.name)

    @classmethod
    def tearDownClass(cls):
        cls.place.cleanup()

    def run_on(self, name, data, to):
        if not (self.folder / name).exists():
            (self.folder / name).write_bytes(data)
        out = Path(tempfile.mkdtemp(dir=self.folder)) / "made"
        done = subprocess.run(
            [self.exe, self.folder / name, out, "--to", to], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER
        )
        return done, next(out.rglob("*.*"), None)

    def seen(self, path):
        """Its dots as a screen shows them, by the profile it carries."""
        with Image.open(path) as picture:
            if picture.mode.startswith("I"):
                return np.dstack([three(np.asarray(picture) / 65535), np.ones((HEIGHT, WIDTH))])
            view = np.asarray(picture.convert("RGBA")) / 255
            profile = picture.info.get("icc_profile")
            if profile:
                view = np.dstack([through(profile, picture.convert("RGB")), view[..., 3]])
            return view

    def compare(self, files, endings):
        def check(name, to):
            data, wanted, seen = files[name]
            done, made = self.run_on(name, data, to)
            self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
            view = self.seen(made)
            seen = np.ones((HEIGHT, WIDTH)) if seen is None else seen
            # A dot that is hardly there has hardly any steps left.
            there = seen > 0.15
            apart = deltaE_ciede2000(rgb2lab(view[..., :3]), rgb2lab(np.clip(wanted, 0, 1)))[there]
            self.assertLess(np.percentile(apart, 99), 2.5 if to == "webp" or ".jpg" in name or "jpeg" in name else UNSEEN, "colours")
            self.assertLess(np.abs(view[..., 3] - seen).max(), 0.01, "what can be seen through")
            self.assertNotIn("strong colours", done.stdout)
            self.assertEqual(LAYERS in done.stdout, ".ps" in name)

        for name, (data, *_) in files.items():
            (self.folder / name).write_bytes(data)
        with ThreadPoolExecutor(4) as pool:
            jobs = [(name, to, pool.submit(check, name, to)) for name in files for to in endings if not name.endswith(to)]
            for name, to, checked in jobs:
                with self.subTest(f"{name} to {to}"):
                    checked.result()

    def test_every_tiff_looks_as_it_should(self):
        self.compare(tiffs(), ["png"])

    def test_every_photoshop_file_looks_as_it_should(self):
        self.compare(photoshops(), ["png"])

    def test_colours_that_are_told_in_other_ways_are_understood(self):
        self.compare(told_lights(), ["png", "webp", "tif"])
        self.compare({name: file for name, file in told_lights().items() if file[2] is None}, ["bmp"])

    def test_even_light_keeps_its_steps_in_bytes(self):
        for to in ("jpg", "webp", "bmp"):
            with self.subTest(to):
                done, made = self.run_on("linear.png", told_lights()["linear.png"][0], to)
                self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
                self.assertGreater(len(np.unique(np.round(self.seen(made)[..., 0] * 255))), 230)

    def test_pages_of_a_pdf_show_the_same(self):
        chosen = [(tiffs(), ["tiles.tif", "lab-8-16.tif", "light-32.tif", "thinned-8.tif", "tiles-1-bit.tif"]),
                  (photoshops(), ["clear-8.psd", "lab.psd", "grey-16.psb"]), (told_lights(), ["for-print.jpg", "camera.jpg"])]
        for files, names in chosen:
            for name in names:
                with self.subTest(name):
                    data, wanted, seen = files[name]
                    done, made = self.run_on(name, data, "pdf")
                    self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
                    with pymupdf.open(made) as pdf:
                        page = pdf[0]
                        dots = page.get_pixmap(matrix=pymupdf.Matrix(WIDTH / page.rect.width, HEIGHT / page.rect.height))
                    view = np.frombuffer(dots.samples, np.uint8).reshape(dots.height, dots.width, -1)[:HEIGHT, :WIDTH, :3] / 255
                    wanted = wanted if seen is None else wanted * seen[..., None] + 1 - seen[..., None]
                    self.assertLess(np.abs(view - np.clip(wanted, 0, 1)).mean() * 255, 3)

    def test_what_is_lost_is_told(self):
        bright = fractions([light(COLOURS[..., i]) * 3 for i in range(3)], 32, "<")
        file = tiff([bright], {258: (3, [32] * 3), 262: (3, [2]), 277: (3, [3]), 339: (3, [3] * 3)})
        self.assertIn("light brighter than white became white", self.run_on("bright.tif", file, "png")[0].stdout)
        self.assertIn("coloured inks (duotone) became grey", self.run_on("two.psd", photoshops()["duotone.psd"][0], "png")[0].stdout)

    def test_a_file_without_its_picture_shows_its_layers(self):
        white = photoshop(3, [np.ones((HEIGHT, WIDTH))] * 3, has_picture=False)
        done, made = self.run_on("empty-layer.psd", white, "png")
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        with Image.open(made) as picture:
            self.assertEqual((picture.size, picture.convert("RGBA").getextrema()[3]), ((WIDTH, HEIGHT), (0, 0)))

    def test_a_file_with_neither_picture_nor_layers_is_refused(self):
        white = photoshop(3, [np.ones((HEIGHT, WIDTH))] * 3, has_picture=False, has_layers=False)
        done, made = self.run_on("neither.psd", white, "png")
        self.assertEqual(done.returncode, 1)
        self.assertIsNone(made)
        self.assertIn("Maximize Compatibility", done.stdout + done.stderr)

    def test_tiles_that_cannot_be_unpacked_are_refused(self):
        parts = tiles([COLOURS[..., i] for i in range(3)], 64, lambda dots: packed(dots, 8))
        # LERC is a way that is not known here; the others are, but these parts were not packed in them.
        for way in (34887, 34925, 50000):
            with self.subTest(way=way):
                tags = {258: (3, [8] * 3), 262: (3, [2]), 277: (3, [3]), 322: (4, [64]), 323: (4, [64]), 259: (3, [way])}
                done, made = self.run_on(f"odd-{way}.tif", tiff(parts, tags), "png")
                self.assertEqual(done.returncode, 1)
                self.assertIsNone(made)
                self.assertIn("not supported yet", done.stdout + done.stderr)


if __name__ == "__main__":
    unittest.main()
