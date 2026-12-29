"""Checks names proposed without writing to the input folder. Scans need Windows OCR and ffmpeg."""
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import pymupdf
from PIL import Image, ImageDraw, ImageFont

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402


class NamingTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()

    def setUp(self):
        holder = tempfile.TemporaryDirectory()
        self.addCleanup(holder.cleanup)
        self.folder = Path(holder.name)

    def file(self, name, text):
        path = self.folder / name
        path.write_text(text, encoding="utf-8")
        return path

    def names(self, *files):
        def snapshot():
            return {p.name: (p.read_bytes(), p.stat().st_mtime_ns) for p in self.folder.iterdir()}

        before = snapshot()
        run = subprocess.run([self.program, "name", *files, "--json"], capture_output=True, text=True,
                             encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(run.returncode, 0, run.stderr + run.stdout)
        self.assertEqual(snapshot(), before)
        rows = json.loads(run.stdout)
        self.assertEqual(len(rows), len(files))
        return [row["proposal"] for row in rows]

    def test_titles_first_and_collisions_in_order(self):
        page = "<html><head><title>North: Wind?</title></head><body><h1>Second choice</h1></body></html>"
        first = self.file("one.html", page)
        second = self.file("two.html", page)
        self.file("NORTH WIND.html", "already here")
        one, two = self.names(first, second)
        self.assertEqual(one, {"name": "North Wind (2).html", "source": "title", "texts": ["North: Wind?"]})
        self.assertEqual(two["name"], "North Wind (3).html")

    def test_placeholders_and_plain_prose(self):
        files = [self.file(f"{i}.html", f"<html><title>{title}</title><h1>First Light</h1><h2>Last</h2></html>")
                 for i, title in enumerate(["untitled", "Microsoft Word - Document1", "scan0001", r"D:\notes\old.doc"])]
        for found in self.names(*files):
            self.assertEqual(found["source"], "heading")
            self.assertEqual(found["texts"], ["First Light"])
        notes = self.file("notes.txt", "There is no heading here.\nJust several lines of ordinary text.")
        date = self.file("date.txt", "Date: 03/04/2026")
        self.assertEqual(self.names(notes, date), [None, None])

    def test_reserved_and_long(self):
        short = self.file("one.md", "# CON\n")
        long = self.file("two.md", "# " + "river " * 40 + "\n")
        one, two = self.names(short, long)
        self.assertEqual(one["name"], "_CON.md")
        self.assertLessEqual(len(two["name"]), 120)
        self.assertTrue(two["name"].endswith("river.md"))

    def test_title_without_a_body_and_a_declared_region(self):
        empty = self.file("empty.html", "<html><head><title>Bright Stars</title></head></html>")
        dated = self.file("dated.html", '<html lang="en-US"><body><p>Date: 03/04/2026</p></body></html>')
        title, day = self.names(empty, dated)
        self.assertEqual(title["name"], "Bright Stars.html")
        self.assertEqual(day["name"], "2026-03-04.html")

    def test_bills(self):
        cases = [
            ("From: Blue Mill", "Invoice No.", "Date: 03/04/2026", None),
            ("Satıcı: Blue Mill", "Fatura No", "Tarih: 03/04/2026", "2026-04-03"),
            ("Absender: Blue Mill", "Rechnungsnummer", "Rechnungsdatum: 14.03.2026", "2026-03-14"),
            ("Emisor: Blue Mill", "Factura número", "Fecha: 14/03/2026", "2026-03-14"),
            ("Émetteur: Blue Mill", "Facture n°", "Date: 03/04/2026", "2026-04-03"),
            ("Emitente: Blue Mill", "Nota fiscal nº", "Data: 14/03/2026", "2026-03-14"),
            ("销售方：Blue Mill", "发票号码", "开票日期：2026年3月14日", "2026-03-14"),
        ]
        for i, (sender, label, day, expected) in enumerate(cases):
            with self.subTest(label=label):
                path = self.file(f"{i}.txt", f"{sender}\n{label}: AB-128\n{day}\nTotal: 900")
                found, = self.names(path)
                self.assertEqual(found["source"], "bill")
                self.assertEqual(found["texts"], ["Blue Mill", "AB-128"] + ([expected] if expected else []))

    def test_photo_and_sound(self):
        photo = self.folder / "wrong.png"
        tags = Image.Exif()
        tags[306] = "2026:05:01 10:20:30"
        tags[36867] = "2026:03:14 12:00:00"
        Image.new("RGB", (64, 64)).save(photo, "JPEG", exif=tags)

        def frame(key, text):
            body = b"\0" + text
            return key + len(body).to_bytes(4, "big") + b"\0\0" + body

        sound = self.folder / "sound.mp3"
        frames = frame(b"TIT2", b"Quiet Rain") + frame(b"TPE1", b"Glass Band")
        sound.write_bytes(b"ID3\3\0\0\0\0\0" + bytes([len(frames)]) + frames + (b"\xff\xfb\x90\x00" + bytes(413)) * 4)
        one, two = self.names(photo, sound)
        self.assertEqual(one["name"], "2026-03-14.jpg")
        self.assertEqual(two["name"], "Glass Band - Quiet Rain.mp3")

    def test_pdf_and_scan(self):
        pdf = self.folder / "page.pdf"
        with pymupdf.open() as doc:
            page = doc.new_page()
            page.insert_text((50, 70), "Winter Light", fontsize=32)
            for i in range(6):
                page.insert_text((50, 120 + 20 * i), "An ordinary line on this page.", fontsize=11)
            doc.set_metadata({"title": "untitled"})
            doc.save(pdf)
        scan = self.folder / "scan.png"
        image = Image.new("RGB", (1500, 600), "white")
        draw = ImageDraw.Draw(image)
        for y, size, line in [(40, 120, "Summer Light"), (260, 48, "A line of smaller text on paper."),
                              (360, 48, "Another line of smaller text.")]:
            draw.text((60, y), line, "black", font=ImageFont.truetype("C:/Windows/Fonts/arial.ttf", size))
        image.save(scan)
        one, two = self.names(pdf, scan)
        self.assertEqual(one["name"], "Winter Light.pdf")
        self.assertEqual(two["name"], "Summer Light.png")
