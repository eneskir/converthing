"""Pictures that move: from one kind to another without a loss, out of a video, and out of several pictures; and sounds that
become videos of one picture. Compared dot by dot and moment by moment by Pillow and FFmpeg.

Needs ffmpeg and ffprobe on the PATH.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
import hashlib
import io
import json
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np
from PIL import Image, ImageSequence

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402
from test_frames import FINE, SMALL, apart, ffmpeg, film, number_of, numbered, photo  # noqa: E402

TIMES = [120, 40, 500, 30, 200, 90]


def drawn(count=6, colours=6):
    """Something that wanders over a ground with holes; more colours than a table holds where that is asked for."""
    rng = np.random.default_rng(3)
    table = np.concatenate([rng.integers(0, 256, (colours - 1, 4)), [[0, 0, 0, 0]]]).astype(np.uint8)
    table[:-1, 3] = 255
    ground = rng.integers(0, colours, (15, 20)).repeat(6, 0).repeat(6, 1)
    pictures = []
    for number in range(count):
        places = ground.copy()
        places[number * 9 : number * 9 + 20, number * 11 : number * 11 + 25] = number % colours
        pictures.append(table[places])
    return pictures


def read(path):
    """The pictures, the thousandths of a second each is seen, and how often all of it plays."""
    with Image.open(path) as picture:
        pictures, times = [], []
        for shown in ImageSequence.Iterator(picture):
            dots = np.asarray(shown.convert("RGBA")).copy()
            dots[dots[..., 3] == 0] = 0
            pictures.append(dots)
            times.append(round(picture.info.get("duration", 0)))
        return pictures, times, picture.info.get("loop")


def told(path):
    run = subprocess.run(["ffprobe", "-v", "error", "-show_streams", "-show_format", "-of", "json", str(path)], capture_output=True, check=True)
    return json.loads(run.stdout)


def sound_of(path):
    """What the packets of the sound hold, as they are."""
    packets = subprocess.run(["ffprobe", "-v", "error", "-select_streams", "a", "-show_packets", "-show_data_hash", "md5", "-show_entries", "packet=data_hash", "-of", "csv=p=0", str(path)],
                             capture_output=True, check=True).stdout
    parts = re.findall(rb"MD5:[0-9a-f]+", packets)
    return len(parts), hashlib.md5(b"".join(parts)).hexdigest()


def at(path, second):
    return Image.open(io.BytesIO(ffmpeg("-ss", second, "-i", path, "-frames:v", 1, "-c:v", "png", "-f", "image2pipe", "pipe:1"))).convert("RGB")


class MovingTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.samples = Path(folder.name)
        for number in range(1, 5):
            Image.fromarray(numbered(number)).save(cls.samples / f"{number}.png")
        ffmpeg("-f", "lavfi", "-i", "sine=440:d=12.3", "-c:a", "libmp3lame", "-metadata", "title=A song", cls.samples / "plain.mp3")
        Image.fromarray(photo("astronaut.png", (500, 500))).save(cls.samples / "cover.jpg", quality=95)
        ffmpeg("-i", cls.samples / "plain.mp3", "-i", cls.samples / "cover.jpg", "-map", 0, "-map", 1, "-c", "copy", "-disposition:v", "attached_pic", cls.samples / "song.mp3")

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.out = Path(folder.name)

    def run_it(self, *words):
        return subprocess.run([self.program, *map(str, words)], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

    def made(self, source, to, *words):
        run = self.run_it(source, self.out, "--to", to, "--overwrite", *words)
        self.assertEqual(run.returncode, 0, run.stderr)
        return self.out / f"{Path(source).stem}.{to}", run.stdout

    def shown(self, name, *words):
        run = self.run_it("show", self.out / name, *words, "--overwrite")
        self.assertEqual(run.returncode, 0, run.stderr)
        return self.out / name, run.stdout

    def saved(self, name, pictures, plays, **more):
        first, *rest = [Image.fromarray(picture) for picture in pictures]
        first.save(self.samples / name, save_all=True, append_images=rest, duration=(TIMES * 2)[: len(pictures)], **({} if plays is None else {"loop": plays}), **more)
        return self.samples / name

    def test_nothing_is_lost_between_the_kinds_that_keep_every_dot(self):
        few, many = drawn(), drawn(colours=290)
        exact = {"lossless": True, "exact": True}
        sources = [self.saved("few.png", few, 3), self.saved("many.png", many, 0), self.saved("few.gif", few, 0, disposal=2)]
        for source in sources:
            pictures, times, plays = read(source)
            self.assertEqual(times, TIMES)
            for to in ("png", "webp", "gif"):
                if source.suffix == f".{to}" or (source.stem, to) == ("many", "gif"):
                    continue
                with self.subTest(source=source.name, to=to):
                    path, losses = self.made(source, to)
                    seen, seen_times, seen_plays = read(path)
                    self.assertEqual(seen_times, times)
                    self.assertTrue(all(np.array_equal(one, other) for one, other in zip(pictures, seen, strict=True)))
                    # A GIF tells how often it comes again after the first time.
                    self.assertEqual(seen_plays, plays - 1 if to == "gif" and plays else plays)
                    self.assertNotIn("animation", losses)
        path, _ = self.made(self.saved("lossless.webp", few, 2, **exact), "png")
        self.assertTrue(all(np.array_equal(one, other) for one, other in zip(few, read(path)[0], strict=True)))
        self.assertEqual(read(path)[1:], (TIMES, 2))

    def test_a_moving_png_is_smaller_than_that_of_others(self):
        source = self.saved("weight.gif", drawn(12), 0, disposal=2)
        path, _ = self.made(source, "png")
        pictures, times, _ = read(source)
        with Image.open(source) as picture:
            picture.save(self.out / "pillow.png", save_all=True, optimize=True)
        ffmpeg("-i", source, "-f", "apng", self.out / "ffmpeg.png")
        self.assertLess(path.stat().st_size, 0.9 * min((self.out / name).stat().st_size for name in ("pillow.png", "ffmpeg.png")))

    def test_avif_moves_too_and_comes_back(self):
        pictures = [np.dstack([photo("chelsea.png", (160, 120), left / 8), np.full((120, 160), 255, np.uint8)]) for left in range(6)]
        for picture in pictures:
            picture[:30, :40] = 0
        path, _ = self.made(self.saved("cat.png", pictures, 0), "avif")
        seen, times, _ = read(path)
        self.assertEqual(times, TIMES)
        for one, other in zip(pictures, seen, strict=True):
            self.assertLess(apart(one[32:, 42:, :3], other[32:, 42:, :3]), 2)
            self.assertLess(other[:28, :38, 3].max(), 20)
        back, _ = self.made(path, "webp")
        self.assertEqual(read(back)[1], TIMES)

    def test_a_video_goes_on_moving(self):
        source = self.samples / "count.mp4"
        film(source, [numbered(number) for number in range(50)], *FINE, "-pix_fmt", "yuv420p", "-colorspace", "smpte170m")
        for to, rate in (("webp", 25), ("avif", 25), ("png", 15), ("gif", 15)):
            with self.subTest(to=to):
                path, _ = self.made(source, to, "--moving")
                pictures, times, _ = read(path)
                self.assertAlmostEqual(sum(times), 2000, delta=70)
                numbers = [number_of(Image.fromarray(picture)) for picture in pictures]
                self.assertEqual(len(numbers), 50 if rate == 25 else 30)
                self.assertTrue(all(abs(number - place * 25 / rate) <= 1 for place, number in enumerate(numbers)), numbers)
        run = self.run_it(source, self.out, "--to", "jpg", "--moving")
        self.assertIn("a video goes on moving as a GIF, WebP, PNG or AVIF", run.stderr)
        path, _ = self.made(source, "webp", "--moving", "--under", "20KB")
        self.assertLessEqual(path.stat().st_size, 20_000)

    def test_a_song_becomes_a_video_of_its_cover(self):
        for to, untouched in (("mp4", True), ("mov", True), ("mkv", True), ("avi", True), ("webm", False)):
            with self.subTest(to=to):
                path, losses = self.made(self.samples / "song.mp3", to)
                self.assertIn("nothing lost", losses)
                about = told(path)
                length = float(told(self.samples / "song.mp3")["format"]["duration"])
                self.assertAlmostEqual(float(about["format"]["duration"]), length, delta=0.15)
                self.assertEqual({name.lower(): value for name, value in about["format"]["tags"].items()}["title"], "A song")
                if untouched:
                    self.assertEqual(sound_of(path), sound_of(self.samples / "song.mp3"))
                cover = Image.open(self.samples / "cover.jpg").resize((640, 640), Image.LANCZOS)
                for second in (0, 11.5):
                    seen = at(path, second)
                    self.assertEqual(seen.size, (640, 640))
                    self.assertLess(apart(seen, cover), 2.5)
        self.assertGreater(np.asarray(at(self.made(self.samples / "plain.mp3", "mp4")[0], 5)).std(), 10)
        given, losses = self.made(self.samples / "song.mp3", "mp4", "--picture", self.samples / "2.png")
        self.assertEqual(number_of(at(given, 6)), 2)
        self.assertIn("the cover picture is not there", losses)

    def test_a_sound_without_a_cover_shows_how_loud_it_is(self):
        source = self.samples / "swell.wav"
        ffmpeg("-f", "lavfi", "-i", "sine=440:d=6,volume='if(lt(t,3),0.05,1)':eval=frame", source)
        path, _ = self.made(source, "mp4")
        shown = np.asarray(at(path, 2).convert("RGB"))[..., 1].astype(int)
        self.assertEqual(shown.shape, (1080, 1920))
        self.assertLess(abs(shown[:300] - 32).max(), 4)
        middle = shown[540] > 126
        self.assertEqual(np.flatnonzero(np.diff(middle.astype(int)) == 1).size, 96)
        quiet, loud = [(shown[:, column] > 126).sum() for column in (np.flatnonzero(middle)[place] for place in (4, -5))]
        self.assertGreater(quiet, 15)
        self.assertLess(quiet, 80)
        self.assertAlmostEqual(loud, 406, delta=8)

    def test_a_standing_picture_takes_few_bytes(self):
        path, _ = self.made(self.samples / "song.mp3", "mp4")
        plain = self.out / "plain-way.mp4"
        ffmpeg("-loop", 1, "-i", self.samples / "cover.jpg", "-i", self.samples / "plain.mp3", "-vf", "scale=640:640", "-c:v", "libx264", "-tune", "stillimage", "-crf", 18,
               "-pix_fmt", "yuv420p", "-c:a", "copy", "-shortest", plain)
        self.assertLess(path.stat().st_size, plain.stat().st_size)

    def test_songs_beside_videos_stay_songs(self):
        folder = self.samples / "both"
        folder.mkdir()
        film(folder / "clip.mov", [numbered(1)] * 5, *FINE, "-pix_fmt", "yuv420p")
        (folder / "song.mp3").write_bytes((self.samples / "song.mp3").read_bytes())
        self.assertEqual(self.run_it(folder, self.out, "--to", "mp4").returncode, 0)
        self.assertEqual([path.name for path in self.out.iterdir()], ["clip.mp4"])

    def test_several_pictures_become_one_that_moves(self):
        names = [self.samples / "1.png", f"{self.samples / '2.png'}@1.5", self.samples / "3.png", self.samples / "4.png"]
        for ending in ("gif", "png", "webp", "avif"):
            for words, times in (([], [500, 1500, 500, 500]), (["--each", "0.04"], [40, 1500, 40, 40])):
                with self.subTest(ending=ending, words=words):
                    pictures, seen, _ = read(self.shown(f"moves.{ending}", *names, *words)[0])
                    self.assertEqual([number_of(Image.fromarray(picture)) for picture in pictures], [1, 2, 3, 4])
                    self.assertEqual(seen, times)
        exact, _, _ = read(self.out / "moves.webp")
        self.assertTrue(np.array_equal(exact[0][..., :3], numbered(1)))

    def test_several_pictures_become_a_video(self):
        names = [self.samples / "1.png", f"{self.samples / '2.png'}@1.5", self.samples / "3.png", self.samples / "4.png"]
        for ending in ("mp4", "mov", "mkv", "webm", "avi"):
            with self.subTest(ending=ending):
                path, _ = self.shown(f"film.{ending}", *names)
                self.assertAlmostEqual(float(told(path)["format"]["duration"]), 10.5, delta=0.1)
                self.assertEqual([number_of(at(path, second)) for second in (0, 2.9, 3.1, 4.4, 4.6, 7.4, 7.6, 10.3)], [1, 1, 2, 2, 3, 3, 4, 4])
        # They share the length of the sound, which stays as it is.
        path, _ = self.shown("song.mp4", *(self.samples / f"{number}.png" for number in range(1, 5)), "--sound", self.samples / "song.mp3")
        self.assertEqual(sound_of(path), sound_of(self.samples / "song.mp3"))
        self.assertEqual([number_of(at(path, second)) for second in (1, 4, 7, 11.9)], [1, 2, 3, 4])
        path, _ = self.shown("small.mp4", *names, "--sound", self.samples / "song.mp3", "--under", "240KB")
        self.assertLessEqual(path.stat().st_size, 240_000)

    def test_one_picture_becomes_a_video_too(self):
        for name, words in (("one.mp4", []), ("one.webm", []), ("one-small.mp4", ["--under", "100KB"])):
            with self.subTest(name=name):
                path, _ = self.shown(name, f"{self.samples / '2.png'}@7", *words)
                self.assertAlmostEqual(float(told(path)["format"]["duration"]), 7, delta=0.1)
                self.assertEqual([number_of(at(path, second)) for second in (0, 6.8)], [2, 2])
        for ending in ("gif", "png", "webp", "avif"):
            with self.subTest(ending=ending):
                pictures, _, _ = read(self.shown(f"one.{ending}", self.samples / "2.png")[0])
                self.assertEqual([number_of(Image.fromarray(picture)) for picture in pictures], [2])

    def test_a_limit_holds_for_a_sound_and_the_picture_seen_with_it(self):
        song = self.samples / "song.mp3"
        for to, limit in (("mp4", 150), ("mkv", 150), ("webm", 120)):
            with self.subTest(to=to):
                path, _ = self.made(song, to, "--picture", self.samples / "2.png", "--under", f"{limit}KB")
                self.assertLessEqual(path.stat().st_size, limit * 1000)
                self.assertEqual([number_of(at(path, second)) for second in (0, 6, 11.5)], [2, 2, 2])
                self.assertAlmostEqual(float(told(path)["format"]["duration"]), float(told(song)["format"]["duration"]), delta=0.15)

    def test_pictures_of_other_shapes_and_a_folder_of_them(self):
        folder = self.samples / "steps"
        folder.mkdir()
        for number in (1, 2, 10):
            Image.fromarray(numbered(number)).save(folder / f"step {number}.png")
        (folder / "notes.txt").write_text("not a picture", encoding="utf-8")
        pictures, _, _ = read(self.shown("steps.gif", folder)[0])
        self.assertEqual([number_of(Image.fromarray(picture)) for picture in pictures], [1, 2, 10])
        tall = self.samples / "tall.png"
        Image.fromarray(photo("chelsea.png", (180, 360))).save(tall)
        pictures, _, _ = read(self.shown("mixed.webp", self.samples / "1.png", self.samples / "2.png", tall)[0])
        self.assertEqual({picture.shape for picture in pictures}, {(360, 640, 4)})
        self.assertEqual((pictures[2][:, 0, 3].max(), pictures[2][180, 320, 3]), (0, 255))
        run = self.run_it("show", self.out / "none.pdf", tall)
        self.assertEqual((run.returncode, (self.out / "none.pdf").exists()), (1, False))
        run = self.run_it("show", self.out / "none.gif", tall, folder / "notes.txt")
        self.assertIn("notes.txt: not done, a video is made of pictures", run.stderr)
        self.assertFalse((self.out / "none.gif").exists())

    def test_broken_moving_pictures_are_refused_or_told(self):
        whole = self.saved("whole.png", drawn(), 0).read_bytes()
        rng = np.random.default_rng(9)
        for number in range(12):
            broken = bytearray(whole if number % 2 else whole[: int(rng.integers(40, len(whole)))])
            for place in rng.integers(33, len(broken), 3):
                broken[place] = int(rng.integers(0, 256))
            path = self.samples / f"broken-{number}.png"
            path.write_bytes(broken)
            for to in ("webp", "gif"):
                run = self.run_it(path, self.out, "--to", to, "--overwrite")
                self.assertIn(run.returncode, (0, 1), run.stderr)
                self.assertNotIn("panicked", run.stderr)


if __name__ == "__main__":
    unittest.main()
