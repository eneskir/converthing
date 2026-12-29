"""Converts sound and video made here, and plays every result to its end with FFmpeg.

Needs ffmpeg and ffprobe on the PATH.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
import json
import os
import subprocess
import sys
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402

SECONDS = 3
PICTURE = ["-f", "lavfi", "-i", f"testsrc2=size=320x180:rate=25:duration={SECONDS}"]
TONE = ["-f", "lavfi", "-i", f"sine=frequency=440:duration={SECONDS}"]
SIX = ["-f", "lavfi", "-i", f"anoisesrc=duration={SECONDS}:amplitude=0.1,aformat=channel_layouts=5.1(side)"]
WORDS = "1\n00:00:00,500 --> 00:00:01,500\nhello\n"
TITLE = ["-metadata", "title=Holiday", "-metadata", "artist=Someone"]
PLAIN = ["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p"]


def ffmpeg(*words):
    subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-y", *map(str, words)], check=True, capture_output=True, timeout=HANGS_AFTER)


def look(path):
    words = ["ffprobe", "-v", "error", "-show_streams", "-show_format", "-of", "json", path]
    return json.loads(subprocess.run(words, check=True, capture_output=True, timeout=HANGS_AFTER).stdout)


def streams(told, kind):
    return [s for s in told["streams"] if s["codec_type"] == kind and not s["disposition"]["attached_pic"]]


def complaints(path):
    """Everything FFmpeg has to say when it plays the file to its end."""
    return subprocess.run(["ffmpeg", "-v", "error", "-nostdin", "-i", path, "-f", "null", "-"], capture_output=True, timeout=HANGS_AFTER).stderr


def make_samples(folder):
    (folder / "words.srt").write_text(WORDS)
    ffmpeg("-f", "lavfi", "-i", "color=red:size=90x90", "-frames:v", "1", folder / "cover.jpg")
    upright = folder / "lying.mp4"
    ffmpeg(*PICTURE, *TONE, *PLAIN, "-c:a", "aac", "-shortest", upright)
    makes = [
        ["-display_rotation:v:0", "90", "-i", upright, "-c", "copy", *TITLE, "-metadata", "creation_time=2026-07-01T10:00:00Z", folder / "phone.mov"],
        [*PICTURE, *TONE, "-vf", "setparams=color_primaries=bt2020:color_trc=arib-std-b67:colorspace=bt2020nc", "-c:v", "libx265", "-preset", "ultrafast",
         "-x265-params", "log-level=none", "-pix_fmt", "yuv420p10le", "-tag:v", "hvc1", "-c:a", "aac", folder / "bright.mov"],
        [*PICTURE, *TONE, *SIX, "-i", folder / "words.srt", "-map", "0", "-map", "1", "-map", "2", "-map", "3", *PLAIN, "-c:a:0", "ac3",
         "-c:a:1", "flac", "-c:s", "srt", folder / "film.mkv"],
        ["-f", "lavfi", "-i", f"testsrc2=size=321x181:rate=10:duration={SECONDS}", "-c:v", "ffv1", "-pix_fmt", "yuv444p", folder / "odd.avi"],
        [*TONE, "-i", folder / "cover.jpg", "-map", "0", "-map", "1", "-c:v", "copy", "-disposition:v", "attached_pic", *TITLE, folder / "song.mp3"],
        [*TONE, "-c:a", "libopus", *TITLE, folder / "voice.ogg"],
        [*TONE, "-c:a", "pcm_s24le", folder / "studio.wav"],
        [*PICTURE, folder / "moving.gif"],
        [*PICTURE, *PLAIN, folder / "silent.mp4"],
    ]
    with ThreadPoolExecutor(4) as pool:
        list(pool.map(lambda words: ffmpeg(*words), makes))
    whole = upright.read_bytes()
    (folder / "cut.mp4").write_bytes(whole[: len(whole) // 2])


class PlayingTest(unittest.TestCase):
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

    def ask(self, name, ending, output=None, more=()):
        words = [self.program, self.samples / name, output or self.output, "--to", ending, *more]
        return subprocess.run(words, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

    def made(self, name, ending, *more):
        run = self.ask(name, ending, more=more)
        self.assertEqual(run.returncode, 0, run.stderr)
        result = self.output / f"{Path(name).stem}.{ending}"
        return run.stdout, look(result), result

    def test_every_result_plays_to_its_end(self):
        wanted = {
            "phone.mov": ["mp4", "mkv", "webm", "avi", "gif", "mp3", "m4a", "wav", "flac", "ogg", "aac", "aiff"],
            "film.mkv": ["mp4", "mov", "webm", "avi"], "odd.avi": ["mp4", "webm"], "moving.gif": ["mp4", "webm", "mkv"],
            "song.mp3": ["m4a", "wav", "flac", "ogg", "aac"], "voice.ogg": ["mp3", "m4a"], "studio.wav": ["flac", "mp3", "aiff"],
        }

        def check(job):
            name, ending = job
            output = self.output / f"{name}-{ending}"
            run = self.ask(name, ending, output)
            if run.returncode:
                return job, run.stderr
            files = list(output.iterdir())
            length = float(look(files[0])["format"]["duration"])
            return job, None if len(files) == 1 and abs(length - SECONDS) < 0.2 and not complaints(files[0]) else (files, length, complaints(files[0]))

        with ThreadPoolExecutor(4) as pool:
            for job, fault in pool.map(check, [(name, ending) for name, endings in wanted.items() for ending in endings]):
                with self.subTest(job):
                    self.assertIsNone(fault)

    def test_what_fits_is_taken_over_as_it_is(self):
        _, told, result = self.made("phone.mov", "mp4")
        hashes = []
        for path in (self.samples / "phone.mov", result):
            words = ["ffmpeg", "-v", "error", "-i", path, "-map", "0:v", "-map", "0:a", "-c", "copy", "-f", "streamhash", "-"]
            hashes.append(subprocess.run(words, check=True, capture_output=True).stdout)
        self.assertEqual(*hashes)
        self.assertEqual(streams(told, "video")[0]["side_data_list"][0]["rotation"], 90)
        self.assertEqual(told["format"]["tags"]["creation_time"][:10], "2026-07-01")
        self.assertEqual(told["format"]["tags"]["title"], "Holiday")
        written = result.read_bytes()
        self.assertLess(written.index(b"moov"), written.index(b"mdat"), "a website has to load all of it before it plays")

    def test_a_video_made_anew_stands_upright(self):
        _, told, _ = self.made("phone.mov", "webm")
        stream = streams(told, "video")[0]
        self.assertEqual((stream["width"], stream["height"]), (180, 320))

    def test_a_video_tells_of_as_many_pictures_as_it_has(self):
        """A writer that is told of twice as many gives each half of its bits. Only woven pictures become two."""
        woven = [*PICTURE[:3], f"testsrc2=size=320x180:rate=50:duration={SECONDS}", "-vf", "tinterlace=interleave_top,setfield=tff"]
        ffmpeg(*woven, "-c:v", "mpeg2video", "-flags", "+ilme+ildct", "-q:v", "3", self.samples / "woven.mkv")
        for name, rate in (("phone.mov", "25/1"), ("woven.mkv", "50/1")):
            for ending in ("avi", "webm"):
                with self.subTest(name=name, ending=ending):
                    _, told, result = self.made(name, ending)
                    self.assertEqual(streams(told, "video")[0]["r_frame_rate"], rate)
                    words = ["ffprobe", "-v", "error", "-select_streams", "v", "-count_packets", "-show_entries", "stream=nb_read_packets", "-of", "csv=p=0", result]
                    count = int(subprocess.run(words, check=True, capture_output=True).stdout)
                    self.assertAlmostEqual(count, SECONDS * int(rate.split("/")[0]), delta=2)

    def test_the_colours_of_a_drawing_are_marked_in_a_video(self):
        shades = [(255, 0, 0), (0, 255, 0), (0, 0, 255), (255, 255, 0), (244, 100, 42), (30, 90, 60)]
        pictures = [b"".join(bytes(shades[(x // 32 + turn) % 6]) for _ in range(64) for x in range(192)) for turn in range(6)]
        words = ["ffmpeg", "-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", "192x64", "-r", "5", "-i", "-",
                 "-filter_complex", "split[a][b];[a]palettegen[p];[b][p]paletteuse=dither=none", self.samples / "shades.gif"]
        subprocess.run(words, input=b"".join(pictures), check=True, capture_output=True, timeout=HANGS_AFTER)
        for ending in ("mp4", "mov", "mkv", "webm", "avi"):
            _, told, result = self.made("shades.gif", ending)
            stream = streams(told, "video")[0]
            if ending != "avi":
                self.assertEqual((ending, stream.get("color_space"), stream.get("color_transfer")), (ending, "bt709", "iec61966-2-1"))
            words = ["ffmpeg", "-v", "error", "-i", result, "-frames:v", "1", "-vf", "crop=16:16:8:8,scale=flags=accurate_rnd,format=gbrp,scale=1:1:flags=area",
                     "-f", "rawvideo", "-pix_fmt", "rgb24", "-"]
            red = subprocess.run(words, check=True, capture_output=True, timeout=HANGS_AFTER).stdout
            self.assertLess(max(abs(one - other) for one, other in zip(red, shades[0])), 5, (ending, list(red)))

    def test_a_colour_that_only_the_last_picture_has_reaches_the_gif(self):
        red = ["-f", "lavfi", "-i", "color=red:size=160x90:rate=15:duration=1"]
        green = ["-f", "lavfi", "-i", "color=lime:size=160x90:rate=15:duration=0.066"]
        ffmpeg(*red, *green, "-filter_complex", "concat=n=2", *PLAIN, self.samples / "ends-green.mp4")
        _, _, result = self.made("ends-green.mp4", "gif")
        words = ["ffmpeg", "-v", "error", "-nostdin", "-i", result, "-vf", "scale=1:1", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"]
        dots = subprocess.run(words, check=True, capture_output=True, timeout=HANGS_AFTER).stdout
        first, last = dots[:3], dots[-3:]
        self.assertTrue(first[0] > 200 > 60 > first[1], list(first))
        self.assertTrue(last[1] > 200 > 60 > last[0], list(last))

    def test_bright_video_becomes_ordinary_and_says_so(self):
        said, told, _ = self.made("bright.mov", "mp4")
        stream = streams(told, "video")[0]
        self.assertEqual((stream["codec_name"], stream["pix_fmt"], stream["color_transfer"]), ("h264", "yuv420p", "bt709"))
        self.assertIn("HDR colours became ordinary ones", said)
        self.assertIn("compressed again, from HEVC to H.264", said)

        said, _, result = self.made("bright.mov", "gif")
        self.assertIn("HDR colours became ordinary ones", said)
        shades = []
        for path in (result, self.output / "bright.mp4"):
            words = ["ffmpeg", "-v", "error", "-nostdin", "-i", path, "-frames:v", "1", "-vf", "format=gbrp,scale=4:3:flags=area", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"]
            shades.append(subprocess.run(words, check=True, capture_output=True, timeout=HANGS_AFTER).stdout)
        self.assertLess(max(abs(one - other) for one, other in zip(*shades)), 12, [list(shade) for shade in shades])

    def test_every_sound_track_and_subtitle_comes_along_where_it_can(self):
        said, told, _ = self.made("film.mkv", "mp4")
        self.assertEqual([s["channels"] for s in streams(told, "audio")], [1, 6])
        self.assertEqual(len(streams(told, "subtitle")), 1)
        self.assertIn("nothing lost", said)
        said, told, _ = self.made("film.mkv", "avi")
        self.assertIn("subtitles are not there", said)
        self.assertIn("compressed again, from H.264 to MPEG-4", said)

    def test_one_of_several_sounds_can_be_chosen(self):
        for ending in ("wav", "mp3", "mp4", "mkv"):
            for number, channels in ((1, 1), (2, 6)):
                with self.subTest(ending=ending, number=number):
                    _, told, _ = self.made("film.mkv", ending, "--sound", str(number), "--overwrite")
                    self.assertEqual([min(s["channels"], channels) for s in streams(told, "audio")], [min(channels, 2) if ending == "mp3" else channels])
        run = self.ask("film.mkv", "mp4", more=("--sound", "3", "--overwrite"))
        self.assertNotEqual(run.returncode, 0)

    def test_a_small_film_keeps_its_sounds_and_subtitles(self):
        said, told, made = self.made("film.mkv", "mp4", "--under", "300KB")
        self.assertLessEqual(made.stat().st_size, 300_000)
        self.assertEqual(len(streams(told, "audio")), 2, said)
        self.assertEqual(len(streams(told, "subtitle")), 1, said)
        self.assertEqual(complaints(made), b"")

    def test_songs_keep_their_names_and_covers(self):
        for name, ending in (("song.mp3", "m4a"), ("song.mp3", "flac"), ("voice.ogg", "mp3"), ("song.mp3", "ogg")):
            with self.subTest(name=name, ending=ending):
                said, told, _ = self.made(name, ending)
                tags = told["format"].get("tags", {}) | told["streams"][0].get("tags", {})
                self.assertEqual({k.lower(): v for k, v in tags.items()}["title"], "Holiday")
                covers = [s for s in told["streams"] if s["disposition"]["attached_pic"]]
                self.assertEqual(len(covers), int(name == "song.mp3" and ending != "ogg"))
                self.assertEqual("the cover picture is not there" in said, name == "song.mp3" and ending == "ogg")

    def test_deep_sound_stays_deep(self):
        for ending in ("flac", "aiff"):
            _, told, _ = self.made("studio.wav", ending)
            self.assertEqual(int(told["streams"][0].get("bits_per_raw_sample") or told["streams"][0]["bits_per_sample"]), 24)

    def test_numbers_of_a_sound_stay_as_long_as_they_were(self):
        for codec in ("pcm_s32le", "pcm_f32le", "pcm_f64le"):
            source = self.samples / f"{codec}.wav"
            ffmpeg("-f", "lavfi", "-i", "anoisesrc=d=1:a=0.3:r=48000", "-af", "aformat=sample_fmts=dbl", "-c:a", codec, source)
            dots = [subprocess.run(["ffmpeg", "-v", "error", "-i", path, "-f", "f64le", "-"], check=True, capture_output=True).stdout
                    for path in (source, self.made(source.name, "aiff")[2])]
            with self.subTest(codec):
                self.assertEqual(*dots)
                self.assertIn("24 bits now", self.made(source.name, "flac")[0])

    def test_every_video_track_comes_along_or_is_named(self):
        two = self.samples / "two.mov"
        ffmpeg(*PICTURE, "-i", self.samples / "phone.mov", "-map", "0:v", "-map", "1:v", *PLAIN, two)
        said, told, _ = self.made("two.mov", "mkv")
        self.assertEqual(len(streams(told, "video")), 2)
        self.assertNotIn("video tracks", said)
        said, told, _ = self.made("two.mov", "mp4")
        self.assertEqual(len(streams(told, "video")), 1)
        self.assertIn("only the first of its video tracks", said)

    def test_what_cannot_be_done_is_said_and_leaves_nothing(self):
        for name, ending, words in (("silent.mp4", "mp3", "there is no sound in this file"), ("cut.mp4", "mkv", "the file is damaged")):
            with self.subTest(name):
                run = self.ask(name, ending)
                self.assertEqual(run.returncode, 1)
                self.assertIn(words, run.stderr)
                self.assertEqual(list(self.output.iterdir()) if self.output.exists() else [], [])
        self.assertIn("say what this", self.ask("phone.mov", "mp4").stderr + subprocess.run(
            [self.program, self.samples / "phone.mov", self.output / "none"], capture_output=True, text=True, encoding="utf-8").stderr)

    def test_ffmpeg_ends_with_the_converter(self):
        source = self.samples / "long.avi"
        ffmpeg("-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=25:duration=40", "-c:v", "mpeg4", "-q:v", "9", source)
        run = subprocess.Popen([self.program, source, self.output, "--to", "webm"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        part = self.output / "long.webm.converthing.part"
        for _ in range(100):
            if part.exists():
                break
            time.sleep(0.05)
        self.assertTrue(part.exists())
        run.kill()
        run.wait()
        for _ in range(40):
            try:
                os.remove(part)
                break
            except PermissionError:
                time.sleep(0.05)
        self.assertFalse(part.exists(), "FFmpeg still writes")
        self.assertEqual(list(self.output.iterdir()), [])


if __name__ == "__main__":
    unittest.main()
