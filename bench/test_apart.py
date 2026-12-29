"""Compares files made here with what became of them, and looks up the difference by itself.

Usage: python -X utf8 -m unittest discover -s bench -p "test_apart.py"   (from the repository root)
"""
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np
from PIL import Image
from reportlab.pdfgen import canvas

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402
from test_playing import ffmpeg  # noqa: E402

WIDE, HIGH, STRONGER = 640, 480, 8


def scene():
    """Hills, a hard edge and grain, so that every kind of loss has something to spoil."""
    y, x = np.mgrid[0:HIGH, 0:WIDE]
    dots = np.stack([x * 255 / WIDE, y * 255 / HIGH, 128 + 100 * np.sin(x / 25) * np.cos(y / 31)], 2)
    dots[100:200, 300:420] = (250, 30, 20)
    dots += np.random.default_rng(5).normal(0, 6, dots.shape)
    return Image.fromarray(dots.clip(0, 255).astype(np.uint8))


def dots(path):
    return np.asarray(Image.open(path).convert("RGB")).astype(int)


class ApartTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.files = Path(folder.name)
        picture = scene()
        picture.save(cls.files / "photo.png")
        # Without coarser colours, which every program fills in its own way.
        picture.save(cls.files / "rough.jpg", quality=40, subsampling=0)
        picture.resize((320, 240), Image.LANCZOS).save(cls.files / "small.png")
        picture.crop((160, 120, 480, 360)).save(cls.files / "part.png")
        picture.transpose(Image.ROTATE_90).save(cls.files / "lying.jpg", quality=95, exif=(b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0"))
        clear = picture.convert("RGBA")
        clear.putalpha(Image.fromarray((np.mgrid[0:HIGH, 0:WIDE][1] * 255 // WIDE).astype(np.uint8)))
        clear.save(cls.files / "clear.png")
        # The picture lies in it dot by dot, not as a JPEG.
        page = canvas.Canvas(str(cls.files / "page.pdf"), pagesize=(WIDE, HIGH))
        page.drawImage(str(cls.files / "photo.png"), 0, 0, WIDE, HIGH)
        page.save()
        film = ["-f", "lavfi", "-i", "testsrc2=size=320x180:rate=25:duration=4", "-c:v", "libx264", "-pix_fmt", "yuv420p"]
        ffmpeg(*film, "-qp", "0", cls.files / "film.mp4")
        ffmpeg("-i", cls.files / "film.mp4", "-crf", "45", cls.files / "rough.webm")
        ffmpeg("-ss", "1", "-i", cls.files / "film.mp4", "-qp", "0", cls.files / "later.mp4")

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.output = Path(folder.name) / "out"

    def compare(self, one, other, *more):
        words = [self.program, "compare", self.files / one, self.files / other, self.output, *map(str, more)]
        run = subprocess.run(words, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(run.returncode, 0, run.stderr)
        return run.stdout, *(dots(self.output / f"{name}.webp") for name in ("original", "result", "difference"))

    def test_the_same_differs_nowhere(self):
        for one, other in (("photo.png", "photo.png"), ("film.mp4", "film.mp4"), ("page.pdf", "page.pdf"), ("clear.png", "clear.png")):
            with self.subTest(one):
                said, _, _, difference = self.compare(one, other)
                self.assertTrue(said.startswith("0.00 % of the dots differ, by at most 0"), said)
                self.assertEqual(difference.max(), 0)

    def test_the_real_result_is_shown_and_the_difference_is_the_true_one(self):
        said, before, after, difference = self.compare("photo.png", "rough.jpg")
        first, second = dots(self.files / "photo.png"), dots(self.files / "rough.jpg")
        np.testing.assert_array_equal(before, first)
        np.testing.assert_allclose(after, second, atol=4)
        np.testing.assert_allclose(difference, (np.abs(before - after) * STRONGER).clip(0, 255), atol=0)
        self.assertGreater(np.abs(before - after).max(), 20)
        self.assertNotIn("brought to the size", said)

    def test_a_part_is_shown_dot_by_dot(self):
        _, before, after, _ = self.compare("photo.png", "rough.jpg", "--view", "25,25,25,25")
        self.assertEqual(before.shape[:2], (120, 160))
        np.testing.assert_array_equal(before, dots(self.files / "photo.png")[120:240, 160:320])
        np.testing.assert_allclose(after, dots(self.files / "rough.jpg")[120:240, 160:320], atol=8)

    def test_other_sizes_and_parts_lie_on_each_other(self):
        said, before, after, _ = self.compare("photo.png", "small.png")
        self.assertIn("brought to the size", said)
        self.assertEqual(before.shape, after.shape)
        self.assertLess(np.abs(before - after).mean(), 3)
        said, before, after, _ = self.compare("photo.png", "part.png", "--area", "25,25,50,50")
        self.assertTrue(said.startswith("0.00 %"), said)
        self.assertNotIn("brought to the size", said)
        np.testing.assert_array_equal(before, after)

    def test_a_photo_that_lies_is_turned(self):
        _, before, after, _ = self.compare("photo.png", "lying.jpg")
        self.assertEqual(before.shape, after.shape)
        self.assertLess(np.abs(before - after).mean(), 6)

    def test_moments_of_videos_are_the_same_moment(self):
        _, before, after, _ = self.compare("film.mp4", "rough.webm", "--at", "2")
        self.assertLess(np.abs(before - after).mean(), 12)
        self.assertGreater(np.abs(before - after).max(), 20)
        said, before, after, _ = self.compare("film.mp4", "later.mp4", "--at", "1.5", "--begins", "1")
        self.assertTrue(said.startswith("0.00 %"), said)

    def test_a_page_is_compared_with_its_picture(self):
        _, before, after, _ = self.compare("page.pdf", "photo.png")
        self.assertEqual(after.shape, (HIGH, WIDE, 3))
        self.assertLess(np.abs(before - after).mean(), 4)

    def test_large_ones_are_shown_smaller(self):
        _, before, after, difference = self.compare("photo.png", "rough.jpg", "--longest", "200")
        self.assertEqual({one.shape for one in (before, after, difference)}, {(150, 200, 3)})

    def test_what_has_no_picture_is_refused(self):
        (self.files / "words.txt").write_text("words")
        for one, other in (("photo.png", "words.txt"), ("photo.png", "missing.png")):
            words = [self.program, "compare", self.files / one, self.files / other, self.output]
            run = subprocess.run(words, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
            self.assertNotEqual(run.returncode, 0)
            self.assertIn("not compared", run.stderr)


if __name__ == "__main__":
    unittest.main()
