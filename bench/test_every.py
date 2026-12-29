"""Every kind the program reads becomes every kind it offers for it, and the result is opened by another reader and compared
with what went in. What the program offers is asked of the program itself, so a new way is tried without a change here.

Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
With EVERY_TABLE=<file> the measured distances are written there, one line for each way.
"""
import io
import json
import os
import re
import struct
import subprocess
import sys
import tempfile
import unittest
import zipfile
from collections.abc import Callable
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
import docx
import openpyxl
import pymupdf
from fontTools.ttLib import TTFont
from PIL import Image, ImageDraw, ImageFont

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from ai_make import as_eps, layer, old_drawing, old_text, rect, write_ai  # noqa: E402
from cdr_check import own_faults  # noqa: E402
from cdr_read import Package  # noqa: E402
from heic_make import write_heic  # noqa: E402
from patience import HANGS_AFTER  # noqa: E402
from psd_read import read_psd  # noqa: E402
from test_converter import build, write_procreate  # noqa: E402
from test_crossing import RATE, distance, ffmpeg, read_sound, tune, write_sound  # noqa: E402
from test_office import book, has_office, show  # noqa: E402
from test_packed import inside, rared, tarred, zipped  # noqa: E402
from test_pictures import scene, write_psd  # noqa: E402
from test_codes import of_drawing  # noqa: E402
from test_fonts import drawn  # noqa: E402
from test_palettes import READERS as COLOURS  # noqa: E402
from test_palettes import Swatch, write_aco, write_act, write_ase, write_gpl  # noqa: E402
from test_subtitles import WRITERS, Cue, write_srt  # noqa: E402

SECONDS = 4
WORDS = "Every way out of here is tried."
PICTURES = {"jpg", "png", "webp", "avif", "gif", "tif", "bmp", "ico"}
SOUNDS = {"mp3", "wav", "m4a", "flac", "ogg", "aac", "aiff"}
VIDEOS = {"mp4", "mov", "mkv", "webm", "avi"}
# The videos that can carry subtitles, and how FFmpeg packs them there.
TRACKS = {"mp4": "mov_text", "mov": "mov_text", "mkv": "copy", "webm": "webvtt"}
TITLES = {"srt", "vtt", "ass", "sub", "sbv"}
PALETTES = {"ase", "aco", "act", "gpl", "css"}
FONTS = {"ttf", "otf", "woff"}
OFFICE = {"docx", "xlsx", "pptx", "odt", "ods", "odp"}
# These become each other without a program of Office.
VALUES = {"csv", "tsv", "xlsx", "json", "xml", "yaml", "html", "md"}
TEXTS = {"docx", "odt", "epub", "rtf", "html", "md", "txt"}
# Word does these where it is there, and test_documents tries them.
BY_WORD = {("docx", "odt"), ("odt", "docx"), ("rtf", "docx"), ("rtf", "odt")}
# Nobody here can write one: a camera and the old Office. They are tried by hand with real files, and JPEG XL by `test_pictures.py`.
UNTRIED = {"dng", "jxl", "doc", "xls", "ppt"}
# How far a result may be from its source: a picture in parts of the whole range, a sound as `distance` tells it.
SUN, NIGHT = (240, 190, 70), (20, 30, 60)
FAR = {"gif": 0.03, "ico": 0.02, "jpg": 0.02, "avif": 0.02, "webp": 0.02}


def view() -> np.ndarray:
    """Colours that change slowly, and a line that can be read."""
    picture = Image.fromarray(scene(640, 400))
    draw = ImageDraw.Draw(picture)
    draw.rectangle((40, 180, 600, 240), fill="white")
    draw.text((56, 190), WORDS, font=ImageFont.truetype("arial.ttf", 34), fill="black")
    return np.asarray(picture)


def pictures(folder: Path) -> None:
    base = Image.fromarray(view())
    for ending in ("jpg", "png", "webp", "tif", "bmp", "gif", "avif", "jp2"):
        base.save(folder / f"a.{ending}", **({"quality": 95} if ending in ("jpg", "webp", "avif") else {}))
    base.resize((256, 256)).save(folder / "a.ico", sizes=[(256, 256)])
    write_heic(folder / "a.heic", view().copy())
    write_psd(folder / "a.psd", view())
    write_procreate(folder / "a.procreate")
    (folder / "a.svg").write_text('<svg xmlns="http://www.w3.org/2000/svg" width="640" height="400"><rect width="640" height="400" fill="#28c"/>'
                                  '<circle cx="200" cy="250" r="120" fill="#fc0"/><rect width="640" height="80" fill="#fff"/>'
                                  f'<text x="30" y="52" font-family="Arial" font-size="36">{WORDS}</text></svg>')


def playing(folder: Path) -> None:
    source = write_sound(folder / "a.wav", tune(SECONDS))
    seen = ["-f", "lavfi", "-i", f"testsrc2=size=320x240:rate=25:duration={SECONDS}", "-i", source, "-shortest"]
    for ending, more in {"mp3": [], "m4a": [], "aac": [], "flac": [], "ogg": [], "wma": [], "aiff": [], "amr": ["-ar", 8000, "-ac", 1]}.items():
        ffmpeg("-i", source, *more, folder / f"a.{ending}")
    plain = ["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p"]
    kinds = {"mp4": plain, "mov": plain, "mkv": plain, "ts": plain, "webm": ["-c:v", "libvpx", "-deadline", "realtime"], "avi": [], "wmv": [], "mpg": [], "flv": []}
    words = folder.parent / "words.srt"
    words.write_text(write_srt([Cue(500, 3000, WORDS)]), encoding="utf-8")

    def film(kind: str) -> None:
        track = ["-i", words, "-map", "0:v", "-map", "1:a", "-map", "2:s", "-c:s", TRACKS[kind]] if kind in TRACKS else []
        ffmpeg(*seen[:-1], *track, "-shortest", *kinds[kind], folder / f"v.{kind}")

    with ThreadPoolExecutor(4) as pool:
        list(pool.map(film, kinds))


def papers(folder: Path) -> None:
    paper = pymupdf.open()
    page = paper.new_page(width=400, height=300)
    page.draw_rect(pymupdf.Rect(30, 80, 370, 270), fill=(0.1, 0.5, 0.8), color=None)
    page.draw_circle((200, 175), 60, fill=(1, 0.8, 0), color=None)
    page.insert_text((30, 50), WORDS, fontsize=18)
    paper.save(folder / "a.pdf")
    (folder / "a.ai").write_bytes((folder / "a.pdf").read_bytes())
    # The same as Illustrator keeps it for itself.
    circle = b"1 0.8 0 Xa\n260 125 m\n260 158.137 233.137 185 200 185 C\n166.863 185 140 158.137 140 125 C\n"
    circle += b"140 91.863 166.863 65 200 65 C\n233.137 65 260 91.863 260 125 C\nf\n"
    own = old_drawing(layer("All", b"0.1 0.5 0.8 Xa\n", rect(30, 30, 370, 220), b"f\n", circle, old_text(30, 250, 18, WORDS)), size=(400, 300))
    write_ai(folder / "own.ai", own, size=(400, 300))
    (folder / "own.eps").write_bytes(as_eps(own))
    (folder / "a.txt").write_text(WORDS + "\n", encoding="utf-8")
    (folder / "a.csv").write_text(f"{WORDS};2\n", encoding="utf-8")
    (folder / "a.html").write_text(f"<html><body><p>{WORDS}</p><table><tr><td>{WORDS}<td>2</table></body></html>", encoding="utf-8")
    (folder / "a.rtf").write_text(r"{\rtf1\ansi " + WORDS + "}", encoding="ascii")


def values(folder: Path) -> None:
    for ending, separator in (("csv", ","), ("tsv", "\t")):
        (folder / f"a.{ending}").write_text(f"words{separator}count\n{WORDS}{separator}2\n", encoding="utf-8")
    book = openpyxl.Workbook()
    for row in (["words", "count"], [WORDS, 2]):
        book.active.append(row)
    book.save(folder / "a.xlsx")
    (folder / "a.json").write_text(json.dumps([{"words": WORDS, "count": 2}]), encoding="utf-8")
    (folder / "a.xml").write_text(f"<all><one><words>{WORDS}</words><count>2</count></one></all>", encoding="utf-8")
    (folder / "a.html").write_text(f"<table><tr><th>words<th>count<tr><td>{WORDS}<td>2</table>", encoding="utf-8")
    (folder / "a.md").write_text(f"| words | count |\n|---|---|\n| {WORDS} | 2 |\n", encoding="utf-8")
    (folder / "a.yaml").write_text(f"- words: {WORDS}\n  count: 2\n", encoding="utf-8")


def texts(folder: Path) -> None:
    (folder / "a.txt").write_text(WORDS + "\n", encoding="utf-8")
    (folder / "a.md").write_text(f"# One\n\n{WORDS}\n", encoding="utf-8")
    (folder / "a.html").write_text(f"<html><body><h1>One</h1><p>{WORDS}</p></body></html>", encoding="utf-8")
    (folder / "a.rtf").write_text(r"{\rtf1\ansi " + WORDS + "}", encoding="ascii")
    paper = docx.Document()
    paper.add_paragraph(WORDS)
    paper.save(folder / "a.docx")
    names = " ".join(f'xmlns:{name}="urn:oasis:names:tc:opendocument:xmlns:{name}:1.0"' for name in ("office", "text"))
    with zipfile.ZipFile(folder / "a.odt", "w") as parts:
        parts.writestr("mimetype", "application/vnd.oasis.opendocument.text")
        parts.writestr("content.xml", f"<office:document-content {names}><office:body><office:text><text:p>{WORDS}</text:p></office:text></office:body>"
                                      "</office:document-content>")
    with zipfile.ZipFile(folder / "a.epub", "w") as parts:
        parts.writestr("mimetype", "application/epub+zip")
        parts.writestr("META-INF/container.xml", '<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles>'
                                                 '<rootfile full-path="a.opf" media-type="application/oebps-package+xml"/></rootfiles></container>')
        parts.writestr("a.opf", '<package xmlns="http://www.idpf.org/2007/opf"><manifest><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/>'
                                '</manifest><spine><itemref idref="a"/></spine></package>')
        parts.writestr("a.xhtml", f'<html xmlns="http://www.w3.org/1999/xhtml"><body><p>{WORDS}</p></body></html>')


def archives(folder: Path) -> None:
    files = {"one.txt": WORDS.encode(), "folder/two.txt": b"2" * 5000}
    zipped(folder / "a.zip", files)
    rared(folder / "a.rar", files)
    for ending, packing in (("tar", ""), ("tgz", "gz"), ("tbz2", "bz2"), ("txz", "xz")):
        tarred(folder / f"a.{ending}", files, packing)


def titles(folder: Path) -> None:
    for name, write in WRITERS.items():
        (folder / f"a.{name}").write_text(write([Cue(1000, 3000, WORDS)]), encoding="utf-8")


def designs(folder: Path) -> None:
    swatches = [Swatch("Sun", "RGB", SUN), Swatch("Night", "RGB", NIGHT)]
    (folder / "a.ase").write_bytes(write_ase(swatches))
    (folder / "a.aco").write_bytes(write_aco(swatches))
    (folder / "a.act").write_bytes(write_act([SUN, NIGHT]))
    (folder / "a.gpl").write_text(write_gpl(swatches), encoding="utf-8")
    (folder / "a.css").write_text(":root { --sun: #f0be46; --night: #141e3c }", encoding="utf-8")
    for has_curves, ending in ((False, "ttf"), (True, "otf")):
        (folder / f"a.{ending}").write_bytes(drawn(has_curves))
        for packing in ("woff", "woff2"):
            font = TTFont(folder / f"a.{ending}")
            font.flavor = packing
            font.save(folder / f"{ending}.{packing}")
    (folder / "a.url").write_text("[InternetShortcut]\nURL=https://ornek.com/\n", encoding="utf-8")


def flat(picture: Image.Image) -> np.ndarray:
    """On white, small enough that a kind's own grain does not count."""
    clear = picture.convert("RGBA").resize((64, 40), Image.BOX)
    return np.asarray(Image.alpha_composite(Image.new("RGBA", clear.size, "white"), clear).convert("RGB"), float) / 255


def seen(path: Path) -> np.ndarray:
    """What the first picture of a file shows, by a reader that is not ours."""
    if path.stem == "own" and path.suffix in (".ai", ".eps"):
        path = path.with_name("a.pdf")
    ending = path.suffix[1:]
    if ending in ("pdf", "ai", "svg"):
        with pymupdf.open(path, filetype="svg" if ending == "svg" else "pdf") as paper:
            drawn = paper[0].get_pixmap(dpi=96)
            return flat(Image.frombytes("RGB", (drawn.width, drawn.height), drawn.samples))
    if ending in ("heic", "psd"):
        return flat(Image.fromarray(view()))
    if ending in PICTURES | {"jp2"}:
        with Image.open(path) as picture:
            return flat(picture)
    with Image.open(io.BytesIO(ffmpeg("-i", path, "-frames:v", 1, "-c:v", "png", "-f", "image2pipe", "pipe:1"))) as picture:
        return flat(picture)


def every(path: Path) -> list[np.ndarray]:
    """All the pictures of a video, made small as `flat` does it: another way to do that differs more than a good picture does."""
    colours = "scale=flags=accurate_rnd+full_chroma_int+full_chroma_inp"
    dots = ffmpeg("-i", path, "-vf", colours, "-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1")
    return [flat(Image.fromarray(picture)) for picture in np.frombuffer(dots, np.uint8).reshape(-1, 240, 320, 3)]


def lag(one: np.ndarray, other: np.ndarray) -> int:
    """How many samples later the other one says the same."""
    size = 1 << 19
    alike = np.fft.irfft(np.fft.rfft(other[: size // 2], size) * np.conj(np.fft.rfft(one[: size // 2], size)))
    best = int(np.argmax(alike))
    return best if best < size // 2 else best - size


def text_in(path: Path) -> str:
    if path.suffix[1:] in (VALUES | TEXTS) - OFFICE - {"epub"}:
        return path.read_text(encoding="utf-8-sig")
    if path.suffix == ".pdf":
        with pymupdf.open(path) as paper:
            return " ".join(page.get_text() for page in paper)
    with zipfile.ZipFile(path) as parts:
        whole = " ".join(parts.read(name).decode("utf-8", "replace") for name in parts.namelist() if name.endswith((".xml", ".xhtml")))
    return re.sub(r"<[^>]*>", "", whole)


class Every(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()
        holder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(holder.cleanup)
        cls.samples = Path(holder.name) / "in"
        cls.samples.mkdir()
        cls.told: list[str] = []

    @classmethod
    def tearDownClass(cls) -> None:
        if table := os.environ.get("EVERY_TABLE"):
            with open(table, "a", encoding="utf-8") as file:
                file.writelines(f"{line}\n" for line in cls.told)

    def setUp(self) -> None:
        holder = tempfile.TemporaryDirectory()
        self.addCleanup(holder.cleanup)
        self.out = Path(holder.name)

    def ask(self, *words: object) -> subprocess.CompletedProcess[str]:
        return subprocess.run([self.program, *map(str, words)], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

    def offers(self, source: Path) -> list[str]:
        """No file can become a program, and the refusal names what it can become."""
        refusal = self.ask(source, self.out / "none", "--to", "exe").stderr
        return re.findall(r"\.(\w+)", refusal.partition("it can become ")[2])

    def fault(self, source: Path, to: str) -> str | None:
        """What is wrong with one way, or nothing."""
        out = self.out / f"{source.name}-{to}"
        run = self.ask(source, out, "--to", to)
        if source.suffix == ".procreate" and to == "txt":
            return None if "there is no text" in run.stderr else f"found words where there are none: {run.stderr}"
        kind = source.suffix[1:]
        if to in TITLES | {"txt"} and (kind in SOUNDS | {"wma", "amr"} or source.stem == "v" and kind not in TRACKS):
            # The sound is a tune. Speech is tried in `test_speech.py`; without that part a video is asked for subtitles only.
            is_silent = any(told in run.stderr for told in ("there is no speech in this file", "there is no subtitle in this file"))
            return None if is_silent else f"found words where there are none: {run.stderr}"
        if kind == "pdf" and to in (VALUES | {"ods"}) - {"html", "md"}:
            # The sample has none. Papers with tables are tried in `test_directions.py`.
            return None if "there is no table in this file" in run.stderr else f"found a table where there is none: {run.stderr}"
        if kind in ("woff", "woff2") and to in ("ttf", "otf") and to != source.stem:
            return None if "the outlines of this font are those of" in run.stderr else f"took other outlines: {run.stderr}"
        if (kind, to) in (("ttf", "otf"), ("otf", "ttf")):
            return "offers other outlines"
        if run.returncode:
            return f"refused: {run.stderr.strip()}"
        results = [path for path in sorted(out.rglob("*")) if path.is_file() and not path.name.endswith(".report.json")]
        if not results or any(path.stat().st_size == 0 for path in results):
            return "no result"
        far, most = self.measured(source, results[0], to)
        self.told.append(f"{source.suffix[1:]}\t{to}\t{far:.4f}\t{results[0].stat().st_size}")
        return None if far <= most else f"{far:.3f} from its source, and at most {most} is right"

    def measured(self, source: Path, result: Path, to: str) -> tuple[float, float]:
        """How far the result is from its source, and how far it may be."""
        if source.parent.name == "designs":
            return self.of_design(source, result, to)
        is_sound = source.suffix[1:] in SOUNDS | {"wma", "amr"}
        if to in SOUNDS:
            heard = read_sound(result)
            if not is_sound and source.suffix[1:] in PICTURES | {"jp2", "heic", "psd", "svg", "procreate", "jxl", "pdf", "ai", "eps"}:
                return (0.0 if len(heard) > RATE and np.abs(heard).max() > 0.1 else 1.0), 0.0
            whole = read_sound(source)
            late = lag(whole, heard)
            # An .aac file has no place to say how much of its beginning is only for the decoder.
            # It is the longer the fewer samples a second there are.
            most = 6000 if source.suffix == ".amr" else 2300 if "aac" in (to, source.suffix[1:]) else 700
            if abs(late) > most:
                return late / RATE, 0.0
            whole, heard = whole[max(-late, 0):], heard[max(late, 0):]
            length = min(len(whole), len(heard))
            if abs(len(whole) - len(heard)) > RATE // 5:
                return abs(len(whole) - len(heard)) / RATE, 0.2
            # The kinds that lose nothing give the same numbers back.
            return distance(whole[:length], heard[:length]), 0.005 if to in ("wav", "flac", "aiff") and source.suffix != ".amr" else 0.35
        if to in VIDEOS:
            complaints = subprocess.run(["ffmpeg", "-v", "error", "-i", result, "-f", "null", "-"], capture_output=True, timeout=HANGS_AFTER).stderr
            if complaints:
                return 1.0, 0.0
            if is_sound:
                return (abs(len(read_sound(source)) - len(read_sound(result))) / RATE if seen(result).std() > 0.02 else 1.0), 0.2
            return float(np.abs(seen(source) - seen(result)).mean()), 0.03
        if to in PICTURES | {"pdf", "svg"}:
            if is_sound:
                return (0.0 if seen(result).std() > 0.02 else 1.0), 0.0
            if source.suffix == ".procreate":
                return (0.0 if seen(result).std() > 0.02 else 1.0), 0.0
            one, other = seen(source), seen(result)
            # An icon is square, with nothing above and below.
            if to == "ico" and source.suffix != ".ico":
                with Image.open(result) as icon:
                    square = icon.convert("RGBA")
                    # The ground of a page is clear, so the paper is told by its form, four to three.
                    is_paper = source.suffix in (".pdf", ".ai", ".eps")
                    other = flat(square.crop((0, square.height // 8, square.width, square.height * 7 // 8) if is_paper else square.getbbox()))
            if source.suffix[1:] in VIDEOS | {"ts", "wmv", "mpg", "flv"}:
                # One of its pictures; which one is left to the program.
                one = min(every(source), key=lambda picture: np.abs(picture - other).mean())
            # Colours that flow into each other become steps when a picture is traced.
            is_traced = to == "svg" and source.suffix[1:] in PICTURES | {"jp2", "heic", "psd", "jxl"}
            return float(np.abs(one - other).mean()), 0.04 if is_traced else FAR.get(to, 0.012)
        if to in ("ai", "eps"):
            if to == "ai":
                # It is a PDF, too.
                page = self.out / f"{source.name}-{to}-again.pdf"
                page.write_bytes(result.read_bytes())
                shown = seen(page)
            else:
                # Its preview is looked at, then what this program draws from the PostScript itself.
                data = result.read_bytes()
                start, size = struct.unpack_from("<2I", data, 20)
                with Image.open(io.BytesIO(data[start : start + size])) as preview:
                    shown = flat(preview)
                again = self.out / f"{source.name}-{to}-again"
                run = self.ask(result, again, "--to", "pdf")
                pages = list(again.glob("*.pdf")) if run.returncode == 0 else []
                if not pages or np.abs(seen(pages[0]) - shown).mean() > 0.02:
                    return 1.0, 0.0
            if source.suffix == ".procreate":
                return (0.0 if shown.std() > 0.02 else 1.0), 0.0
            return float(np.abs(seen(source) - shown).mean()), 0.02
        if to in ("dxf", "dwg"):
            # `test_dxf.py` looks at each kind of line; here it counts that there is a drawing which opens again.
            run = self.ask(result, self.out / f"{source.name}-{to}-again", "--to", "pdf")
            again = list((self.out / f"{source.name}-{to}-again").glob("*.pdf")) if run.returncode == 0 else []
            return (0.0 if again and seen(again[0]).std() > 0.02 else 1.0), 0.0
        if to in TITLES | {"txt"}:
            return (0.0 if WORDS in " ".join(result.read_text(encoding="utf-8").split()) else 1.0), 0.0
        if to in PALETTES:
            found = {tuple(round(number) for number in one.numbers) for one in COLOURS[to](result.read_bytes())}
            return (0.0 if len(found) > 1 else 1.0), 0.0
        if to == "cdr":
            return float(len(own_faults(Package(result)))), 0.0
        if to == "psd":
            return (0.0 if read_psd(result).layers else 1.0), 0.0
        if to == "cbz":
            with zipfile.ZipFile(result) as parts, Image.open(io.BytesIO(parts.read(min(parts.namelist())))) as first:
                return float(np.abs(seen(source) - flat(first)).mean()), 0.012
        if to in ("zip", "7z"):
            unpacked = self.out / f"{source.name}-{to}-again"
            run = self.ask(result, unpacked, "--unpack")
            files = {name.split("/")[-1]: data for name, data in inside(unpacked).items()} if run.returncode == 0 else {}
            return (0.0 if files == {"one.txt": WORDS.encode(), "two.txt": b"2" * 5000} else 1.0), 0.0
        if to in OFFICE | VALUES | TEXTS:
            return (0.0 if WORDS in text_in(result) else 1.0), 0.0
        self.fail(f"nobody checks .{to}")

    def of_design(self, source: Path, result: Path, to: str) -> tuple[float, float]:
        if to in PALETTES:
            found = [tuple(round(number) for number in one.numbers) for one in COLOURS[to](result.read_bytes())]
            return (0.0 if found == [SUN, NIGHT] else 1.0), 0.0
        if to in FONTS:
            own, other = TTFont(source), TTFont(result)
            is_same = own.getGlyphOrder() == other.getGlyphOrder() and own["hmtx"].metrics == other["hmtx"].metrics
            return (0.0 if is_same else 1.0), 0.0
        if to == "svg":
            return (0.0 if len(of_drawing(result.read_text(encoding="utf-8"))) == 25 else 1.0), 0.0
        dots = seen(result)
        if source.suffix[1:] in PALETTES:
            return float(max(np.abs(dots - np.array(one) / 255).mean(-1).min() for one in (SUN, NIGHT))), 0.02
        return (0.0 if dots.std() > 0.02 else 1.0), 0.0

    def tried(self, make: Callable[[Path], None], hands: int = 4) -> None:
        folder = self.samples / make.__name__
        folder.mkdir()
        make(folder)
        sources = sorted(folder.iterdir())
        with ThreadPoolExecutor(hands) as pool:
            ways = [(source, to) for source, offers in zip(sources, pool.map(self.offers, sources)) for to in offers]
            if make is papers:
                ways = [(source, to) for source, to in ways if source.suffix in (".pdf", ".ai", ".eps")]
            if make is values:
                ways = [(source, to) for source, to in ways if to in VALUES]
                self.assertEqual(len(ways), len(VALUES) * (len(VALUES) - 1))
            if make is texts:
                ways = [(source, to) for source, to in ways if to in TEXTS and (source.suffix[1:], to) not in BY_WORD]
                self.assertEqual(len(ways), len(TEXTS) * (len(TEXTS) - 1) - len(BY_WORD))
            faults = list(pool.map(lambda way: self.fault(*way), ways))
        for source in sources:
            offered = [to for one, to in ways if one == source]
            self.told.append(f"{source.suffix[1:]}\toffers\t{len(offered)}")
        self.assertGreater(len(ways), 0)
        wrong = [f"{source.suffix[1:]} to {to}: {fault}" for (source, to), fault in zip(ways, faults) if fault]
        self.assertEqual(wrong, [], f"{len(wrong)} of {len(ways)} ways")

    def test_pictures(self) -> None:
        self.tried(pictures)

    def test_sounds_and_videos(self) -> None:
        self.tried(playing)

    def test_pages(self) -> None:
        self.tried(papers)

    def test_titles(self) -> None:
        self.tried(titles)

    def test_designs(self) -> None:
        self.tried(designs)

    def test_values(self) -> None:
        self.tried(values)

    def test_texts(self) -> None:
        self.tried(texts)

    def test_archives(self) -> None:
        self.tried(archives)

    @unittest.skipUnless(has_office(), "Office is not installed")
    def test_documents(self) -> None:
        """Each program of Office does one thing after another. The converter makes its own sources of the simple ones."""
        folder = self.samples / "documents"
        folder.mkdir()
        papers(folder)
        for name in ("a.pdf", "a.ai", "own.ai", "own.eps"):
            (folder / name).unlink()
        book(folder / "a.xlsx")
        show(folder / "a.odp")
        for source, to in (("a.rtf", "docx"), ("a.docx", "odt"), ("a.xlsx", "ods"), ("a.odp", "pptx")):
            run = self.ask(folder / source, folder, "--to", to)
            self.assertEqual(run.returncode, 0, run.stderr)
        wrong = []

        def tried(sources: list[Path]) -> None:
            for source in sources:
                for to in self.offers(source):
                    out = self.out / f"{source.name}-{to}"
                    run = self.ask(source, out, "--to", to)
                    # Several pages stand in a folder of their own.
                    results = list(out.rglob(f"*.{to}")) if run.returncode == 0 else []
                    if not results:
                        wrong.append(f"{source.suffix} to {to}: {run.stderr.strip()}")
                    elif to in OFFICE | {"pdf"} and not text_in(results[0]).strip():
                        wrong.append(f"{source.suffix} to {to}: no words in it")
                    self.told.append(f"{source.suffix[1:]}\t{to}\t{len(results)}")

        programs = ({"xlsx", "ods"}, {"pptx", "odp"})
        sources = sorted(path for path in folder.iterdir() if not path.name.endswith(".json"))
        groups = [[source for source in sources if source.suffix[1:] in kinds] for kinds in programs]
        groups.append([source for source in sources if not any(source in group for group in groups)])
        with ThreadPoolExecutor(len(groups)) as pool:
            list(pool.map(tried, groups))
        self.assertEqual(wrong, [], chr(10).join(wrong))


if __name__ == "__main__":
    unittest.main()
