"""Takes a part out of sounds and videos made here, and looks up which of their pictures and sounds came along.

Every picture carries its own number, and the sound is noise, so any moment of it is found again.
Usage: python -X utf8 -m unittest discover -s bench -p "test_parts.py"   (from the repository root)
"""
import hashlib
import json
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402
from test_playing import complaints, ffmpeg, look, streams  # noqa: E402

LENGTH, RATE, HEARD = 8, 25, 48000
NUMBERED = ["-f", "lavfi", "-i", f"color=black:size=320x180:rate={RATE}:duration={LENGTH},format=gray,"
            "geq=lum='if(mod(floor(N/pow(2,floor(X/40))),2),235,16)',noise=alls=6:allf=t"]
NOISE = ["-f", "lavfi", "-i", f"anoisesrc=duration={LENGTH}:amplitude=0.3:seed=7:sample_rate={HEARD},lowpass=f=3000"]
BOTH = [*NUMBERED, *NOISE]
WORDS = "1\n00:00:00,500 --> 00:00:01,000\nearly\n\n2\n00:00:03,000 --> 00:00:04,000\nwithin\n\n3\n00:00:06,000 --> 00:00:07,000\nlate\n"
SONG = ["-metadata", "title=Holiday", "-metadata", "artist=Someone"]
H264 = ["-c:v", "libx264", "-preset", "medium", "-g", "50", "-bf", "3", "-pix_fmt", "yuv420p"]


def make_samples(folder):
    (folder / "words.srt").write_text(WORDS)
    (folder / "marks.txt").write_text(";FFMETADATA1\n" + "".join(
        f"[CHAPTER]\nTIMEBASE=1/1\nSTART={begin}\nEND={begin + 4}\ntitle=part {begin}\n" for begin in (0, 4)))
    ffmpeg("-f", "lavfi", "-i", "color=red:size=90x90", "-frames:v", "1", folder / "cover.jpg")
    covered = [*NOISE, "-i", folder / "cover.jpg", "-map", "0", "-map", "1", "-c:v", "copy", "-disposition:v", "attached_pic", *SONG]
    hevc = ["-c:v", "libx265", "-preset", "ultrafast", "-x265-params", "log-level=none:keyint=50", "-pix_fmt", "yuv420p10le",
            "-vf", "setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=bt2020nc"]
    makes = [
        [*BOTH, "-i", folder / "marks.txt", "-map_metadata", "2", *H264, "-c:a", "aac", *SONG, folder / "film.mp4"],
        [*BOTH, "-c:v", "mpeg4", "-q:v", "3", "-g", "50", "-c:a", "pcm_s16le", folder / "camera.mov"],
        [*BOTH, "-i", folder / "words.srt", "-map", "0", "-map", "1", "-map", "2", *hevc, "-c:a", "ac3", "-c:s", "srt", folder / "bright.mkv"],
        [*BOTH, *H264, "-c:a", "aac", folder / "plain.mkv"],
        [*BOTH, "-c:v", "libvpx-vp9", "-deadline", "realtime", "-cpu-used", "8", "-g", "50", "-c:a", "libopus", folder / "web.webm"],
        [*BOTH, "-c:v", "mpeg4", "-q:v", "3", "-g", "50", "-c:a", "libmp3lame", folder / "old.avi"],
        [*BOTH, "-c:v", "wmv2", "-q:v", "3", "-c:a", "wmav2", folder / "older.wmv"],
        [*NOISE, "-c:a", "pcm_s24le", *SONG, folder / "studio.wav"],
        [*NOISE, "-c:a", "pcm_f32le", folder / "float.wav"],
        [*NOISE, "-c:a", "pcm_s16be", folder / "apple.aiff"],
        [*covered, "-c:a", "flac", folder / "song.flac"],
        [*covered, "-c:a", "libmp3lame", folder / "song.mp3"],
        [*covered, "-c:a", "aac", folder / "song.m4a"],
        [*NOISE, "-c:a", "libopus", *SONG, folder / "voice.ogg"],
        [*NOISE, "-c:a", "aac", folder / "stream.aac"],
    ]
    with ThreadPoolExecutor(4) as pool:
        list(pool.map(lambda words: ffmpeg(*words), makes))


def numbers(path):
    """Which pictures of the source a player shows, in their order."""
    words = ["ffmpeg", "-v", "error", "-i", path, "-map", "0:v:0", "-fps_mode", "passthrough", "-vf", "scale=320:180", "-pix_fmt", "gray", "-f", "rawvideo", "-"]
    dots = np.frombuffer(subprocess.run(words, check=True, capture_output=True, timeout=HANGS_AFTER).stdout, np.uint8).reshape(-1, 180, 320)
    middles = dots[:, 60:120].reshape(len(dots), 60, 8, 40)[:, :, :, 10:30].mean(axis=(1, 3)) > 126
    return (middles * (1 << np.arange(8))).sum(axis=1).tolist()


def within(path, begin, end):
    """Which pictures of the source are shown between these seconds, by the times that the file tells."""
    words = ["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries", "frame=pts_time", "-of", "json", path]
    times = [float(frame["pts_time"]) for frame in json.loads(subprocess.run(words, check=True, capture_output=True).stdout)["frames"]]
    return [number for number, time in zip(numbers(path), times, strict=True) if begin - 0.001 <= time < end - 0.001]


def heard(path, by_time=False):
    """What is heard of it. By its times it begins with silence where the file says that the first sound comes later."""
    steps = ["-af", "aresample=async=1:first_pts=0"] if by_time else []
    words = ["ffmpeg", "-v", "error", "-i", path, "-map", "0:a:0", *steps, "-ac", "1", "-ar", str(HEARD), "-f", "f32le", "-"]
    return np.frombuffer(subprocess.run(words, check=True, capture_output=True, timeout=HANGS_AFTER).stdout, np.float32)


def place(part, whole):
    """The second of the whole that the middle of the part comes from, less how far that is from the part's beginning."""
    middle = len(part) // 2
    piece = part[middle - 8192:middle + 8192]
    size = 1 << (len(whole) + len(piece)).bit_length()
    alike = np.fft.irfft(np.fft.rfft(whole, size) * np.conj(np.fft.rfft(piece, size)), size)
    return (int(alike[:len(whole)].argmax()) - middle + 8192) / HEARD


class PartsTest(unittest.TestCase):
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
        self.output = Path(folder.name)

    def ask(self, name, part, *more):
        folder = self.output / f"{name}-{part.replace(':', '.')}-{'-'.join(more).strip('-')}"
        words = [self.program, self.samples / name, folder, "--part", part, *more]
        run = subprocess.run(words, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        return run, next(iter(folder.glob("*")), None) if folder.exists() else None

    def cut(self, name, part, *more):
        run, result = self.ask(name, part, *more)
        self.assertEqual(run.returncode, 0, run.stderr)
        for made in result.iterdir() if result.is_dir() else [result]:
            self.assertEqual(complaints(made), b"")
        return run.stdout, result

    def each(self, jobs, check):
        with ThreadPoolExecutor(4) as pool:
            done = [(job, pool.submit(check, *job)) for job in jobs]
            for job, one in done:
                with self.subTest(job):
                    one.result()

    def test_a_video_has_exactly_the_pictures_of_its_part(self):
        """From picture 55, which none of these files can be entered at, to 124."""
        exact = [("film.mp4",), ("camera.mov",), ("bright.mkv",), ("plain.mkv",), ("web.webm",), ("old.avi",), ("older.wmv",),
                 ("film.mp4", "webm"), ("film.mp4", "mov"), ("film.mp4", "mkv"), ("plain.mkv", "mp4"), ("bright.mkv", "mp4"), ("film.mp4", "avi")]

        def check(name, ending=None):
            said, result = self.cut(name, "0:02.2-5", *(["--to", ending] if ending else []))
            self.assertEqual(result.suffix[1:], ending or name.split(".")[1].replace("wmv", "mp4"))
            wanted = within(self.samples / name, 2.2, 5)
            self.assertGreater(len(wanted), 68)
            self.assertEqual(numbers(result), wanted, said)
            self.assertAlmostEqual(place(heard(result, True), heard(self.samples / name, True)), 2.2, delta=0.05, msg=said)
            self.assertAlmostEqual(float(look(result)["format"]["duration"]), 2.8, delta=0.08)

        self.each(exact, check)

    def test_a_video_stays_as_it_is_where_it_can(self):
        """An MP4 always, an MKV from a picture that it can be entered at."""
        for name, begin in (("film.mp4", 2.2), ("plain.mkv", 1.96), ("web.webm", 2), ("old.avi", 2), ("bright.mkv", 0), ("bright.mkv", 2)):
            with self.subTest(name):
                said, result = self.cut(name, f"{begin}-{begin + 3}")
                self.assertNotIn("compressed once more", said)
                shown = numbers(result)
                self.assertEqual(shown[:60], within(self.samples / name, begin, 8)[:60])
                self.assertLess(len(shown), 80)
                self.assertAlmostEqual(place(heard(result, True), heard(self.samples / name, True)), begin, delta=0.05, msg=said)
                hashes = []
                for path in (self.samples / name, result):
                    words = ["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries", "packet=data_hash", "-show_data_hash", "md5", "-of", "csv=p=0", path]
                    hashes.append(set(subprocess.run(words, check=True, capture_output=True).stdout.split()))
                # A file in Annex B or with other heads has other bytes; these kinds keep them.
                self.assertLessEqual(len(hashes[1] - hashes[0]), 1)

    def test_what_stays_unseen_in_the_file_is_told(self):
        said, _ = self.cut("film.mp4", "2.2-5")
        self.assertIn("0.2 seconds before its beginning stay in the file", said)
        said, _ = self.cut("film.mp4", "1.96-5")
        self.assertNotIn("stay in the file", said)
        # Just behind a picture that this file can be entered at, and at that very one.
        for part, unseen in (("2-5", True), ("1.96-5", False)):
            said, result = self.cut("plain.mkv", part, "--to", "mp4")
            self.assertEqual("stay in the file" in said, unseen, said)
            words = ["ffprobe", "-v", "error", "-ignore_editlist", "1", "-select_streams", "v:0", "-count_packets", "-show_entries", "stream=nb_read_packets", "-of", "csv=p=0", result]
            held = int(subprocess.run(words, check=True, capture_output=True).stdout.split()[0]) - len(numbers(result))
            self.assertEqual(held > 40, unseen, f"{held} pictures more than are shown")
            self.assertEqual(numbers(result), within(self.samples / "plain.mkv", float(part.split("-")[0]), 5))

    def test_the_colours_of_a_bright_video_stay(self):
        said, result = self.cut("bright.mkv", "2.2-5")
        self.assertIn("compressed once more", said)
        self.assertNotIn("HDR", said)
        stream = streams(look(result), "video")[0]
        self.assertEqual((stream["codec_name"], stream["pix_fmt"], stream["color_transfer"], stream["color_primaries"]), ("hevc", "yuv420p10le", "smpte2084", "bt2020"))

    def test_a_sound_begins_and_ends_where_it_should(self):
        names = ("studio.wav", "float.wav", "apple.aiff", "song.flac", "song.mp3", "song.m4a", "voice.ogg", "stream.aac")

        def check(name, ending=None):
            said, result = self.cut(name, "2.2-5", *(["--to", ending] if ending else []))
            whole, part = heard(self.samples / name), heard(result)
            is_exact = name in ("studio.wav", "float.wav", "apple.aiff", "song.flac") or ending
            self.assertAlmostEqual(place(part, whole), 2.2, delta=0.002 if is_exact else 0.04, msg=said)
            self.assertAlmostEqual(len(part) / HEARD, 2.8, delta=0.002 if is_exact and not ending else 0.06)
            if is_exact and not ending:
                begin = round(2.2 * HEARD)
                np.testing.assert_array_equal(part, whole[begin:begin + len(part)])
            before, after = look(self.samples / name), look(result)
            if not ending:
                self.assertEqual(streams(before, "audio")[0]["codec_name"], streams(after, "audio")[0]["codec_name"])
            self.assertIn("nothing lost", said)

        self.each([(name,) for name in names] + [("voice.ogg", "wav"), ("studio.wav", "mp3"), ("film.mp4", "mp3"), ("voice.ogg", "m4a")], check)

    def test_titles_covers_subtitles_and_chapters_come_along(self):
        for name in ("song.mp3", "song.m4a", "song.flac"):
            with self.subTest(name):
                told = look(self.cut(name, "2.2-5")[1])
                self.assertTrue(any(stream["disposition"]["attached_pic"] for stream in told["streams"]))
                self.assertEqual({key.lower(): value for key, value in told["format"]["tags"].items()}["title"], "Holiday")
        _, result = self.cut("bright.mkv", "2.2-5")
        words = ["ffmpeg", "-v", "error", "-i", result, "-map", "0:s:0", "-f", "srt", "-"]
        shown = subprocess.run(words, check=True, capture_output=True).stdout.decode().split()
        self.assertIn("within", shown)
        self.assertNotIn("early", shown)
        self.assertNotIn("late", shown)
        self.assertTrue(shown[1].startswith("00:00:00,8"), shown)
        told = subprocess.run(["ffprobe", "-v", "error", "-show_chapters", "-of", "csv=p=0", self.cut("film.mp4", "2.2-5")[1]], check=True, capture_output=True).stdout.decode()
        self.assertEqual([line.split(",")[-1] for line in told.split()] and len(told.splitlines()), 2, told)

    def test_a_part_becomes_other_things_and_fits_a_size(self):
        _, result = self.cut("film.mp4", "2.2-5", "--to", "gif")
        self.assertAlmostEqual(float(look(result)["format"]["duration"]), 2.8, delta=0.1)
        for ending in ("mp4", "webm"):
            _, result = self.cut("film.mp4", "2.2-5", "--under", "90KB", "--to", ending)
            self.assertLessEqual(result.stat().st_size, 90_000)
            self.assertEqual(numbers(result)[0], 55)
            self.assertAlmostEqual(float(look(result)["format"]["duration"]), 2.8, delta=0.08)
        _, result = self.cut("song.mp3", "2.2-5", "--to", "mp4")
        self.assertAlmostEqual(float(look(result)["format"]["duration"]), 2.8, delta=0.08)
        self.assertAlmostEqual(place(heard(result), heard(self.samples / "song.mp3")), 2.2, delta=0.05)

    def test_a_part_of_a_video_becomes_pictures(self):
        for ending in ("png", "webp", "avif"):
            _, result = self.cut("film.mp4", "2.2-5", "--moving", "--to", ending)
            if ending == "png":
                shown = numbers(result)
                self.assertEqual(shown[0], 55)
                self.assertTrue(120 <= shown[-1] < 125 and shown == sorted(shown), shown)
                self.assertAlmostEqual(len(shown) / 15, 2.8, delta=0.08)
        for name in ("film.mp4", "old.avi", "camera.mov"):
            _, result = self.cut(name, "2.2-5", "--every", "1", "--to", "png")
            # The AVI shows its first picture for two, so all others come one later.
            late = name == "old.avi"
            self.assertEqual([numbers(result / f"{result.name}-{number}.png") for number in (1, 2, 3)], [[55 - late], [80 - late], [105 - late]], name)
            self.assertEqual(len(list(result.iterdir())), 3)
        _, result = self.cut("film.mp4", "2.2-5", "--to", "jpg")
        self.assertTrue(55 <= numbers(result)[0] < 125)
        _, result = self.cut("film.mp4", "2.2-5", "--sheet=4", "--to", "png")
        self.assertTrue(result.is_file())

    def test_a_part_of_a_sound_becomes_a_picture_that_keeps_it(self):
        for name in ("song.mp3", "studio.wav"):
            for more in ((), ("--wave",)):
                _, picture = self.cut(name, "2.2-5", "--to", "png", *more)
                subprocess.run([self.program, picture, picture.parent / "back", "--to", "wav", "--overwrite"], check=True, capture_output=True, timeout=HANGS_AFTER)
                sound = heard(picture.parent / "back" / f"{picture.stem}.wav")
                self.assertAlmostEqual(len(sound) / HEARD, 2.8, delta=0.08)
                self.assertAlmostEqual(place(sound, heard(self.samples / name)), 2.2, delta=0.05)

    def test_the_end_of_the_file_is_the_last_end(self):
        for part in ("7-", "7-99"):
            _, result = self.cut("film.mp4", part)
            self.assertEqual(numbers(result), list(range(175, 200)))
        run, result = self.ask("film.mp4", "9-12")
        self.assertIn("it lasts only 0:08.0", run.stderr)
        self.assertIsNone(result)

    def test_what_cannot_be_is_said_and_the_file_stays(self):
        before = {path.name: hashlib.sha256(path.read_bytes()).digest() for path in self.samples.iterdir()}
        for name, more in (("film.mp4", ("--to", "srt")), ("cover.jpg", ()), ("words.srt", ()), ("song.mp3", ("--to", "gif"))):
            run, result = self.ask(name, "1-2", *more)
            self.assertNotEqual(run.returncode, 0)
            self.assertIsNone(result)
        self.cut("film.mp4", "1-2")
        self.assertEqual(before, {path.name: hashlib.sha256(path.read_bytes()).digest() for path in self.samples.iterdir()})


if __name__ == "__main__":
    unittest.main()
