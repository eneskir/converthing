"""Documents of Office through LibreOffice, as on a computer without Microsoft's. `CONVERTHING_OFFICE` says where it lies."""

from __future__ import annotations

import os
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

import docx
import openpyxl
import pymupdf
from docx.oxml import OxmlElement
from docx.oxml.ns import qn
from openpyxl.chart import BarChart, Reference
from openpyxl.comments import Comment

sys.path.insert(0, str(Path(__file__).resolve().parent))
import listener  # noqa: E402
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402
from test_office import RTF, TEXT, show  # noqa: E402

ROOM = Path(os.environ.get("CONVERTHING_OFFICE", ""))
PROGRAM = ROOM / "program/soffice.bin"
HIDDEN = 0x0800_0000


def words(pdf: Path) -> str:
    with pymupdf.open(pdf) as document:
        return "\n".join(page.get_text() for page in document)


def left() -> set[str]:
    listed = subprocess.run(["tasklist", "/fo", "csv", "/nh"], capture_output=True, check=True).stdout.decode("ascii", "replace")
    return {line.split('","')[1] for line in listed.splitlines() if line.lower().startswith('"soffice')}


def marked(path: Path) -> Path:
    """A word that was added, one that went, and a comment."""
    document = docx.Document()
    paragraph = document.add_paragraph("stays ")
    for tag, inner, text in (("w:ins", "w:t", "added"), ("w:del", "w:delText", "gone")):
        change, run, said = OxmlElement(tag), OxmlElement("w:r"), OxmlElement(inner)
        change.set(qn("w:id"), "7" if tag == "w:ins" else "8")
        change.set(qn("w:author"), "Somebody")
        said.text = text
        run.append(said)
        change.append(run)
        paragraph._p.append(change)
    document.add_comment(paragraph.runs[0], "a remark", author="Somebody", initials="S")
    document.save(path)
    return path


def book(path: Path) -> Path:
    made = openpyxl.Workbook()
    sheet = made.active
    sheet.title = "Işık"
    for row in (("name", "count"), ("şeker", 12), ("çay", 7)):
        sheet.append(row)
    sheet["C2"] = "=B2*B3"
    sheet["B2"].comment = Comment("a remark", "Somebody")
    chart = BarChart()
    chart.title = "drawn"
    chart.add_data(Reference(sheet, min_col=2, min_row=1, max_row=3), titles_from_data=True)
    sheet.add_chart(chart, "A6")
    made.save(path)
    return path


@unittest.skipUnless(PROGRAM.is_file(), "CONVERTHING_OFFICE does not say where LibreOffice lies")
class Suite(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.converter = build()
        cls.before = left()

    def setUp(self) -> None:
        holder = tempfile.TemporaryDirectory(prefix="converthing-suite ışık ", ignore_cleanup_errors=True)
        self.addCleanup(holder.cleanup)
        self.folder = Path(holder.name)
        self.temp = self.folder / "temp"
        self.temp.mkdir()
        self.said = ""

    def tearDown(self) -> None:
        self.assertLessEqual(left(), self.before)
        self.assertEqual(list(self.temp.iterdir()), [])

    def run_on(self, document: Path, to: str) -> subprocess.CompletedProcess[str]:
        env = os.environ | {"CONVERTHING_OFFICE_FIRST": "1", "TMP": str(self.temp), "TEMP": str(self.temp)}
        done = subprocess.run([self.converter, document, self.folder / "out", "--to", to], capture_output=True, text=True, encoding="utf-8", env=env, timeout=HANGS_AFTER)
        self.said = done.stdout + done.stderr
        return done

    def convert(self, document: Path, to: str) -> Path:
        self.assertEqual(self.run_on(document, to).returncode, 0, self.said)
        return self.folder / "out" / f"{document.stem}.{to}"

    def older(self, document: Path, to: str) -> Path:
        """No way of the converter writes the kinds of before 2007."""
        own = f"-env:UserInstallation={(self.folder / 'own').as_uri()}"
        # This one starts the program again when it asks for it.
        subprocess.run([PROGRAM.with_name("soffice.com"), own, "--headless", "--convert-to", to, "--outdir", self.folder / "older", document],
                       cwd=PROGRAM.parent, creationflags=HIDDEN, capture_output=True, check=True, timeout=HANGS_AFTER)
        return self.folder / "older" / f"{document.stem}.{to}"

    def test_a_text_of_word_accepts_what_is_marked(self) -> None:
        document = marked(self.folder / "text.docx")
        for one in (document, self.older(document, "doc")):
            made = self.convert(one, "pdf")
            said = words(made)
            with pymupdf.open(made) as pdf:
                self.assertEqual(list(pdf[0].annots()), [])
            self.assertIn("stays added", said)
            self.assertNotIn("gone", said)
            self.assertIn("as if accepted", self.said)
            self.assertIn("comments are not in it", self.said)
            (self.folder / "out/text.pdf").unlink()

    def test_a_table_keeps_its_chart(self) -> None:
        document = book(self.folder / "book.xlsx")
        for one in (document, self.older(document, "xls")):
            pdf = self.convert(one, "pdf")
            said = words(pdf)
            for word in ("şeker", "84", "drawn"):
                self.assertIn(word, said)
            pdf.unlink()

    def test_an_older_table_becomes_a_newer_one(self) -> None:
        made = openpyxl.load_workbook(self.convert(self.older(book(self.folder / "book.xlsx"), "xls"), "xlsx"))
        self.assertEqual(made["Işık"]["C2"].value, "=B2*B3")
        self.assertEqual(len(made["Işık"]._charts), 1)

    def test_a_presentation_becomes_a_pdf_and_pictures(self) -> None:
        document = show(self.folder / "talk.odp")
        slides = self.convert(document, "pptx")
        old = self.older(slides, "ppt")
        for one in (document, old):
            with pymupdf.open(self.convert(one, "pdf")) as pdf:
                self.assertEqual(len(pdf), 2)
                self.assertIn(TEXT, pdf[1].get_text())
            (self.folder / "out/talk.pdf").unlink()
        self.assertEqual(self.run_on(old, "png").returncode, 0, self.said)
        self.assertEqual(len(list((self.folder / "out").rglob("*.png"))), 2)

    def test_rtf_becomes_word(self) -> None:
        (self.folder / "note.rtf").write_text(RTF, "ascii")
        made = docx.Document(self.convert(self.folder / "note.rtf", "docx"))
        self.assertIn(TEXT, "\n".join(paragraph.text for paragraph in made.paragraphs))

    def test_newer_letters_get_a_stand_in(self) -> None:
        document = docx.Document()
        document.add_paragraph().add_run("letters").font.name = "Aptos"
        document.save(self.folder / "new.docx")
        with pymupdf.open(self.convert(self.folder / "new.docx", "pdf")) as pdf:
            self.assertTrue(any("Calibri" in font[3] or "Aptos" in font[3] for font in pdf[0].get_fonts()), pdf[0].get_fonts())

    def test_nobody_is_told_that_it_was_opened(self) -> None:
        address, asked = listener.server(self)
        self.assertIn("text", words(self.convert(listener.document(self.folder / "spy.docx", address), "pdf")))
        self.assertIn("do not lie beside it are missing", self.said)
        self.convert(self.older(self.folder / "spy.docx", "doc"), "docx")
        self.assertEqual(asked, [])

    def test_a_damaged_one_says_so(self) -> None:
        whole = book(self.folder / "whole.xlsx").read_bytes()
        (self.folder / "half.xlsx").write_bytes(whole[: len(whole) // 2])
        self.assertNotEqual(self.run_on(self.folder / "half.xlsx", "pdf").returncode, 0, self.said)
        self.assertFalse((self.folder / "out/half.pdf").exists())

    def test_one_with_a_password_says_so(self) -> None:
        document = show(self.folder / "open.odp")
        with zipfile.ZipFile(document) as old, zipfile.ZipFile(self.folder / "shut.odp", "w") as new:
            for name in old.namelist():
                data = old.read(name)
                if name == "content.xml":
                    data = os.urandom(len(data))
                if name.endswith("manifest.xml"):
                    data = data.replace(b'manifest:full-path="content.xml" manifest:media-type="text/xml"/>',
                                        b'manifest:full-path="content.xml" manifest:media-type="text/xml" manifest:size="9"><manifest:encryption-data/></manifest:file-entry>')
                new.writestr(name, data)
        self.assertNotEqual(self.run_on(self.folder / "shut.odp", "pdf").returncode, 0)
        self.assertIn("password", self.said)


if __name__ == "__main__":
    unittest.main()
