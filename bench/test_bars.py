"""Numbers and texts become bar codes that other readers read, and bar codes in pictures are read: straight, turned, small,
blurred and in a bad light. ReportLab draws the codes to be read, and OpenCV reads those of goods that are written here.

Needs ffmpeg on the PATH.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""

from __future__ import annotations

import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import cv2
import numpy as np
import pymupdf
from PIL import Image, ImageFilter
from reportlab.graphics import renderPDF
from reportlab.graphics.barcode import createBarcodeDrawing
from reportlab.graphics.shapes import Drawing

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

GOODS = {"4006381333931": "4006381333931", "96385074": "96385074", "036000291452": "0036000291452"}


def drawn(name: str, value: str, dots: int = 300, **more: object) -> Image.Image:
    """A code on white paper, as large as on a parcel."""
    code = createBarcodeDrawing(name, value=value, barHeight=50, **more)
    page = Drawing(code.width + 80, code.height + 80)
    code.translate(40, 40)
    page.add(code)
    with pymupdf.open("pdf", renderPDF.drawToString(page)) as paper:
        shown = paper[0].get_pixmap(dpi=dots, colorspace=pymupdf.csGRAY)
    return Image.frombytes("L", (shown.width, shown.height), shown.samples)


class Bars(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.converter = build()

    def setUp(self) -> None:
        room = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(room.cleanup)
        self.room = Path(room.name)

    def run_program(self, *said: object) -> subprocess.CompletedProcess[str]:
        done = subprocess.run([self.converter, *map(str, said), "--overwrite"], capture_output=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertNotEqual(done.returncode, PANIC, done.stderr)
        return done

    def read(self, picture: Image.Image) -> list[str]:
        source = self.room / "code.png"
        picture.save(source)
        done = self.run_program(source, self.room / "read", "--qr", "--to", "txt")
        return (self.room / "read" / "code.txt").read_text(encoding="utf-8").splitlines() if done.returncode == 0 else []

    def write(self, text: str, ending: str) -> Path:
        source = self.room / "say.txt"
        source.write_text(text, encoding="utf-8")
        done = self.run_program(source, self.room / "made", "--bars", "--to", ending)
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        return self.room / "made" / f"say.{ending}"

    def test_codes_of_all_usual_sorts_are_read(self) -> None:
        for name, value, wanted, more in [
            ("EAN13", "4006381333931", "4006381333931", {}),
            ("EAN8", "96385074", "96385074", {}),
            ("UPCA", "036000291452", "036000291452", {}),
            ("Code128", "Parcel 00340434161094042557", "Parcel 00340434161094042557", {"barWidth": 1}),
            ("Standard39", "SHELF-42/B", "SHELF-42/B", {"barWidth": 1, "checksum": 0}),
            ("I2of5", "15400141288763", "15400141288763", {"barWidth": 1, "checksum": 0, "bearers": 0}),
        ]:
            with self.subTest(name):
                self.assertIn(wanted, self.read(drawn(name, value, **more)))

    def test_turned_small_blurred_and_dark_ones_are_read(self) -> None:
        code = drawn("EAN13", "4006381333931")
        noise = np.random.default_rng(5).normal(0, 12, (code.height, code.width))
        across = np.linspace(0.35, 1, code.width)
        looks = {
            "upside down": code.rotate(180),
            "on its side": code.rotate(90, expand=True),
            "a little askew": code.rotate(4, expand=True, fillcolor=255),
            "askew": code.rotate(38, expand=True, fillcolor=255, resample=Image.Resampling.BICUBIC),
            "small": code.resize((code.width * 2 // 5, code.height * 2 // 5), Image.Resampling.LANCZOS),
            "blurred": code.filter(ImageFilter.GaussianBlur(2.2)),
            "grainy and in half a shadow": Image.fromarray(np.clip(np.asarray(code) * across * 0.8 + 20 + noise, 0, 255).astype(np.uint8)),
        }
        for name, look in looks.items():
            with self.subTest(name):
                self.assertEqual(self.read(look), ["4006381333931"])

    def test_several_codes_on_a_page_are_told_from_the_top(self) -> None:
        codes = [drawn("EAN13", "4006381333931"), drawn("Code128", "Second 2", barWidth=1), drawn("EAN8", "96385074")]
        page = Image.new("L", (max(code.width for code in codes) + 200, sum(code.height for code in codes) + 100), 255)
        down = 50
        for code in codes:
            page.paste(code, (100, down))
            down += code.height
        self.assertEqual(self.read(page), ["4006381333931", "Second 2", "96385074"])

    def test_what_is_no_code_is_not_read_as_one(self) -> None:
        chance = np.random.default_rng(8)
        stripes = np.repeat(chance.integers(0, 2, (1, 300)), 400, axis=0).repeat(3, axis=1) * 255
        for name, dots in {"stripes": stripes, "noise": chance.integers(0, 256, (200, 300)),
                           "even": np.tile([0, 0, 0, 255, 255, 255], (300, 100))}.items():
            with self.subTest(name):
                self.assertEqual(self.read(Image.fromarray(dots.astype(np.uint8))), [])

    def test_written_codes_are_read_by_another_program(self) -> None:
        reader = cv2.barcode.BarcodeDetector()
        for text, wanted in GOODS.items():
            for ending in ("png", "svg", "pdf"):
                with self.subTest(f"{text} {ending}"):
                    made = self.write(text, ending)
                    if ending == "png":
                        shown = cv2.imread(str(made), cv2.IMREAD_GRAYSCALE)
                    else:
                        with pymupdf.open(made) as paper:
                            dots = paper[0].get_pixmap(dpi=300, colorspace=pymupdf.csGRAY)
                        shown = np.frombuffer(dots.samples, np.uint8).reshape(dots.height, dots.width).copy()
                    # This reader misses bars that are more than a few dots wide.
                    sizes = [cv2.resize(shown, None, fx=part, fy=part, interpolation=cv2.INTER_AREA) for part in (1, 0.5, 0.33, 0.25)]
                    said = {reader.detectAndDecode(size)[0] for size in sizes} - {""}
                    self.assertTrue(said and said <= {wanted, text}, f"{text} as {ending}: {said}")

    def test_written_texts_come_back(self) -> None:
        for text in ("4006381333931", "Shelf 12 / left", "00340434161094042557", "a1B2c3"):
            for ending in ("png", "pdf"):
                with self.subTest(f"{text} {ending}"):
                    made = self.write(text, ending)
                    if ending == "pdf":
                        with pymupdf.open(made) as paper:
                            self.assertEqual("".join(paper[0].get_text().split()), "".join(text.split()))
                            dots = paper[0].get_pixmap(dpi=300)
                        made = self.room / "shown.png"
                        dots.save(made)
                    with Image.open(made) as shown:
                        self.assertEqual(self.read(shown.convert("L")), [text])

    def test_every_bar_lies_on_whole_dots(self) -> None:
        with Image.open(self.write("4006381333931", "png")) as made:
            row = np.asarray(made.convert("L"))[made.height // 3].astype(int)
        self.assertEqual(sorted(set(row.tolist())), [0, 255])
        edges = np.flatnonzero(np.diff(row))
        self.assertEqual({int(width) % 8 for width in np.diff(edges)}, {0})

    def test_what_no_bar_code_holds_is_told(self) -> None:
        for text in ("ğüş", "a" * 81):
            source = self.room / "say.txt"
            source.write_text(text, encoding="utf-8")
            done = self.run_program(source, self.room / "made", "--bars")
            self.assertNotEqual(done.returncode, 0)
            self.assertIn("in a bar code", done.stderr)

    def test_a_mistyped_number_of_goods_is_told(self) -> None:
        for text, is_told in (("4006381333931", False), ("4006381333932", True), ("400638133393", True), ("20261227", False), ("shelf 12", False)):
            with self.subTest(text):
                source = self.room / "goods.txt"
                source.write_text(text, encoding="utf-8")
                done = self.run_program(source, self.room / "made", "--bars")
                self.assertEqual(done.returncode, 0, done.stderr)
                self.assertEqual("does not fit a product number" in done.stdout, is_told, done.stdout)


if __name__ == "__main__":
    unittest.main()
