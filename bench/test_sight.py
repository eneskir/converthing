"""Takes the background out of drawn pictures and enlarges them, and measures what came of it.

Needs ffmpeg and ffprobe on the PATH, and the folder of the networks as CONVERTHING_SIGHT; without it nothing is tested.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np
import pymupdf
from PIL import Image, ImageDraw

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402
from test_pictures import WIDE, notes  # noqa: E402

SIGHT = os.environ.get("CONVERTHING_SIGHT")
WIDTH, HEIGHT = 640, 480
RED = (190, 60, 40)


def jug():
    """A red jug before a light wall, and how much of each dot is the jug."""
    times = 4
    wide, high = WIDTH * times, HEIGHT * times
    share = Image.new("L", (wide, high), 0)
    draw = ImageDraw.Draw(share)
    at = lambda *places: [place * times for place in places]
    draw.ellipse(at(380, 170, 500, 330), fill=255)
    draw.ellipse(at(405, 200, 470, 300), fill=0)
    draw.ellipse(at(210, 150, 430, 420), fill=255)
    draw.rectangle(at(265, 90, 375, 220), fill=255)
    draw.ellipse(at(250, 70, 390, 115), fill=255)
    wall = np.linspace(225, 190, high)[:, None, None] * np.ones((high, wide, 1)) * np.array([1, 1.02, 1.05])
    light = np.linspace(1.25, 0.6, wide)[None, :, None]
    body = np.clip(np.array(RED)[None, None] * light * np.ones((high, wide, 1)), 0, 255)
    shares = np.asarray(share, np.float64)[..., None] / 255
    whole = Image.fromarray((wall * (1 - shares) + body * shares).clip(0, 255).astype(np.uint8))
    ImageDraw.Draw(whole).ellipse(at(300, 78, 345, 108), fill=(70, 20, 14))
    size = (WIDTH, HEIGHT)
    return whole.resize(size, Image.Resampling.LANCZOS), np.asarray(share.resize(size, Image.Resampling.LANCZOS), np.float64) / 255


@unittest.skipUnless(SIGHT, "the networks are not here")
class Sight(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.converter = build()
        cls.work = tempfile.TemporaryDirectory()
        cls.folder = Path(cls.work.name) / "Çizim ığ"
        cls.folder.mkdir()
        cls.picture, cls.share = jug()
        cls.jug = cls.folder / "jug.png"
        cls.picture.save(cls.jug)
        cls.count = 0

    @classmethod
    def tearDownClass(cls):
        cls.work.cleanup()

    def convert(self, path, *words, fails=False, sight=SIGHT, into=None):
        type(self).count += 1
        out = into or self.folder / f"out{self.count}"
        done = subprocess.run([self.converter, path, out, *words], capture_output=True, encoding="utf-8", timeout=HANGS_AFTER,
                              env={**os.environ, "CONVERTHING_SIGHT": str(sight)})
        self.assertEqual(done.returncode != 0, fails, done.stdout + done.stderr)
        self.assertEqual([path for path in out.glob("*") if "part" in path.name], [] if out.exists() else [], "nothing is left behind")
        return out, done.stdout + done.stderr

    def test_only_the_jug_is_left(self):
        out, said = self.convert(self.jug, "--no-background")
        self.assertIn("nothing lost", said)
        made = np.asarray(Image.open(out / "jug.png"), np.float64)
        self.assertEqual(made.shape, (HEIGHT, WIDTH, 4))
        self.assertLess(np.abs(made[..., 3] / 255 - self.share).mean(), 0.01)
        self.assertTrue((made[:60, :150] == 0).all(), "the wall is gone")
        # On black no light line of the wall may stand around it.
        soft = (made[..., 3] > 40) & (made[..., 3] < 215)
        self.assertGreater(soft.sum(), 100)
        self.assertLess(np.median(made[soft][:, 2]), 90, "the wall was light blue, the jug is dark there")

    def test_the_same_in_other_kinds(self):
        photo = self.folder / "photo.jpg"
        self.picture.save(photo, quality=95, exif=notes(1), icc_profile=WIDE)
        out, said = self.convert(photo, "--no-background", "--to", "jpg")
        made = np.asarray(Image.open(out / "photo.jpg").convert("RGB"))
        self.assertGreater(made[:60, :150].min(), 250, "white behind it")
        self.assertIn("see-through places became white", said)
        out, _ = self.convert(photo, "--no-background", "--to", "webp")
        self.assertEqual(Image.open(out / "photo.webp").convert("RGBA").getpixel((20, 20))[3], 0)
        out, _ = self.convert(photo, "--no-background")
        made = Image.open(out / "photo.png")
        self.assertEqual((made.mode, made.info.get("icc_profile")), ("RGBA", WIDE))
        out, _ = self.convert(photo, "--no-background", "--to", "pdf")
        page = pymupdf.open(stream=(out / "photo.pdf").read_bytes())[0]
        seen = page.get_pixmap(alpha=True)
        self.assertEqual(seen.pixel(8, 8)[3], 0)
        out, _ = self.convert(photo, "--no-background", "--under", "60KB", "--to", "png")
        self.assertLessEqual((out / "photo.png").stat().st_size, 60_000)
        self.assertEqual(Image.open(out / "photo.png").convert("RGBA").getpixel((5, 5))[3], 0)

    def test_what_was_seen_through_stays_so(self):
        half = self.picture.convert("RGBA")
        half.paste((0, 0, 0, 0), (0, 0, WIDTH, 200))
        half.save(self.folder / "half.png")
        for words in (["--no-background"], ["--enlarge", "2"]):
            out, _ = self.convert(self.folder / "half.png", *words)
            made = np.asarray(Image.open(out / "half.png"))
            self.assertEqual(made.shape[2], 4)
            rows = made.shape[0] // HEIGHT
            self.assertEqual(made[: 195 * rows, :, 3].max(), 0, words)
            self.assertGreater(made[300 * rows, 320 * rows, 3], 250, words)

    def test_it_becomes_larger_and_stays_the_same(self):
        small = self.folder / "small.png"
        little = self.picture.resize((WIDTH // 4, HEIGHT // 4), Image.Resampling.BOX)
        little.save(small)
        without_card = self.folder / "sight"
        without_card.mkdir()
        for name in ("eye.exe", "onnxruntime.dll", "subject.onnx", "enlarge.onnx"):
            shutil.copy(Path(SIGHT) / name, without_card / name)
        made = {}
        for by, sight in (("card", SIGHT), ("processor", without_card)):
            for times in (2, 4):
                out, said = self.convert(small, "--enlarge", str(times), sight=sight)
                self.assertIn("its fine detail is guessed", said)
                large = Image.open(out / "small.png").convert("RGB")
                self.assertEqual(large.size, (little.width * times, little.height * times))
                back = np.asarray(large.resize(little.size, Image.Resampling.BOX), np.float64)
                self.assertLess(np.abs(back - np.asarray(little)).mean(), 4, (by, times))
                made[by, times] = np.asarray(large, np.float64)
        for times in (2, 4):
            self.assertLess(np.abs(made["card", times] - made["processor", times]).mean(), 3, "both ways draw the same")
        real = np.asarray(self.picture, np.float64)
        usual = np.asarray(little.resize(self.picture.size, Image.Resampling.LANCZOS), np.float64)
        self.assertLess(((made["card", 4] - real) ** 2).mean(), ((usual - real) ** 2).mean(), "nearer to the real one than usual")

    def test_both_at_once_and_into_a_folder_of_many(self):
        many = self.folder / "many"
        many.mkdir()
        self.picture.resize((160, 120), Image.Resampling.BOX).save(many / "one.png")
        self.picture.resize((120, 90), Image.Resampling.BOX).save(many / "two.jpg", quality=95)
        (many / "words.txt").write_text("no picture", encoding="utf-8")
        out, _ = self.convert(many, "--no-background", "--enlarge", "2", "--to", "png")
        self.assertEqual(sorted(path.name for path in out.iterdir()), ["one.png", "two.png"])
        made = Image.open(out / "one.png")
        self.assertEqual((made.mode, made.size, made.getpixel((4, 4))[3]), ("RGBA", (320, 240), 0))

    def test_an_original_is_never_replaced(self):
        beside = self.folder / "beside"
        beside.mkdir()
        shutil.copy(self.jug, beside / "jug.png")
        before = (beside / "jug.png").read_bytes()
        _, said = self.convert(beside / "jug.png", "--no-background", "--overwrite", into=beside, fails=True)
        self.assertIn("already exists", said)
        self.assertEqual((beside / "jug.png").read_bytes(), before)
        self.assertEqual([path.name for path in beside.iterdir()], ["jug.png"])

    def test_it_says_why_it_cannot(self):
        words = self.folder / "words.txt"
        words.write_text("no picture", encoding="utf-8")
        self.convert(words, "--no-background", "--to", "pdf", fails=True)
        steps = [Image.new("RGB", (60, 40), colour) for colour in ("red", "blue")]
        steps[0].save(self.folder / "moves.gif", save_all=True, append_images=steps[1:], duration=100)
        _, said = self.convert(self.folder / "moves.gif", "--enlarge", "2", fails=True)
        self.assertIn("moving picture", said)
        _, said = self.convert(self.jug, "--no-background", sight=self.folder / "nowhere", fails=True)
        self.assertIn("the part that looks at pictures is missing", said)
        Image.new("RGB", (9000, 9000), "white").save(self.folder / "vast.png")
        _, said = self.convert(self.folder / "vast.png", "--enlarge", "2", fails=True)
        self.assertIn("200 million", said)


if __name__ == "__main__":
    unittest.main()
