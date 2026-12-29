"""Converts pictures that are printed with inks of their own: duotones, files whose channels are an ink each, inks beside the
usual four, and TIFFs that name theirs. The PDFs are read with pypdf and drawn by MuPDF and PDFium, and the looks are
compared with paper that is covered by dots of each ink, counted here once more.

Needs ffmpeg and ffprobe on the PATH.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
import io
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np
import pymupdf
import pypdf
import pypdfium2
from PIL import Image, ImageCms
from skimage.color import deltaE_ciede2000, rgb2lab

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402

WIDTH, HEIGHT = 240, 160
DOWN, ACROSS = np.mgrid[:HEIGHT, :WIDTH]
SLOPE = ACROSS / (WIDTH - 1)
RISE = DOWN / (HEIGHT - 1)
COATED = (HERE.parent / "core/src/coated.icc").read_bytes()
GREY, COLOURS, INKS, ALONE, DUOTONE = 1, 3, 4, 7, 8
SPOT, SELECTION = 2, 1
SCREEN = "its own inks became screen colours"
# In CIEDE2000, where 1 is hardly seen.
UNSEEN = 1.5
NONE = 65535
# As a file holds them: a kind (0 red, green and blue; 2 inks, with the most for none; 3 the number in a book of colours) and
# four numbers. Then their light.
ORANGE = (0, 65535, 32768, 0, 0), (1.0, 0.2140, 0.0)
BLUE = (0, 6554, 13107, 52429, 0), (0.0100, 0.0331, 0.6038)
BOOK = tuple(struct.unpack(">5H", struct.pack(">H", 3) + b"  151C\0\0"))


def light(number):
    return np.where(number <= 0.04045, number / 12.92, ((number + 0.055) / 1.055) ** 2.4)


def shown(light):
    return np.where(light <= 0.0031308, light * 12.92, 1.055 * np.maximum(light, 1e-9) ** (1 / 2.4) - 0.055)


def printed(below, *inks):
    """Light from below through inks of (share, light, how solid); half of an ink covers seven tenths of the paper."""
    out = np.broadcast_to(np.asarray(below, float), (HEIGHT, WIDTH, 3)).copy()
    for share, own, solid in inks:
        share = (share + 0.8 * share * (1 - share))[..., None]
        out = out * (1 - share) + share * np.asarray(own) * (solid + (1 - solid) * out)
    return shown(out)


def usual(*inks):
    """What the usual four look like on coated paper, by LittleCMS."""
    dots = np.round(np.dstack([np.broadcast_to(ink, (HEIGHT, WIDTH)) for ink in inks]) * 255).astype(np.uint8)
    way = ImageCms.buildTransform(
        ImageCms.ImageCmsProfile(io.BytesIO(COATED)), ImageCms.createProfile("sRGB"), "CMYK", "RGB", 1, 0x140 | 0x2000)
    return np.asarray(ImageCms.applyTransform(Image.frombytes("CMYK", (WIDTH, HEIGHT), dots.tobytes()), way)) / 255


def piece(number, body):
    return b"8BIM" + struct.pack(">HHI", number, 0, len(body)) + body + bytes(len(body) % 2)


def channels_told(told, is_old=False):
    """Of each (name, colour, how solid in percent, kind)."""
    entries = [struct.pack(">5HHB", *colour, solid, kind) for _, colour, solid, kind in told]
    names = b"".join(struct.pack(">I", len(name) + 1) + name.encode("utf-16-be") + b"\0\0" for name, *_ in told)
    short = b"".join(bytes((len(name),)) + name.encode("latin-1", "replace") for name, *_ in told)
    if is_old:
        return piece(1006, short) + piece(1007, b"".join(entry + b"\0" for entry in entries))
    return piece(1006, short) + piece(1045, names) + piece(1077, struct.pack(">I", 1) + b"".join(entries))


def small_picture(look):
    """The preview that Photoshop keeps for lists of files."""
    file = io.BytesIO()
    picture = Image.fromarray(np.round(look * 255).astype(np.uint8)).resize((160, 107), Image.Resampling.BOX)
    picture.save(file, "JPEG", quality=90)
    body = file.getvalue()
    return piece(1036, struct.pack(">6I2H", 1, 160, 107, 480, 480 * 107, len(body), 24, 1) + body)


def photoshop(mode, planes, bits=8, notes=b"", table=b"", big=False, has_picture=True, layer=None):
    """`planes` as the file holds them: all light, or no ink, is 1. A `layer` holds the colours of the picture alone."""
    long, most = ">Q" if big else ">I", 2**bits - 1
    packed = [np.round(np.broadcast_to(plane, (HEIGHT, WIDTH)) * most).astype(f">u{bits // 8}").tobytes() for plane in planes]
    layers = b""
    if layer is not None:
        own = [np.round(np.broadcast_to(plane, (HEIGHT, WIDTH)) * most).astype(f">u{bits // 8}").tobytes() for plane in layer]
        channels = b"".join(struct.pack(">hQ" if big else ">hI", at, len(plane) + 2) for at, plane in enumerate(own))
        layers = struct.pack(">h4iH", 1, 0, 0, HEIGHT, WIDTH, len(own)) + channels + b"8BIMnorm" + bytes([255, 0, 0, 0])
        layers += struct.pack(">I", 12) + bytes(12) + b"".join(b"\0\0" + plane for plane in own)
        layers += bytes(-len(layers) % 4)
        layers = struct.pack(long, len(layers)) + layers + bytes(4)
    notes = piece(1057, struct.pack(">IBB", 1, has_picture, 0)) + notes
    head = b"8BPS" + struct.pack(">H6xHIIHH", 1 + big, len(planes), HEIGHT, WIDTH, bits, mode)
    head += struct.pack(">I", len(table)) + table + struct.pack(">I", len(notes)) + notes + struct.pack(long, len(layers)) + layers
    return head + b"\0\0" + b"".join(packed)


def duotone(inks, together=()):
    """Inks of (name, colour, curve of thirteen points in thousandths or -1)."""
    colours = b"".join(struct.pack(">5H", *colour) for _, colour, _ in inks).ljust(40, b"\0")
    names = b"".join((bytes((len(name),)) + name.encode()).ljust(64, b"\0") for name, *_ in inks).ljust(256, b"\0")
    curves = b"".join(struct.pack(">13hH", *curve, 0) for *_, curve in inks).ljust(112, b"\0")
    rest = [dict(together).get(at, (NONE, 0, 0, 0, 0)) for at in range(11)]
    return struct.pack(">HH", 1, len(inks)) + colours + names + curves + struct.pack(">h", 20) + b"".join(
        struct.pack(">5H", *colour) for colour in rest) + bytes(28)


STRAIGHT = [0] + [-1] * 11 + [1000]
HALF = [0] + [-1] * 11 + [500]
BLACK = 2, 65535, 65535, 65535, 0


def tiff(planes, names, notes=b""):
    """Inks that a TIFF names; no ink is 0 there."""
    data = np.round(np.dstack([np.broadcast_to(plane, (HEIGHT, WIDTH)) for plane in planes]) * 255).astype(np.uint8).tobytes()
    told = b"".join(name.encode() + b"\0" for name in names)
    count = len(planes)
    tags = {256: (4, [WIDTH]), 257: (4, [HEIGHT]), 258: (3, [8] * count), 259: (3, [1]), 262: (3, [5]), 273: (4, [8]),
            277: (3, [count]), 278: (4, [HEIGHT]), 279: (4, [len(data)]), 332: (3, [2]), 333: (2, list(told)), 334: (3, [count])}
    if notes:
        tags[34377] = (1, list(notes))
    data += bytes(len(data) % 2)
    first, entries, later = 8 + len(data), b"", b""
    behind = first + 2 + 12 * len(tags) + 4
    for name, (kind, numbers) in sorted(tags.items()):
        body = struct.pack(f"<{len(numbers)}{ {1: 'B', 2: 'B', 3: 'H', 4: 'I'}[kind]}", *numbers)
        place = body.ljust(4, b"\0") if len(body) <= 4 else struct.pack("<I", behind + len(later))
        entries += struct.pack("<HHI", name, kind, len(numbers)) + place
        later += b"" if len(body) <= 4 else body + bytes(len(body) % 2)
    return b"II*\0" + struct.pack("<I", first) + data + struct.pack("<H", len(tags)) + entries + bytes(4) + later


def apart(one, other):
    return np.percentile(deltaE_ciede2000(rgb2lab(np.clip(one, 0, 1)), rgb2lab(np.clip(other, 0, 1))), 99)


class InksOfItsOwn(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.exe = build()
        cls.place = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        cls.folder = Path(cls.place.name)

    @classmethod
    def tearDownClass(cls):
        cls.place.cleanup()

    def made(self, name, data, to):
        (self.folder / name).write_bytes(data)
        out = Path(tempfile.mkdtemp(dir=self.folder))
        done = subprocess.run(
            [self.exe, self.folder / name, out, "--to", to], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        return out / f"{Path(name).stem}.{to}", done.stdout

    def seen(self, name, data, wanted, told=SCREEN, unseen=UNSEEN):
        made, said = self.made(name, data, "png")
        self.assertIn(told, said)
        with Image.open(made) as picture:
            view = np.asarray(picture.convert("RGB")) / 255
        self.assertLess(apart(view, wanted), unseen, name)
        return view

    def in_a_pdf(self, name, data):
        """The names of the inks, their shares, how two programs draw the page, and what was said."""
        made, said = self.made(name, data, "pdf")
        self.assertNotIn(SCREEN, said)
        image = next(iter(pypdf.PdfReader(made).pages[0]["/Resources"]["/XObject"].values())).get_object()
        space, table = image["/ColorSpace"], None
        if space[0] == "/Indexed":
            space, table = space[1].get_object(), space[3]
            table = np.frombuffer(table if isinstance(table, bytes) else table.original_bytes, np.uint8)
        names = {"/DeviceN": lambda: list(space[1]), "/Separation": lambda: [space[1]]}.get(space[0], lambda: [str(space)])()
        dots = np.frombuffer(image.get_data(), f">u{image['/BitsPerComponent'] // 8}")
        dots = dots.reshape(HEIGHT, WIDTH, -1)
        if table is not None:
            dots = table.reshape(256, -1)[dots[..., 0]]
        views = []
        with pymupdf.open(made) as pdf:
            page = pdf[0]
            view = page.get_pixmap(matrix=pymupdf.Matrix(WIDTH / page.rect.width, HEIGHT / page.rect.height))
            views.append(np.frombuffer(view.samples, np.uint8).reshape(view.height, view.width, -1)[:HEIGHT, :WIDTH, :3] / 255)
        pdf = pypdfium2.PdfDocument(made)
        views.append(np.asarray(pdf[0].render(scale=WIDTH / pdf[0].get_width()).to_pil().convert("RGB"))[:HEIGHT, :WIDTH] / 255)
        pdf.close()
        return names, dots / np.iinfo(dots.dtype).max, views, said

    def test_a_duotone_keeps_its_inks(self):
        file = photoshop(DUOTONE, [SLOPE], table=duotone([("PANTONE Orange", ORANGE[0], STRAIGHT), ("Night (blue)", BLUE[0], HALF)]))
        wanted = printed([1, 1, 1], (1 - SLOPE, ORANGE[1], 0), ((1 - SLOPE) / 2, BLUE[1], 0))
        self.seen("two.psd", file, wanted)
        names, shares, views, said = self.in_a_pdf("two.psd", file)
        self.assertEqual(names, ["/PANTONE Orange", "/Night (blue)"])
        self.assertLess(np.abs(shares - np.dstack([1 - SLOPE, (1 - SLOPE) / 2])).max(), 0.006)
        for view in views:
            self.assertLess(apart(view, wanted), 2.5)
        self.assertNotIn("grey", said)

    def test_black_alone_looks_as_black_ink_does(self):
        file = photoshop(DUOTONE, [SLOPE], table=duotone([("Black", BLACK, STRAIGHT)]))
        self.seen("one.psd", file, usual(0, 0, 0, 1 - SLOPE), told="its layers became one picture")
        names, shares, *_ = self.in_a_pdf("one.psd", file)
        self.assertLess(np.abs(shares[..., -1] - (1 - SLOPE)).max(), 0.006)

    def test_what_inks_look_like_together_is_kept(self):
        file = photoshop(DUOTONE, [SLOPE], table=duotone(
            [("One", ORANGE[0], STRAIGHT), ("Two", BLUE[0], STRAIGHT)], {0: (0, 0, 65535, 0, 0)}))
        view = self.seen("together.psd", file, np.broadcast_to([0, 1, 0], (HEIGHT, WIDTH, 3)), unseen=120)
        self.assertLess(np.abs(view[5, 0] - [0, 1, 0]).max(), 0.02)

    def test_an_ink_of_a_book_is_found_in_the_small_picture(self):
        wanted = printed([1, 1, 1], (1 - SLOPE, ORANGE[1], 0), ((1 - SLOPE) / 2, BLUE[1], 0))
        table = duotone([("PANTONE 151 C", BOOK, STRAIGHT), ("Night", BLUE[0], HALF)])
        told = "the file does not tell the colour of its ink PANTONE 151 C, so it can look different"
        self.seen("book.psd", photoshop(DUOTONE, [SLOPE], notes=small_picture(wanted), table=table), wanted, told, 3)
        # Without one it looks like black, and the PDF has the ink all the same.
        names, _, _, said = self.in_a_pdf("bare.psd", photoshop(DUOTONE, [SLOPE], table=table))
        self.assertEqual(names, ["/PANTONE 151 C", "/Night"])
        self.assertIn(told, said)

    def test_channels_that_are_an_ink_each(self):
        inks = [("Kırmızı", ORANGE[0], 0, SPOT), ("Night", BLUE[0], 60, SPOT)]
        wanted = printed([1, 1, 1], (SLOPE, ORANGE[1], 0), (RISE, BLUE[1], 0.6))
        for bits in (8, 16):
            for big in (False, True):
                with self.subTest(f"{bits} bits, large {big}"):
                    file = photoshop(ALONE, [1 - SLOPE, 1 - RISE], bits, channels_told(inks), big=big)
                    name = "alone.psb" if big else "alone.psd"
                    self.seen(name, file, wanted)
                    names, shares, views, _ = self.in_a_pdf(name, file)
                    self.assertEqual((names[1], len(names)), ("/Night", 2))
                    self.assertLess(np.abs(shares - np.dstack([SLOPE, RISE])).max(), 0.003)
                    for view in views:
                        self.assertLess(apart(view, wanted), 2.5)

    def test_channels_of_the_usual_inks_are_those(self):
        cyan, yellow = (2, 0, 65535, 65535, 65535), (2, 65535, 65535, 0, 65535)
        file = photoshop(ALONE, [1 - RISE, 1 - SLOPE], notes=channels_told([("Yellow", yellow, 0, SPOT), ("Cyan", cyan, 0, SPOT)]))
        wanted = usual(SLOPE, 0, RISE, 0)
        self.seen("some.psd", file, wanted, told="its layers became one picture")
        names, shares, *_ = self.in_a_pdf("some.psd", file)
        self.assertEqual(names, ["/DeviceCMYK"])
        self.assertLess(np.abs(shares - np.dstack([SLOPE, SLOPE * 0, RISE, SLOPE * 0])).max(), 0.003)
        # Nothing is told of them: then they are the usual ones in their order.
        self.seen("untold.psd", photoshop(ALONE, [1 - SLOPE, 1 - RISE, 1]), usual(SLOPE, RISE, 0, 0), "one picture")

    def test_an_ink_beside_the_usual_colours(self):
        spot = np.where(ACROSS // 40 % 2 == 0, RISE, 0)
        told = channels_told([("Mask", (0, 65535, 0, 0, 0), 50, SELECTION), ("Orange", ORANGE[0], 0, SPOT)])
        base = {
            INKS: ([1 - SLOPE, 1, 1, 1], usual(SLOPE, 0, 0, 0)),
            GREY: ([SLOPE], np.dstack([SLOPE] * 3)),
            COLOURS: ([SLOPE, 1 - RISE, 1], np.dstack([SLOPE, 1 - RISE, SLOPE * 0 + 1])),
        }
        for mode, (planes, below) in base.items():
            for is_old in (False, True):
                with self.subTest(f"mode {mode}, old notes {is_old}"):
                    notes = told if not is_old else channels_told([("Orange", ORANGE[0], 0, SPOT)], True)
                    file = photoshop(mode, planes + ([SLOPE] if not is_old else []) + [1 - spot], notes=notes)
                    wanted = printed(light(below), (spot, ORANGE[1], 0))
                    self.seen("beside.psd", file, wanted)
                    if mode == COLOURS:
                        continue
                    names, shares, views, _ = self.in_a_pdf("beside.psd", file)
                    self.assertEqual(names[-1], "/Orange")
                    self.assertEqual(names[:-1], ["/Cyan", "/Magenta", "/Yellow", "/Black"] if mode == INKS else ["/Black"])
                    self.assertLess(np.abs(shares[..., -1] - spot).max(), 0.003)
                    self.assertLess(apart(views[0][:, 41:79], views[1][:, 41:79]), 12)

    def test_the_ink_is_there_without_the_finished_picture(self):
        spot = np.where(ACROSS > 100, 1.0, 0.0)
        file = photoshop(INKS, [1, 1, 1, 1, 1 - spot], notes=channels_told([("Orange", ORANGE[0], 0, SPOT)]), has_picture=False,
                         layer=[1 - SLOPE, 1, 1, 1])
        self.seen("without.psd", file, printed(light(usual(SLOPE, 0, 0, 0)), (spot, ORANGE[1], 0)))
        self.assertEqual(self.in_a_pdf("without.psd", file)[0][-1], "/Orange")
        self.assertIn("its own ink Orange is not there", self.made("without.psd", file, "cdr")[1])

    def test_a_drawing_shows_the_look(self):
        file = photoshop(ALONE, [1 - SLOPE], notes=channels_told([("Orange", ORANGE[0], 0, SPOT)]))
        made, said = self.made("drawing.psd", file, "cdr")
        self.assertIn(SCREEN, said)
        self.assertGreater(made.stat().st_size, 1000)

    def test_a_tiff_names_its_inks(self):
        file = tiff([SLOPE, RISE], ["Cyan", "Silver 877"])
        told = "the file does not tell the colour of its ink Silver 877"
        self.made("named.tif", file, "png")
        names, shares, _, said = self.in_a_pdf("named.tif", file)
        self.assertEqual(names, ["/Cyan", "/Silver 877"])
        self.assertIn(told, said)
        self.assertLess(np.abs(shares - np.dstack([SLOPE, RISE])).max(), 0.003)
        notes = channels_told([("Orange", ORANGE[0], 0, SPOT), ("Night", BLUE[0], 0, SPOT)])
        self.seen("noted.tif", tiff([SLOPE, RISE], ["a", "b"], notes), printed([1, 1, 1], (SLOPE, ORANGE[1], 0), (RISE, BLUE[1], 0)))


if __name__ == "__main__":
    unittest.main()
