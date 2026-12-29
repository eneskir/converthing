"""Raw pictures of cameras come out in the colours of the scene, upright, and as bright as the camera shows them."""

from __future__ import annotations

import os
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
import raw_make  # noqa: E402
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

SCENE = raw_make.scene()


def middles(picture: np.ndarray) -> np.ndarray:
    """The colour in the middle of each square of the scene."""
    height, width, _ = picture.shape
    places = [(height * (2 * row + 1) // 6, width * (2 * column + 1) // 8) for row in range(3) for column in range(4)]
    return np.array([picture[y - 8 : y + 8, x - 8 : x + 8].mean((0, 1)) for y, x in places])


@unittest.skipUnless(os.environ.get("CONVERTHING_CAMERAS"), "needs CONVERTHING_CAMERAS")
class Cameras(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()

    def setUp(self) -> None:
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        self.room = Path(room.name)

    def convert(self, name: str, data: bytes, ending: str, *more: str, **world: str) -> tuple[subprocess.CompletedProcess[str], Path]:
        source = self.room / name
        source.write_bytes(data)
        out = self.room / "made"
        done = subprocess.run([self.program, source, out, "--to", ending, "--overwrite", *more], capture_output=True, text=True,
                              encoding="utf-8", timeout=HANGS_AFTER, env=os.environ | world)
        self.assertNotEqual(done.returncode, PANIC, done.stderr)
        self.assertEqual(source.read_bytes(), data)
        return done, out / f"{source.stem}.{ending}"

    def shown(self, name: str, data: bytes, ending: str = "png") -> np.ndarray:
        done, made = self.convert(name, data, ending)
        self.assertEqual(done.returncode, 0, done.stderr + done.stdout)
        with Image.open(made) as picture:
            return np.asarray(picture.convert("RGB")) / 255

    def assert_near(self, picture: np.ndarray, wanted: np.ndarray, far: float) -> None:
        apart = abs(middles(picture) - middles(wanted))
        self.assertLess(apart.max(), far, f"{middles(picture).round(2)} {middles(wanted).round(2)}")

    def test_it_looks_as_the_camera_shows_it(self) -> None:
        for power, ending in ((0.7, "jpg"), (1.0, "png"), (1.4, "webp"), (0.7, "avif")):
            with self.subTest(power=power, ending=ending):
                picture = self.shown("one.dng", raw_make.dng(SCENE, raw_make.preview(SCENE, power)), ending)
                self.assertEqual(picture.shape, SCENE.shape)
                self.assert_near(picture, SCENE**power, 0.06)

    def test_without_a_picture_beside_it_the_colours_are_right(self) -> None:
        picture = middles(self.shown("bare.dng", raw_make.dng(SCENE)))
        wanted = middles(SCENE)
        # How bright it has to be nobody says, so only which part is the weakest and that grey is grey.
        greys = np.ptp(wanted, axis=1) < 0.01
        self.assertLess(np.ptp(picture[greys], axis=1).max(), 0.03)
        weakest = picture[~greys][np.arange((~greys).sum()), wanted[~greys].argmin(1)]
        self.assertLess((weakest - picture[~greys].min(1)).max(), 0.02)
        self.assertGreater(picture.max(), 0.7)

    def test_a_turned_one_stands_upright(self) -> None:
        picture = self.shown("turned.dng", raw_make.dng(SCENE, turn=6))
        self.assertEqual(picture.shape[:2], (480, 320))
        # The first square of the scene is at the right now.
        self.assertGreater(picture[60, 270][0], picture[60, 270][2] + 0.2)

    def test_a_tiff_is_finer_than_a_screen(self) -> None:
        slope = np.repeat(np.linspace(0.2, 0.4, 480)[None, :, None], 320, 0).repeat(3, 2)
        done, made = self.convert("slope.dng", raw_make.dng(slope, raw_make.preview(slope)), "tif")
        self.assertEqual(done.returncode, 0, done.stderr)
        run = subprocess.run(["ffmpeg", "-v", "error", "-i", made, "-f", "rawvideo", "-pix_fmt", "rgb48le", "-"], capture_output=True, check=True, timeout=HANGS_AFTER)
        row = np.frombuffer(run.stdout, "<u2").reshape(320, 480, 3)[160, :, 1]
        self.assertGreater(len(set(row.tolist())), 200)

    def test_what_the_camera_wrote_down_comes_along(self) -> None:
        _, made = self.convert("notes.dng", raw_make.dng(SCENE, raw_make.preview(SCENE)), "jpg")
        with Image.open(made) as picture:
            notes = picture.getexif()
        self.assertEqual((notes.get(271), notes.get(272), notes.get(306)), ("Benchmaker", "Bench One", "2026:12:28 10:11:12"))

    def test_shades_of_grey_beside_it_leave_the_colours(self) -> None:
        grey = np.repeat(SCENE.mean(2, keepdims=True), 3, 2)
        picture = middles(self.shown("grey.dng", raw_make.dng(SCENE, raw_make.preview(grey))))
        self.assertGreater(np.ptp(picture[0]), 0.2)

    def test_a_pdf_and_letters_of_other_languages(self) -> None:
        done, made = self.convert("fotoğraf 写真.dng", raw_make.dng(SCENE, raw_make.preview(SCENE)), "pdf")
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertLess(made.stat().st_size, 60_000)
        self.assertEqual([path.name for path in (self.room / "made").iterdir()], ["fotoğraf 写真.pdf"])

    def test_damaged_ones_and_a_missing_part_are_told(self) -> None:
        whole = raw_make.dng(SCENE, raw_make.preview(SCENE))
        for name, data in {"head": whole[:200], "nothing": b"II*" + bytes((0, 8)) + bytes(10)}.items():
            with self.subTest(name):
                done, made = self.convert(f"{name}.dng", data, "jpg")
                self.assertNotEqual(done.returncode, 0)
                self.assertFalse(made.exists())
        done, _ = self.convert("one.dng", whole, "jpg", CONVERTHING_CAMERAS=str(self.room))
        self.assertIn("missing", done.stderr)

    def test_the_picture_beside_it_steps_in(self) -> None:
        # A way to pack the sensor's numbers that nobody knows.
        whole = raw_make.dng(SCENE, raw_make.preview(SCENE))
        packed = struct.pack("<HHIHH", 259, 3, 1, 1, 0)
        self.assertEqual(whole.count(packed), 1)
        done, made = self.convert("odd.dng", whole.replace(packed, struct.pack("<HHIHH", 259, 3, 1, 39321, 0)), "jpg")
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn("stored in the file", done.stdout + done.stderr)
        with Image.open(made) as picture:
            self.assert_near(np.asarray(picture) / 255, SCENE, 0.04)


if __name__ == "__main__":
    unittest.main()
