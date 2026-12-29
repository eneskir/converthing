"""Subtitles come out of videos, each track into a file of its own that is named after its language, and go into videos without
packing picture or sound anew. Those that are pictures are read by their letters. FFmpeg makes the videos and reads the results.

Needs ffmpeg and ffprobe on the PATH, and Windows with a text reader for English and Turkish.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
With SUBTITLES_TABLE=<file> how many letters were read wrong is written there.
"""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from painted import disc  # noqa: E402
from test_converter import build  # noqa: E402
from test_crossing import ffmpeg  # noqa: E402
from test_subtitles import READERS, STEP, Cue, Subtitles, kept, sample, write_ass, write_frames, write_srt, write_vtt  # noqa: E402

SECONDS = 130
VIDEO = ["-f", "lavfi", "-i", f"testsrc=s=320x180:r=25:d={SECONDS}", "-f", "lavfi", "-i", f"sine=440:d={SECONDS}"]
CODECS = {"mp4": ["-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac"], "webm": ["-c:v", "libvpx", "-b:v", "200k", "-cpu-used", "8", "-deadline", "realtime", "-c:a", "libopus"]}
CODECS |= {"mov": CODECS["mp4"], "mkv": CODECS["mp4"], "ts": CODECS["mp4"], "avi": ["-c:v", "mpeg4", "-c:a", "libmp3lame"]}

ENGLISH = ["Where were you last night?", "I waited for you\nat the old station.", "Nobody came. Nobody!", "- Is that true?\n- Every word of it.", "It costs $1,250 (or less).",
           "He said: \"Leave it there.\"", "We have 48 hours left.", "Turn off the light,\nplease.", "What's your name?", "The quick brown fox jumps\nover the lazy dog."]
TURKISH = ["Dün gece neredeydin?", "Seni eski istasyonda\nbekledim.", "Kimse gelmedi. Hiç kimse!", "- Bu doğru mu?\n- Her kelimesi doğru.", "Işığı kapat, çünkü üşüyorum.",
           "Şöyle dedi: \"Orada bırak.\"", "48 saatimiz kaldı.", "Pijamalı hasta yağız şoföre\nçabucak güvendi.", "İstanbul'a ne zaman gidiyoruz?", "Ağaç gölgesinde uyuyan çocuk"]


def spoken(lines: list[str]) -> list[Cue]:
    return [Cue(2000 + at * 4000, 5000 + at * 4000, line) for at, line in enumerate(lines)]


def streams(path: Path) -> list[dict]:
    run = subprocess.run(["ffprobe", "-v", "error", "-show_streams", "-of", "json", str(path)], capture_output=True, check=True)
    return json.loads(run.stdout)["streams"]


def packed(path: Path, what: str) -> str:
    """A sum over the packets as they are packed, which only stays when nothing was packed anew."""
    return ffmpeg("-i", path, "-map", f"0:{what}", "-c", "copy", "-f", "streamhash", "pipe:1").decode()


def shown(path: Path, what: str) -> str:
    """A sum over the pictures or sounds as they are played."""
    return ffmpeg("-i", path, "-map", f"0:{what}", "-f", "streamhash", "pipe:1").decode()


def changes(one: str, other: str) -> int:
    """How many letters have to be changed, added or taken away to come from one text to the other."""
    row = list(range(len(other) + 1))
    for at, letter in enumerate(one, 1):
        before, row[0] = row[0], at
        for place, seen in enumerate(other, 1):
            before, row[place] = row[place], min(row[place] + 1, row[place - 1] + 1, before + (letter != seen))
    return row[-1]


class Tracks(Subtitles):
    """With the tools of the subtitle tests, but not their tests."""

    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.films = Path(folder.name)
        cls.plain = {}
        for kind, codecs in CODECS.items():
            cls.plain[kind] = cls.films / f"film.{kind}"
            ffmpeg(*VIDEO, *codecs, "-shortest", cls.plain[kind])

    def film(self, kind: str, tracks: list[tuple], *words: str) -> Path:
        """A video with these tracks: each the name of a file, what is in it, how FFmpeg packs it, and what is told of it."""
        inputs, maps = [], []
        for at, (name, data, codec, told) in enumerate(tracks):
            path = self.folder / name
            path.write_bytes(data if isinstance(data, bytes) else data.encode("utf-8"))
            inputs += ["-i", path]
            maps += ["-map", f"{at + 1}:0", f"-c:s:{at}", codec]
            for word in told:
                maps += ["-disposition:s:" + str(at), word[1:]] if word.startswith("+") else [f"-metadata:s:s:{at}", word]
        path = self.folder / f"film.{kind}"
        ffmpeg("-i", self.plain[kind], *inputs, "-map", "0", "-c", "copy", *maps, *words, path)
        return path

    def out(self, video: Path, to: str, *words: object) -> tuple[Path, str]:
        out = self.folder / "out"
        run = self.ask(video, out, "--to", to, "--overwrite", *words)
        self.assertEqual(run.returncode, 0, run.stderr)
        return out, run.stdout

    def test_every_track_gets_a_file_named_after_its_language(self) -> None:
        cues = sample()
        tracks = [("a.srt", write_srt(cues), "copy", ["language=tur"]), ("b.ass", write_ass(cues), "copy", ["language=eng", "+forced"]),
                  ("c.srt", write_srt(cues[:9]), "copy", ["language=eng", "title=English (SDH)"]), ("d.vtt", write_vtt(cues[:9]), "copy", ["language=pt-BR"]),
                  ("e.srt", write_srt(cues[:5]), "copy", ["language=eng", "title=SDH"]), ("f.srt", write_srt(cues[:4]), "copy", [])]
        video = self.film("mkv", tracks)
        for to in ("srt", "vtt", "ass"):
            with self.subTest(to):
                shutil.rmtree(self.folder / "out", ignore_errors=True)
                out, _ = self.out(video, to)
                names = sorted(path.name for path in (out / "film").iterdir())
                expected = [f"film{mark}.{to}" for mark in (".tr", ".en.forced", ".en.sdh", ".pt-BR", ".en.sdh.2", "")]
                self.assertEqual(names, sorted(expected))
                found = READERS[to]((out / "film" / expected[0]).read_bytes().decode("utf-8"))
                count = kept(cues, found, STEP[to])
                self.assertEqual((count["words"], count["times"], count["marks"], count["colours"]), (len(cues),) * 4, count)

    def test_one_track_becomes_one_file(self) -> None:
        cues = sample()
        for kind, codec in (("mkv", "copy"), ("mp4", "mov_text"), ("mov", "mov_text"), ("webm", "webvtt")):
            with self.subTest(kind):
                video = self.film(kind, [("a.srt", write_srt(cues), codec, ["language=tur"])])
                for to in ("srt", "vtt", "ass", "sub", "sbv", "txt"):
                    out, _ = self.out(video, to)
                    path = out / f"film.tr.{to}"
                    self.assertTrue(path.exists(), list(out.iterdir()))
                    if to == "txt":
                        self.assertTrue(path.read_text(encoding="utf-8").startswith("Işığı kapat, çünkü üşüyorum!"))
                        continue
                    count = kept(cues, READERS[to](path.read_bytes().decode("utf-8")), max(STEP[to], 40 if to == "sub" else 0) + 1)
                    # FFmpeg cuts the last but one off in such a file, as two are there at once.
                    cut = codec == "mov_text"
                    self.assertEqual((count["words"], count["times"]), (len(cues), len(cues) - cut), f"{to}: {count}")

    def test_a_file_of_a_track_is_the_one_that_went_in(self) -> None:
        cues = sample()
        whole = write_ass(cues).replace("Default,Arial,20", "Default,Some Font,33")
        out, _ = self.out(self.film("mkv", [("a.ass", whole, "copy", [])]), "ass")
        text = (out / "film.ass").read_bytes().decode("utf-8")
        self.assertIn("Default,Some Font,33", text)
        self.assertEqual([line for line in text.splitlines() if line.startswith("Dialogue")],
                         sorted((line for line in whole.splitlines() if line.startswith("Dialogue")), key=lambda line: line.split(",")[1]))

    def test_times_count_from_the_beginning_of_the_video(self) -> None:
        # A stream that was cut out of a broadcast begins somewhere.
        cues = sample()[:20]
        for kind, codec in (("mkv", "copy"), ("mp4", "mov_text")):
            with self.subTest(kind):
                video = self.film(kind, [("a.srt", write_srt(cues), codec, [])], "-output_ts_offset", "7.5", "-avoid_negative_ts", "disabled")
                begin = float(ffmpeg_begin(video))
                out, _ = self.out(video, "srt")
                found = read(out / "film.srt")
                # The player shows the video from its first picture on.
                shift = 7500 - round(begin * 1000)
                self.assertLess(abs(found[0].begin - cues[0].begin - shift), 60, (begin, found[0], cues[0]))

    @patch.dict(os.environ, CONVERTHING_SPEECH="no such folder")
    def test_without_subtitles_it_says_so(self) -> None:
        # With the part that hears speech it would listen to the video instead.
        for kind in ("mp4", "avi", "webm"):
            run = self.ask(self.plain[kind], self.folder / "out", "--to", "srt")
            self.assertNotEqual(run.returncode, 0)
            self.assertIn("there is no subtitle in this file", run.stderr)

    def test_subtitles_go_into_a_video_that_stays_as_it_is(self) -> None:
        cues = sample()
        for kind, to in (("mp4", "mp4"), ("mov", "mov"), ("mkv", "mkv"), ("webm", "webm"), ("avi", "mkv"), ("ts", "mkv"), ("mp4", "mkv")):
            for name, text in (("film.tr.srt", write_srt(cues)), ("film.en.forced.vtt", write_vtt(cues)), ("other.ass", write_ass(cues))):
                with self.subTest(kind, to=to, name=name):
                    path = self.folder / name
                    path.write_text(text, encoding="utf-8", newline="")
                    words = ["--to", to] if (kind, to) == ("mp4", "mkv") else []
                    out = self.folder / "in"
                    shutil.rmtree(self.folder / "out", ignore_errors=True)
                    run = self.ask(self.plain[kind], out, "--subtitles", path, "--overwrite", *words)
                    self.assertEqual(run.returncode, 0, run.stderr)
                    made = out / f"film.{to}"
                    for what in ("v", "a"):
                        # In a broadcast the parts of a picture are told apart in another way.
                        sums = shown if kind == "ts" else packed
                        self.assertEqual(sums(made, what), sums(self.plain[kind], what))
                    track = [one for one in streams(made) if one["codec_type"] == "subtitle"]
                    self.assertEqual(len(track), 1)
                    language = {"film.tr.srt": "tur", "film.en.forced.vtt": "eng"}.get(name)
                    if language:
                        self.assertEqual(track[0]["tags"].get("language"), language)
                    if to in ("mp4", "mov"):
                        flags = made.read_bytes().split(b"tx3g")[1][8:12]
                        self.assertEqual(flags, bytes([0xC0 if "forced" in name else 0, 0, 0, 0]))
                    if to != "mov":  # There FFmpeg does not look at these flags.
                        self.assertEqual(track[0]["disposition"]["forced"], int("forced" in name))
                    # As another program sees it, and as it comes back.
                    seen = ffmpeg("-i", made, "-map", "0:s", "-f", "srt", "pipe:1").decode("utf-8")
                    for word in ("Işığı kapat", "你在哪里", "أين أنت", "Two at once"):
                        self.assertIn(word, seen)
                    back, _ = self.out(made, "srt")
                    found = read(next(back.glob("film*.srt")))
                    count = kept(cues, found, 1 if name.endswith("ass") is False else 11)
                    self.assertEqual((count["words"], count["times"], count["marks"]), (len(cues),) * 3, count)
                    if to != "webm":
                        self.assertEqual(count["colours"], len(cues))

    def test_a_limit_holds_for_the_video_and_its_subtitles_together(self) -> None:
        cues = sample()
        path = self.folder / "film.tr.srt"
        path.write_text(write_srt(cues), encoding="utf-8")
        for kind in ("mp4", "mkv", "webm"):
            with self.subTest(kind):
                limit = max(self.plain[kind].stat().st_size * 6 // 10, 60_000) // 1000 * 1000
                out = self.folder / "small"
                run = self.ask(self.plain[kind], out, "--subtitles", path, "--under", f"{limit // 1000}KB", "--overwrite")
                self.assertEqual(run.returncode, 0, run.stderr)
                made = out / f"film.{kind}"
                self.assertLessEqual(made.stat().st_size, limit)
                self.assertEqual([one["codec_type"] for one in streams(made)].count("subtitle"), 1)
                back, _ = self.out(made, "srt")
                self.assertEqual(kept(cues, read(next(back.glob("film*.srt"))), 1)["words"], len(cues))
        run = self.ask(self.plain["mp4"], self.folder / "small", "--subtitles", path, "--under", "2KB", "--overwrite")
        self.assertNotEqual(run.returncode, 0)

    def test_several_tracks_at_once(self) -> None:
        cues = sample()
        files = []
        for name, text in (("film.tr.srt", write_srt(cues)), ("film.en.srt", write_srt(cues[:7])), ("film.de.sub", write_frames(cues[:7]))):
            files += ["--subtitles", self.folder / name]
            (self.folder / name).write_text(text, encoding="utf-8")
        for kind in ("mp4", "mkv"):
            out = self.folder / "in"
            run = self.ask(self.plain[kind], out, *files, "--overwrite")
            self.assertEqual(run.returncode, 0, run.stderr)
            tracks = [one for one in streams(out / f"film.{kind}") if one["codec_type"] == "subtitle"]
            self.assertEqual([one["tags"]["language"] for one in tracks], ["tur", "eng", "ger" if kind == "mkv" else "deu"] if tracks[2]["tags"]["language"] != "deu" else ["tur", "eng", "deu"])
            self.assertEqual([one["disposition"]["default"] for one in tracks], [1, 0, 0])

    def test_a_language_is_told_by_its_words(self) -> None:
        path = self.folder / "subtitles.srt"
        path.write_text(write_srt(spoken(TURKISH)), encoding="utf-8")
        run = self.ask(self.plain["mp4"], self.folder / "in", "--subtitles", path)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual([one["tags"]["language"] for one in streams(self.folder / "in" / "film.mp4") if one["codec_type"] == "subtitle"], ["tur"])

    def test_more_goes_into_an_mp4_than_ffmpeg_puts_there(self) -> None:
        cues = sample()
        path = self.folder / "film.ass"
        path.write_text(write_ass(cues), encoding="utf-8")
        run = self.ask(self.plain["mp4"], self.folder / "in", "--subtitles", path)
        self.assertEqual(run.returncode, 0, run.stderr)
        theirs = self.folder / "theirs.mp4"
        ffmpeg("-i", self.plain["mp4"], "-i", path, "-map", "0", "-map", "1", "-c", "copy", "-c:s", "mov_text", theirs)
        # Our reader for both, as FFmpeg's own does not read what it cannot write.
        ours, others = (kept(cues, read(next(self.out(video, "srt")[0].glob(f"{video.stem}*.srt"))), 11) for video in (self.folder / "in" / "film.mp4", theirs))
        self.tell("mp4", str(len(cues)), str(ours), str(others))
        for what in ours:
            self.assertGreaterEqual(ours[what], others[what], f"{what}: {ours} {others}")
        self.assertGreater(ours["colours"], others["colours"])

    def test_pictures_are_read_by_their_letters(self) -> None:
        for language, lines, most in (("eng", ENGLISH, 0.02), ("tur", TURKISH, 0.03)):
            cues = spoken(lines * 3)
            for font, size in (("arial.ttf", 56), ("verdanab.ttf", 44), ("timesi.ttf", 52)):
                with self.subTest(language, font=font):
                    data = disc([(cue.begin / 1000, cue.end / 1000, cue.text) for cue in cues], font, size)
                    video = self.film("mkv", [("a.sup", data, "copy", [f"language={language}"])])
                    out, said = self.out(video, "srt")
                    self.assertIn("read from pictures, so letters may be wrong", said)
                    found = read(out / f"film.{dict(eng="en", tur="tr")[language]}.srt")
                    self.assertEqual(len(found), len(cues))
                    # FFmpeg lets a file of such pictures begin with its first one.
                    late = cues[0].begin
                    self.assertTrue(all(abs(one.begin - late - other.begin) <= 2 and abs(one.end - late - other.end) <= 2 for one, other in zip(cues, found)))
                    wrong = sum(changes(one.text, other.text) for one, other in zip(cues, found)) / sum(len(cue.text) for cue in cues)
                    self.tell("letters", language, font, f"{wrong:.4f}", str(sum(one.text == other.text for one, other in zip(cues, found))), str(len(cues)))
                    self.assertLess(wrong, most, "\n".join(f"{one.text!r} {other.text!r}" for one, other in zip(cues, found) if one.text != other.text)[:1500])

    def test_pictures_of_a_dvd_are_read_too(self) -> None:
        cues = spoken(ENGLISH)
        (self.folder / "a.sup").write_bytes(disc([(cue.begin / 1000, cue.end / 1000, cue.text) for cue in cues], "arial.ttf", 64))
        video = self.folder / "film.mkv"
        ffmpeg("-i", self.plain["mkv"], "-i", self.folder / "a.sup", "-map", "0", "-map", "1", "-c", "copy", "-c:s", "dvdsub", "-metadata:s:s:0", "language=eng", video)
        out, _ = self.out(video, "srt")
        found = read(out / "film.en.srt")
        self.assertEqual(len(found), len(cues))
        right = sum(one.text == other.text for one, other in zip(cues, found))
        self.tell("dvd", str(right), str(len(cues)))
        self.assertGreaterEqual(right, len(cues) - 2, "\n".join(f"{one.text!r} {other.text!r}" for one, other in zip(cues, found)))

    def test_a_folder_of_films_gives_its_subtitles(self) -> None:
        cues = sample()[:6]
        self.film("mkv", [("a.srt", write_srt(cues), "copy", ["language=eng"])])
        inside = self.folder / "films"
        inside.mkdir()
        (self.folder / "film.mkv").rename(inside / "film.mkv")
        run = self.ask(inside, self.folder / "all", "--to", "srt")
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertTrue(any(re.fullmatch(r"film\.en\.srt", path.name) for path in (self.folder / "all").rglob("*.srt")))


for name in [name for name in dir(Subtitles) if name.startswith("test_") and name not in vars(Tracks)]:
    setattr(Tracks, name, None)
del Subtitles


def read(path: Path) -> list[Cue]:
    return READERS["srt"](path.read_bytes().decode("utf-8"))


def ffmpeg_begin(path: Path) -> str:
    run = subprocess.run(["ffprobe", "-v", "error", "-show_entries", "format=start_time", "-of", "csv=p=0", str(path)], capture_output=True, text=True, check=True)
    return run.stdout.strip()


if __name__ == "__main__":
    unittest.main()
