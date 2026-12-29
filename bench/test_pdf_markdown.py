"""PDFs become Markdown: a known text is set as PDF in several ways, and what comes back is compared with it.

Word and a browser say in their files which part is what, so each of their files is read once with that and once without it.
The paper in two columns and its scan never say it.
"""

from __future__ import annotations

import io
import re
import subprocess
import sys
import tempfile
import unittest
from collections import Counter
from pathlib import Path

import docx
import pymupdf
import pypdf
from reportlab.graphics.shapes import Circle, Drawing, Line, PolyLine, String
from reportlab.lib.pagesizes import A4
from reportlab.lib.styles import ParagraphStyle
from reportlab.pdfbase import pdfmetrics
from reportlab.pdfbase.ttfonts import TTFont
from reportlab.pdfgen import canvas
from reportlab.platypus import BaseDocTemplate, Frame, FrameBreak, NextPageTemplate, PageTemplate, Paragraph, Spacer, Table, TableStyle

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402
from test_office import has_office  # noqa: E402

BROWSER = Path("C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe")
KNOWN = """# The river and the town

The town stands where the river bends twice, and nobody remembers which of the two bends came first. The older maps show only one of them, drawn with a hand that did not care for it.

The second paragraph has **bold words**, some *slanted ones*, a [link to a page](https://example.com/river) and a bit of `code` in the middle. It also goes on for more than one line, because short paragraphs prove nothing.

## What was measured

- The width of the river at the old bridge, which was taken three times on three days and then once more after the rain had stopped
- The depth
  - in summer
  - in winter
- The speed of the water

1. Walk to the bridge.
2. Drop the cork, and count until it passes the second post.
3. Write the number down.

| Station | Depth |   Sand |
| ------- | ----: | -----: |
| North   |  1.25 |  12.40 |
| Mill    |  2.10 |   8.75 |
| Harbour | 11.90 | 104.20 |

### What it means

> Nobody steps into the same river twice, for it is not the same river, and it is not the same person who steps into it again after a while.

```
def settle(water, hours):
    for hour in range(hours):
        water = water * 0.9
    return water
```

The harbour has to be cleared every other year. That costs more than the bridge did, and the reason is the sand[^1] that the mill used to hold back.

הנהר חוצה את העיר פעמיים.

[^1]: Measured in the spring, when the water is high.
"""
TEXT = (
    "The sediment of a slow river tells more about its past than any map that was drawn of it, because every flood leaves a "
    "layer of its own. We measured these layers at four places over two years and compared them with the records of the mill."
)
FIGURE = "Figure 1. Depth of the layers over the years."
NOTE = "The records are kept in the town hall and can be read there."
CELLS = [["Place", "Depth (m)", "Layers"], ["North", "1.25", "14"], ["Old mill", "2.10", "9"], ["Harbour", "11.90", "31"]]
PAPER = f"""# On the sediment of slow rivers

A. River and B. Lake

## 1. Introduction

{TEXT} The mill[^1] closed when the water fell.

{TEXT}

{TEXT} {TEXT}

## 2. Methods

{TEXT}

### 2.1 Places

{TEXT} {TEXT}

| Place    | Depth (m) | Layers |
| -------- | --------: | -----: |
| North    |      1.25 |     14 |
| Old mill |      2.10 |      9 |
| Harbour  |     11.90 |     31 |

{TEXT} {TEXT}

![years](PICTURE)

{FIGURE}

## 3. Results

{" ".join([TEXT] * 6)}

{" ".join([TEXT] * 5)}

[^1]: {NOTE}
"""


def words(text: str) -> Counter[str]:
    return Counter(re.findall(r"\w+", text))


def paper(target: Path) -> None:
    """Two columns with heads, page numbers, a note, a table as in books and a drawing."""
    for name, file in {"T": "times.ttf", "TB": "timesbd.ttf", "TI": "timesi.ttf"}.items():
        pdfmetrics.registerFont(TTFont(name, f"C:/Windows/Fonts/{file}"))
    pdfmetrics.registerFontFamily("T", normal="T", bold="TB", italic="TI", boldItalic="TB")
    body = ParagraphStyle("body", fontName="T", fontSize=9.5, leading=11.4, alignment=4, firstLineIndent=10)
    plain = ParagraphStyle("plain", parent=body, firstLineIndent=0)
    title = ParagraphStyle("title", fontName="TB", fontSize=18, leading=22, alignment=1, spaceAfter=8)
    names = ParagraphStyle("names", fontName="T", fontSize=11, leading=14, alignment=1, spaceAfter=14)
    first = ParagraphStyle("first", fontName="TB", fontSize=12, leading=15, spaceBefore=10, spaceAfter=4)
    second = ParagraphStyle("second", fontName="TB", fontSize=9.5, leading=12, spaceBefore=6, spaceAfter=2)
    small = ParagraphStyle("small", fontName="T", fontSize=7.5, leading=9)

    def edges(page, pages) -> None:
        page.setFont("TI", 8)
        page.drawString(50, 810, "Journal of Slow Rivers")
        page.drawRightString(545, 810, f"Vol. 12, {pages.page}")
        page.setFont("T", 8)
        page.drawCentredString(297, 30, f"{pages.page}")
        if pages.page == 1:
            page.line(50, 92, 130, 92)
            page.setFont("T", 5.5)
            page.drawString(50, 84, "1")
            page.setFont("T", 7.5)
            page.drawString(54, 81, NOTE)

    pages = BaseDocTemplate(str(target), pagesize=A4, title="On the sediment of slow rivers", author="A. River")
    top = Frame(50, 690, 495, 100, leftPadding=0, rightPadding=0)

    def columns(low: int, high: int) -> list[Frame]:
        return [Frame(left, low, 238, high, leftPadding=0, rightPadding=0) for left in (50, 307)]

    pages.addPageTemplates([
        PageTemplate("first", [top, *columns(100, 585)], onPage=edges),
        PageTemplate("next", columns(60, 730), onPage=edges),
    ])
    table = Table(CELLS, colWidths=[80, 70, 60])
    table.setStyle(TableStyle([
        ("FONT", (0, 0), (-1, -1), "T", 9), ("LINEABOVE", (0, 0), (-1, 0), 1, "black"), ("LINEBELOW", (0, 0), (-1, 0), 0.5, "black"),
        ("LINEBELOW", (0, -1), (-1, -1), 1, "black"), ("ALIGN", (1, 0), (-1, -1), "RIGHT"),
    ]))
    drawing = Drawing(230, 90)
    for shape in (PolyLine([10, 10, 60, 50, 120, 30, 200, 80], strokeWidth=1), Line(10, 10, 220, 10), Line(10, 10, 10, 85),
                  *(Circle(x, y, 3) for x, y in ((60, 50), (120, 30), (200, 80))), String(90, 0, "years", fontName="T", fontSize=8)):
        drawing.add(shape)
    pages.build([
        NextPageTemplate("next"), Paragraph("On the sediment of slow rivers", title), Paragraph("A. River and B. Lake", names), FrameBreak(),
        Paragraph("1. Introduction", first), Paragraph(f"{TEXT} The mill<super size=6>1</super> closed when the water fell.", plain),
        Paragraph(TEXT, body), Paragraph(f"{TEXT} {TEXT}", body), Paragraph("2. Methods", first), Paragraph(TEXT, plain),
        Paragraph("2.1 Places", second), Paragraph(f"{TEXT} {TEXT}", plain), table, Spacer(1, 8), Paragraph(f"{TEXT} {TEXT}", body),
        drawing, Spacer(1, 6), Paragraph(FIGURE, small), Spacer(1, 8), Paragraph("3. Results", first),
        Paragraph(" ".join([TEXT] * 6), plain), Paragraph(" ".join([TEXT] * 5), body),
    ])


def scan(source: Path, target: Path) -> None:
    made = pymupdf.open()
    with pymupdf.open(source) as pages:
        for page in pages:
            new = made.new_page(width=page.rect.width, height=page.rect.height)
            new.insert_image(new.rect, stream=page.get_pixmap(dpi=200).tobytes("jpg"))
    made.save(target)


def without_parts(source: Path, target: Path) -> None:
    """The same pages in a file that does not say which part is what."""
    made = pypdf.PdfWriter(clone_from=pypdf.PdfReader(source))
    for key in ("/StructTreeRoot", "/MarkInfo"):
        made.root_object.pop(pypdf.generic.NameObject(key), None)
    made.write(target)


class PdfToMarkdown(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.converter = build()

    def setUp(self) -> None:
        room = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(room.cleanup)
        self.room = Path(room.name)

    def convert(self, source: Path, ending: str = "md") -> tuple[Path, str]:
        out = self.room / "out"
        done = subprocess.run([self.converter, source, out, "--to", ending, "--overwrite"], capture_output=True, encoding="utf-8",
                              timeout=HANGS_AFTER)
        told = done.stdout + done.stderr
        self.assertEqual(done.returncode, 0, told)
        return next(out.rglob(f"{source.stem}.{ending}")), told

    def read(self, source: Path) -> tuple[str, str]:
        found, told = self.convert(source)
        return found.read_text(encoding="utf-8"), told

    def test_what_word_and_a_browser_made_comes_back_as_it_was(self) -> None:
        source = self.room / "known.md"
        source.write_text(KNOWN, encoding="utf-8", newline="")
        made = []
        if has_office():
            made.append(self.room / "word.pdf")
            self.convert(self.convert(source, "docx")[0], "pdf")[0].replace(made[-1])
        if BROWSER.exists():
            made.append(self.room / "browser.pdf")
            page, _ = self.convert(source, "html")
            subprocess.run([BROWSER, "--headless=new", "--disable-gpu", "--no-first-run", f"--user-data-dir={self.room / 'browser'}",
                            "--no-pdf-header-footer", f"--print-to-pdf={made[-1]}", page.as_uri()], capture_output=True, timeout=HANGS_AFTER)
        if not made:
            self.skipTest("neither Word nor a browser is here")
        for whole in made:
            bare = whole.with_stem(f"{whole.stem}-bare")
            without_parts(whole, bare)
            for pdf in (whole, bare):
                with self.subTest(pdf.stem):
                    self.assertEqual(self.read(pdf)[0], KNOWN)

    def test_a_paper_in_two_columns_is_read_in_its_order(self) -> None:
        source = self.room / "paper.pdf"
        paper(source)
        text, told = self.read(source)
        picture = re.search(r"\]\((.*?\.png)\)", text)
        self.assertIsNotNone(picture, text)
        self.assertEqual(text.replace(picture[1], "PICTURE"), PAPER)
        self.assertTrue(any(self.room.rglob(picture[1])))
        self.assertIn("headers, footers and page numbers", told)

    def test_a_paper_becomes_a_document_to_write_on(self) -> None:
        source = self.room / "paper.pdf"
        paper(source)
        wanted = words(PAPER.replace("![years](PICTURE)", "").replace("[^1]", ""))
        book = docx.Document(str(self.convert(source, "docx")[0]))
        heads = [line.text for line in book.paragraphs if re.match("Heading|Title", line.style.name)]
        self.assertEqual(heads, [name for _, name in re.findall("^(#+) (.*)$", PAPER, re.M)])
        self.assertEqual([[cell.text for cell in row.cells] for row in book.tables[0].rows], CELLS)
        self.assertEqual(len(book.inline_shapes), 1)
        for ending in ("docx", "odt", "rtf"):
            with self.subTest(ending):
                made, told = self.convert(source, ending)
                self.assertGreater(made.stat().st_size, 2000)
                # Read back by the reader that has its own tests with files of other programs.
                text, _ = self.read(made.replace(made.with_stem(f"{ending}-paper")))
                self.assertLess(sum((wanted - words(text)).values()), 0.01 * sum(wanted.values()), text)
                self.assertIn("| Harbour", text)

    def test_a_scan_keeps_its_words_headings_and_table(self) -> None:
        whole, source = self.room / "paper.pdf", self.room / "scan.pdf"
        paper(whole)
        scan(whole, source)
        text, told = self.read(source)
        wanted = words(PAPER.replace("![years](PICTURE)", "").replace("[^1]", ""))
        self.assertLess(sum((wanted - words(text)).values()), 0.02 * sum(wanted.values()), text)
        self.assertEqual(re.findall("^(#+) (.*)$", text, re.M), re.findall("^(#+) (.*)$", PAPER, re.M))
        self.assertIn("| Harbour  |     11.90 |     31 |", text)
        self.assertNotIn("Journal", text)
        self.assertIn("letters may be wrong", told)

    def test_a_table_of_contents_goes_only_when_the_headings_are_there(self) -> None:
        names = ["The bridge", "The mill", "The harbour", "The town"]
        for has_headings in (True, False):
            with self.subTest(has_headings=has_headings):
                source = self.room / "contents.pdf"
                pages = canvas.Canvas(str(source))
                pages.setFont("Helvetica-Bold", 14)
                pages.drawString(72, 780, "Contents")
                pages.setFont("Helvetica", 11)
                for at, name in enumerate(names):
                    pages.drawString(72, 750 - 24 * at, f"{name} {'.' * 60} {at + 2}")
                pages.showPage()
                for name in names:
                    if has_headings:
                        pages.setFont("Helvetica-Bold", 14)
                        pages.drawString(72, 780, name)
                    pages.setFont("Helvetica", 11)
                    pages.drawString(72, 750, "What is to be said about it stands here, and it is not much.")
                    pages.showPage()
                pages.save()
                text, told = self.read(source)
                self.assertNotIn("....", text)
                self.assertEqual("table of contents" in told, has_headings)
                self.assertEqual("Contents" in text, not has_headings)
                for name in names:
                    self.assertRegex(text, f"(?m)^{'#+' if has_headings else '-'} {name}$")

    def test_what_cannot_be_read_is_told(self) -> None:
        source = self.room / "paper.pdf"
        paper(source)
        whole = source.read_bytes()
        locked = pypdf.PdfWriter(clone_from=pypdf.PdfReader(io.BytesIO(whole)))
        locked.encrypt("secret", algorithm="RC4-128")
        locked.write(self.room / "locked.pdf")
        (self.room / "cut.pdf").write_bytes(whole[: len(whole) // 3])
        (self.room / "noise.pdf").write_bytes(b"%PDF-1.7\n" + bytes(range(256)) * 40)
        for name in ("locked", "cut", "noise"):
            with self.subTest(name):
                done = subprocess.run([self.converter, self.room / f"{name}.pdf", self.room / "out", "--to", "md"], capture_output=True,
                                      encoding="utf-8", timeout=HANGS_AFTER)
                self.assertNotEqual(done.returncode, PANIC, done.stderr)
                self.assertNotIn("panicked", done.stdout + done.stderr)


if __name__ == "__main__":
    unittest.main()
