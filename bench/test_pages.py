"""Draws the pages of PDF and Illustrator files as pictures, and compares them with what MuPDF draws.

Needs ffmpeg and ffprobe on the PATH.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np
import pymupdf
from PIL import Image

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402

RED, BLUE = (1, 0, 0), (0, 0, 1)
SEVERAL = "ığüş 照片"


def write_pdf(path, pages, turn=0, creator="", **more):
    """Every page has a square at its top left and says its number."""
    with pymupdf.open() as file:
        for number, (width, height) in enumerate(pages, 1):
            page = file.new_page(width=width, height=height)
            side = min(width, height) / 4
            page.draw_rect((0, 0, side, side), color=None, fill=RED if number % 2 else BLUE)
            page.insert_text((side, height / 2), f"Page {number}", fontsize=side / 2)
            page.set_rotation(turn)
        file.set_metadata({"creator": creator})
        file.save(path, **more)


def write_excuse(path):
    with pymupdf.open() as file:
        page = file.new_page()
        page.insert_text((40, 60), ["This is an Adobe Illustrator File that was", "saved without PDF Content."])
        file.set_metadata({"creator": "Adobe Illustrator 30.0"})
        file.save(path)


class PagesTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.samples = Path(folder.name)
        write_pdf(cls.samples / "one.pdf", [(300, 200)])
        write_pdf(cls.samples / f"{SEVERAL}.pdf", [(300, 200), (200, 300), (150, 150)])
        write_pdf(cls.samples / "turned.pdf", [(300, 200)], turn=90)
        write_pdf(cls.samples / "poster.pdf", [(6000, 3000)])
        write_pdf(cls.samples / "locked.pdf", [(300, 200)], encryption=pymupdf.PDF_ENCRYPT_AES_256, user_pw="a", owner_pw="b")
        write_pdf(cls.samples / "drawing.ai", [(300, 200)], creator="Adobe Illustrator 30.0")
        write_excuse(cls.samples / "excuse.ai")
        (cls.samples / "cut.pdf").write_bytes((cls.samples / "one.pdf").read_bytes()[:300])

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.output = Path(folder.name) / "out"

    def ask(self, name, ending, *more):
        words = [self.program, self.samples / name, self.output, "--to", ending, *more]
        return subprocess.run(words, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

    def made(self, name, ending, *more):
        run = self.ask(name, ending, *more)
        self.assertEqual(run.returncode, 0, run.stderr)
        return run.stdout

    def assert_page(self, path, source, number, width, height):
        with pymupdf.open(self.samples / source) as file:
            drawn = file[number].get_pixmap(dpi=300)
            expected = np.frombuffer(drawn.samples, np.uint8).reshape(drawn.height, drawn.width, 3).astype(int)
        with Image.open(path) as seen:
            self.assertEqual(seen.size, (round(width / 72 * 300), round(height / 72 * 300)))
            self.assertAlmostEqual(seen.info["dpi"][0], 300, delta=0.5)
            seen = np.asarray(seen.convert("RGB")).astype(int)
        self.assertLess(np.abs(seen - expected[: seen.shape[0], : seen.shape[1]]).mean(), 2)

    def test_one_page_is_one_file(self):
        for ending in ("jpg", "png"):
            with self.subTest(ending):
                self.assertIn("nothing lost", self.made("one.pdf", ending))
                self.assert_page(self.output / f"one.{ending}", "one.pdf", 0, 300, 200)
        self.made("one.pdf", "webp")
        self.assertEqual({path.name for path in self.output.iterdir()}, {"one.jpg", "one.png", "one.webp"})

    def test_several_pages_go_into_a_folder(self):
        self.assertIn("nothing lost", self.made(f"{SEVERAL}.pdf", "jpg"))
        folder = self.output / SEVERAL
        self.assertEqual([path.name for path in self.output.iterdir()], [folder.name])
        self.assertEqual({path.name for path in folder.iterdir()}, {f"{SEVERAL}-{number}.jpg" for number in (1, 2, 3)})
        for number, (width, height) in enumerate([(300, 200), (200, 300), (150, 150)]):
            self.assert_page(folder / f"{SEVERAL}-{number + 1}.jpg", f"{SEVERAL}.pdf", number, width, height)

    def test_a_folder_that_is_there_loses_nothing(self):
        folder = self.output / SEVERAL
        folder.mkdir(parents=True)
        (folder / "mine.txt").write_text("mine")
        self.assertIn("already exists", self.ask(f"{SEVERAL}.pdf", "jpg").stderr)
        self.assertEqual([path.name for path in folder.iterdir()], ["mine.txt"])
        for _ in range(2):
            self.made(f"{SEVERAL}.pdf", "jpg", "--overwrite")
        self.assertEqual(len(list(folder.iterdir())), 4)
        self.assertEqual((folder / "mine.txt").read_text(), "mine")
        self.assertEqual([path.name for path in self.output.iterdir()], [folder.name])

    def test_a_turned_page_stands_upright(self):
        self.made("turned.pdf", "png")
        self.assert_page(self.output / "turned.png", "turned.pdf", 0, 200, 300)

    def test_a_drawing_has_no_ground_and_a_page_has(self):
        for name, ending, alpha in (("drawing.ai", "png", 0), ("drawing.ai", "webp", 0), ("drawing.ai", "jpg", 255), ("one.pdf", "png", 255)):
            with self.subTest(name=name, ending=ending):
                said = self.made(name, ending)
                self.assertEqual("its layers became one picture" in said, name.endswith("ai"))
                with Image.open(self.output / f"{Path(name).stem}.{ending}") as seen:
                    self.assertEqual(seen.convert("RGBA").getpixel((seen.width - 5, 5))[3], alpha)

    def test_a_page_becomes_pictures_of_other_kinds(self):
        for ending in ("avif", "tif", "ico"):
            for name in ("one.pdf", "drawing.ai"):
                with self.subTest(ending=ending, name=name):
                    self.made(name, ending, "--overwrite")
                    with Image.open(self.output / f"{Path(name).stem}.{ending}") as picture:
                        self.assertAlmostEqual(picture.width / picture.height, 1.0 if ending == "ico" else 1.5, delta=0.01)
                        self.assertGreaterEqual(picture.width, 256 if ending == "ico" else 1200)
                        dots = np.asarray(picture.convert("RGBA")).astype(int)
                    corner = dots[dots.shape[0] // 2 if ending == "ico" else 20, 20]
                    self.assertEqual(int(corner[3]) == 0 or tuple(corner[:3]) != (0, 0, 0), True)
                    red = (dots[..., 0] > 230) & (dots[..., 1] < 25) & (dots[..., 3] > 250)
                    self.assertGreater(red.mean(), 0.02)

    def test_a_poster_is_drawn_as_fine_as_it_can(self):
        self.assertIn("with 192 dots an inch", self.made("poster.pdf", "png"))
        with Image.open(self.output / "poster.png") as seen:
            self.assertEqual(seen.size, (16000, 8000))

    def test_what_cannot_be_drawn_is_told(self):
        for name, words in (("locked.pdf", "the PDF is protected"), ("excuse.ai", "the drawing is not in the file"), ("cut.pdf", "the file is damaged")):
            with self.subTest(name):
                run = self.ask(name, "jpg")
                self.assertEqual(run.returncode, 1)
                self.assertIn(words, run.stderr)
        self.assertFalse(self.output.exists() and any(self.output.iterdir()))


if __name__ == "__main__":
    unittest.main()
