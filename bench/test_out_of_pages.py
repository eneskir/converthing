"""What stands on the pages of a PDF becomes tables, a page for a browser and a book."""

from __future__ import annotations

import csv
import json
import os
import re
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

import openpyxl
from lxml import etree
from reportlab.lib.pagesizes import A4
from reportlab.lib.styles import getSampleStyleSheet
from reportlab.pdfbase import pdfmetrics
from reportlab.pdfbase.ttfonts import TTFont
from reportlab.platypus import PageBreak, Paragraph, SimpleDocTemplate, Spacer, Table, TableStyle

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

PLACES = [["Place", "Depth", "Since"], ["North", "1.25", "1998"], ["Old mill, south", "2.10", "2004"], ["Harbour", "11.90", "2011"]]
PEOPLE = [["Name", "Hours"], ['A "short" one', "7"], ["Çağrı", "12"]]
WORDS = "The river bends twice before it reaches the town, and nobody remembers which of the two bends came first."


class OutOfPages(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()
        cls.held = tempfile.TemporaryDirectory()
        cls.room = Path(os.environ.get("KEEP_PAGES") or cls.held.name)
        cls.room.mkdir(parents=True, exist_ok=True)
        pdfmetrics.registerFont(TTFont("Own", "C:/Windows/Fonts/arial.ttf"))
        grid = TableStyle([("GRID", (0, 0), (-1, -1), 0.5, "black"), ("FONTNAME", (0, 0), (-1, -1), "Own")])
        style = getSampleStyleSheet()
        cls.report = cls.room / "report.pdf"
        story = [Paragraph("On the river", style["Title"]), Paragraph(WORDS, style["Normal"]), Spacer(1, 12), Table(PLACES, style=grid),
                 PageBreak(), Paragraph("Who measured", style["Heading1"]), Paragraph(WORDS, style["Normal"]), Spacer(1, 12), Table(PEOPLE, style=grid)]
        SimpleDocTemplate(str(cls.report), pagesize=A4, title="On the river").build(story)
        cls.plain = cls.room / "plain.pdf"
        SimpleDocTemplate(str(cls.plain), pagesize=A4).build([Paragraph(WORDS, style["Normal"])])

    @classmethod
    def tearDownClass(cls) -> None:
        cls.held.cleanup()

    def run_it(self, source: Path, ending: str) -> subprocess.CompletedProcess[str]:
        command = [str(self.program), str(source), str(self.room / "made"), "--to", ending, "--overwrite"]
        done = subprocess.run(command, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertNotEqual(done.returncode, PANIC, done.stderr)
        return done

    def convert(self, source: Path, ending: str) -> tuple[Path, str]:
        done = self.run_it(source, ending)
        self.assertEqual(done.returncode, 0, done.stderr)
        return self.room / "made" / f"{source.stem}.{ending}", done.stdout + done.stderr

    def test_every_table_becomes_a_sheet_with_numbers(self) -> None:
        made, told = self.convert(self.report, "xlsx")
        self.assertIn("text", told)
        sheets = openpyxl.load_workbook(made).worksheets
        self.assertEqual(len(sheets), 2)
        rows = [list(row) for row in sheets[0].iter_rows(values_only=True)]
        self.assertEqual(rows[0], PLACES[0])
        self.assertEqual([row[0] for row in rows[1:]], [row[0] for row in PLACES[1:]])
        self.assertEqual([row[1] for row in rows[1:]], [1.25, 2.1, 11.9])
        self.assertEqual([[str(cell) for cell in row] for row in sheets[1].iter_rows(values_only=True)], PEOPLE)

    def test_the_tables_as_lines_of_text(self) -> None:
        self.convert(self.report, "csv")
        files = sorted((self.room / "made").rglob("*.csv"))
        self.assertEqual(len(files), 2, files)
        found = []
        for file in files:
            with file.open(encoding="utf-8-sig", newline="") as lines:
                found.append(list(csv.reader(lines)))
        self.assertIn(PLACES, found)
        self.assertIn(PEOPLE, found)
        made, _ = self.convert(self.report, "json")
        held = json.dumps(json.loads(made.read_text(encoding="utf-8")), ensure_ascii=False)
        self.assertTrue(all(json.dumps(cell, ensure_ascii=False)[1:-1] in held for row in PEOPLE for cell in row), held)

    def test_a_page_without_a_table_is_refused(self) -> None:
        done = self.run_it(self.plain, "xlsx")
        self.assertNotEqual(done.returncode, 0)
        self.assertIn("table", done.stderr)

    def test_a_page_for_a_browser_and_a_book(self) -> None:
        made, _ = self.convert(self.report, "html")
        page = etree.HTML(made.read_text(encoding="utf-8"))
        self.assertEqual(["".join(head.itertext()) for head in page.iter("h1", "h2")], ["On the river", "Who measured"])
        self.assertEqual([len(list(table.iter("tr"))) for table in page.iter("table")], [len(PLACES), len(PEOPLE)])
        self.assertEqual("".join(page.itertext()).count(WORDS), 2)
        book, _ = self.convert(self.report, "epub")
        with zipfile.ZipFile(book) as held:
            self.assertEqual(held.namelist()[0], "mimetype")
            text = "".join(held.read(name).decode() for name in held.namelist() if name.endswith((".xhtml", ".html")))
        self.assertEqual(re.sub(r"\s+", " ", text).count(WORDS), 2)
        self.assertIn("Çağrı", text)


if __name__ == "__main__":
    unittest.main()
