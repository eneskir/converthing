"""Scans become documents in the font, size and weight they show, with their tables."""

import json
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import docx
import numpy
import pymupdf
from PIL import Image, ImageDraw, ImageFilter, ImageFont

sys.path.insert(0, str(Path(__file__).parent))

from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402

DOTS = 300
W = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"
WINDOWS = Path("C:/Windows/Fonts")
FONTS = {
    "Arial": ("arial.ttf", "arialbd.ttf"),
    "Times New Roman": ("times.ttf", "timesbd.ttf"),
    "Calibri": ("calibri.ttf", "calibrib.ttf"),
    "Georgia": ("georgia.ttf", "georgiab.ttf"),
    "Verdana": ("verdana.ttf", "verdanab.ttf"),
}
TITLE = "Repair of the front window"
BODY = [
    "Thank you for your visit on 9 March. The sash on the left side has to be",
    "replaced, the glass can stay. The work takes two days, and we bring the new",
    "frame with us. Please make sure that somebody is at home in the morning.",
]
ROWS = [("Part", "Price"), ("New larch frame", "640.00"), ("Fitting and paint", "285.50"), ("Total", "925.50")]
HEAVY = "before"
END = ["Please pay the first half before the work begins, and the rest when it", "is done. We are glad to answer questions at any time."]


def drawn(family: str, size: float, is_ruled: bool = True) -> Image.Image:
    """A letter as it was printed, A4."""
    usual, bold = (str(WINDOWS / name) for name in FONTS[family])
    page = Image.new("L", (2480, 3508), 255)
    pen = ImageDraw.Draw(page)
    dots = size * DOTS / 72
    font, heavy, large = (ImageFont.truetype(name, dots * more) for name, more in ((usual, 1), (bold, 1), (bold, 1.6)))
    step, y = dots * 1.3, 300
    pen.text((300, y), TITLE, font=large, fill=0)
    y += dots * 3
    for line in BODY:
        pen.text((300, y), line, font=font, fill=0)
        y += step
    y += step
    top, high = y, dots * 1.8
    for at, row in enumerate(ROWS):
        for x, text in zip((320, 1420), row):
            pen.text((x, y + dots * 0.3), text, font=heavy if at == 0 else font, fill=0)
        y += high
    if is_ruled:
        for at in range(len(ROWS) + 1):
            pen.line((300, top + at * high, 2100, top + at * high), fill=0, width=3)
        for x in (300, 1400, 2100):
            pen.line((x, top, x, y), fill=0, width=3)
    y += step
    for line in END:
        x = 300
        for part in re.split(f"({HEAVY})", line):
            own = heavy if part == HEAVY else font
            pen.text((x, y), part, font=own, fill=0)
            x += own.getlength(part)
        y += step
    return page


def scanned(page: Image.Image, lean: float = 0.0) -> Image.Image:
    """The same as a scanner sees it."""
    if lean:
        page = page.rotate(lean, fillcolor=255, resample=Image.Resampling.BICUBIC)
    dots = numpy.asarray(page.filter(ImageFilter.GaussianBlur(0.9)), dtype=float)
    noise = numpy.random.default_rng(7).normal(0, 6, dots.shape)
    return Image.fromarray(numpy.clip(30 + dots / 255 * 208 + noise, 0, 255).astype("uint8"))


class ScansTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()
        cls.folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.folder.cleanup)
        cls.work = Path(cls.folder.name)

    def paper(self, name: str, *pages: Image.Image) -> Path:
        path = self.work / f"{name}.pdf"
        with pymupdf.open() as made:
            for page in pages:
                picture = self.work / "page.jpg"
                page.save(picture, quality=85, dpi=(DOTS, DOTS))
                sheet = made.new_page(width=page.width * 72 / DOTS, height=page.height * 72 / DOTS)
                sheet.insert_image(sheet.rect, filename=str(picture))
            made.save(path)
        return path

    def run_(self, *words) -> str:
        run = subprocess.run([self.program, *words], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(run.returncode, 0, run.stderr)
        return run.stdout

    def written(self, path: Path, *words: str) -> docx.document.Document:
        self.run_(path, self.work / "out", "--to", "docx", "--overwrite", *words)
        return docx.Document(self.work / "out" / f"{path.stem}.docx")

    def document(self, name: str, *pages: Image.Image) -> docx.document.Document:
        return self.written(self.paper(name, *pages))

    def told(self, document) -> dict:
        usual = document.styles.element.find(f"{W}docDefaults/{W}rPrDefault/{W}rPr")
        text = [one for one in document.paragraphs if not one.style.name.startswith("Heading")]
        return {
            "font": usual.find(f"{W}rFonts").get(f"{W}ascii"),
            "size": int(usual.find(f"{W}sz").get(f"{W}val")) / 2,
            "tables": [[[cell.text.strip() for cell in row.cells] for row in table.rows] for table in document.tables],
            "heads": [one.text for one in document.paragraphs if one.style.name.startswith("Heading")],
            "heavy": [run.text.strip() for one in text for run in one.runs if run.bold and run.text.strip()],
        }

    def test_the_font_and_its_size_are_seen(self):
        for family in FONTS:
            for size in (9, 11, 12):
                with self.subTest(family, size=size):
                    told = self.told(self.document("letter", scanned(drawn(family, size))))
                    self.assertEqual(told["font"], family)
                    self.assertAlmostEqual(told["size"], size, delta=0.5)
                    self.assertEqual(told["heavy"], [HEAVY])
                    self.assertEqual(told["tables"], [[list(row) for row in ROWS]])
                    self.assertEqual(told["heads"], [TITLE])

    def test_a_ruled_table_stays_one(self):
        wanted = [[list(row) for row in ROWS]]
        for lean in (0, 0.6, -1.2):
            with self.subTest(lean=lean):
                document = self.document("table", scanned(drawn("Calibri", 11), lean))
                self.assertEqual(self.told(document)["tables"], wanted)
                first = [run for cell in document.tables[0].rows[0].cells for one in cell.paragraphs for run in one.runs]
                second = [run for cell in document.tables[0].rows[1].cells for one in cell.paragraphs for run in one.runs]
                self.assertTrue(all(run.bold for run in first) and not any(run.bold for run in second))

    def test_a_page_on_its_side_is_read_as_well(self):
        told = self.told(self.document("side", scanned(drawn("Arial", 11)).rotate(90, expand=True)))
        self.assertEqual((told["font"], told["tables"]), ("Arial", [[list(row) for row in ROWS]]))

    def test_a_page_without_lines_has_no_table_of_noise(self):
        told = self.told(self.document("plain", scanned(drawn("Arial", 11, is_ruled=False))))
        self.assertEqual(told["heads"], [TITLE])
        self.assertLess(len(told["tables"]), 2)

    def seen(self, path: Path, *words: str) -> dict:
        return json.loads(self.run_("look", path, *words))

    def test_every_word_is_told_with_its_place(self):
        for lean in (0, -1.2):
            with self.subTest(lean=lean):
                page = scanned(drawn("Arial", 11), lean)
                path = self.paper("seen", page)
                [told] = self.seen(path)["pages"]
                words = {word["text"]: word for word in told["words"]}
                self.assertEqual((told["page"], told["language"].split("-")[0], told["family"]), (0, "en", "Arial"))
                self.assertGreater(len(told["rules"]), 5)
                for text in ("window", "sash", "640.00", "questions"):
                    left, top, wide, high = words[text]["place"]
                    piece = numpy.asarray(page)[int(top * page.height) : int((top + high) * page.height), int(left * page.width) : int((left + wide) * page.width)]
                    # Dark strokes from side to side, and paper on both sides of them.
                    dark = numpy.flatnonzero((piece < 110).any(axis=0))
                    self.assertGreater(dark[-1] - dark[0], 0.85 * piece.shape[1], text)
                    self.assertAlmostEqual(words[text]["left"] / told["width"], left, delta=0.03)
                doubtful = [word["text"] for word in told["words"] if word["other"] is not None]
                self.assertLess(len(doubtful), 5, doubtful)

    def test_what_somebody_writes_for_a_word_goes_into_the_document(self):
        path = self.paper("fixed", scanned(drawn("Arial", 11)))
        [told] = self.seen(path)["pages"]
        [sash], [glass] = ([word for word in told["words"] if word["text"] == text] for text in ("sash", "glass"))
        fix = lambda word, text: ("--correct", f"0:{word['line']}:{word['word']}={text}")  # noqa: E731
        text = "\n".join(one.text for one in self.written(path, *fix(sash, "pane = old"), *fix(glass, "")).paragraphs)
        self.assertIn("The pane = old on the left side", text)
        self.assertIn("the can stay", text)

    def test_the_lines_of_the_scan_stay_when_somebody_wants_them(self):
        path = self.paper("lines", scanned(drawn("Arial", 11)))
        flowing, kept = (sum(len(one._p.findall(f".//{W}br")) for one in self.written(path, *words).paragraphs) for words in ((), ("--same-lines",)))
        self.assertEqual(flowing, 0)
        self.assertGreaterEqual(kept, len(BODY) - 1 + len(END) - 1)

    def test_the_language_can_be_told(self):
        path = self.paper("told", scanned(drawn("Arial", 11)))
        languages = self.seen(path)["languages"]
        for language in languages[:2]:
            self.assertEqual(self.seen(path, "--language", language)["pages"][0]["language"], language)


if __name__ == "__main__":
    unittest.main()
