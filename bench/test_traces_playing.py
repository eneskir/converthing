"""What a sound or a video tells about whoever made it is found, and goes one by one: its word leaves the bytes of the file, every other stays, and
FFmpeg plays the same dots and the same sound to the end.

Needs ffmpeg and ffprobe on the PATH.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
from __future__ import annotations

import io
import struct
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402
from test_pictures import scene  # noqa: E402
from test_playing import complaints, ffmpeg  # noqa: E402

PICTURE = ["-f", "lavfi", "-i", "testsrc2=size=320x180:rate=25:duration=2"]
TONE = ["-f", "lavfi", "-i", "sine=frequency=440:duration=2"]
H264 = ["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p"]
TAGS = {"title": "Qtitle", "artist": "Qartist", "album": "Qalbum", "genre": "Qgenre", "comment": "Qremark", "copyright": "Qcopyright"}
CHAPTERS = ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1000\ntitle=Qfirst part\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=1000\nEND=2000\ntitle=Qlast part\n"
# What each trace is known by, wherever it stands.
WORDS = {
    "place": ["+46.2022"],
    "date": ["2019-03-04", "2019:03:04"],
    "author": ["Qauthor"],
    "serial": ["Qserial"],
    "camera": ["Qcamera"],
    "program": ["Lavf", "x264 - core", "Qprogram"],
    "copyright": ["Qcopyright"],
    "title": ["Qtitle"],
    "artist": ["Qartist"],
    "album": ["Qalbum"],
    "music": ["Qgenre"],
    "caption": ["Qremark"],
    "lyrics": ["Qlyrics"],
    "chapters": ["Qfirst part", "Qlast part"],
    "attachments": ["Qattached"],
    "other": ["Qsomething"],
}


def said(**tags):
    return [word for name, value in (TAGS | tags).items() for word in ("-metadata", f"{name}={value}")]


def piece(name, body, big=False):
    return name + struct.pack(">I" if big else "<I", len(body)) + body + b"\0" * (len(body) % 2)


def with_pieces(path, *pieces, big=False):
    data = path.read_bytes() + b"".join(pieces)
    path.write_bytes(data[:4] + struct.pack(">I" if big else "<I", len(data) - 8) + data[8:])


def ape(**items):
    body = b"".join(struct.pack("<II", len(value), 0) + name.encode() + b"\0" + value.encode() for name, value in items.items())
    edge = lambda flags: b"APETAGEX" + struct.pack("<4I", 2000, len(body) + 32, len(items), flags) + bytes(8)  # noqa: E731
    return edge(0xA0000000) + body + edge(0x80000000)


def make(folder):
    """One file of each kind that holds what its kind can."""
    (folder / "raw").mkdir()
    raw = folder / "raw"
    cover = io.BytesIO()
    exif = Image.Exif()
    exif[271] = "Qcamera"
    Image.fromarray(scene(64, 64)).save(cover, "JPEG", exif=exif)
    (raw / "cover.jpg").write_bytes(cover.getvalue())
    (raw / "chapters.txt").write_text(CHAPTERS, "utf-8")
    (raw / "notes.txt").write_text("Qattached", "utf-8")
    pictured = [*TONE, "-i", raw / "cover.jpg", "-map", "0", "-map", "1", "-c:v", "copy", "-disposition:v", "attached_pic"]
    chaptered = ["-f", "ffmetadata", "-i", raw / "chapters.txt"]
    moving = [*PICTURE, *TONE, *chaptered, "-map", "0", "-map", "1", "-map_chapters", "2", *H264]
    when, where = {"creation_time": "2019-03-04T05:06:07Z"}, {"location": "+46.2022+006.1457/"}
    makes = [
        [*pictured, *said(date="2019-03-04", lyrics="Qlyrics", Qown="Qsomething"), "-id3v2_version", "3", "-write_id3v1", "1", folder / "song.mp3"],
        [*pictured, *said(date="2019-03-04", Qown="Qsomething"), "-id3v2_version", "4", folder / "newer.mp3"],
        [*pictured, *said(date="2019-03-04", lyrics="Qlyrics", Qown="Qsomething"), folder / "song.flac"],
        [*pictured, *said(date="2019-03-04", lyrics="Qlyrics"), "-c:a", "aac", folder / "song.m4a"],
        [*TONE, *said(date="2019-03-04", Qown="Qsomething"), "-c:a", "libopus", folder / "voice.ogg"],
        [*TONE, *said(date="2019-03-04", Qown="Qsomething", location="+46.2022+006.1457/"), "-c:a", "libvorbis", folder / "older.ogg"],
        [*TONE, *said(date="2019-03-04", encoder="Qprogram"), folder / "studio.wav"],
        [*TONE, *said(), "-write_id3v2", "1", folder / "studio.aiff"],
        [*moving, *said(**when, **where), "-c:a", "aac", folder / "film.mp4"],
        [*moving, *said(**when, **where), "-c:a", "aac", "-movflags", "+faststart", folder / "film.mov"],
        [*moving, *said(**when, **{"com.apple.quicktime.location.ISO6709": "+46.2022+006.1457+375/", "com.apple.quicktime.make": "Qcamera",
                                   "com.apple.quicktime.author": "Qauthor", "Qown": "Qsomething"}),
         "-c:a", "aac", "-movflags", "use_metadata_tags", folder / "phone.mov"],
        [*moving, *said(**when, Qown="Qsomething", make="Qcamera", **where), "-c:a", "flac", "-attach", raw / "notes.txt", "-metadata:s:t:0", "mimetype=text/plain",
         "-attach", raw / "cover.jpg", "-metadata:s:t:1", "mimetype=image/jpeg", folder / "film.mkv"],
        [*PICTURE, *TONE, *said(**when), "-c:v", "libvpx", "-deadline", "realtime", "-c:a", "libopus", folder / "web.webm"],
        [*PICTURE, *TONE, *said(date="2019-03-04"), *H264, "-c:a", "libmp3lame", folder / "old.avi"],
    ]
    with ThreadPoolExecutor(4) as pool:
        list(pool.map(lambda words: ffmpeg(*words), makes))
    data = (folder / "newer.mp3").read_bytes()
    (folder / "newer.mp3").write_bytes(data + ape(Title="Qtitle", Artist="Qartist", Own="Qsomething"))
    bext = b"Qremark".ljust(256, b"\0") + b"Qauthor".ljust(32, b"\0") + b"Qserial".ljust(32, b"\0") + b"2019-03-0405:06:07" + bytes(264) + b"Qprogram"
    with_pieces(folder / "studio.wav", piece(b"bext", bext), piece(b"iXML", b"<BWFXML><NOTE>Qsomething</NOTE></BWFXML>"))
    with_pieces(folder / "studio.aiff", piece(b"AUTH", b"Qauthor", True), piece(b"ANNO", b"Qremark", True), big=True)
    for path in raw.iterdir():
        path.unlink()
    raw.rmdir()


def held(path):
    data = path.read_bytes()
    codes = ("utf-8", "utf-16-le", "utf-16-be")
    return {trace: [word for word in words if any(word.encode(code) in data for code in codes)] for trace, words in WORDS.items()}


def plays(path):
    """The sum of every picture and every sound."""
    words = ["ffmpeg", "-v", "error", "-nostdin", "-i", path, "-map", "0:V?", "-map", "0:a?", "-f", "streamhash", "-hash", "md5", "-"]
    done = subprocess.run(words, capture_output=True, check=True, timeout=HANGS_AFTER)
    return done.stdout, done.stderr


class TracesPlayingTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()
        cls.kept = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.kept.cleanup)
        cls.files = Path(cls.kept.name)
        make(cls.files)

    def setUp(self) -> None:
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        self.home = Path(home.name)

    def ask(self, *words):
        done = subprocess.run([self.program, *map(str, words)], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertNotEqual(done.returncode, PANIC)
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        return done.stdout + done.stderr

    def told(self, path):
        lines = [line.removeprefix(f"{path}: ") for line in self.ask(path, "--traces").splitlines()]
        return dict(line.split(": ", 1) for line in lines)

    def without(self, path, *traces, to=None):
        folder = self.home / ("-".join(traces)[:40] or "all") / path.name.replace(".", "-") / (to or "same")
        self.ask(path, folder, *(word for trace in traces for word in ("--remove", trace)), *(("--to", to) if to else ()))
        return next(folder.iterdir())

    def test_each_goes_alone(self) -> None:
        for path in sorted(self.files.iterdir()):
            before, first, told, played = held(path), path.read_bytes(), self.told(path), plays(path)
            with self.subTest(path.name, told=told):
                self.assertLessEqual({trace for trace, words in before.items() if words}, set(told))
            with ThreadPoolExecutor(4) as pool:
                results = dict(zip(told, pool.map(lambda trace: self.attempt(path, trace), told), strict=True))
            for trace, result in results.items():
                with self.subTest(path.name, trace=trace):
                    self.assertIsInstance(result, Path, result)
                    expected = {name: [] if name == trace else words for name, words in before.items()}
                    if trace == "cover" and path.suffix != ".mkv":
                        expected["camera"] = [word for word in expected["camera"] if path.suffix == ".mov"]
                    if trace == "chapters":
                        expected["title"] = expected["title"] and ["Qtitle"]
                    self.assertEqual(held(result), expected)
                    # Only the tag behind an MP3 leaves no room.
                    self.assertEqual(result.stat().st_size, len(first)) if path.name != "newer.mp3" else None
                    left = self.told(result)
                    self.assertNotIn(trace, left)
                    lost = {name for name in told if name != trace and left.get(name) != told[name]}
                    self.assertLessEqual(lost, {"camera"} if trace == "cover" else set())
                    self.assertEqual(plays(result), played)
            self.assertEqual(path.read_bytes(), first)

    def attempt(self, path, trace):
        try:
            return self.without(path, trace)
        except AssertionError as fault:
            return str(fault)

    def test_all_together(self) -> None:
        for path in sorted(self.files.iterdir()):
            with self.subTest(path.name):
                result = self.without(path, *self.told(path))
                self.assertEqual({trace: words for trace, words in held(result).items() if words}, {})
                self.assertEqual(self.told(result), {})
                self.assertEqual(plays(result), plays(path))
                self.assertEqual(complaints(result), b"")

    def test_places_and_days_are_told_plainly(self) -> None:
        for name in ("film.mp4", "phone.mov", "film.mkv"):
            told = self.told(self.files / name)
            with self.subTest(name):
                self.assertEqual(told["place"], "46.2022, 6.1457")
                self.assertTrue(told["date"].startswith("2019-03-04 05:06:07"), told["date"])

    def test_another_kind_goes_without_them_too(self) -> None:
        gone = ("place", "date", "title", "program")
        for name, to in (("film.mp4", "mkv"), ("film.mkv", "mp4"), ("phone.mov", "webm"), ("film.mp4", "mp3"), ("song.mp3", "ogg"), ("song.flac", "m4a"), ("studio.wav", "flac")):
            with self.subTest(name, to=to):
                result = self.without(self.files / name, *gone, to=to)
                left = held(result)
                self.assertEqual([left[trace] for trace in gone], [[], [], [], []])
                self.assertFalse(set(gone) & set(self.told(result)))
                self.assertEqual(left["artist"], ["Qartist"])

    def test_an_original_inside_tells_nothing_that_went(self) -> None:
        sound = self.files / "studio.wav"
        plain = self.home / "plain"
        self.ask(sound, plain, "--to", "png")
        picture = plain / "studio.png"
        self.assertIn("original", self.told(picture))
        self.assertEqual(held(picture)["title"], ["Qtitle"])
        # What nobody asks to go stays, and the sound comes back as it was.
        kept = self.without(picture, "place")
        self.ask(kept, self.home / "back", "--to", "wav")
        self.assertEqual((self.home / "back" / "studio.wav").read_bytes(), sound.read_bytes())
        for path in (self.without(picture, "title"), self.without(picture, "original"), self.without(sound, "title", to="png")):
            self.assertEqual(held(path)["title"], [])
            self.assertNotIn("original", self.told(path))

    def test_what_an_ai_was_asked_for_in_a_video(self) -> None:
        plan = '{"prompt": "Qasked for a lamp", "seed": 77123, "steps": 30}'
        for name in ("one.mp4", "one.mkv", "one.webm", "one.mov"):
            path = self.home / name
            codec = ["-c:v", "libvpx", "-deadline", "realtime"] if name.endswith("webm") else H264
            ffmpeg(*PICTURE, *codec, "-metadata", f"comment={plan}", path)
            with self.subTest(name):
                self.assertLessEqual({"prompt", "generation"}, set(self.told(path)))
                asked = self.without(path, "prompt")
                self.assertEqual((b"Qasked" in asked.read_bytes(), b"77123" in asked.read_bytes()), (False, True))
                made = self.without(path, "generation")
                self.assertEqual((b"Qasked" in made.read_bytes(), b"77123" in made.read_bytes()), (True, False))
                self.assertEqual(plays(asked), plays(path))

    def test_damaged_files_do_not_break_it(self) -> None:
        chance = np.random.default_rng(5)

        def hurt(path, number):
            data = bytearray(path.read_bytes())
            head = min(len(data), 9000)
            places = [*chance.integers(0, head, 4), *(len(data) - 1 - chance.integers(0, head, 4))]
            for place in places:
                data[place] = int(chance.integers(0, 256))
            if number % 3 == 0:
                data = data[: int(chance.integers(20, len(data)))]
            broken = self.home / f"broken-{number}-{path.name}"
            broken.write_bytes(data)
            return broken

        broken = [hurt(path, number) for path in sorted(self.files.iterdir()) for number in range(12)]

        def attempt(path):
            asks = ((path, "--traces"), (path, self.home / "out" / path.name, "--remove", "title", "--remove", "date", "--to", path.suffix[1:]))
            return [subprocess.run([self.program, *map(str, words)], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER) for words in asks]

        with ThreadPoolExecutor(4) as pool:
            for path, results in zip(broken, pool.map(attempt, broken), strict=True):
                for done in results:
                    with self.subTest(path.name):
                        self.assertNotEqual(done.returncode, PANIC, done.stderr)
                        self.assertNotIn("broke off", done.stderr)


if __name__ == "__main__":
    unittest.main()
