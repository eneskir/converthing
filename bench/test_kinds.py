"""Asks the built converter what files are that other programs wrote.

Usage: python -X utf8 -m unittest discover -s bench
"""
import bz2
import gzip
import io
import lzma
import random
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
import wave
import zipfile
from pathlib import Path

from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402


def picture(form):
    out = io.BytesIO()
    Image.effect_noise((64, 48), 60).convert("RGB").save(out, form)
    return out.getvalue()


def sound():
    out = io.BytesIO()
    with wave.open(out, "wb") as file:
        file.setnchannels(1)
        file.setsampwidth(2)
        file.setframerate(8000)
        file.writeframes(bytes(4000))
    return out.getvalue()


def package(names, media_type=None):
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as archive:
        if media_type:
            archive.writestr("mimetype", media_type, zipfile.ZIP_STORED)
        for name in names:
            archive.writestr(name, "content " * 900)
    return out.getvalue()


def tar():
    out = io.BytesIO()
    with tarfile.open(fileobj=out, mode="w") as archive:
        archive.addfile(tarfile.TarInfo("note.txt"))
    return out.getvalue()


TEXT = "Öğle arası, saat 12.30\n".encode()
OPEN_DOCUMENT = "application/vnd.oasis.opendocument."
FILES = {
    "jpg": (picture("JPEG"), "JPEG picture"),
    "png": (picture("PNG"), "PNG picture"),
    "webp": (picture("webP"), "WebP picture"),
    "gif": (picture("GIF"), "GIF picture"),
    "bmp": (picture("BMP"), "BMP picture"),
    "tif": (picture("TIFF"), "TIFF picture"),
    "ico": (picture("ICO"), "icon"),
    "jp2": (picture("JPEG2000"), "JPEG 2000 picture"),
    "pdf": (picture("PDF"), "PDF document"),
    "eps": (picture("EPS"), "PostScript drawing"),
    "wav": (sound(), "WAV sound"),
    "docx": (package(["[Content_Types].xml", "_rels/.rels", "word/document.xml"]), "Word document"),
    "xlsx": (package(["[Content_Types].xml", "xl/workbook.xml"]), "Excel workbook"),
    "pptx": (package(["[Content_Types].xml", "ppt/presentation.xml"]), "PowerPoint presentation"),
    "odt": (package(["content.xml"], OPEN_DOCUMENT + "text"), "OpenDocument text"),
    "ods": (package(["content.xml"], OPEN_DOCUMENT + "spreadsheet"), "OpenDocument spreadsheet"),
    "odp": (package(["content.xml"], OPEN_DOCUMENT + "presentation"), "OpenDocument presentation"),
    "epub": (package(["META-INF/container.xml"], "application/epub+zip"), "EPUB book"),
    "mid": (b"MThd" + bytes((0, 0, 0, 6, 0, 0, 0, 1, 0, 96)), "MIDI music"),
    "mobi": (b"A_Book".ljust(60, bytes(1)) + b"BOOKMOBI" + bytes(20), "Kindle book"),
    "dwg": (b"AC1032" + bytes(40), "AutoCAD drawing"),
    "emf": (bytes([1, 0, 0, 0]) + bytes(36) + b" EMF" + bytes(60), "EMF drawing"),
    "wmf": (bytes([0xD7, 0xCD, 0xC6, 0x9A]) + bytes(40), "WMF drawing"),
    "procreate": (package(["Document.archive"]), "Procreate drawing"),
    "zip": (package(["note.txt", "photo.jpg"]), "ZIP archive"),
    "tar": (tar(), "TAR archive"),
    "gz": (gzip.compress(TEXT), "GZIP archive"),
    "bz2": (bz2.compress(TEXT), "BZIP2 archive"),
    "xz": (lzma.compress(TEXT), "XZ archive"),
    "txt": (TEXT, "plain text"),
    "html": (b"<!DOCTYPE html><title>a</title>", "web page"),
    "svg": (b'<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg"/>', "SVG drawing"),
    "rtf": (b"{" + bytes([92]) + b"rtf1 text}", "rich text document"),
}
# Known by what is in them too, but converting one into its own kind mends it.
MENDED = {
    "srt": ("1\n00:00:01,000 --> 00:00:02,000\nÖğle arası\n".encode(), "SRT subtitles"),
    "vtt": ("WEBVTT\n\n00:01.000 --> 00:02.000\nÖğle arası\n".encode(), "VTT subtitles"),
    "ass": ("[Script Info]\nScriptType: v4.00+\n\n[Events]\nDialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,Öğle\n".encode(), "ASS subtitles"),
    "sub": ("{25}{50}Öğle arası\n{60}{90}Akşam\n".encode(), "SUB subtitles"),
    "sbv": ("0:00:01.000,0:00:02.000\nÖğle arası\n".encode(), "SBV subtitles"),
    "url": (b"[InternetShortcut]\r\nURL=https://ornek.com/a\r\n", "link"),
    "gpl": (b"GIMP Palette\nName: a\n#\n255 0 0 Red\n", "GPL palette"),
    "aco": (bytes([0, 1, 0, 1, 0, 0, 255, 255, 0, 0, 0, 0, 0, 0]), "ACO palette"),
    "ase": (b"ASEF" + bytes([0, 1, 0, 0, 0, 0, 0, 0]), "ASE palette"),
}
KNOWN = FILES | MENDED


class KindsTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def tell(self):
        run = subprocess.run([self.program, "--what", self.folder], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(run.returncode, 0, run.stderr)
        lines = [line.removeprefix(str(self.folder))[1:].split(": ", 1) for line in run.stdout.splitlines()]
        return dict(lines)

    def test_files_are_known_by_their_own_name(self):
        for ending, (data, _) in KNOWN.items():
            (self.folder / f"a.{ending}").write_bytes(data)
        self.assertEqual(self.tell(), {f"a.{ending}": kind for ending, (_, kind) in KNOWN.items()})

    def test_files_are_known_under_a_wrong_name(self):
        for ending, (data, _) in KNOWN.items():
            (self.folder / f"{ending}.mp4").write_bytes(data)
        told = self.tell()
        self.assertEqual({name: kind.split(", ")[0] for name, kind in told.items()}, {f"{e}.mp4": kind for e, (_, kind) in KNOWN.items()})
        self.assertEqual(told["jpg.mp4"], "JPEG picture, usually named .jpg")

    def test_a_file_with_a_wrong_name_is_copied_under_the_right_one(self):
        output = self.folder.parent / (self.folder.name + "-out")
        self.addCleanup(shutil.rmtree, output, ignore_errors=True)
        for ending, (data, _) in FILES.items():
            for name in (f"{ending}-a.mp3", f"{ending}-b.dat", f"{ending}-c"):
                source = self.folder / name
                source.write_bytes(data)
                if name.endswith(".dat") and ending in ("txt", "html", "zip", "tar", "gz", "bz2", "xz", "tif"):
                    continue
                run = self.ask(source, output, "--to", ending)
                self.assertEqual(run.returncode, 0, run.stderr)
                self.assertEqual((output / f"{Path(name).stem}.{ending}").read_bytes(), data)
                self.assertEqual(source.read_bytes(), data)

    def ask(self, *words):
        return subprocess.run([self.program, *words], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

    def test_a_right_name_is_no_reason_for_a_copy(self):
        for name, data in (("a.json", TEXT), ("a.ts", TEXT), ("a.apk", FILES["zip"][0]), ("a.jpeg", FILES["jpg"][0])):
            source = self.folder / name
            source.write_bytes(data)
            run = self.ask(source, self.folder / "out", "--to", {"a.apk": "zip", "a.jpeg": "jpg"}.get(name, "txt"))
            self.assertEqual(run.returncode, 1, name)
            self.assertFalse((self.folder / "out").exists())
        self.assertNotIn("usually", " ".join(self.tell().values()))

    def test_a_program_that_is_named_like_a_document_does_not_become_one_that_starts(self):
        source = self.folder / "invoice.pdf"
        source.write_bytes(Path(sys.executable).read_bytes()[:4096])
        run = self.ask(source, self.folder / "out", "--to", "exe")
        self.assertEqual(run.returncode, 1)
        self.assertFalse((self.folder / "out").exists())
        self.assertEqual(self.tell(), {"invoice.pdf": "Windows program, usually named .exe"})

    def test_a_copy_still_tells_that_it_came_from_the_internet(self):
        source = self.folder / "attachment.dat"
        source.write_bytes(FILES["docx"][0])
        note = "[ZoneTransfer]\nZoneId=3\n"
        Path(f"{source}:Zone.Identifier").write_text(note)
        run = self.ask(source, self.folder / "out", "--to", "docx")
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(Path(f"{self.folder / 'out' / 'attachment.docx'}:Zone.Identifier").read_text(), note)

    def test_less_usual_beginnings(self):
        web = "web page, usually named .html"
        (self.folder / "empty.zip").write_bytes(package([]))
        (self.folder / "saved.txt").write_bytes(b"<!-- saved from a page --><html><body>a</body></html>")
        (self.folder / "strict.txt").write_bytes(b'<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml"/>')
        self.assertEqual(self.tell(), {"empty.zip": "ZIP archive", "saved.txt": web, "strict.txt": web})

    def test_cut_and_random_files_never_crash_it(self):
        chance = random.Random(7)
        for ending, (data, _) in KNOWN.items():
            for part in range(12):
                (self.folder / f"{ending}{part}.{ending}").write_bytes(data[: chance.randrange(len(data))])
        for number in range(60):
            (self.folder / f"random{number}.jpg").write_bytes(chance.randbytes(chance.randrange(5000)))
        (self.folder / "empty.jpg").touch()
        told = self.tell()
        self.assertEqual(len(told), 12 * len(KNOWN) + 61)
        self.assertEqual(told["empty.jpg"], "unknown")

    def test_a_missing_file_is_a_failure_and_no_crash(self):
        run = subprocess.run([self.program, "--what", self.folder / "none.jpg"], capture_output=True)
        self.assertNotIn(run.returncode, (0, PANIC))


if __name__ == "__main__":
    unittest.main()
