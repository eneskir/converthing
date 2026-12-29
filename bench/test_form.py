"""Gives photos the size, weight and kind that real forms ask for, and measures the results with another program.

Needs ffmpeg and ffprobe on the PATH.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
from PIL import Image

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from heic_make import write_heic  # noqa: E402
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402
from test_fit import grainy  # noqa: E402
from test_pictures import WIDE, notes  # noqa: E402

RED, GREEN, BLUE = (220, 30, 30), (30, 200, 30), (30, 30, 220)
# The rules, the size of the result, its least and most bytes, and its kind.
FORMS = {
    "visa": ("600x600 pixels, JPEG, less than or equal to 240 kB", (600, 600), 0, 240_000, "JPEG"),
    "exam": ("Dimensions 200 x 230 pixels (preferred)\nSize of file should be between 20kb–50 kb", (200, 230), 20_000, 50_000, "JPEG"),
    "signature": ("140 x 60 pixels, 10 KB to 20 KB", (140, 60), 10_000, 20_000, "JPEG"),
    "school": ("133x171 piksel, 20-150 KB", (133, 171), 20_000, 150_000, "JPEG"),
    "university": ("750x960 piksel, maksimum 500 KB", (750, 960), 0, 500_000, "JPEG"),
    "narrow": ("600x800 piksel, maksimum 50KB, JPEG formatı", (600, 800), 0, 50_000, "JPEG"),
    "drawing": ("300x300 px, PNG, en fazla 300 KB", (300, 300), 0, 300_000, "PNG"),
}


def stripes(width, height):
    """Three stripes across the longer side: what is left of the outer ones shows where the picture was cut."""
    picture = np.zeros((height, width, 3), np.uint8)
    place = np.arange(max(width, height)) * 3 // max(width, height)
    colours = np.array([RED, GREEN, BLUE], np.uint8)[place]
    picture[:] = colours[None, :] if width > height else colours[:, None]
    return picture


class FormTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.samples = Path(folder.name)
        photo = grainy(1500, 2000)
        Image.fromarray(photo).save(cls.samples / "photo.jpg", quality=95, exif=notes(1), icc_profile=WIDE)
        Image.fromarray(np.rot90(photo)).save(cls.samples / "turned.jpg", quality=95, exif=notes(6))
        write_heic(cls.samples / "phone.heic", np.rot90(grainy(750, 1000)).copy(), quarter_turns=3)
        Image.fromarray(stripes(300, 900)).save(cls.samples / "tall.png")
        Image.fromarray(stripes(900, 300)).save(cls.samples / "wide.png")

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.output = Path(folder.name)

    def ask(self, source, rules, name="out", *more):
        words = [self.program, self.samples / source, self.output / name, "--form", rules, *more]
        return subprocess.run(words, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

    def made(self, source, rules, name="out", *more):
        run = self.ask(source, rules, name, *more)
        self.assertEqual(run.returncode, 0, run.stderr)
        files = list((self.output / name).iterdir())
        self.assertEqual(len(files), 1, files)
        return run.stdout, files[0]

    def test_every_form_gets_exactly_what_it_asks_for(self):
        sources = ("photo.jpg", "turned.jpg", "phone.heic", "wide.png")
        jobs = [(source, form) for source in sources for form in FORMS]
        with ThreadPoolExecutor(4) as pool:
            results = list(pool.map(lambda job: self.made(job[0], FORMS[job[1]][0], "-".join(job)), jobs))
        for (source, form), (said, path) in zip(jobs, results):
            _, size, least, most, kind = FORMS[form]
            with self.subTest(source=source, form=form, bytes=path.stat().st_size), Image.open(path) as result:
                result.load()
                self.assertEqual((result.size, result.format), (size, kind))
                self.assertGreaterEqual(path.stat().st_size, least)
                self.assertLessEqual(path.stat().st_size, most)
                self.assertIn(f"kept: width {size[0]}: {size[0]}", said)
                self.assertNotIn("NOT KEPT", said)
                self.assertEqual(len(result.getexif()), 0)

    def test_a_turned_photo_looks_like_the_straight_one(self):
        rules = "300x400 px, JPG"
        straight, turned = (np.asarray(Image.open(self.made(name, rules, name)[1]).convert("RGB")).astype(int) for name in ("photo.jpg", "turned.jpg"))
        self.assertLess(np.abs(straight - turned).mean(), 3)

    def test_the_middle_stays_and_less_is_cut_above_than_below(self):
        said, path = self.made("wide.png", "300x300 px", "wide")
        wide = np.asarray(Image.open(path).convert("RGB")).astype(int)
        self.assertLess(np.abs(wide[:, 5:-5] - GREEN).max(), 40)
        self.assertIn("67 % of its width was cut off, half on each side", said)
        said, path = self.made("tall.png", "300x600 px", "tall")
        tall = np.asarray(Image.open(path).convert("RGB")).astype(int)
        red, blue = ((np.abs(tall - colour).max(axis=2) < 60).all(axis=1).sum() for colour in (RED, BLUE))
        self.assertAlmostEqual(red, 200, delta=4)
        self.assertAlmostEqual(blue, 100, delta=4)
        self.assertIn("34 % of its height was cut off, most of it below", said)

    def test_the_part_somebody_chose_is_what_the_form_gets(self):
        """Each third of the stripes, and the same part of a turned photo as of the straight one."""
        def part(source, name, area):
            said, path = self.made(source, "300x300 px, PNG", name, "--area", area)
            self.assertNotIn("cut off", said)
            return np.asarray(Image.open(path).convert("RGB")).astype(int)

        for place, colour in enumerate((RED, GREEN, BLUE)):
            with self.subTest(colour=colour):
                picture = part("wide.png", f"stripe-{place}", f"{place * 100 / 3},0,{100 / 3},100")
                self.assertEqual(picture.shape, (300, 300, 3))
                self.assertLessEqual(np.abs(picture[:, 5:-5] - colour).max(), 8)
        straight, turned = (part(name, name, "40,50,20,15") for name in ("photo.jpg", "turned.jpg"))
        self.assertLess(np.abs(straight - turned).mean(), 4)
        self.assertGreater(np.abs(straight - part("photo.jpg", "elsewhere", "10,10,20,15")).mean(), 10)

    def test_a_picture_is_cut_and_gets_its_size_in_every_format(self):
        # Both areas have the shape of the size that is asked for.
        for source, area in (("wide.png", "0,20,33.3,60"), ("phone.heic", "0,20,40,18")):
            for ending in ("jpg", "png", "webp", "avif", "gif", "tif", "bmp"):
                with self.subTest(source=source, ending=ending):
                    said, path = self.made(source, "200x120 px", f"{source}-{ending}", "--area", area, "--to", ending)
                    self.assertEqual(path.suffix, f".{ending}")
                    self.assertNotIn("cut off", said)
                    with Image.open(path) as result:
                        self.assertEqual(result.size, (200, 120))
                        if source == "wide.png":
                            self.assertLess(np.abs(np.asarray(result.convert("RGB")).astype(int)[:, 5:-5] - RED).max(), 40)

    def test_every_picture_of_a_moving_one_is_cut(self):
        moving = [Image.fromarray(np.roll(stripes(900, 300), 300 * step, axis=1)) for step in range(3)]
        moving[0].save(self.samples / "moving.gif", save_all=True, append_images=moving[1:], duration=200, loop=0)
        for ending in ("gif", "webp"):
            with self.subTest(ending=ending):
                _, path = self.made("moving.gif", "200x120 px", f"moving-{ending}", "--area", "0,20,33.3,60", "--to", ending)
                with Image.open(path) as result:
                    self.assertEqual((result.size, result.n_frames), ((200, 120), 3))
                    seen = []
                    for step in range(3):
                        result.seek(step)
                        seen.append(np.asarray(result.convert("RGB")).astype(int)[:, 5:-5].mean(axis=(0, 1)))
                for one, other in ((0, 1), (1, 2), (0, 2)):
                    self.assertGreater(np.abs(seen[one] - seen[other]).max(), 60)

    def test_where_the_form_leaves_room_nothing_is_cut(self):
        said, path = self.made("photo.jpg", "between 715 x 1000 and 2000 x 2800 pixels, 4 MB or less")
        self.assertEqual(Image.open(path).size, (1500, 2000))
        self.assertNotIn("cut off", said)
        said, path = self.made("photo.jpg", "at least 300 by 400 pixels, no more than 60 KB", "light")
        with Image.open(path) as result:
            self.assertGreaterEqual(result.size[0], 300)
            self.assertAlmostEqual(result.size[0] / result.size[1], 0.75, delta=0.01)
        self.assertLessEqual(path.stat().st_size, 60_000)

    def test_paper_sizes_are_written_with_their_density(self):
        for kind in ("JPG", "PNG"):
            _, path = self.made("photo.jpg", f"35 x 45 mm, 300 dpi, {kind}", kind)
            with Image.open(path) as result:
                self.assertEqual(result.size, (413, 531))
                self.assertAlmostEqual(result.info["dpi"][0], 300, delta=0.1)

    def test_a_small_photo_is_enlarged_and_that_is_told(self):
        said, _ = self.made("tall.png", "600x600 px")
        self.assertIn("it was enlarged and can look soft: it had 300 x 900 dots", said)

    def test_what_cannot_be_kept_leaves_no_file(self):
        run = self.ask("photo.jpg", "2000x2000 px, at most 5 KB")
        self.assertEqual(run.returncode, 1)
        self.assertIn("it cannot get that small", run.stderr)
        run = self.ask("photo.jpg", "300x300 px, PNG, at least 900 KB")
        self.assertEqual(run.returncode, 1)
        self.assertIn("the form asks for more than could be kept", run.stderr)
        self.assertEqual([path for path in self.output.rglob("*") if path.is_file()], [])

    def test_what_was_not_understood_is_told(self):
        run = self.ask("photo.jpg", "600x600 px, taken in the last 6 months")
        self.assertIn("not understood: taken in the last 6 months", run.stderr)
        self.assertEqual(run.returncode, 0)
        run = self.ask("photo.jpg", "a nice picture of you", "none")
        self.assertEqual(run.returncode, 1)


if __name__ == "__main__":
    unittest.main()
