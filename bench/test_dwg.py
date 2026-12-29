"""Drawings of AutoCAD look as the DXF of the same drawing does, and a broken one says so."""

from __future__ import annotations

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

PROGRAM = os.environ.get("CONVERTHING_DRAWINGS")
SAMPLES = os.environ.get("CONVERTHING_DWG_SAMPLES")
# Of each age one whose DXF was written by another program.
PAIRS = ["example_r14", "example_2000", "example_2004", "example_2007", "example_2010", "example_2013", "example_2018"]


@unittest.skipUnless(PROGRAM and SAMPLES, "needs CONVERTHING_DRAWINGS and CONVERTHING_DWG_SAMPLES")
class Drawings(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.converter = build()

    def setUp(self) -> None:
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        self.room = Path(room.name)

    def convert(self, file: Path, ending: str, **more: str) -> tuple[subprocess.CompletedProcess[str], Path]:
        out = self.room / f"{file.stem}-{file.suffix[1:]}-{ending}"
        out.mkdir(exist_ok=True)
        done = subprocess.run(
            [self.converter, file, out, "--to", ending, "--overwrite"],
            capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER, env=os.environ | more,
        )
        self.assertNotEqual(done.returncode, PANIC, done.stderr)
        return done, out / f"{file.stem}.{ending}"

    def made(self, file: Path, ending: str) -> Path:
        done, output = self.convert(file, ending)
        self.assertEqual(done.returncode, 0, done.stderr + done.stdout)
        return output

    def test_it_looks_as_its_dxf(self) -> None:
        for name in PAIRS:
            with self.subTest(name):
                pictures = []
                for ending in ("dwg", "dxf"):
                    picture = Image.open(self.made(Path(SAMPLES, f"{name}.{ending}"), "png")).convert("RGBA")
                    white = Image.new("RGBA", picture.size, "white")
                    white.alpha_composite(picture)
                    pictures.append(white.convert("L"))
                one, other = pictures
                self.assertLessEqual(max(abs(a - b) for a, b in zip(one.size, other.size)), 2)
                dots = [np.asarray(picture.resize((800, 800))).astype(int) for picture in pictures]
                self.assertLess((abs(dots[0] - dots[1]) > 60).mean(), 0.01)

    def test_old_drawings_keep_their_dimensions(self) -> None:
        self.assertIn("R1.0000", self.made(Path(SAMPLES, "r2.6", "dim.dwg"), "svg").read_text("utf-8"))

    def test_every_ending_is_made(self) -> None:
        for ending in ("pdf", "dxf", "svg", "cdr", "jpg"):
            with self.subTest(ending):
                self.assertGreater(self.made(Path(SAMPLES, "example_2018.dwg"), ending).stat().st_size, 1000)

    def test_it_is_written_and_reads_the_same(self) -> None:
        source = self.room / "plan.svg"
        source.write_text(
            '<svg xmlns="http://www.w3.org/2000/svg" width="200mm" height="120mm" viewBox="0 0 200 120" fill="none" stroke="#c00">'
            '<path d="M5 5h190v110h-190z"/><circle cx="40" cy="60" r="25"/><path d="M80 90C90 20 130 20 140 90"/></svg>', "utf-8")
        looks = []
        for ending in ("dxf", "dwg"):
            made = self.made(source, ending)
            looks.append(np.asarray(Image.open(self.made(made, "png")).convert("RGBA")).astype(int))
        self.assertEqual(looks[0].shape, looks[1].shape)
        self.assertLess((abs(looks[0] - looks[1]).max(axis=2) > 60).mean(), 0.0005)

    def test_a_dxf_becomes_a_dwg(self) -> None:
        for name in ("example_2000", "sample_2018"):
            with self.subTest(name):
                file = self.made(Path(SAMPLES, f"{name}.dxf"), "dwg")
                self.assertEqual(file.read_bytes()[:6], b"AC1015")
                self.assertGreater(self.made(file, "svg").stat().st_size, 1000)

    def test_a_name_of_any_letters(self) -> None:
        file = self.room / "çizim 图纸 ığ.dwg"
        file.write_bytes(Path(SAMPLES, "2000", "Multiline.dwg").read_bytes())
        self.assertIn("<path", self.made(file, "svg").read_text("utf-8"))

    def test_a_broken_one_says_so(self) -> None:
        whole = Path(SAMPLES, "example_2018.dwg").read_bytes()
        for name, data in {"short": whole[:200], "half": whole[: len(whole) // 2], "empty": b"AC1032" + bytes(200)}.items():
            with self.subTest(name):
                file = self.room / f"{name}.dwg"
                file.write_bytes(data)
                done, output = self.convert(file, "pdf")
                self.assertTrue(done.returncode != 0 or "damaged" in done.stdout + done.stderr, done.stdout + done.stderr)
                self.assertEqual(output.exists(), done.returncode == 0)

    def test_without_its_program_it_is_not_made(self) -> None:
        done, output = self.convert(Path(SAMPLES, "example_2018.dwg"), "pdf", CONVERTHING_DRAWINGS=str(self.room))
        self.assertNotEqual(done.returncode, 0)
        self.assertFalse(output.exists())


if __name__ == "__main__":
    unittest.main()
