"""EMF and WMF drawings look the way Windows shows them, and stay drawings with live text."""

from __future__ import annotations

import gzip
import os
import random
import re
import struct
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import cv2
import numpy as np
import pymupdf
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
import metafile_make as made  # noqa: E402
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

ACROSS = 900
KEEP = os.environ.get("KEEP_DRAWINGS")


def drawn(page: Path) -> np.ndarray:
    with pymupdf.open(stream=page.read_bytes()) as pages:
        first = pages[0]
        dots = first.get_pixmap(matrix=pymupdf.Matrix(ACROSS / first.rect.width, ACROSS / first.rect.width))
        out = np.frombuffer(dots.samples, np.uint8).reshape(dots.height, dots.width, dots.n)[:, :, :3]
    return cv2.resize(out, (ACROSS, round(ACROSS * made.HIGH / made.WIDE)))


def apart(ours: np.ndarray, theirs: np.ndarray) -> float:
    """The share of the picture that differs by more than the edge of a line."""
    soft = [cv2.GaussianBlur(side.astype(np.float32), (0, 0), 1.5) for side in (ours, theirs)]
    differs = (np.abs(soft[0] - soft[1]).max(axis=2) > 70).astype(np.uint8)
    return float(cv2.erode(differs, np.ones((3, 3), np.uint8)).mean())


class MetafilesTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def run_it(self, input: Path, to: str) -> subprocess.CompletedProcess:
        return subprocess.run(
            [self.program, input, self.folder / "out", "--to", to, "--overwrite"],
            capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER,
        )

    def convert(self, name: str, data: bytes, to: str) -> tuple[Path, str]:
        input = self.folder / name
        input.write_bytes(data)
        run = self.run_it(input, to)
        self.assertEqual(run.returncode, 0, run.stderr)
        return self.folder / "out" / f"{input.stem}.{to}", run.stdout + run.stderr

    def compare(self, name: str, data: bytes) -> str:
        page, told = self.convert(name, data, "pdf")
        ours, theirs = drawn(page), made.shown(data, ACROSS)
        if KEEP:
            Image.fromarray(np.vstack([ours, theirs])).save(Path(KEEP) / f"{name.replace('.', '-')}.png")
        self.assertLess(apart(ours, theirs), 0.0015, name)
        return told

    def test_new_drawings_look_as_windows_shows_them(self):
        for name, scene in made.SCENES.items():
            with self.subTest(name):
                self.compare(f"{name}.emf", made.emf(scene))

    def test_old_drawings_look_as_windows_shows_them(self):
        for name, scene in made.SCENES.items():
            if name not in made.ONLY_NEW:
                with self.subTest(name):
                    self.compare(f"{name}.wmf", made.wmf(scene))

    def test_the_page_is_as_large_as_the_drawing_says(self):
        for name, data in (("a.emf", made.emf(made.shapes)), ("b.wmf", made.wmf(made.shapes))):
            page, _ = self.convert(name, data, "pdf")
            with pymupdf.open(stream=page.read_bytes()) as pages:
                size = [side / 72 * 25.4 for side in (pages[0].rect.width, pages[0].rect.height)]
            for side, wanted in zip(size, made.MM):
                self.assertAlmostEqual(side, wanted, delta=0.5)

    def test_one_that_was_not_placed_is_shown_whole(self):
        self.compare("bare.wmf", made.wmf(made.shapes, is_placed=False))

    def test_words_stay_words(self):
        for name, data in (("a.emf", made.emf(made.words)), ("b.wmf", made.wmf(made.words))):
            page, _ = self.convert(name, data, "pdf")
            with pymupdf.open(stream=page.read_bytes()) as pages:
                text = "".join(pages[0].get_text().split())
            for line in ("Çığ düştü, 12.30", "Bold and slanted", "In the middle", "Wide letters", "On a ground"):
                # Letters far apart are read with room between them.
                self.assertIn(line.replace(" ", ""), text, name)

    def test_a_packed_one_is_the_same(self):
        data = made.emf(made.shapes)
        plain, _ = self.convert("a.emf", data, "svg")
        packed, _ = self.convert("b.emz", gzip.compress(data), "svg")
        self.assertEqual(plain.read_text("utf-8"), packed.read_text("utf-8"))

    def test_every_kind_of_drawing_comes_of_it(self):
        data = made.emf(made.shapes)
        for ending in ("svg", "png", "cdr", "ai", "eps", "psd", "dxf", "jpg"):
            with self.subTest(ending):
                self.assertGreater(self.convert("a.emf", data, ending)[0].stat().st_size, 500)

    def test_a_mask_and_its_picture_become_one(self):
        drawing = self.convert("a.emf", made.emf(made.pictures), "svg")[0].read_text("utf-8")
        self.assertEqual(len(re.findall("<image ", drawing)), 4)
        self.assertNotIn("mix-blend-mode", drawing)

    def test_what_is_only_in_the_newest_form_is_said(self):
        data = made.emf(lambda pen: None)
        # A comment that says that nothing stands beside it.
        comment = b"EMF+" + struct.pack("<HHIIIII", 0x4001, 0, 28, 16, 0xDBC01002, 0, 96) + struct.pack("<I", 96)
        record = struct.pack("<III", 70, 12 + len(comment), len(comment)) + comment
        head = struct.unpack_from("<I", data, 4)[0]
        input = self.folder / "plus.emf"
        input.write_bytes(data[:head] + record + data[-20:])
        run = self.run_it(input, "pdf")
        self.assertNotEqual(run.returncode, 0)
        self.assertIn("EMF+", run.stdout + run.stderr)

    def test_a_broken_one_never_breaks_the_program(self):
        chance = random.Random(5)
        files = []
        for number in range(48):
            scene = list(made.SCENES.values())[number % len(made.SCENES)]
            data = bytearray((made.wmf if number % 3 == 0 else made.emf)(scene))
            if number % 2:
                del data[chance.randrange(100, len(data)) :]
            else:
                for _ in range(12):
                    data[chance.randrange(100, len(data))] = chance.randrange(256)
            files.append(self.folder / f"broken-{number}.{'wmf' if number % 3 == 0 else 'emf'}")
            files[-1].write_bytes(data)
        with ThreadPoolExecutor(3) as pool:
            for file, run in zip(files, pool.map(lambda file: self.run_it(file, "svg"), files)):
                self.assertNotEqual(run.returncode, PANIC, file.name)
                self.assertIn(run.returncode, (0, 1, 2), file.name)


if __name__ == "__main__":
    unittest.main()
