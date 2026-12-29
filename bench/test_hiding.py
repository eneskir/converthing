"""Blacks out words of documents and looks at what is left of them.

Needs ffmpeg and ffprobe on the PATH, and Windows for the words of scans.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np
import pymupdf
from PIL import Image

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402

ARIAL = "C:/Windows/Fonts/arial.ttf"
LETTER = [
    ("Maria Example", 90), ("12 Example Street", 108), ("maria@example.com", 126), ("Phone: +44 20 7946 0958", 144),
    ("14 March 2026", 180), ("Repair of the front window", 220), ("Dear Maria Example,", 250),
    ("the sash on the left side has to be replaced.", 280), ("IBAN: GB82 WEST 1234 5698 7654 32", 320), ("Total 925.50", 350),
]
SECRET = ["Maria Example", "12 Example Street", "maria@example.com", "7946 0958", "GB82 WEST 1234 5698 7654 32"]
OPEN = ["14 March 2026", "Repair of the front window", "the sash on the left side", "Total 925.50"]


def letter(pages=1, turn=0, **saving):
    """A letter, and where each of its lines stands on the page that is seen."""
    document = pymupdf.open()
    for _ in range(pages):
        page = document.new_page(width=595, height=842)
        for text, y in LETTER:
            page.insert_text((62, y), text, fontsize=12, fontname="arial", fontfile=ARIAL)
        page.set_rotation(turn)
    return document.tobytes(**saving)


def look(page, scale=2.0):
    sight = page.get_pixmap(matrix=pymupdf.Matrix(scale, scale))
    return np.frombuffer(sight.samples, np.uint8).reshape(sight.height, sight.width, sight.n)[:, :, :3].astype(int)


class HidingTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()

    def setUp(self):
        holder = tempfile.TemporaryDirectory()
        self.addCleanup(holder.cleanup)
        self.folder = Path(holder.name)
        self.output = self.folder / "covered.pdf"

    def run_it(self, *words):
        return subprocess.run([self.program, "black-out", *map(str, words)], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

    def file(self, data, name="letter.pdf"):
        path = self.folder / name
        path.write_bytes(data)
        return path

    def found(self, path, *words):
        run = self.run_it(path, "--json", *words)
        self.assertEqual(run.returncode, 0, run.stderr)
        return json.loads(run.stdout)

    def covered(self, path, *words):
        run = self.run_it(path, self.output, *words)
        self.assertEqual(run.returncode, 0, run.stderr)
        return pymupdf.open("pdf", self.output.read_bytes())

    def check(self, before, after, secret, still):
        """Each secret line is black, each other one is as it was, and no word can be taken out."""
        self.assertEqual(after.get_text().strip(), "")
        self.assertEqual([round(side) for side in before.rect], [round(side) for side in after.rect])
        was, now = look(before), look(after)
        for lines, is_black in ((secret, True), (still, False)):
            for line in lines:
                areas = before.search_for(line)
                self.assertTrue(areas, line)
                for area in areas:
                    box = area * before.rotation_matrix if before.rotation else area
                    box = pymupdf.Rect(box).normalize()
                    part = np.s_[int(box.y0 * 2) + 5:int(box.y1 * 2) - 5, int(box.x0 * 2) + 2:int(box.x1 * 2) - 2]
                    if is_black:
                        self.assertLess(now[part].max(), 60, line)
                    else:
                        self.assertLess(np.abs(now[part] - was[part]).mean(), 25, line)
                        self.assertGreater(now[part].mean(), 120, line)

    def test_what_belongs_to_a_person_is_found_and_told(self):
        marks = self.found(self.file(letter()))
        kinds = {}
        for mark in marks:
            kinds.setdefault(mark["what"], []).append(mark["text"])
        self.assertEqual(len(kinds["name"]), 2, kinds)
        self.assertEqual(set(kinds), {"name", "address", "email", "phone", "account", "date"}, kinds)
        self.assertIn("maria@example.com", kinds["email"][0])
        self.assertIn("GB82", kinds["account"][0])
        for mark in marks:
            for place in mark["places"]:
                self.assertTrue(0 <= place["left"] < 1 and 0 < place["left"] + place["width"] <= 1.001, place)
        self.assertFalse(self.output.exists())

    def test_what_is_covered_is_gone_and_the_rest_is_as_it_was(self):
        path = self.file(letter(pages=2))
        was = path.read_bytes()
        after = self.covered(path)
        self.assertEqual(after.page_count, 2)
        before = pymupdf.open("pdf", was)
        for number in range(2):
            self.check(before[number], after[number], SECRET, OPEN)
        self.assertEqual(path.read_bytes(), was)
        for secret in (b"Maria", b"Example", b"GB82"):
            self.assertNotIn(secret, self.output.read_bytes())

    def test_only_the_wanted_kinds_and_words_are_covered(self):
        path = self.file(letter())
        after = self.covered(path, "--what", "emails,dates", "--word", "front WINDOW")
        self.check(pymupdf.open("pdf", path.read_bytes())[0], after[0], ["maria@example.com", "14 March 2026", "front window"], ["12 Example Street", "Total 925.50", "Repair of the"])

    def test_a_place_is_covered_without_any_words(self):
        path = self.file(letter(pages=2))
        after = self.covered(path, "--what", "nothing", "--place", "2:10,50,30,10")
        seen = look(after[1])
        high, wide = seen.shape[:2]
        self.assertLess(seen[int(high * 0.51):int(high * 0.59), int(wide * 0.11):int(wide * 0.39)].max(), 30)
        self.assertGreater(seen[int(high * 0.62):int(high * 0.9)].min(), 225)
        self.check(pymupdf.open("pdf", path.read_bytes())[0], after[0], [], SECRET)

    def test_a_turned_page_is_covered_where_it_is_seen(self):
        for turn in (90, 180, 270):
            with self.subTest(turn=turn):
                path = self.file(letter(turn=turn), f"turned-{turn}.pdf")
                self.output = self.folder / f"covered-{turn}.pdf"
                self.check(pymupdf.open("pdf", path.read_bytes())[0], self.covered(path)[0], SECRET, OPEN)

    def test_the_words_of_a_scan_are_found_and_covered(self):
        page = pymupdf.open("pdf", letter())[0]
        picture = Image.fromarray(look(page, 300 / 72).astype(np.uint8))
        scan = pymupdf.open()
        sheet = scan.new_page(width=595, height=842)
        path = self.folder / "scan.png"
        picture.save(path)
        sheet.insert_image(sheet.rect, filename=path)
        for source in (self.file(scan.tobytes(), "scan.pdf"), path):
            with self.subTest(source=source.suffix):
                self.output = self.folder / f"covered{source.suffix}.pdf"
                after = self.covered(source)[0]
                now = look(after, 1190 / after.rect.width)
                for line in SECRET:
                    for area in page.search_for(line):
                        part = now[int(area.y0 * 2) + 6:int(area.y1 * 2) - 6, int(area.x0 * 2) + 4:int(area.x1 * 2) - 4]
                        self.assertLess((part.max(axis=2) > 60).mean(), 0.02, line)
                self.assertEqual(after.get_text().strip(), "")

    def test_words_that_nobody_sees_are_not_carried_over(self):
        document = pymupdf.open("pdf", letter())
        page = document[0]
        page.insert_text((62, 600), "hidden words", fontsize=12, render_mode=3)
        page.add_text_annot((300, 300), "a remark by Maria Example")
        document.set_metadata({"author": "Maria Example", "title": "Letter to Maria"})
        document.embfile_add("notes.txt", b"Maria Example")
        after = self.covered(self.file(document.tobytes()))
        self.assertEqual(after.get_text() if hasattr(after, "get_text") else after[0].get_text(), "")
        self.assertEqual(after.embfile_count(), 0)
        self.assertEqual(list(after[0].annots()), [])
        self.assertFalse(after.metadata.get("author") or after.metadata.get("title"), after.metadata)

    def test_a_file_never_takes_the_place_of_another_unasked(self):
        path = self.file(letter())
        self.assertNotEqual(self.run_it(path, path, "--overwrite").returncode, 0)
        self.assertEqual(path.read_bytes()[:5], b"%PDF-")
        self.assertIn("Maria", pymupdf.open("pdf", path.read_bytes())[0].get_text())
        self.output.write_bytes(b"mine")
        self.assertNotEqual(self.run_it(path, self.output).returncode, 0)
        self.assertEqual(self.output.read_bytes(), b"mine")

    def test_what_cannot_be_covered_is_refused(self):
        path = self.file(letter())
        self.assertNotEqual(self.run_it(path, self.output, "--what", "nothing").returncode, 0)
        self.assertNotEqual(self.run_it(path, self.output, "--what", "nothing", "--word", "nowhere to be found").returncode, 0)
        self.assertNotEqual(self.run_it(path, self.output, "--what", "nothing", "--place", "7:10,10,10,10").returncode, 0)
        locked = self.file(letter(encryption=pymupdf.PDF_ENCRYPT_AES_256, user_pw="open", owner_pw="own"), "locked.pdf")
        self.assertNotEqual(self.run_it(locked, self.output).returncode, 0)
        text = self.file(b"Maria Example", "words.txt")
        self.assertNotEqual(self.run_it(text, self.output).returncode, 0)
        self.assertFalse(self.output.exists())


if __name__ == "__main__":
    unittest.main()
