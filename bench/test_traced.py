"""A picture becomes a drawing: its forms are the true ones between the dots too, and a photo stays one where it can."""

from __future__ import annotations

import io
import math
import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np
import pymupdf
from PIL import Image, ImageDraw

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

KEEP = os.environ.get("KEEP_DRAWINGS")
WIDTH, HEIGHT = 300, 200
FINE = 8
RED, GREEN, BLUE, YELLOW, BLACK = (230, 60, 40), (20, 140, 90), (40, 90, 200), (250, 200, 40), (0, 0, 0)


def scaled(*values: float) -> list[float]:
    return [value * FINE for value in values]


def forms(ground: tuple[int, int, int, int]) -> Image.Image:
    """Eight times as large as the picture that is traced."""
    picture = Image.new("RGBA", (WIDTH * FINE, HEIGHT * FINE), ground)
    pen = ImageDraw.Draw(picture)
    pen.ellipse(scaled(20, 20, 180, 180), fill=RED)
    pen.pieslice(scaled(20, 20, 180, 180), 0, 120, fill=BLUE)
    pen.pieslice(scaled(20, 20, 180, 180), 120, 200, fill=YELLOW)
    pen.ellipse(scaled(70, 70, 130, 130), fill=ground)
    pen.rounded_rectangle(scaled(195.3, 20, 290.6, 80), radius=20 * FINE, fill=GREEN)
    pen.rounded_rectangle(scaled(210, 35, 275, 65), radius=8 * FINE, fill=YELLOW)
    star = [
        (240 + radius * math.sin(math.pi * at / 5), 140 - radius * math.cos(math.pi * at / 5))
        for at, radius in enumerate([42, 17] * 5)
    ]
    pen.polygon([tuple(scaled(*point)) for point in star], fill=BLACK)
    return picture


def small(picture: Image.Image) -> Image.Image:
    dots = np.asarray(picture).astype(float).reshape(HEIGHT, FINE, WIDTH, FINE, 4)
    solid = dots[..., 3:].sum((1, 3))
    colour = (dots[..., :3] * dots[..., 3:]).sum((1, 3)) / np.maximum(solid, 1)
    return Image.fromarray(np.concatenate([colour, solid / FINE**2], -1).round().astype(np.uint8))


def on_white(picture: Image.Image) -> np.ndarray:
    white = Image.new("RGBA", picture.size, "white")
    return np.asarray(Image.alpha_composite(white, picture).convert("RGB")).astype(int)


def drawn(file: Path) -> np.ndarray:
    page = pymupdf.open(stream=file.read_bytes(), filetype="svg")[0]
    zoom = pymupdf.Matrix(WIDTH * FINE / page.rect.width, HEIGHT * FINE / page.rect.height)
    return np.asarray(Image.open(io.BytesIO(page.get_pixmap(matrix=zoom).tobytes("png"))).convert("RGB")).astype(int)


def wrong(one: np.ndarray, other: np.ndarray) -> float:
    """The part of all dots that show another colour, in percent."""
    return float((np.abs(one - other).max(-1) > 40).mean() * 100)


class Traced(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()
        cls.held = tempfile.TemporaryDirectory()
        cls.room = Path(KEEP) / "traced" if KEEP else Path(cls.held.name)
        cls.room.mkdir(exist_ok=True, parents=True)

    @classmethod
    def tearDownClass(cls) -> None:
        cls.held.cleanup()

    def become(self, name: str, kind: str, *more: str) -> tuple[Path, str]:
        command = [self.program, self.room / name, self.room, "--to", kind, "--overwrite", *more]
        done = subprocess.run(command, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertNotEqual(done.returncode, PANIC, done.stderr)
        self.assertEqual(done.returncode, 0, done.stderr)
        return self.room / f"{Path(name).stem}.{kind}", done.stdout

    def test_forms_are_true_between_the_dots_too(self) -> None:
        for name, ground, most, colours in (
            ("soft.png", (255, 255, 255, 255), 0.5, 6),
            ("clear.png", (0, 0, 0, 0), 0.5, 5),
            ("packed.jpg", (255, 255, 255, 255), 1.4, None),
        ):
            with self.subTest(name):
                true = forms(ground)
                picture = small(true)
                (picture.convert("RGB") if name.endswith("jpg") else picture).save(self.room / name)
                made, _ = self.become(name, "svg")
                self.assertLess(wrong(drawn(made), on_white(true)), most)
                named = set(re.findall(r"#[0-9a-f]{6}", made.read_text(encoding="utf-8")))
                if colours:
                    self.assertEqual(len(named), colours, named)
                    self.assertLessEqual({"#e63c28", "#148c5a", "#285ac8", "#fac828", "#000000"}, named)

    def test_paper_size_comes_from_the_dots_an_inch(self) -> None:
        small(forms((255, 255, 255, 255))).save(self.room / "inch.png", dpi=(300, 300))
        made, _ = self.become("inch.png", "svg")
        self.assertAlmostEqual(pymupdf.open(made)[0].rect.width, WIDTH / 300 * 72, delta=0.5)

    def test_a_machine_cuts_each_border_once_and_no_background(self) -> None:
        true = Image.new("RGBA", (WIDTH * FINE, HEIGHT * FINE), "white")
        ImageDraw.Draw(true).ellipse(scaled(50, 20, 210, 180), fill=BLACK)
        small(true).save(self.room / "cut.png", dpi=(96, 96))
        made, told = self.become("cut.png", "dxf")
        self.assertIn("background is left out", told)
        words = made.read_text(encoding="cp1252").split("\n")
        words = [word.strip() for word in words]
        tags = list(zip(words[::2], words[1::2]))
        circles = [place for place, tag in enumerate(tags) if tag == ("0", "CIRCLE")]
        self.assertEqual(len(circles), 1)
        radius = next(float(value) for code, value in tags[circles[0]:] if code == "40")
        self.assertAlmostEqual(radius, 80 / 96 * 25.4, delta=0.2)

    def test_a_photo_is_drawn_lightly_and_stays_one_in_coreldraw(self) -> None:
        rows, columns = np.mgrid[0:600, 0:900]
        dots = np.stack([90 + rows / 8, 140 + 40 * np.sin(columns / 90), 220 - rows / 20], -1)
        dots += np.random.default_rng(1).normal(0, 5, dots.shape)
        Image.fromarray(dots.clip(0, 255).astype(np.uint8)).save(self.room / "photo.jpg", quality=90)
        made, told = self.become("photo.jpg", "svg")
        self.assertRegex(told, r"so \d+ are left")
        self.assertLess(made.stat().st_size, 1_500_000)
        _, told = self.become("photo.jpg", "cdr")
        self.assertIn("it stays a picture", told)

    def test_a_drawing_keeps_only_as_many_colours_as_are_wanted(self) -> None:
        def colours(path: Path) -> set[str]:
            return set(re.findall(r"#[0-9a-f]{6}", path.read_text(encoding="utf-8")))

        true = forms((255, 255, 255, 255))
        small(true).save(self.room / "few.png")
        rows, columns = np.mgrid[0:300, 0:400]
        dots = np.stack([90 + rows / 3, 140 + 40 * np.sin(columns / 40), 220 - rows / 4], -1)
        Image.fromarray(dots.clip(0, 255).astype(np.uint8)).save(self.room / "run.png")
        for name in ("few.png", "run.png"):
            before = None
            for count in (2, 3, 5):
                with self.subTest(name=name, count=count):
                    # Beside its original no result takes the place of another file.
                    (self.room / name).with_suffix(".svg").unlink(missing_ok=True)
                    made, told = self.become(name, "svg", "--colours", str(count))
                    self.assertEqual(len(colours(made)), count)
                    self.assertNotIn("too many colours", told)
                    off = wrong(drawn(made), on_white(true)) if name == "few.png" else 0
                    if before is not None:
                        self.assertLess(off, before + 0.5)
                    before = off
        # A photo is drawn over in CorelDRAW too when somebody says how.
        _, told = self.become("run.png", "cdr", "--colours", "4")
        self.assertNotIn("it stays a picture", told)

    def test_tiny_and_empty_pictures(self) -> None:
        Image.new("RGB", (1, 1), "red").save(self.room / "dot.png")
        made, _ = self.become("dot.png", "svg")
        self.assertIn("#ff0000", made.read_text(encoding="utf-8"))
        Image.new("RGBA", (40, 30)).save(self.room / "nothing.png")
        command = [self.program, self.room / "nothing.png", self.room, "--to", "svg", "--overwrite"]
        done = subprocess.run(command, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertNotIn(done.returncode, (0, PANIC), done.stderr)


if __name__ == "__main__":
    unittest.main()
