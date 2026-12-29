"""What is said in a sound or a video is written down: the right words, at the right time, and none where nobody speaks."""

from __future__ import annotations

import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

ENGLISH = "The harbour was quiet when the ships came home in the evening. Nobody had expected that seven of them would bring oranges."
TURKISH = "Gemiler akşam limana döndüğünde rıhtımda kimse yoktu ve hava çok soğuktu."
CUES = re.compile(r"(\d+):(\d+):(\d+),(\d+) --> (\d+):(\d+):(\d+),(\d+)")


def words(text: str) -> list[str]:
    return re.findall(r"\w+", text.replace("I", "ı").replace("İ", "i").lower())


def wrong(said: str, heard: str) -> int:
    """How many words were left out, put in or heard as others."""
    left, right = words(said), words(heard)
    row = list(range(len(right) + 1))
    for at, word in enumerate(left, 1):
        last, row[0] = row[0], at
        for place, other in enumerate(right, 1):
            last, row[place] = row[place], min(row[place] + 1, row[place - 1] + 1, last + (word != other))
    return row[-1]


@unittest.skipUnless(os.environ.get("CONVERTHING_SPEECH"), "CONVERTHING_SPEECH names no folder with whisper.cpp and its models")
class Heard(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()
        # The program that listens knows only the letters of the language of Windows.
        room = tempfile.TemporaryDirectory(prefix="ses şığ 日本 ")
        cls.addClassCleanup(room.cleanup)
        cls.room = Path(room.name)
        cls.english = cls.speak("english", ENGLISH)
        cls.turkish = cls.speak("konuşma", TURKISH)

    @classmethod
    def run_program(cls, *said: object) -> subprocess.CompletedProcess[str]:
        return subprocess.run([cls.program, *map(str, said)], capture_output=True, encoding="utf-8", errors="replace", timeout=HANGS_AFTER)

    @classmethod
    def speak(cls, name: str, text: str) -> Path:
        path = cls.room / f"{name}.txt"
        path.write_text(text, "utf-8")
        run = cls.run_program(path, cls.room / "said", "--to", "wav")
        assert run.returncode == 0, run.stderr
        return cls.room / "said" / f"{name}.wav"

    def ffmpeg(self, name: str, *said: object) -> Path:
        path = self.room / name
        subprocess.run(["ffmpeg", "-v", "error", "-y", *map(str, said), path], check=True)
        return path

    def write_down(self, source: Path, to: str, *said: str) -> str:
        out = Path(tempfile.mkdtemp(dir=self.room))
        run = self.run_program(source, out, "--to", to, *said)
        self.assertNotEqual(run.returncode, PANIC, run.stderr)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.told = run.stdout + run.stderr
        self.assertEqual([path.name for path in out.iterdir()], [f"{source.stem}.{to}"])
        return (out / f"{source.stem}.{to}").read_text("utf-8-sig")

    def test_the_words_of_two_languages_are_found(self) -> None:
        self.assertLessEqual(wrong(ENGLISH, self.write_down(self.english, "txt")), 1)
        self.assertIn("words may be wrong", self.told)
        self.assertLessEqual(wrong(TURKISH, self.write_down(self.turkish, "txt")), 1)

    def test_a_quick_look_finds_most_words(self) -> None:
        self.assertLessEqual(wrong(ENGLISH, self.write_down(self.english, "txt", "--listen", "fast")), 3)

    def test_subtitles_stand_where_somebody_speaks(self) -> None:
        late = self.ffmpeg("late.mp4", "-f", "lavfi", "-i", "color=navy:s=320x180:d=14", "-i", self.english, "-af", "adelay=4000:all=1", "-pix_fmt", "yuv420p")
        text = self.write_down(late, "srt")
        times = [[int(part) for part in cue.groups()] for cue in CUES.finditer(text)]
        begins = [(hour * 60 + minute) * 60 + second + part / 1000 for hour, minute, second, part, *_ in times]
        ends = [(hour * 60 + minute) * 60 + second + part / 1000 for *_, hour, minute, second, part in times]
        self.assertGreaterEqual(begins[0], 2.5, text)
        self.assertLessEqual(begins[0], 5.0, text)
        self.assertTrue(all(begin < end for begin, end in zip(begins, ends)), text)
        self.assertTrue(all(end <= begin + 0.01 for end, begin in zip(ends, begins[1:])), text)
        lines = [line for line in text.splitlines() if line and not line.isdigit() and "-->" not in line]
        self.assertLessEqual(max(map(len, lines)), 50, text)
        self.assertLessEqual(wrong(ENGLISH, " ".join(lines)), 1)

    def test_subtitles_of_a_video_are_taken_before_anybody_listens(self) -> None:
        titles = self.room / "titles.srt"
        titles.write_text("1\n00:00:01,000 --> 00:00:02,000\nWritten by hand\n", "utf-8")
        film = self.ffmpeg("titled.mkv", "-f", "lavfi", "-i", "color=navy:s=320x180:d=9", "-i", self.english, "-i", titles, "-map", "0", "-map", "1", "-map", "2", "-pix_fmt", "yuv420p")
        self.assertIn("Written by hand", self.write_down(film, "srt"))
        heard = self.write_down(film, "txt", "--listen", "fast")
        self.assertNotIn("Written by hand", heard)
        self.assertLessEqual(wrong(ENGLISH, heard), 3)

    def test_nothing_is_made_up_where_nobody_speaks(self) -> None:
        for name, sound in {"silence": "anullsrc=r=44100:d=20", "tone": "sine=frequency=330:duration=20", "noise": "anoisesrc=d=20:a=0.05:c=pink:seed=3"}.items():
            with self.subTest(name):
                source = self.ffmpeg(f"{name}.wav", "-f", "lavfi", "-i", sound)
                run = self.run_program(source, self.room / f"of {name}", "--to", "txt")
                self.assertNotEqual(run.returncode, 0, [path.read_text("utf-8") for path in (self.room / f"of {name}").glob("*.txt")])
                self.assertIn("no speech", run.stderr)

    def test_only_the_wanted_part_is_heard(self) -> None:
        long = self.ffmpeg("two.wav", "-i", self.turkish, "-i", self.english, "-filter_complex", "[0]apad=whole_dur=10[a];[a][1]concat=n=2:v=0:a=1")
        heard = self.write_down(long, "txt", "--part", "10-")
        self.assertLessEqual(wrong(ENGLISH, heard), 2)

    def test_without_the_program_it_says_what_is_missing(self) -> None:
        run = subprocess.run([self.program, str(self.english), str(self.room / "none"), "--to", "txt"], capture_output=True, encoding="utf-8", env={**os.environ, "CONVERTHING_SPEECH": str(self.room)}, timeout=HANGS_AFTER)
        self.assertNotEqual(run.returncode, 0)
        self.assertIn("missing", run.stderr)


if __name__ == "__main__":
    unittest.main()
