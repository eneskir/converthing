"""Converts files made here with a recovery file beside the result, and wants every byte of the originals back.

Usage: python -X utf8 -m unittest discover -s bench -p "test_recovery.py"   (from the repository root)
"""
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np
from PIL import Image

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402
from test_playing import ffmpeg  # noqa: E402

PANIC = 101
NOISE = ["-f", "lavfi", "-i", "anoisesrc=duration=20:amplitude=0.3:seed=3:sample_rate=48000,aformat=channel_layouts=stereo"]
FILM = ["-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25:duration=12,noise=alls=20:allf=t", *NOISE, "-t", "12", "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p"]


def make(folder):
    ffmpeg(*NOISE, "-c:a", "pcm_s24le", "-metadata", "title=Holiday", folder / "studio.wav")
    ffmpeg(*NOISE, "-c:a", "pcm_s16le", folder / "plain.wav")
    # What a recorder leaves in a file that no converter takes along, and an odd end.
    data = bytearray((folder / "plain.wav").read_bytes())
    data += b"junk" + struct.pack("<I", 5000) + bytes(np.random.default_rng(1).integers(0, 256, 5000, dtype=np.uint8)) + b"tail"
    (folder / "recorder.wav").write_bytes(data)
    ffmpeg(*NOISE, "-c:a", "pcm_s16be", folder / "apple.aiff")
    ffmpeg(*FILM, "-c:a", "aac", "-metadata", "comment=somewhere", folder / "film.mov")
    ffmpeg(*FILM, "-c:a", "aac", folder / "film.mkv")
    dots = np.random.default_rng(2).normal(0, 9, (901, 1203, 3)) + np.linspace(20, 230, 1203)[None, :, None]
    picture = Image.fromarray(dots.clip(0, 255).astype(np.uint8))
    picture.save(folder / "photo.bmp")
    picture.save(folder / "photo.tiff")
    picture.save(folder / "photo.jpg", quality=90)


class RecoveryTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.files = Path(folder.name)
        make(cls.files)

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.home = Path(folder.name)

    def ask(self, *words, fails=False):
        run = subprocess.run([self.program, *map(str, words)], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertNotEqual(run.returncode, PANIC, run.stderr)
        self.assertEqual(run.returncode != 0, fails, run.stdout + run.stderr)
        return run.stdout + run.stderr

    def converted(self, name, ending):
        # Each has a folder of its own, so that one that goes wrong leaves nothing in the way of the next.
        home = self.home / f"{name} to {ending}"
        said = self.ask(self.files / name, home, "--to", ending, "--recovery")
        result, = (path for path in home.iterdir() if path.suffix != ".recovery")
        return said, result, result.with_name(f"{result.name}.recovery")

    def test_nothing_is_made_when_the_name_of_the_recovery_file_is_taken(self):
        home = self.home / "taken"
        home.mkdir()
        (home / "photo.png.recovery").write_bytes(b"of somebody")
        self.ask(self.files / "photo.bmp", home, "--to", "png", "--recovery", fails=True)
        self.assertEqual({path.name: path.read_bytes() for path in home.iterdir()}, {"photo.png.recovery": b"of somebody"})

    def test_every_byte_comes_back(self):
        jobs = (("studio.wav", "flac"), ("recorder.wav", "flac"), ("plain.wav", "aiff"), ("apple.aiff", "wav"), ("apple.aiff", "flac"),
                ("photo.bmp", "png"), ("photo.tiff", "png"), ("photo.bmp", "tiff"), ("film.mov", "mp4"), ("film.mkv", "mp4"), ("film.mov", "mkv"))
        for name, ending in jobs:
            with self.subTest(name=name, ending=ending):
                said, result, recovery = self.converted(name, ending)
                self.assertTrue(recovery.exists(), said)
                original = (self.files / name).read_bytes()
                self.assertLess(recovery.stat().st_size, len(original) / 10)
                back = self.home / f"{name} back from {ending}"
                self.ask("recover", recovery, back)
                self.assertEqual((back / name).read_bytes(), original)
                self.assertEqual([path.name for path in back.iterdir()], [name])
                self.assertEqual({path.name for path in result.parent.iterdir()}, {result.name, recovery.name})

    def test_it_is_small_where_nothing_else_differs(self):
        for name, ending, most in (("plain.wav", "flac", 2000), ("photo.bmp", "png", 20_000), ("film.mov", "mp4", 60_000)):
            with self.subTest(name):
                _, _, recovery = self.converted(name, ending)
                self.assertLess(recovery.stat().st_size, most)

    def test_none_is_left_where_it_would_be_large(self):
        for name, ending in (("plain.wav", "mp3"), ("photo.jpg", "png"), ("photo.bmp", "jpg")):
            with self.subTest(name=name, ending=ending):
                said, result, recovery = self.converted(name, ending)
                self.assertIn("no recovery file", said)
                self.assertTrue(result.exists())
                self.assertFalse(recovery.exists())

    def test_the_result_may_have_another_name_or_place(self):
        _, result, recovery = self.converted("plain.wav", "flac")
        renamed = result.rename(result.with_name("other name.flac"))
        self.ask("recover", recovery, self.home / "one")
        away = self.home / "away"
        away.mkdir()
        renamed = shutil.move(renamed, away / "there.flac")
        self.assertIn("only together with plain.flac", self.ask("recover", recovery, self.home / "two", fails=True))
        self.ask("recover", recovery, self.home / "two", "--with", renamed)
        for folder in ("one", "two"):
            self.assertEqual((self.home / folder / "plain.wav").read_bytes(), (self.files / "plain.wav").read_bytes())

    def test_nothing_is_replaced_and_nothing_wrong_is_written(self):
        _, result, recovery = self.converted("plain.wav", "flac")
        (result.parent / "plain.wav").write_bytes(b"mine")
        self.assertIn("already exists", self.ask("recover", recovery, fails=True))
        self.assertEqual((result.parent / "plain.wav").read_bytes(), b"mine")
        data = bytearray(result.read_bytes())
        data[-100] ^= 1
        result.write_bytes(data)
        self.ask("recover", recovery, self.home / "back", fails=True)
        self.assertFalse((self.home / "back" / "plain.wav").exists())

    def test_damaged_and_hostile_files_are_refused(self):
        _, result, recovery = self.converted("plain.wav", "flac")
        whole = recovery.read_bytes()
        chance = np.random.default_rng(4)
        for number in range(40):
            data = bytearray(whole)
            data[int(chance.integers(0, len(data)))] ^= int(chance.integers(1, 256))
            if number % 4 == 0:
                data = data[: int(chance.integers(0, len(data)))]
            recovery.write_bytes(data)
            folder = self.home / f"broken-{number}"
            run = subprocess.run([self.program, "recover", recovery, folder], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
            self.assertNotEqual(run.returncode, PANIC, run.stderr)
            for path in folder.glob("*") if folder.exists() else ():
                self.assertEqual(path.read_bytes(), (self.files / "plain.wav").read_bytes())
        for name in ("../plain.wav", "C:plain.wav", "a/plain.wav", ".."):
            swapped = whole.replace(b'"plain.wav"', b'"' + name.encode() + b'"', 1)
            length = struct.unpack("<I", whole[16:20])[0] + len(name) - len("plain.wav")
            recovery.write_bytes(swapped[:16] + struct.pack("<I", length) + swapped[20:])
            self.assertIn("names no file", self.ask("recover", recovery, self.home / "hostile", fails=True))

    def test_what_should_not_be_told_is_not_kept(self):
        self.ask(self.files / "plain.wav", self.home, "--to", "flac", "--recovery", "--remove", "title", fails=True)


if __name__ == "__main__":
    unittest.main()
