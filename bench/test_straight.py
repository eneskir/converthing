"""Photos of a sheet of paper become straight pages: the sheet fills the page, and nothing is cut where there is none.

The sheet has five black marks. Where they come to lie tells how far off its corners were found.
"""

from __future__ import annotations

import math
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import cv2
import numpy as np
import pymupdf
from PIL import Image, ImageDraw, ImageFilter

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402
from test_text import ENGLISH, plain, printed, wrong  # noqa: E402

A4 = 297 / 210
MARKS = [(0.06, 0.045), (0.94, 0.045), (0.94, 0.955), (0.06, 0.955), (0.5, 0.62)]


def sheet(shape: float = A4) -> Image.Image:
    page = Image.new("L", (1654, round(1654 * shape)), 250)
    words = printed(ENGLISH)
    page.paste(words.point(lambda light: light * 250 // 255), (0, 200))
    draw = ImageDraw.Draw(page)
    for x, y in MARKS:
        draw.ellipse([x * 1654 - 13, y * page.height - 13, x * 1654 + 13, y * page.height + 13], fill=0)
    return page.convert("RGB")


def seen(shape: float, size: tuple[int, int], tilt: float, turn: float, roll: float, away: float) -> list[tuple[float, float]]:
    """The corners of a sheet 210 mm wide through the lens of a phone, `away` mm from it."""
    (width, height), corners = size, []
    tilt, turn, roll = map(math.radians, (tilt, turn, roll))
    for x, y in ((-105, -105 * shape), (105, -105 * shape), (105, 105 * shape), (-105, 105 * shape)):
        x, y = x * math.cos(roll) - y * math.sin(roll), x * math.sin(roll) + y * math.cos(roll)
        x, z = x * math.cos(turn), x * math.sin(turn)
        y, z = y * math.cos(tilt) - z * math.sin(tilt), y * math.sin(tilt) + z * math.cos(tilt) + away
        corners.append((width / 2 + 0.72 * max(size) * x / z, height / 2 + 0.72 * max(size) * y / z))
    return corners


def photo(page: Image.Image, corners: list[tuple[float, float]], size: tuple[int, int], table: tuple[int, int, int]) -> Image.Image:
    """With the grain of wood, a shadow, light from one side and the noise of a sensor."""
    rows, wanted = [], []
    for (x, y), (u, v) in zip(corners, [(0, 0), (page.width, 0), page.size, (0, page.height)]):
        rows += [[x, y, 1, 0, 0, 0, -u * x, -u * y], [0, 0, 0, x, y, 1, -v * x, -v * y]]
        wanted += [u, v]
    way = np.linalg.solve(np.array(rows, float), np.array(wanted, float))
    laid = np.asarray(page.transform(size, Image.Transform.PERSPECTIVE, way, Image.Resampling.BICUBIC), float)

    def spread(points: list[tuple[float, float]], blur: float) -> np.ndarray:
        shape = Image.new("L", size, 0)
        ImageDraw.Draw(shape).polygon(points, fill=255)
        return np.asarray(shape.filter(ImageFilter.GaussianBlur(blur)), float)[..., None] / 255

    width, height = size
    noise = np.random.default_rng(1)
    grain = Image.fromarray(noise.integers(150, 255, (height // 5 + 1, width // 200 + 1), "uint8")).resize(size, Image.Resampling.BICUBIC)
    ground = np.array(table, float) * np.asarray(grain, float)[..., None] / 255
    ground *= 1 - 0.4 * spread([(x + width / 140, y + width / 120) for x, y in corners], width / 140)
    cover = spread(corners, 1)
    made = ground * (1 - cover) + laid * cover
    made *= np.linspace(0.75, 1, width)[None, :, None]
    made += noise.normal(0, 5, (height, width, 1))
    return Image.fromarray(made.clip(0, 255).astype("uint8"))


def bent(page: Image.Image, rise, size: tuple[int, int], tilt: float, roll: float, table: tuple[int, int, int], stands: bool = True) -> Image.Image:
    """A sheet that lies `rise` mm above the table, told from -1 to 1 across it, or from top to bottom unless it `stands`."""
    (width, height), away, lens = size, 430, 0.72 * max(size)
    tilt, roll = math.radians(tilt), math.radians(roll)
    lean = np.array([[1, 0, 0], [0, math.cos(tilt), -math.sin(tilt)], [0, math.sin(tilt), math.cos(tilt)]])
    lean = lean @ np.array([[math.cos(roll), -math.sin(roll), 0], [math.sin(roll), math.cos(roll), 0], [0, 0, 1]])
    across, down = np.meshgrid(np.arange(width) + 0.5 - width / 2, np.arange(height) + 0.5 - height / 2)
    rays = np.stack([across / lens, down / lens, np.ones_like(across)], -1) @ lean
    eye = np.array([0, 0, -away]) @ lean
    wide, high = 105, 105 * page.height / page.width
    half = wide if stands else high
    steps = np.linspace(-1.02, 1.02, 4001)
    way = np.concatenate([[0], np.cumsum(np.hypot(np.diff(steps * half), np.diff(rise(steps))))])
    way -= np.interp(0, steps, way)

    def met(up):
        far = (-up - eye[2]) / rays[..., 2]
        return eye[0] + far * rays[..., 0], eye[1] + far * rays[..., 1]

    up = np.zeros((height, width))
    for _ in range(50):
        up = up / 2 + rise(np.clip(met(up)[0 if stands else 1] / half, -1.02, 1.02)) / 2
    x, y = met(up)
    place = (x if stands else y) / half
    x, y = (np.interp(place, steps, way), y) if stands else (x, np.interp(place, steps, way))
    x, y = ((x / wide + 1) / 2 * page.width - 0.5).astype("float32"), ((y / high + 1) / 2 * page.height - 0.5).astype("float32")
    laid = cv2.remap(np.asarray(page, "float32"), x, y, cv2.INTER_CUBIC, borderMode=cv2.BORDER_REPLICATE)
    # Light falls on a slope from the side.
    laid *= np.clip(1 - 0.35 * np.interp(place, steps, np.gradient(rise(steps), steps * half)), 0.45, 1.12)[..., None]
    cover = ((x > -0.5) & (x < page.width - 0.5) & (y > -0.5) & (y < page.height - 0.5) & (abs(place) < 1.019)).astype("float32")
    noise = np.random.default_rng(1)
    grain = Image.fromarray(noise.integers(150, 255, (height // 5 + 1, width // 200 + 1), "uint8")).resize(size, Image.Resampling.BICUBIC)
    ground = np.array(table, float) * np.asarray(grain, float)[..., None] / 255
    ground *= 1 - 0.4 * cv2.GaussianBlur(np.roll(cover, (height // 110, width // 130), (0, 1)), (0, 0), width / 130)[..., None]
    cover = cv2.GaussianBlur(cover, (0, 0), 0.8)[..., None]
    made = (ground * (1 - cover) + laid * cover) * np.linspace(0.78, 1, width)[None, :, None] + noise.normal(0, 5, (height, width, 1))
    return Image.fromarray(made.clip(0, 255).astype("uint8"))


def off(result: Image.Image) -> float:
    """How far a mark is from its place at most, in parts of the width."""
    light = np.asarray(result.convert("L").resize((1000, round(1000 * result.height / result.width))), float)
    worst = 0.0
    for x, y in MARKS:
        left, top = round(x * 1000) - 38, round(y * light.shape[0]) - 38
        part = light[max(top, 0) : top + 76, max(left, 0) : left + 76]
        ys, xs = np.nonzero(part < np.median(part) * 0.55)
        if len(xs) < 60:
            return 1.0
        found = xs.mean() + 0.5 + max(left, 0), ys.mean() + 0.5 + max(top, 0)
        worst = max(worst, math.dist(found, (x * 1000, y * light.shape[0])) / 1000)
    return worst


class Straight(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()
        cls.folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.folder.cleanup)
        cls.work = Path(cls.folder.name)

    def ask(self, source: Path, *wish: str) -> subprocess.CompletedProcess:
        words = [self.program, source, self.work / "out", "--straighten", *wish, "--overwrite"]
        run = subprocess.run(words, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(run.returncode, 0, run.stderr)
        return run

    def test_a_sheet_on_a_table_fills_the_picture(self):
        wood, light, dark, letter = (165, 115, 70), (225, 205, 175), (50, 50, 55), 11 / 8.5
        cases = {
            "from the front": (A4, (1500, 2000), (0, 0, 1, 400), wood),
            "from below": (A4, (1500, 2000), (28, 0, 4, 430), wood),
            "from a corner": (A4, (1500, 2000), (20, 18, -9, 440), dark),
            "on light wood": (A4, (1500, 2000), (24, -10, 6, 430), light),
            "a photo that lies": (A4, (2000, 1500), (20, 6, 3, 470), wood),
            "steep": (A4, (1500, 2000), (46, 0, 2, 440), dark),
            "from far": (A4, (2250, 3000), (30, 12, 8, 740), wood),
            "a letter of the US": (letter, (1500, 2000), (22, 9, -4, 400), wood),
            "a receipt": (2.6, (1500, 2000), (12, 5, 7, 740), dark),
        }
        path = self.work / "photo.jpg"
        for name, (shape, size, way, table) in cases.items():
            with self.subTest(name):
                photo(sheet(shape), seen(shape, size, *way), size, table).save(path, quality=92)
                self.assertIn("nothing lost", self.ask(path, "--to", "jpg").stdout)
                with Image.open(self.work / "out" / "photo.jpg") as made:
                    self.assertAlmostEqual(made.height / made.width / shape, 1, delta=0.012)
                    self.assertLess(off(made), 0.012)

    def test_a_bent_sheet_is_laid_flat(self):
        wood, light, dark = (165, 115, 70), (225, 205, 175), (50, 50, 55)
        arch, book, wave = lambda at: 1 - at * at, lambda at: np.exp(-(((at + 1) / 0.45) ** 2)), lambda at: np.sin(at * 3.2)
        cases = {
            "a little": (arch, 10, (22, 2, wood)),
            "much": (arch, 25, (25, -3, wood)),
            "from the front": (arch, 25, (0, 0, dark)),
            "a page of a book": (book, 40, (20, 0, wood)),
            "waves": (wave, 15, (20, 1, dark)),
            "on light wood": (wave, 8, (24, 1, light)),
            "from top to bottom": (arch, 20, (15, 0, wood, False)),
        }
        path = self.work / "bent.jpg"
        for name, (rise, much, way) in cases.items():
            with self.subTest(name):
                bent(sheet(), lambda at: much * rise(at), (1500, 2000), *way).save(path, quality=92)
                self.assertIn("nothing lost", self.ask(path, "--to", "jpg").stdout)
                with Image.open(self.work / "out" / "bent.jpg") as made:
                    self.assertAlmostEqual(made.height / made.width / A4, 1, delta=0.012)
                    self.assertLess(off(made), 0.01)

    def test_lines_of_a_page_whose_edges_are_not_seen_become_level(self):
        words = printed(ENGLISH)
        words = words.crop(words.point(lambda light: 255 - light).getbbox())
        page = Image.new("L", (1654, 2339), 250)
        for top in range(60, 2339 - words.height, words.height + 40):
            page.paste(words, (100, top))

        def seen(much: float, tilt: float) -> Image.Image:
            photo = bent(page.convert("RGB"), lambda at: much * np.exp(-(((at + 1) / 0.5) ** 2)), (2250, 3000), tilt, 0, (165, 115, 70))
            return photo.crop((690, 800, 1560, 2050))

        def empty(picture: Image.Image) -> float:
            """The share of rows without letters, in the middle of the page."""
            light = np.asarray(picture.convert("L"), float)[60:-60, 30:-30]
            paper = cv2.GaussianBlur(light, (0, 0), 25)
            return float(((light < paper * 0.7).mean(axis=1) < 0.004).mean())

        path, flat = self.work / "book.png", seen(0, 0)
        for much, tilt in ((35, 12), (45, 0)):
            with self.subTest(much):
                before = seen(much, tilt)
                before.save(path)
                self.assertLess(empty(before), empty(flat) * 0.5)
                self.assertIn("only its lines of text were set level", self.ask(path, "--to", "png").stdout)
                with Image.open(self.work / "out" / "book.png") as made:
                    self.assertGreaterEqual(made.height, before.height)
                    self.assertGreater(empty(made), empty(flat) * 0.8)

    def test_a_bent_letter_can_be_searched(self):
        path = self.work / "rolled.jpg"
        photo = bent(sheet(), lambda at: 30 * (1 - at * at), (2250, 3000), 22, -4, (165, 115, 70))
        photo.transpose(Image.Transpose.ROTATE_90).save(path, quality=92)
        self.ask(path, "--searchable")
        with pymupdf.open(self.work / "out" / "rolled.pdf") as made:
            (page,) = made
            self.assertAlmostEqual(page.rect.width, 595.3, delta=1)
            self.assertAlmostEqual(page.rect.height, 841.9, delta=1)
            self.assertLess(wrong(ENGLISH, plain(page.get_text())), 0.05)

    def test_it_becomes_a_page_of_its_size_that_can_be_searched(self):
        size, path = (2250, 3000), self.work / "letter.jpg"
        # Held sideways, so that the text runs from below.
        photo(sheet(), seen(A4, size, 18, 8, -5, 400), size, (165, 115, 70)).transpose(Image.Transpose.ROTATE_90).save(path, quality=92)
        self.ask(path, "--searchable")
        with pymupdf.open(self.work / "out" / "letter.pdf") as made:
            (page,) = made
            self.assertAlmostEqual(page.rect.width, 595.3, delta=1)
            self.assertAlmostEqual(page.rect.height, 841.9, delta=1)
            self.assertLess(wrong(ENGLISH, plain(page.get_text())), 0.05)
            self.assertEqual(len(page.search_for("caretaker")), 1)

    def test_photos_are_straightened_on_their_way_into_a_bound_file(self):
        size, book, output = (2250, 3000), self.work / "text.pdf", self.work / "bound.pdf"
        photo(sheet(), seen(A4, size, 20, 5, 4, 430), size, (165, 115, 70)).save(self.work / "page.jpg", quality=92)
        with pymupdf.open() as file:
            file.new_page().insert_text((40, 60), "Typed words", fontsize=20)
            file.save(book)
        pages = [self.work / "page.jpg", book, f"{self.work / 'page.jpg'}@90"]
        words = [self.program, "bind", output, *pages, "--straighten", "--searchable"]
        run = subprocess.run(words, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(run.returncode, 0, run.stderr)
        with pymupdf.open(output) as file:
            self.assertEqual(file.page_count, 3)
            for number, turns in ((0, 0), (2, 1)):
                page = file[number]
                long, short = max(page.rect[2:]), min(page.rect[2:])
                self.assertAlmostEqual(long, 297 / 25.4 * 72, delta=1)
                self.assertAlmostEqual(short, 210 / 25.4 * 72, delta=1)
                shown = page.get_pixmap(dpi=100)
                drawn = Image.frombytes("RGB", (shown.width, shown.height), shown.samples)
                self.assertLess(off(drawn.rotate(90 * turns, expand=True)), 0.012, number)
                self.assertLess(wrong(ENGLISH, plain(page.get_text())), 0.05, number)
            self.assertEqual(file[1].get_text().strip(), "Typed words")

    def test_a_bound_file_with_nothing_to_read_is_made_all_the_same(self):
        book, output = self.work / "typed.pdf", self.work / "still.pdf"
        with pymupdf.open() as file:
            file.new_page().insert_text((40, 60), "Typed words", fontsize=20)
            file.save(book)
        words = [self.program, "bind", output, book, "--searchable"]
        run = subprocess.run(words, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(run.returncode, 0, run.stderr)
        with pymupdf.open(output) as file:
            self.assertEqual(file[0].get_text().strip(), "Typed words")

    def test_a_scan_that_leans_is_set_right(self):
        path = self.work / "scan.png"
        printed(ENGLISH).rotate(3, expand=False, fillcolor=255, resample=Image.Resampling.BICUBIC).save(path)
        self.ask(path, "--to", "png")
        with Image.open(self.work / "out" / "scan.png") as made, printed(ENGLISH) as flat:
            self.assertEqual(made.size, flat.size)
            # Rows without letters are white from one side to the other only when the lines lie straight.
            empty = [int((np.asarray(picture.convert("L")).min(axis=1) > 200).sum()) for picture in (made, flat)]
            self.assertGreater(empty[0], empty[1] * 0.85)

    def test_what_is_no_sheet_stays_as_it_is(self):
        path = self.work / "view.png"
        height, width = 900, 1200
        y, x = np.mgrid[:height, :width]
        sky = np.dstack([120 + y / 9, 160 + y / 12, 230 - y / 20])
        sky[y > 600 + 60 * np.sin(x / 90)] = (60, 110, 50)
        # A house: straight sides, and lighter than what is around it.
        sky[(y > 380) & (y < 700) & (x > 420) & (x < 760)] = (200, 190, 170)
        sky[(y > 300) & (y <= 380) & (abs(x - 590) < (y - 290) * 2.1)] = (140, 50, 40)
        Image.fromarray(sky.astype("uint8")).save(path)
        self.assertIn("no sheet of paper was found", self.ask(path, "--to", "png").stdout)
        with Image.open(self.work / "out" / "view.png") as made, Image.open(path) as before:
            self.assertEqual(made.convert("RGB").tobytes(), before.tobytes())

    def test_the_whole_photo_goes_into_the_pdf_when_there_is_no_sheet(self):
        path = self.work / "plain.jpg"
        Image.linear_gradient("L").convert("RGB").save(path)
        self.assertIn("no sheet of paper was found", self.ask(path).stdout)
        with pymupdf.open(self.work / "out" / "plain.pdf") as made:
            (picture,) = made[0].get_images()
            self.assertEqual(made.extract_image(picture[0])["image"][:2], b"\xff\xd8")


if __name__ == "__main__":
    unittest.main()
