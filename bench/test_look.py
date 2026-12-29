"""Asks what the window shows of a file: its size, how long it plays, and a small picture of it.

Needs ffmpeg and ffprobe on the PATH.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
import io
import os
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
from heic_make import write_heic  # noqa: E402
from patience import HANGS_AFTER  # noqa: E402
from test_converter import CORE, TARGET, shown, write_procreate  # noqa: E402
from test_pictures import WIDE, notes, scene  # noqa: E402
from test_playing import ffmpeg  # noqa: E402

LONGEST = 112


def build():
    if program := os.environ.get("CONVERTER"):
        return Path(program).with_name("look.exe")
    subprocess.run(["cargo", "build", "--release", "--offline", "--quiet", "--example", "look", "--manifest-path", CORE / "Cargo.toml"], check=True)
    return TARGET / "release" / "examples" / "look.exe"


def make_samples(folder):
    photo = scene(800, 500)
    Image.fromarray(photo).save(folder / "photo.jpg", quality=95, icc_profile=WIDE)
    Image.fromarray(np.rot90(photo)).save(folder / "turned.jpg", quality=95, exif=notes(6))
    write_heic(folder / "phone.heic", photo, quarter_turns=0, profile=WIDE, camera=notes(1).tobytes()[6:])
    Image.fromarray(photo[:40, :64]).save(folder / "tiny.png")
    clear = np.dstack([photo, np.full(photo.shape[:2], 255, np.uint8)])
    clear[:, :400, 3] = 0
    Image.fromarray(clear).save(folder / "clear.png")
    dark_then_blue = "color=black:size=640x360:rate=25:duration=1[a];color=blue:size=640x360:rate=25:duration=19[b];[a][b]concat"
    ffmpeg("-filter_complex", dark_then_blue, "-pix_fmt", "yuv420p", folder / "film.mp4")
    ffmpeg("-display_rotation:v:0", "90", "-i", folder / "film.mp4", "-c", "copy", folder / "upright.mov")
    Image.fromarray(photo).save(folder / "cover.jpg")
    tone = ["-f", "lavfi", "-i", "sine=duration=7"]
    ffmpeg(*tone, "-i", folder / "cover.jpg", "-map", "0", "-map", "1", "-c:v", "copy", "-disposition:v", "attached_pic", folder / "song.mp3")
    ffmpeg(*tone, folder / "plain.wav")
    (folder / "words.txt").write_text("only words")
    (folder / "cut.jpg").write_bytes((folder / "photo.jpg").read_bytes()[:300])


class LookTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.samples = Path(folder.name)
        make_samples(cls.samples)

    def look(self, name):
        output = self.samples / f"{name}.webp"
        run = subprocess.run([self.program, self.samples / name, str(LONGEST), output], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(run.returncode, 0, run.stderr)
        return run.stdout, Image.open(io.BytesIO(output.read_bytes())) if output.exists() else None

    def test_pictures_are_shown_upright_and_measured(self):
        for name in ("photo.jpg", "turned.jpg", "phone.heic"):
            with self.subTest(name):
                said, picture = self.look(name)
                self.assertIn("size: Some((800, 500))", said)
                self.assertEqual(picture.size, (112, 70))
                seen = np.asarray(picture.convert("RGB").resize((320, 200))).astype(int)
                self.assertLess(np.abs(seen - scene()).mean(), 8)
                self.assertEqual(picture.info.get("icc_profile"), None if name == "turned.jpg" else WIDE)

    def test_a_small_picture_does_not_grow(self):
        self.assertEqual(self.look("tiny.png")[1].size, (64, 40))

    def test_what_can_be_seen_through_stays_so(self):
        alpha = np.asarray(self.look("clear.png")[1].convert("RGBA"))[..., 3]
        self.assertLess(alpha[:, :50].mean(), 5)
        self.assertGreater(alpha[:, -50:].mean(), 250)

    def test_a_video_shows_a_moment_after_its_dark_beginning(self):
        said, picture = self.look("film.mp4")
        self.assertIn("size: Some((640, 360)), seconds: Some(20", said)
        self.assertGreater(np.asarray(picture.convert("RGB"))[..., 2].mean(), 200)
        said, picture = self.look("upright.mov")
        self.assertIn("size: Some((360, 640))", said)
        self.assertEqual(picture.size, (63, 112))

    def test_sound_shows_its_cover_or_nothing(self):
        said, picture = self.look("song.mp3")
        self.assertIn("size: None, seconds: Some(7", said)
        self.assertEqual(picture.size, (112, 70))
        self.assertIsNone(self.look("plain.wav")[1])

    def test_a_document_shows_its_first_page(self):
        document = pymupdf.open()
        page = document.new_page(width=300, height=200)
        page.draw_rect(pymupdf.Rect(0, 0, 150, 200), fill=(0, 0, 1), color=None)
        document.new_page().draw_rect(pymupdf.Rect(0, 0, 600, 800), fill=(1, 0, 0), color=None)
        document.save(self.samples / "ığüş 照片.pdf")
        document.save(self.samples / "locked.pdf", encryption=pymupdf.PDF_ENCRYPT_AES_256, user_pw="a", owner_pw="b")
        (self.samples / "cut.pdf").write_bytes((self.samples / "ığüş 照片.pdf").read_bytes()[:200])
        said, picture = self.look("ığüş 照片.pdf")
        self.assertIn("size: None, seconds: None", said)
        self.assertEqual(picture.size, (112, 75))
        seen = np.asarray(picture.convert("RGB")).astype(int)
        self.assertLess(np.abs(seen[:, :50] - (0, 0, 255)).mean(), 5)
        self.assertGreater(seen[:, 62:].mean(), 250)
        for name in ("locked.pdf", "cut.pdf"):
            self.assertIsNone(self.look(name)[1], name)

    def test_a_drawing_shows_the_picture_procreate_keeps(self):
        seen = shown(write_procreate(self.samples / "art.procreate")["composite"], 4)
        said, picture = self.look("art.procreate")
        self.assertIn(f"size: Some(({seen.shape[1]}, {seen.shape[0]}))", said)
        self.assertEqual(max(picture.size), 112)

    def test_other_files_have_neither(self):
        said, picture = self.look("words.txt")
        self.assertIn("size: None, seconds: None", said)
        self.assertIsNone(picture)

    def test_a_cut_file_ends_with_a_message(self):
        run = subprocess.run([self.program, self.samples / "cut.jpg", "112", self.samples / "none"], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertNotEqual(run.returncode, 0)
        self.assertNotIn("panicked", run.stderr)


if __name__ == "__main__":
    unittest.main()
