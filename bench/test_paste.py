"""What was copied becomes a file. The clipboard is a folder here, with one file for each form, so that no test touches the
real one. The pictures are written the ways programs write them, and are compared dot by dot with what was drawn.

Needs ffmpeg on the PATH.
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
from PIL import Image

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

PLAIN, RUNS, MASKS, IN_JPEG, IN_PNG = 0, 1, 3, 4, 5
SRGB = int.from_bytes(b"sRGB", "big")
WIDE, HIGH = 203, 101


def drawn() -> np.ndarray:
    """Slopes of colour, hard edges, and dots at random, with an odd width so that rows need filling."""
    y, x = np.mgrid[:HIGH, :WIDE]
    picture = np.stack([x * 255 // WIDE, y * 255 // HIGH, (x + y) % 256], axis=-1).astype(np.uint8)
    picture[20:40, 30:90] = [255, 0, 0]
    picture[50:60, 10:20] = 0
    picture[70:, 150:] = np.random.default_rng(5).integers(0, 256, (HIGH - 70, WIDE - 150, 3), dtype=np.uint8)
    return picture


def head(length: int, bits: int, packing: int, size: int, colours: int = 0, is_from_the_top: bool = False) -> bytes:
    usual = struct.pack("<IiiHHIIiiII", length, WIDE, -HIGH if is_from_the_top else HIGH, 1, bits, packing, size, 11811, 11811, colours, 0)
    return usual.ljust(length, b"\0")


def rows(dots: np.ndarray, is_from_the_top: bool = False) -> bytes:
    lines = dots if is_from_the_top else dots[::-1]
    return b"".join(line.tobytes().ljust((len(line.tobytes()) + 3) // 4 * 4, b"\0") for line in lines)


def of_24(picture: np.ndarray) -> bytes:
    body = rows(picture[..., ::-1])
    return head(40, 24, PLAIN, len(body)) + body


def of_32(picture: np.ndarray, fourth: int | np.ndarray, is_from_the_top: bool = False) -> bytes:
    dots = np.empty((HIGH, WIDE, 4), np.uint8)
    dots[..., :3], dots[..., 3] = picture[..., ::-1], fourth
    body = rows(dots, is_from_the_top)
    return head(40, 32, PLAIN, len(body), is_from_the_top=is_from_the_top) + body


def v5(picture: np.ndarray, cover: np.ndarray | int, masks_again: bool) -> bytes:
    """With the bits that say how much can be seen, as browsers and Windows itself write it."""
    dots = np.empty((HIGH, WIDE, 4), np.uint8)
    dots[..., :3], dots[..., 3] = picture[..., ::-1], cover
    body = rows(dots)
    masks = struct.pack("<III", 0xFF0000, 0xFF00, 0xFF)
    begin = bytearray(head(124, 32, MASKS, len(body)))
    begin[40:60] = masks + struct.pack("<II", 0xFF000000, SRGB)
    return bytes(begin) + (masks if masks_again else b"") + body


def of_16(picture: np.ndarray) -> tuple[bytes, np.ndarray]:
    red, green, blue = (picture[..., place].astype(np.uint16) for place in range(3))
    packed = (red >> 3) << 11 | (green >> 2) << 5 | blue >> 3
    body = rows(packed.astype("<u2"))
    of = lambda value, most: np.rint(value * 255 / most).astype(np.uint8)  # noqa: E731
    seen = np.stack([of(red >> 3, 31), of(green >> 2, 63), of(blue >> 3, 31)], axis=-1)
    return head(40, 16, MASKS, len(body)) + struct.pack("<III", 0xF800, 0x7E0, 0x1F) + body, seen


def of_a_table(picture: np.ndarray, colours: int, bits: int) -> tuple[bytes, np.ndarray]:
    small = Image.fromarray(picture).quantize(colours, dither=Image.Dither.NONE)
    places = np.asarray(small)
    table = np.array(small.getpalette()[:colours * 3], np.uint8).reshape(-1, 3)
    wide = np.unpackbits(places.astype(np.uint8)[..., None], axis=-1)[..., -bits:].reshape(HIGH, -1)
    body = rows(np.packbits(wide, axis=-1))
    entries = b"".join(bytes([blue, green, red, 0]) for red, green, blue in table)
    return head(40, bits, PLAIN, len(body), len(table)) + entries, table[places], body


def wide(text: str) -> bytes:
    return (text + "\0").encode("utf-16-le")


class Paste(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()

    def setUp(self):
        self.place = tempfile.TemporaryDirectory(prefix="converter-paste-")
        self.addCleanup(self.place.cleanup)
        self.folder = Path(self.place.name) / "İğdır ışık"
        self.folder.mkdir()
        self.times = 0

    def paste(self, to: str, forms: list[tuple[str, bytes]], works: bool = True) -> list[Path]:
        self.times += 1
        clipboard = Path(self.place.name) / f"clipboard {self.times}"
        clipboard.mkdir()
        for place, (name, held) in enumerate(forms, 1):
            (clipboard / f"{place:02} {name}").write_bytes(held)
        before = set(self.folder.iterdir())
        done = subprocess.run([self.program, "paste", self.folder, "--to", to, "--clipboard", clipboard], capture_output=True, text=True,
                              encoding="utf-8", timeout=HANGS_AFTER)
        self.assertNotEqual(done.returncode, PANIC, done.stderr)
        self.assertEqual(done.returncode == 0, works, done.stdout + done.stderr)
        self.told = done.stdout + done.stderr
        return sorted(set(self.folder.iterdir()) - before)

    def seen(self, to: str, forms: list[tuple[str, bytes]]) -> Image.Image:
        [made] = self.paste(to, forms)
        with Image.open(made) as picture:
            picture.load()
            return picture

    def same(self, picture: Image.Image, expected: np.ndarray, message: str):
        got = np.asarray(picture.convert("RGBA" if expected.shape[-1] == 4 else "RGB"))
        self.assertEqual(got.shape, expected.shape, message)
        self.assertTrue(np.array_equal(got, expected), f"{message}: {np.abs(got.astype(int) - expected).max()}")

    def test_every_way_to_write_dots_comes_out_dot_by_dot(self):
        picture = drawn()
        low, of_low = of_16(picture)
        cases = {"24 bits": (of_24(picture), picture), "fourth byte empty": (of_32(picture, 0), picture), "fourth byte full": (of_32(picture, 255), picture),
                 "from the top": (of_32(picture, 0, True), picture), "16 bits": (low, of_low)}
        for colours, bits in [(256, 8), (16, 4), (2, 1)]:
            begin, expected, body = of_a_table(picture, colours, bits)
            cases[f"table of {colours}"] = begin + body, expected
        for name, (dib, expected) in cases.items():
            with self.subTest(name):
                self.same(self.seen("png", [("CF_DIB", dib)]), expected, name)

    def test_what_cannot_be_seen_stays_so(self):
        picture = drawn()
        cover = np.tile(np.arange(WIDE) * 255 // (WIDE - 1), (HIGH, 1)).astype(np.uint8)
        expected = np.dstack([picture, cover])
        for again in (True, False):
            got = np.asarray(self.seen("png", [("CF_DIBV5", v5(picture, cover, again)), ("CF_DIB", of_24(picture))]).convert("RGBA"))
            self.assertTrue(np.array_equal(got[..., 3], cover))
            self.assertTrue(np.array_equal(got[cover > 0], expected[cover > 0]))
        whole = self.seen("png", [("CF_DIBV5", v5(picture, 0, False))])
        self.same(whole, picture, "a program that writes the head and forgets the cover")

    def test_the_whole_picture_is_taken_and_not_the_nearly_whole(self):
        picture = drawn()
        file, poor = io.BytesIO(), io.BytesIO()
        Image.fromarray(picture).save(file, "PNG")
        Image.fromarray(picture).save(poor, "JPEG", quality=20)
        [made] = self.paste("png", [("CF_DIB", of_24(picture // 2)), ("JFIF", poor.getvalue()), ("PNG", file.getvalue() + b"\0" * 40)])
        self.assertEqual(made.read_bytes(), file.getvalue())
        self.same(self.seen("png", [("PNG", file.getvalue()[:-30]), ("JFIF", poor.getvalue()), ("CF_DIB", of_24(picture))]), picture, "a cut PNG")
        [made] = self.paste("jpg", [("JFIF", poor.getvalue())])
        self.assertEqual(made.read_bytes()[:2], b"\xff\xd8")

    def test_a_jpg_looks_like_what_was_copied(self):
        picture = np.asarray(Image.fromarray(drawn()[:70, :150]).resize((WIDE, HIGH), Image.Resampling.BICUBIC))
        got = self.seen("jpg", [("CF_DIB", of_24(picture))])
        self.assertEqual((got.format, got.size), ("JPEG", (WIDE, HIGH)))
        off = np.abs(np.asarray(got.convert("RGB")).astype(int) - picture)
        self.assertLess(off.mean(), 3)
        for picture_of in (got, self.seen("png", [("CF_DIB", of_24(picture))])):
            self.assertEqual([round(dots) for dots in picture_of.info["dpi"]], [300, 300])

    def test_a_large_picture_comes_quickly_and_whole(self):
        global WIDE, HIGH
        usual, (WIDE, HIGH) = (WIDE, HIGH), (5000, 3001)
        try:
            y, x = np.mgrid[:HIGH, :WIDE]
            picture = np.stack([x % 256, y % 256, (x * y) % 256], axis=-1).astype(np.uint8)
            self.same(self.seen("png", [("CF_DIB", of_32(picture, 255))]), picture, "15 megapixels")
        finally:
            WIDE, HIGH = usual

    def test_text_is_the_same_to_the_letter(self):
        text = "Işık, İğne\tşöyle  \r\n照片 👩‍👩‍👧 é e\u0301 \u200f שלום\r\n\r\nson"
        [made] = self.paste("txt", [("HTML Format", b"<b>other</b>"), ("CF_UNICODETEXT", wide(text) + b"\1\2\3\4")])
        self.assertEqual(made.read_bytes().decode("utf-8"), text)
        [second] = self.paste("txt", [("CF_UNICODETEXT", wide("iki"))])
        self.assertEqual((made.name, second.name), ("Text.txt", "Text (2).txt"))
        self.assertEqual(made.read_bytes().decode("utf-8"), text)

    def test_copied_files_become_the_kind_and_keep_their_names(self):
        photos = Path(self.place.name) / "photos"
        photos.mkdir()
        picture = Image.fromarray(drawn())
        picture.save(photos / "çiçek 1.webp", lossless=True)
        picture.save(photos / "b.png")
        names = "".join(f"{photos / name}\0" for name in ("çiçek 1.webp", "b.png"))
        listed = struct.pack("<IiiII", 20, 0, 0, 0, 1) + wide(names)
        made = self.paste("png", [("CF_HDROP", listed)])
        self.assertEqual([one.name for one in made], ["b.png", "çiçek 1.png"])
        for one in made:
            self.same(Image.open(one), drawn(), one.name)
        self.assertEqual(made[0].read_bytes(), (photos / "b.png").read_bytes())
        self.assertEqual(len(list(photos.iterdir())), 2)

    def test_what_cannot_be_pasted_leaves_nothing(self):
        cases = [("png", [("CF_UNICODETEXT", wide("a"))]), ("txt", [("CF_DIB", of_24(drawn()))]), ("jpg", []), ("png", [("CF_DIB", of_24(drawn())[:5000])]),
                 ("png", [("CF_HDROP", struct.pack("<IiiII", 20, 0, 0, 0, 1) + wide("D:/none/gone.png\0"))])]
        for to, forms in cases:
            with self.subTest(to=to, forms=[name for name, _ in forms]):
                self.assertEqual(self.paste(to, forms, works=False), [])
                self.assertIn("not pasted", self.told)


if __name__ == "__main__":
    unittest.main()
