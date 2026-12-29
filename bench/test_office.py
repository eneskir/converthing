"""Documents become PDF, pictures and the other kinds through the Office that is installed, and nothing of it stays behind."""

from __future__ import annotations

import subprocess
import sys
import tempfile
import time
import unittest
import winreg
import zipfile
from pathlib import Path

import openpyxl

sys.path.insert(0, str(Path(__file__).resolve().parent))
import listener  # noqa: E402
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402

TEXT = "Işık ğüşöç İ"
RTF = r"{\rtf1\ansi\deff0{\fonttbl{\f0 Arial;}}\f0\fs28 I\u351?\u305?k \u287?\u252?\u351?\u246?\u231? \u304?\par second line\par}"
OFFICE = "urn:oasis:names:tc:opendocument:xmlns:"
PROGRAMS = {"winword.exe", "excel.exe", "powerpnt.exe"}


def has_office() -> bool:
    try:
        for name in ("Word", "Excel", "PowerPoint"):
            winreg.CloseKey(winreg.OpenKey(winreg.HKEY_CLASSES_ROOT, f"{name}.Application"))
        return True
    except OSError:
        return False


def packed(path: Path, parts: dict[str, str]) -> Path:
    with zipfile.ZipFile(path, "w") as archive:
        for name, text in parts.items():
            archive.writestr(name, text if name == "mimetype" else f'<?xml version="1.0" encoding="UTF-8"?>{text}')
    return path


def book(path: Path) -> Path:
    main, ties = "http://schemas.openxmlformats.org/spreadsheetml/2006/main", "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
    package, office = "http://schemas.openxmlformats.org/package/2006/", "application/vnd.openxmlformats-officedocument.spreadsheetml."
    tie = f'<Relationships xmlns="{package}relationships"><Relationship Id="rId1" Type="{ties}/{{}}" Target="{{}}"/></Relationships>'
    return packed(path, {
        "[Content_Types].xml": f'<Types xmlns="{package}content-types">'
                               f'<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                               f'<Override PartName="/xl/workbook.xml" ContentType="{office}sheet.main+xml"/>'
                               f'<Override PartName="/xl/sheet.xml" ContentType="{office}worksheet+xml"/></Types>',
        "_rels/.rels": tie.format("officeDocument", "xl/workbook.xml"),
        "xl/_rels/workbook.xml.rels": tie.format("worksheet", "sheet.xml"),
        "xl/workbook.xml": f'<workbook xmlns="{main}" xmlns:r="{ties}"><sheets><sheet name="a" sheetId="1" r:id="rId1"/></sheets></workbook>',
        "xl/sheet.xml": f'<worksheet xmlns="{main}"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>{TEXT}</t></is></c></row></sheetData></worksheet>',
    })


def show(path: Path) -> Path:
    kind = "application/vnd.oasis.opendocument.presentation"
    spaces = " ".join(f'xmlns:{short}="{OFFICE}{long}:1.0"' for short, long in [
        ("office", "office"), ("text", "text"), ("draw", "drawing"), ("svg", "svg-compatible"), ("style", "style"), ("fo", "xsl-fo-compatible"),
        ("manifest", "manifest"), ("presentation", "presentation"),
    ])
    page = ('<draw:page draw:name="{0}" draw:master-page-name="M"><draw:frame svg:x="2cm" svg:y="2cm" svg:width="20cm" svg:height="4cm">'
            f"<draw:text-box><text:p>{TEXT} {{0}}</text:p></draw:text-box></draw:frame></draw:page>")
    entries = [("/", kind), ("content.xml", "text/xml"), ("styles.xml", "text/xml")]
    return packed(path, {
        "mimetype": kind,
        "content.xml": f'<office:document-content {spaces} office:version="1.2"><office:body><office:presentation>'
                       f"{page.format('one')}{page.format('two')}</office:presentation></office:body></office:document-content>",
        "styles.xml": f'<office:document-styles {spaces} office:version="1.2"><office:styles/><office:automatic-styles>'
                      '<style:page-layout style:name="P"><style:page-layout-properties fo:page-width="28cm" fo:page-height="15.75cm"/></style:page-layout>'
                      '</office:automatic-styles><office:master-styles><style:master-page style:name="M" style:page-layout-name="P"/>'
                      "</office:master-styles></office:document-styles>",
        "META-INF/manifest.xml": f'<manifest:manifest {spaces} manifest:version="1.2">'
                                 + "".join(f'<manifest:file-entry manifest:full-path="{name}" manifest:media-type="{mime}"/>' for name, mime in entries)
                                 + "</manifest:manifest>",
    })


def running() -> set[str]:
    listed = subprocess.run(["tasklist", "/fo", "csv", "/nh"], capture_output=True, check=True).stdout.decode("ascii", "replace")
    lines = [line.split('","') for line in listed.splitlines()]
    return {line[1] for line in lines if line[0].strip('"').lower() in PROGRAMS}


@unittest.skipUnless(has_office(), "Office is not installed")
class Office(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.converter = build()
        cls.before = running()

    def setUp(self) -> None:
        holder = tempfile.TemporaryDirectory(prefix="converthing-office-test ışık ")
        self.addCleanup(holder.cleanup)
        self.folder = Path(holder.name)
        self.out = self.folder / "out"

    def run_on(self, document: Path, *more: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run([self.converter, document, self.out, *more], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

    def convert(self, document: Path, to: str) -> Path:
        done = self.run_on(document, "--to", to)
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        return self.out / f"{document.stem}.{to}"

    def words(self, pdf: Path) -> str:
        return self.convert(pdf, "txt").read_text(encoding="utf-8-sig")

    def tearDown(self) -> None:
        # One that takes long to close is ended together with the converter, and Windows lists it a moment longer.
        for _ in range(20):
            if running() <= self.before:
                break
            time.sleep(0.5)
        self.assertLessEqual(running(), self.before)
        self.assertEqual([path.name for path in self.folder.rglob("*.part")], [])

    def test_text_goes_through_every_kind_of_word(self) -> None:
        letter = self.folder / "letter ışık.rtf"
        letter.write_text(RTF, encoding="ascii")
        before = letter.read_bytes()
        newer = self.convert(letter, "docx")
        self.assertIn("word/document.xml", zipfile.ZipFile(newer).namelist())
        opened = self.convert(newer, "odt")
        words = self.words(self.convert(opened, "pdf"))
        self.assertIn(TEXT, words)
        self.assertIn("second line", words)
        self.assertEqual(letter.read_bytes(), before)

    def test_a_table_goes_through_excel(self) -> None:
        opened = self.convert(book(self.folder / "table.xlsx"), "ods")
        self.assertIn(TEXT, self.words(self.convert(opened, "pdf")))

    def test_a_table_that_takes_long_becomes_a_pdf(self) -> None:
        """Excel shows a bar with how far it is, and that is no question."""
        large = openpyxl.Workbook(write_only=True)
        sheet = large.create_sheet()
        for row in range(25_000):
            sheet.append([f"word {row} {column}" for column in range(8)])
        large.save(self.folder / "large.xlsx")
        self.assertIn("word 24999", self.words(self.convert(self.folder / "large.xlsx", "pdf")))

    def test_the_pages_of_a_presentation_become_pictures(self) -> None:
        done = self.run_on(show(self.folder / "talk.odp"), "--to", "png")
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        self.assertEqual(sorted(path.name for path in self.out.rglob("*") if path.is_file()), ["talk-1.png", "talk-2.png"])

    def test_a_document_with_a_wrong_ending_is_read_as_what_it_is(self) -> None:
        letter = self.folder / "letter.xlsx"
        letter.write_text(RTF, encoding="ascii")
        self.assertIn(TEXT, self.words(self.convert(letter, "pdf")))

    def test_a_damaged_document_says_so_and_leaves_nothing(self) -> None:
        whole = book(self.folder / "table.xlsx").read_bytes()
        half = self.folder / "half.xlsx"
        half.write_bytes(whole[: len(whole) // 2])
        done = self.run_on(half, "--to", "pdf")
        self.assertNotEqual(done.returncode, 0)
        self.assertFalse((self.out / "half.pdf").exists())

    def test_nobody_is_told_that_it_was_opened(self) -> None:
        address, asked = listener.server(self)
        done = self.run_on(listener.document(self.folder / "spy.docx", address), "--to", "pdf")
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        self.assertIn("do not lie beside it are missing", done.stdout + done.stderr)
        self.assertEqual(asked, [])

    def test_the_mark_of_an_open_document_is_none(self) -> None:
        inside = self.folder / "in"
        inside.mkdir()
        (inside / "letter.rtf").write_text(RTF, encoding="ascii")
        (inside / "~$letter.docx").write_bytes(b"\x04Name" + bytes(150))
        done = self.run_on(inside, "--to", "pdf")
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        self.assertEqual([path.name for path in self.out.iterdir()], ["letter.pdf"])


if __name__ == "__main__":
    unittest.main()
