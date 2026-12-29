"""Makes files fit a number of bytes, and measures every result with other programs.

Needs ffmpeg and ffprobe on the PATH.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
import re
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
from test_pictures import WIDE, notes, scene  # noqa: E402
from test_playing import complaints, ffmpeg, look, streams  # noqa: E402

MB = 1_000_000
CLOSE = 0.97


def grainy(width, height, grain=1):
    """A picture with noise, so that it weighs as much as a real photo. A camera's grain is larger than a dot."""
    rng = np.random.default_rng(1)
    noise = rng.normal(0, 14, (height // grain + 1, width // grain + 1)).repeat(grain, 0).repeat(grain, 1)[:height, :width, None]
    return np.clip(scene(width, height) + noise, 0, 255).astype(np.uint8)


def clouds(width, height):
    """As many colours as a real photo has."""
    rng = np.random.default_rng(4)
    layers = [np.asarray(Image.fromarray(rng.integers(0, 256, (cells * height // width, cells, 3), np.uint8)).resize((width, height), Image.BICUBIC)) * share
              for cells, share in ((8, 0.6), (32, 0.25), (160, 0.15))]
    return Image.fromarray(sum(layers).astype(np.uint8))


def make_samples(folder):
    photo = grainy(2000, 1250)
    Image.fromarray(photo).save(folder / "photo.jpg", quality=95, exif=notes(1), icc_profile=WIDE)
    Image.fromarray(photo).save(folder / "photo.png")
    Image.fromarray(photo).save(folder / "photo.webp", quality=95)
    # From one step to the next AVIF drops grain of a single dot altogether, and nine tenths of the bytes with it.
    Image.fromarray(grainy(2000, 1250, 2)).save(folder / "camera.png")
    write_heic(folder / "phone.heic", np.rot90(grainy(1200, 750)).copy(), quarter_turns=3, profile=WIDE, camera=notes(6).tobytes()[6:])
    Image.fromarray(scene(300, 188)).save(folder / "small.jpg")
    noisy = "testsrc2=size=1280x720:rate=60:duration=8,noise=alls=12:allf=t"
    sound = ["-f", "lavfi", "-i", "anoisesrc=duration=8:amplitude=0.3:color=pink"]
    x264 = ["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p"]
    makes = [
        ["-f", "lavfi", "-i", noisy, *sound, *x264, "-crf", "14", "-c:a", "aac", folder / "party.mov"],
        ["-f", "lavfi", "-i", "color=navy:size=640x360:rate=25:duration=600", "-f", "lavfi", "-i", "sine=duration=600", *x264, "-c:a", "aac", folder / "talk.mp4"],
        ["-f", "lavfi", "-i", "anoisesrc=duration=60:amplitude=0.3:color=pink,aformat=channel_layouts=stereo", folder / "song.wav"],
    ]
    with ThreadPoolExecutor(3) as pool:
        list(pool.map(lambda words: ffmpeg(*words), makes))
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-display_rotation:v:0", "90", "-i", folder / "party.mov", "-c", "copy", folder / "upright.mov"], check=True)


class FitTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.samples = Path(folder.name)
        make_samples(cls.samples)

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.output = Path(folder.name) / "out"

    def ask(self, source, *options, output=None):
        words = [self.program, self.samples / source, output or self.output, *options]
        return subprocess.run(words, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

    def made(self, source, *options):
        output = self.output / "-".join([source, *options]).replace("--", "")
        run = self.ask(source, *options, output=output)
        self.assertEqual(run.returncode, 0, run.stderr)
        files = list(output.iterdir())
        self.assertEqual(len(files), 1, files)
        return run.stdout, files[0]

    def test_pictures_stay_under_every_limit_and_keep_their_labels(self):
        jobs = [(name, limit, more) for name, more in (("photo.jpg", ()), ("photo.png", ()), ("photo.webp", ()), ("phone.heic", ()), ("camera.png", ("--to", "avif")))
                for limit in (900_000, 240_000, 40_000)]

        def check(job):
            name, limit, more = job
            _, path = self.made(name, "--under", f"{limit / 1000}KB", *more)
            with Image.open(path) as result:
                result.load()
                shape, format_, profile, day = result.size, result.format, result.info.get("icc_profile"), result.getexif().get(0x0132)
            seen = np.asarray(Image.open(path).convert("RGB").resize((320, 200))).astype(int)
            return job, path.stat().st_size, shape, format_, profile == WIDE, day, np.abs(seen - scene()).mean()

        with ThreadPoolExecutor(3) as pool:
            for (name, limit, more), size, shape, format_, wide, day, off in pool.map(check, jobs):
                with self.subTest(name=name, limit=limit, more=more, size=size, shape=shape):
                    self.assertLessEqual(size, limit)
                    self.assertGreater(size, limit * 0.4)
                    self.assertAlmostEqual(shape[0] / shape[1], 1.6, delta=0.02)
                    self.assertLess(off, 8)
                    self.assertEqual(format_, "AVIF" if more else {"jpg": "JPEG", "png": "PNG", "webp": "WEBP", "heic": "JPEG"}[name[-4:].strip(".")])
                    if name in ("photo.jpg", "phone.heic"):
                        self.assertEqual((wide, day), (True, "2026:07:01 10:00:00"))

    def test_a_smaller_picture_is_told(self):
        said, path = self.made("photo.png", "--under", "200KB")
        with Image.open(path) as result:
            self.assertIn(f"the picture is smaller now: {result.size[0]} x {result.size[1]} dots", said)
        self.assertIn("nothing lost", self.made("photo.jpg", "--under", "900KB")[0])

    def test_a_png_that_has_to_fit_gets_few_colours_or_fewer_dots(self):
        """Where that looks better: in a drawing, but not in a photo."""
        rng = np.random.default_rng(2)
        drawing = Image.new("RGB", (1200, 800), "white")
        for _ in range(900):
            (x, y), (width, height) = rng.integers(0, (1200, 800)), rng.integers(4, 60, 2)
            drawing.paste(tuple(int(value) for value in rng.integers(0, 256, 3)), (int(x), int(y), int(x + width), int(y + height)))
        drawing.save(self.samples / "drawing.png")
        # One byte less than it has, for then it is packed again and loses nothing.
        whole = self.made("drawing.png", "--under", f"{((self.samples / 'drawing.png').stat().st_size - 1) / 1000}KB")[1].stat().st_size
        for share in (0.85, 0.65):
            said, path = self.made("drawing.png", "--under", f"{int(whole * share) / 1000}KB")
            self.assertRegex(said, "it has at most (256|128|64|32|16) colours now")
            self.assertNotIn("the picture is smaller", said)
            self.assertLessEqual(path.stat().st_size, whole * share)
            with Image.open(path) as result:
                self.assertEqual((result.mode, result.size), ("P", (1200, 800)))
        clouds(960, 600).save(self.samples / "clouds.png")
        said, _ = self.made("clouds.png", "--under", "250KB")
        self.assertIn("the picture is smaller now", said)
        self.assertNotIn("colours now", said)

    def test_a_gif_fits_and_still_moves(self):
        for seconds, rate in ((3, 10), (1, 10)):
            ffmpeg("-f", "lavfi", "-i", f"testsrc2=size=480x300:rate={rate}:duration={seconds},noise=alls=8:allf=t", self.samples / f"moves-{seconds}.gif")
        whole = (self.samples / "moves-1.gif").stat().st_size
        said, path = self.made("moves-1.gif", "--under", f"{whole // 3 / 1000}KB")
        with Image.open(path) as result:
            self.assertEqual((result.format, result.n_frames), ("GIF", 10))
            self.assertIn(f"the picture is smaller now: {result.size[0]} x {result.size[1]} dots", said)
        self.assertTrue(whole / 6 < path.stat().st_size <= whole / 3, (whole, path.stat().st_size))

        ffmpeg("-i", self.samples / "moves-3.gif", "-pix_fmt", "yuv420p", self.samples / "moves.mp4")
        # The film itself shows 10 pictures a second.
        for limit, rate in ((1_000_000, 10), (25_000, 8)):
            with self.subTest(limit=limit):
                said, path = self.made("moves.mp4", "--to", "gif", "--under", f"{limit / 1000}KB")
                self.assertTrue(limit / 2 < path.stat().st_size <= limit, path.stat().st_size)
                self.assertIn("the picture is smaller now", said)
                self.assertIn(f"a GIF has no sound, {rate} pictures a second", said)
                with Image.open(path) as result:
                    self.assertAlmostEqual(result.n_frames, 3 * rate, delta=1)

    def test_what_fits_already_stays_as_it_is(self):
        said, path = self.made("small.jpg", "--under", "1MB")
        self.assertEqual(path.read_bytes(), (self.samples / "small.jpg").read_bytes())
        self.assertIn("nothing lost", said)

    def test_videos_use_the_limit_and_never_pass_it(self):
        for name, limit in (("party.mov", 3 * MB), ("upright.mov", MB)):
            with self.subTest(name=name, limit=limit):
                said, path = self.made(name, "--under", f"{limit / MB}MB")
                self.assertEqual(path.suffix, ".mp4")
                self.assertLessEqual(path.stat().st_size, limit)
                self.assertGreaterEqual(path.stat().st_size, limit * CLOSE)
                self.assertEqual(complaints(path), b"")
                told = look(path)
                video = streams(told, "video")[0]
                self.assertAlmostEqual(float(told["format"]["duration"]), 8, delta=0.2)
                self.assertEqual(len(streams(told, "audio")), 1)
                self.assertEqual(video["width"] < video["height"], name == "upright.mov")
                before = "720 x 1280" if name == "upright.mov" else "1280 x 720"
                if f"{video['width']} x {video['height']}" != before:
                    self.assertIn(f"the video is {video['width']} x {video['height']} now, it was {before}", said)

    def test_every_kind_of_video_fits(self):
        for ending, codecs in (("webm", ("vp9", "opus")), ("avi", ("mpeg4", "mp3")), ("mkv", ("h264", "aac"))):
            with self.subTest(ending=ending):
                _, path = self.made("party.mov", "--to", ending, "--under", "2MB")
                self.assertTrue(2 * MB * CLOSE <= path.stat().st_size <= 2 * MB, path.stat().st_size)
                self.assertEqual(complaints(path), b"")
                told = look(path)
                self.assertEqual(tuple(streams(told, kind)[0]["codec_name"] for kind in ("video", "audio")), codecs)
                self.assertAlmostEqual(float(told["format"]["duration"]), 8, delta=0.2)

    def test_a_video_that_cannot_fit_names_a_size_that_would_do(self):
        run = self.ask("talk.mp4", "--under", "1MB")
        self.assertEqual(run.returncode, 1)
        least = float(re.search(r"it needs about ([\d.]+) MB", run.stderr)[1])
        self.assertGreater(least, 1)
        self.assertEqual(list(self.output.iterdir()) if self.output.exists() else [], [])

    def test_a_noisy_avi_names_a_size_that_does(self):
        """Its writer gives up long before the bits are so few that no plan is made."""
        noisy = "testsrc2=size=640x360:rate=30:duration=4,noise=alls=60:allf=t"
        ffmpeg("-f", "lavfi", "-i", noisy, "-c:v", "libx264", "-qp", "10", "-pix_fmt", "yuv420p", self.samples / "noisy.mp4")
        run = self.ask("noisy.mp4", "--to", "avi", "--under", "60KB")
        self.assertEqual(run.returncode, 1)
        told = re.search("it needs about ([0-9.]+) (KB|MB)", run.stderr)
        self.assertIsNotNone(told, run.stderr)
        _, path = self.made("noisy.mp4", "--to", "avi", "--under", told[1] + told[2])
        self.assertEqual(complaints(path), b"")

    def test_sound_takes_as_many_bits_as_there_is_room_for(self):
        said, path = self.made("song.wav", "--under", "1MB")
        self.assertEqual(path.suffix, ".mp3")
        self.assertLessEqual(path.stat().st_size, MB)
        self.assertGreater(path.stat().st_size, 0.8 * MB)
        said, path = self.made("song.wav", "--under", "400KB", "--to", "m4a")
        self.assertLessEqual(path.stat().st_size, 400_000)
        self.assertIn("mono", said)
        self.assertIn("it needs about", self.ask("song.wav", "--under", "100KB").stderr)

    def test_files_for_one_message_fit_together(self):
        together = self.samples / "together"
        together.mkdir(exist_ok=True)
        for name in ("photo.jpg", "small.jpg", "party.mov"):
            (together / name).write_bytes((self.samples / name).read_bytes())
        run = self.ask("together", "--all-under", "4MB")
        self.assertEqual(run.returncode, 0, run.stderr)
        sizes = {path.name: path.stat().st_size for path in self.output.iterdir()}
        self.assertEqual(sorted(sizes), ["party.mp4", "photo.jpg", "small.jpg"])
        self.assertLessEqual(sum(sizes.values()), 4 * MB)
        self.assertEqual(sizes["small.jpg"], (self.samples / "small.jpg").stat().st_size)
        self.assertGreater(sum(sizes.values()), 3 * MB)

    def test_a_wrong_size_or_kind_is_refused(self):
        self.assertIn("a size looks like", self.ask("photo.jpg", "--under", "20").stderr)
        (self.samples / "note.txt").write_text("words " * 1000)
        self.assertIn("cannot be fitted to a size", self.ask("note.txt", "--under", "1KB").stderr)


if __name__ == "__main__":
    unittest.main()
