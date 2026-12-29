"""Subtitles of every kind become every other, in many languages and old encodings, and damaged ones are read to the end. The
results are read by small readers made here from the standards, and drawn by FFmpeg.

Needs ffmpeg and ffprobe on the PATH.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
With SUBTITLES_TABLE=<file> what each program keeps is written there.
"""
import os
import random
import re
import subprocess
import sys
import tempfile
import unittest
from dataclasses import dataclass, field
from pathlib import Path

import numpy as np

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402
from test_crossing import ffmpeg  # noqa: E402
from tongues import TONGUES  # noqa: E402

BACKSLASH = chr(92)
MARK = chr(0xFEFF)
CLOCK = r"\d+:\d\d:\d\d[.,]\d+"
# A subtitle with both its times and a letter, as each kind writes it.
WHOLE = {"srt": rf"(?m)^{CLOCK} --> {CLOCK}\r?\n[^\r\n]*\w", "vtt": rf"(?m)^{CLOCK} --> {CLOCK}[^\n]*\n[^\n]*\w",
         "ass": rf"(?m)^Dialogue: 0,{CLOCK},{CLOCK},[^,\n]*,[^\n]*,,[^\n]*\w", "frames.sub": r"(?m)^\{\d+\}\{\d+\}(?:\{[^}\n]*\})*[^{\n]*[^\W\d]",
         "viewer.sub": rf"(?m)^{CLOCK},{CLOCK}\r?\n[^\r\n]*\w", "sbv": rf"(?m)^{CLOCK},{CLOCK}\r?\n[^\r\n]*\w"}
KINDS = ("srt", "vtt", "ass", "sub", "sbv")
# How far a time may be from its source, in thousandths of a second: SUB files have hundredths, or pictures of the video.
STEP = {"srt": 0, "vtt": 0, "ass": 5, "sub": 5, "sbv": 0}


@dataclass
class Cue:
    begin: int
    end: int
    text: str
    marks: str = ""
    colour: str = ""
    zone: int = 2


def sample() -> list[Cue]:
    """Every language here, and every look that players show."""
    lines = ["Işığı kapat, çünkü üşüyorum!", "Привет,\nкак дела?", "你在哪里？\n我不知道。", "أين أنت؟ (هنا)", "איפה אתה?\n- כאן, בבית!", "3 < 4 & 5 > 2",
             "- Hello.\n- 1984?", "1984", "Łódź, żółć", "¿Qué? ¡No!", "ありがとう", "어디에 있어?"]
    cues = []
    for at in range(48):
        cue = Cue(1000 + at * 2500 + at % 7 * 40, 3000 + at * 2500 + at % 5 * 100, lines[at % len(lines)])
        cue.marks = ("", "i", "b", "u", "bi", "")[at % 6]
        cue.colour = ("", "", "ffff00", "", "12ab9f")[at % 5]
        cue.zone = (2, 2, 2, 8, 2, 2, 2, 5, 7, 3, 2)[at % 11]
        cues.append(cue)
    # Two at once, as when a sign is translated below a voice.
    cues.append(Cue(cues[-1].begin + 500, cues[-1].end + 900, "Two at once"))
    return cues


def clock(time: int, sign: str, parts: int = 3, hours: int = 2) -> str:
    seconds, rest = divmod(time, 1000)
    return f"{seconds // 3600:0{hours}}:{seconds // 60 % 60:02}:{seconds % 60:02}{sign}{f'{rest:03}'[:parts]}"


def tagged(cue: Cue) -> str:
    text = cue.text
    for mark in reversed(cue.marks):
        text = f"<{mark}>{text}</{mark}>"
    return text


def write_srt(cues: list[Cue]) -> str:
    out = ""
    for number, cue in enumerate(cues, 1):
        text = f'<font color="#{cue.colour}">{tagged(cue)}</font>' if cue.colour else tagged(cue)
        place = "" if cue.zone == 2 else f"{{{BACKSLASH}an{cue.zone}}}"
        out += f"{number}\r\n{clock(cue.begin, ',')} --> {clock(cue.end, ',')}\r\n{place}{text}\r\n\r\n".replace("\r\n", "\n").replace("\n", "\r\n")
    return out


def write_vtt(cues: list[Cue]) -> str:
    colours = sorted({cue.colour for cue in cues if cue.colour})
    out = "WEBVTT\n\nSTYLE\n" + "".join(f"::cue(.x{colour}) {{ color: #{colour} }}\n" for colour in colours)
    for cue in cues:
        escaped = Cue(0, 0, cue.text.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;"), cue.marks)
        text = f"<c.x{cue.colour}>{tagged(escaped)}</c>" if cue.colour else tagged(escaped)
        row = ("", " line:47%", " line:0")[(cue.zone - 1) // 3]
        side = (" align:left", "", " align:right")[(cue.zone - 1) % 3]
        out += f"\n{clock(cue.begin, '.')} --> {clock(cue.end, '.')}{row}{side}\n{text}\n"
    return out


def write_ass(cues: list[Cue]) -> str:
    out = "[Script Info]\nScriptType: v4.00+\nPlayResX: 640\nPlayResY: 360\n\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, Bold, Italic, Alignment, MarginV\n"
    out += "Style: Default,Arial,20,&H00FFFFFF,0,0,2,10\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n"
    for cue in cues:
        block = "" if cue.zone == 2 else f"{BACKSLASH}an{cue.zone}"
        block += "".join(f"{BACKSLASH}{mark}1" for mark in cue.marks)
        block += f"{BACKSLASH}c&H{cue.colour[4:]}{cue.colour[2:4]}{cue.colour[:2]}&" if cue.colour else ""
        text = (f"{{{block}}}" if block else "") + cue.text.replace("\n", BACKSLASH + "N")
        out += f"Dialogue: 0,{clock(cue.begin, '.', 2, 1)},{clock(cue.end, '.', 2, 1)},Default,,0,0,0,,{text}\n"
    return out


def write_frames(cues: list[Cue], rate: float = 25) -> str:
    out = f"{{1}}{{1}}{rate}\r\n"
    for cue in cues:
        commands = "{P:0}" if cue.zone > 6 else ""
        commands += f"{{Y:{','.join(cue.marks)}}}" if cue.marks else ""
        commands += f"{{C:${(cue.colour[4:] + cue.colour[2:4] + cue.colour[:2]).upper()}}}" if cue.colour else ""
        out += f"{{{round(cue.begin * rate / 1000)}}}{{{round(cue.end * rate / 1000)}}}{commands}{cue.text.replace(chr(10), '|')}\r\n"
    return out


def write_viewer(cues: list[Cue]) -> str:
    out = "[INFORMATION]\n[TITLE]\n[AUTHOR]\n[END INFORMATION]\n[SUBTITLE]\n[COLF]&HFFFFFF,[STYLE]bd,[SIZE]18,[FONT]Arial\n"
    return out + "".join(f"{clock(cue.begin, '.', 2)},{clock(cue.end, '.', 2)}\n{cue.text.replace(chr(10), '[br]')}\n\n" for cue in cues)


def write_sbv(cues: list[Cue]) -> str:
    return "".join(f"{clock(cue.begin, '.', 3, 1)},{clock(cue.end, '.', 3, 1)}\n{cue.text}\n\n" for cue in cues)


WRITERS = {"srt": write_srt, "vtt": write_vtt, "ass": write_ass, "frames.sub": write_frames, "viewer.sub": write_viewer, "sbv": write_sbv}


def time(text: str) -> int:
    hours, minutes, seconds = re.fullmatch(r"(?:(\d+):)?(\d\d):(\d\d[.,]\d+)", text).groups()
    return round((int(hours or 0) * 3600 + int(minutes) * 60 + float(seconds.replace(",", "."))) * 1000)


@dataclass
class Look:
    """Reads the tags of a text: what holds for all of it."""
    text: str = ""
    marks: set = field(default_factory=set)
    colour: str = ""


def look(text: str, colours: dict[str, str]) -> Look:
    found = Look()
    for tag in re.findall(r"<([^/>][^>]*)>", text):
        if tag in ("b", "i", "u"):
            found.marks.add(tag)
        elif named := re.fullmatch(r'font color="#(\w{6})"', tag):
            found.colour = named[1]
        elif named := re.fullmatch(r"c\.(\w+)", tag):
            found.colour = colours[named[1]]
    found.text = re.sub(r"</?(?:b|i|u|font[^>]*|c[.\w]*)>", "", text)
    return found


def read_srt(text: str) -> list[Cue]:
    cues = []
    blocks = text.removeprefix(MARK).replace("\r\n", "\n").strip("\n").split("\n\n")
    for number, block in enumerate(blocks, 1):
        first, times, *lines = block.split("\n")
        assert first == str(number), block
        begin, end = map(time, times.split(" --> "))
        seen = look("\n".join(lines), {})
        place = re.match(r"\{.an(\d)\}", seen.text)
        cues.append(Cue(begin, end, seen.text[place.end():] if place else seen.text, "".join(sorted(seen.marks)), seen.colour, int(place[1]) if place else 2))
    return cues


def read_vtt(text: str) -> list[Cue]:
    head, *blocks = text.rstrip("\n").split("\n\n")
    assert head == "WEBVTT", head
    colours = {"yellow": "ffff00", "red": "ff0000", "lime": "00ff00", "cyan": "00ffff", "blue": "0000ff", "magenta": "ff00ff", "black": "000000"}
    cues = []
    for block in blocks:
        if block.startswith("STYLE\n"):
            colours |= dict(re.findall(r"::cue\(\.(\w+)\) \{ color: #(\w{6}); \}", block))
            continue
        times, *lines = block.split("\n")
        begin, arrow, end, *settings = times.split(" ")
        assert arrow == "-->" and all(re.fullmatch(r"(line:(-?\d+|[\d.]+%)|position:[\d.]+%|align:(left|right))", one) for one in settings), times
        settings = dict(one.split(":") for one in settings)
        line = settings.get("line")
        row = 2 if line in ("0", "0%") else 1 if line else 0
        seen = look("\n".join(lines), colours)
        plain = seen.text.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
        cues.append(Cue(time(begin), time(end), plain, "".join(sorted(seen.marks)), seen.colour, row * 3 + {"left": 1, "right": 3}.get(settings.get("align"), 2)))
    return cues


def read_ass(text: str) -> list[Cue]:
    assert text.startswith(MARK + "[Script Info]"), "players know UTF-8 by its mark"
    cues = []
    for line in re.findall(r"^Dialogue: (.*)\r$", text, re.M):
        parts = line.split(",", 9)
        whole = parts[9].replace(BACKSLASH + "N", "\n").replace(BACKSLASH + "h", chr(0xA0))
        blocks = "".join(re.findall(r"\{([^}]*)\}", whole))
        colour = re.search(r"\\c&H(\w\w)(\w\w)(\w\w)&", blocks)
        place = re.search(r"\\an(\d)", blocks)
        cues.append(Cue(time(parts[1].zfill(11)), time(parts[2].zfill(11)), re.sub(r"\{[^}]*\}", "", whole), "".join(sorted(set(re.findall(r"\\([biu])1", blocks)))),
                        "".join(colour.groups()[::-1]).lower() if colour else "", int(place[1]) if place else 2))
    return cues


def read_sub(text: str) -> list[Cue]:
    text = text.removeprefix(MARK).replace("\r\n", "\n")
    if text.startswith("[INFORMATION]"):
        body = text.split("[FONT]Arial\n")[1]
        found = re.findall(r"(\d\d:\d\d:\d\d\.\d\d),(\d\d:\d\d:\d\d\.\d\d)\n(.*)\n\n", body + "\n")
        return [Cue(time(begin), time(end), words.replace("[br]", "\n")) for begin, end, words in found]
    first, *lines = text.rstrip("\n").split("\n")
    rate = float(re.fullmatch(r"\{1\}\{1\}([\d.]+)", first)[1])
    cues = []
    for line in lines:
        begin, end, commands, words = re.fullmatch(r"\{(\d+)\}\{(\d+)\}((?:\{\w:[^}]*\})*)(.*)", line).groups()
        marks, colour = re.search(r"\{Y:([^}]*)\}", commands), re.search(r"\{C:\$(\w\w)(\w\w)(\w\w)\}", commands)
        cues.append(Cue(round(int(begin) * 1000 / rate), round(int(end) * 1000 / rate), words.replace("|", "\n"), "".join(sorted(marks[1].split(","))) if marks else "",
                        "".join(colour.groups()[::-1]).lower() if colour else "", 8 if "{P:0}" in commands else 2))
    return cues


def read_sbv(text: str) -> list[Cue]:
    blocks = (text.rstrip("\n") + "\n").split("\n\n")
    return [Cue(*(time(one.zfill(12)) for one in block.split("\n")[0].split(",")), "\n".join(block.strip("\n").split("\n")[1:])) for block in blocks]


READERS = {"srt": read_srt, "vtt": read_vtt, "ass": read_ass, "sub": read_sub, "sbv": read_sbv}


def kept(source: list[Cue], result: list[Cue], step: int) -> dict[str, int]:
    """How many subtitles of the source are in the result as they were, by what they are made of."""
    by_begin = {}
    for cue in result:
        by_begin.setdefault(cue.text.strip(), []).append(cue)
    count = dict.fromkeys(("words", "times", "marks", "colours", "places"), 0)
    for cue in source:
        near = [other for other in by_begin.get(cue.text, []) if abs(other.begin - cue.begin) <= max(step, 100)]
        if not near:
            continue
        count["words"] += 1
        count["times"] += abs(near[0].begin - cue.begin) <= step and abs(near[0].end - cue.end) <= step
        count["marks"] += near[0].marks == "".join(sorted(cue.marks))
        count["colours"] += near[0].colour == cue.colour
        count["places"] += near[0].zone == cue.zone
    return count


class Subtitles(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()

    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def ask(self, *words: object) -> subprocess.CompletedProcess[str]:
        return subprocess.run([self.program, *map(str, words)], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

    def convert(self, source: str | bytes, name: str, to: str, *words: object) -> tuple[str, str]:
        """The result as text, its ends of lines as they are, and what was said."""
        path = self.folder / name
        path.write_bytes(source if isinstance(source, bytes) else source.encode("utf-8"))
        out = self.folder / f"out-{to}"
        run = self.ask(path, out, "--to", to, "--overwrite", *words)
        self.assertEqual(run.returncode, 0, f"{name} to {to}: {run.stderr}")
        return (out / f"{path.stem}.{to}").read_bytes().decode("utf-8"), run.stdout

    def test_every_kind_becomes_every_other(self) -> None:
        cues = sample()
        # Of the looks only what a kind can hold is asked for, and of the places those that both know.
        holds = {"srt": "icz", "vtt": "icz", "ass": "icz", "frames.sub": "ict", "viewer.sub": "", "sbv": ""}
        for name, write in WRITERS.items():
            source = write(cues)
            for to in KINDS:
                if name.endswith(to) and to != "sub":
                    continue
                with self.subTest(name, to=to):
                    text, said = self.convert(source, f"a.{name}", to)
                    result = READERS[to](text)
                    self.assertEqual(len(result), len(cues))
                    own, other = holds[name], holds[to if to != "sub" else "frames.sub" if name.startswith("frames") else "viewer.sub"]
                    step = {"frames.sub": 20, "viewer.sub": 9, "ass": 9}.get(name, 0) + STEP[to]
                    for cue, back in zip(cues, result):
                        self.assertEqual(back.text, cue.text)
                        self.assertLessEqual(max(abs(back.begin - cue.begin), abs(back.end - cue.end)), step, cue)
                        both = set(own) & set(other)
                        self.assertEqual(back.marks, "".join(sorted(cue.marks)) if "i" in both else "")
                        self.assertEqual(back.colour, cue.colour if "c" in both else "")
                        zone = cue.zone if "z" in both else 8 if "t" in own + other and own and other and cue.zone > 6 else 2
                        self.assertEqual(back.zone, zone)
                    lost = {"bold, italic": "i" in own and "i" not in other, "colours are": "c" in own and "c" not in other}
                    for words, is_lost in lost.items():
                        self.assertEqual(words in said, is_lost, f"{words}: {said}")

    def test_what_comes_back_is_the_same_file(self) -> None:
        cues = [cue for cue in sample() if not set(cue.text) & set("&<>")]
        for cue in cues:
            cue.begin, cue.end = cue.begin // 40 * 40, cue.end // 40 * 40
        first = MARK + write_srt(cues)
        for by in ("vtt", "ass"):
            there, _ = self.convert(first, "a.srt", by)
            back, _ = self.convert(there, f"b.{by}", "srt")
            self.assertEqual(back, first, by)
        plain = [Cue(cue.begin, cue.end, cue.text) for cue in cues]
        first = MARK + write_srt(plain)
        for by in KINDS[1:]:
            there, _ = self.convert(first, "a.srt", by)
            back, _ = self.convert(there, f"b.{by}", "srt")
            self.assertEqual(back, first, by)
        counted = write_frames([cue for cue in cues if cue.zone in (2, 8)])
        there, _ = self.convert(counted, "a.sub", "srt")
        back, _ = self.convert(there, "b.srt", "sub", "--rate", 25)
        self.assertEqual(back, MARK + counted)

    def test_letters_of_every_encoding(self) -> None:
        """A whole file of each language must be right, and nearly all lines alone."""
        lines = right = 0
        wrong = []
        for tongue, (encodings, text) in TONGUES.items():
            text = text.replace(chr(0xFEFF), "")
            for encoding in encodings:
                cues = [Cue(1000 + at * 3000, 3000 + at * 3000, line) for at, line in enumerate(text.splitlines())]
                got, said = self.convert(write_srt(cues).encode(encoding), "a.srt", "vtt")
                self.assertEqual([cue.text for cue in read_vtt(got)], text.splitlines(), f"{tongue} in {encoding}")
                self.assertNotIn("does not say how its letters are written", said, tongue)
                folder = self.folder / f"{tongue}-{encoding}"
                folder.mkdir()
                for at, cue in enumerate(cues):
                    (folder / f"{at}.srt").write_bytes(write_srt([cue]).encode(encoding))
                run = self.ask(folder, folder / "out", "--to", "vtt")
                self.assertEqual(run.returncode, 0, run.stderr)
                for at, cue in enumerate(cues):
                    is_right = read_vtt((folder / "out" / f"{at}.vtt").read_text("utf-8"))[0].text == cue.text
                    lines, right = lines + 1, right + is_right
                    if not is_right:
                        wrong.append(f"{tongue} in {encoding}: {cue.text}")
        self.tell("letters", f"{right} of {lines} single lines", *wrong)
        self.assertGreater(right / lines, 0.95, wrong)
        for encoding in ("utf-8", "utf-8-sig", "utf-16", "utf-16-le", "utf-16-be"):
            got, _ = self.convert(write_srt(sample()).encode(encoding), "a.srt", "vtt")
            self.assertEqual([cue.text for cue in read_vtt(got)], [cue.text for cue in sample()], encoding)

    def tell(self, *words: str) -> None:
        if table := os.environ.get("SUBTITLES_TABLE"):
            with open(table, "a", encoding="utf-8") as file:
                file.write("\t".join(words) + "\n")

    def test_more_is_kept_than_ffmpeg_keeps(self) -> None:
        cues = sample()
        for name in ("srt", "vtt", "ass", "frames.sub", "viewer.sub"):
            for to in ("srt", "vtt", "ass"):
                if name == to:
                    continue
                with self.subTest(name, to=to):
                    source = WRITERS[name](cues)
                    ours = READERS[to](self.convert(source, f"a.{name}", to)[0])
                    theirs = ffmpeg("-i", self.folder / f"a.{name}", "-f", {"vtt": "webvtt"}.get(to, to), "pipe:1").decode("utf-8")
                    # Of its ASS files only the lines are read, and of its fonts only their colour.
                    if to == "ass":
                        theirs = MARK + theirs.replace("\r\n", "\n").replace("\n", "\r\n")
                    if to == "srt":
                        theirs = re.sub(r'<font(?: face="[^"]*")?(?: size="[^"]*")?', "<font", theirs)
                    theirs = READERS[to](theirs)
                    step = {"frames.sub": 20, "viewer.sub": 9, "ass": 9}.get(name, 0) + STEP[to]
                    one, other = kept(cues, ours, step), kept(cues, theirs, step)
                    self.tell("kept", name, to, str(len(cues)), str(one), str(other))
                    self.assertEqual(one["words"], len(cues))
                    for what in one:
                        self.assertGreaterEqual(one[what], other[what], f"{what}: {one}, {other}")

    def test_damaged_files_are_read_to_the_end(self) -> None:
        cues = [Cue(1000 + at * 3000, 3000 + at * 3000, text) for at, text in enumerate(["Işık", "a\nb", "1984", "üç", "Привет", "你好", "x", "y"])]
        whole = write_srt(cues).replace("\r\n", "\n")
        numbers = iter(range(90, 0, -7))
        damages = {
            "no empty lines": whole.replace("\n\n", "\n"),
            "numbers that go back": re.sub(r"(?m)^\d+(?=\n\d\d:)", lambda _: str(next(numbers)), whole),
            "no numbers": re.sub(r"(?m)^\d+\n(?=\d\d:)", "", whole),
            "all lines twice": whole.replace("\n", "\n\n"),
            "ends of an old Mac": whole.replace("\n", "\r"),
            "ends of all kinds": whole.replace("\n", "\r\r\n", 9).replace("\n", "\r\n", 5),
            "points for commas": whole.replace(",", "."),
            "short times": whole.replace("00:00:0", "0:0:").replace(",000", ",0"),
            "another arrow": whole.replace(" --> ", " -> "),
            "spaces everywhere": re.sub(r"(?m)$", "  ", whole).replace(" --> ", "   -->   "),
            "a mark in the middle": whole.replace("\n3\n", f"\n{MARK}3\n"),
            "zeros at the end": whole + "\0" * 100,
            "words before": f"Subtitles by a program\n\n{whole}",
        }
        for name, text in damages.items():
            with self.subTest(name):
                got = read_vtt(self.convert(text, "a.srt", "vtt")[0])
                self.assertEqual([(cue.begin, cue.end, cue.text) for cue in got], [(cue.begin, cue.end, cue.text) for cue in cues])
        mixed = "\n\n".join(reversed(whole.strip().split("\n\n")))
        self.assertEqual([cue.text for cue in read_vtt(self.convert(mixed, "a.srt", "vtt")[0])], [cue.text for cue in cues])
        over = write_srt([Cue(1000, 9000, "long"), Cue(2000, 1000, "back"), Cue(5000, 5000, "none")])
        got, said = self.convert(over, "a.srt", "vtt")
        self.assertEqual([(cue.begin, cue.end) for cue in read_vtt(got)], [(1000, 9000), (2000, 3500), (5000, 6500)])
        self.assertIn("2 subtitles that ended before they began got new ends", said)

    def test_no_damage_stops_the_others(self) -> None:
        """Every damaged file that still holds a whole subtitle is converted. Some lose all of them, or nearly all their bytes."""
        random.seed(7)
        whole_ones = set()
        sources = self.folder / "in"
        sources.mkdir()
        count = 0
        for name, write in WRITERS.items():
            whole = write(sample()).encode()
            for _ in range(60):
                data = bytearray(whole)
                for _ in range(random.randint(1, 60)):
                    at = random.randrange(len(data) + 1)
                    data[at:at + random.choice((0, 1, 1, 1, 5, 900))] = random.choice((b"", b"{", b"}", b"<", b"\n", b"9" * 30, b"\0", bytes([random.randrange(256)]), b"-->", b":", bytes([92]), b"("))
                (sources / f"{count}.{name.split('.')[-1]}").write_bytes(data)
                if re.search(WHOLE[name], data.decode("utf-8", "replace")):
                    whole_ones.add(str(count))
                count += 1
        self.assertGreater(len(whole_ones), count / 2)
        for to in ("srt", "vtt", "ass", "sub", "sbv", "txt"):
            run = self.ask(sources, self.folder / f"to-{to}", "--to", to)
            self.assertNotEqual(run.returncode, PANIC)
            self.assertNotIn("panicked", run.stderr)
            self.assertNotIn("broke off", run.stderr)
            done = {path.stem.split(".")[0] for path in (self.folder / f"to-{to}").iterdir()}
            self.assertEqual(whole_ones - done, set(), run.stderr[-500:])

    def test_captions_of_a_live_voice_stand_once(self) -> None:
        text = """WEBVTT
Kind: captions
Language: tr

00:00:00.160 --> 00:00:02.000 align:start position:0%

merhaba<00:00:00.500><c> bugün</c>

00:00:02.000 --> 00:00:02.010 align:start position:0%
merhaba bugün


00:00:02.010 --> 00:00:04.000 align:start position:0%
merhaba bugün
hava<00:00:02.900><c> güzel</c>

00:00:04.000 --> 00:00:04.010 align:start position:0%
hava güzel


00:00:04.010 --> 00:00:06.000 align:start position:0%
hava güzel
değil<00:00:05.000><c> mi</c>
"""
        got, said = self.convert(text, "a.vtt", "srt")
        self.assertEqual([(cue.text, cue.zone) for cue in read_srt(got)], [("merhaba bugün", 2), ("hava güzel", 2), ("değil mi", 2)])
        self.assertIn("lines that rolled up and stood twice stand once", said)
        self.assertEqual(self.convert(text, "a.vtt", "txt")[0], "merhaba bugün hava güzel değil mi\r\n")

    def test_pictures_a_second_come_from_whoever_knows_them(self) -> None:
        counted = "{250}{500}a\n"
        self.assertEqual([cue.begin for cue in read_srt(self.convert(counted, "film.sub", "srt", "--rate", "50")[0])], [5000])
        got, said = self.convert(counted, "film.sub", "srt")
        self.assertEqual([cue.begin for cue in read_srt(got)], [10427])
        self.assertIn("23.976 were taken", said)
        ffmpeg("-f", "lavfi", "-i", "testsrc2=size=64x48:rate=25:duration=1", "-c:v", "libx264", self.folder / "film.mkv")
        for name in ("film.sub", "Film.tr.sub"):
            got, said = self.convert(counted, name, "srt")
            self.assertEqual([cue.begin for cue in read_srt(got)], [10000], name)
            self.assertIn("nothing lost", said)
        self.assertTrue(self.convert(write_srt(sample()), "film.srt", "sub")[0].startswith(MARK + "{1}{1}25\r\n"))

    def test_places_and_colours_are_drawn_where_they_belong(self) -> None:
        """FFmpeg draws the ASS files that come out."""
        cues = [Cue(at * 1000, at * 1000 + 1000, "XXXXXX", colour="ff0000" if at % 2 else "", zone=at + 1) for at in range(9)]
        for name in ("srt", "vtt"):
            self.convert(WRITERS[name](cues), f"a.{name}", "ass")
            words = ["-f", "lavfi", "-i", "color=black:s=640x360:r=1:d=9", "-vf", "ass=a.ass", "-pix_fmt", "rgb24", "-f", "rawvideo", "pipe:1"]
            drawn = subprocess.run(["ffmpeg", "-v", "error", *words], cwd=self.folder / "out-ass", check=True, capture_output=True, timeout=HANGS_AFTER).stdout
            for at, frame in enumerate(np.frombuffer(drawn, np.uint8).reshape(-1, 360, 640, 3)[:9]):
                rows, columns = np.nonzero(frame[..., 0] > 128)
                row, column = 2 - int(rows.mean() // 120), int(columns.mean() // 213.4)
                self.assertEqual(row * 3 + column + 1, at + 1, name)
                self.assertEqual(frame[rows, columns, 1].mean() < 60, at % 2 == 1)

    def test_a_file_becomes_a_better_one_of_its_kind(self) -> None:
        cues = [Cue(1000, 2000, "Işığı söndür, çok geç"), Cue(3000, 4000, "Şimdi değil")]
        broken = write_srt(cues).replace("\r\n2\r\n", "\r\n8\r\n").encode("cp1254")
        self.assertEqual(self.convert(broken, "a.srt", "srt")[0], MARK + write_srt(cues))
        styled = write_ass(sample()).replace("Default,Arial", "Default,Georgia")
        self.assertEqual(self.convert(styled.encode("utf-16"), "a.ass", "ass")[0], MARK + styled.replace("\n", "\r\n"))
        self.assertNotIn(".srt", self.ask(self.folder / "a.srt", self.folder, "--to", "exe").stderr.split("can become")[1])

    def test_kinds_are_known_by_what_is_in_them(self) -> None:
        kinds = {"srt": "SRT", "vtt": "VTT", "ass": "ASS", "frames.sub": "SUB", "viewer.sub": "SUB", "sbv": "SBV"}
        for name, write in WRITERS.items():
            for encoding in ("utf-8", "utf-16"):
                (self.folder / f"{name}-{encoding}.txt").write_bytes(write(sample()).encode(encoding))
        (self.folder / "notes.txt").write_text("1. at 00:01 --> nothing\n{a}{b}\n", encoding="utf-8")
        said = dict(line.removeprefix(str(self.folder) + os.sep).split(": ", 1) for line in self.ask("--what", self.folder).stdout.splitlines())
        for name, kind in kinds.items():
            for encoding in ("utf-8", "utf-16"):
                self.assertTrue(said[f"{name}-{encoding}.txt"].startswith(f"{kind} subtitles"), said)
        self.assertEqual(said["notes.txt"], "plain text")


if __name__ == "__main__":
    unittest.main()
