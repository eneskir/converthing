"""Tests text that is not read from left to right in lines across: Hebrew, Arabic, and lines that run down the page."""

import io
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import pymupdf

sys.path.insert(0, str(Path(__file__).parent))

from cdr_check import CURVE, TEXT, objects, own_faults, text_record  # noqa: E402
from cdr_read import Package  # noqa: E402
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402

ARIAL = "C:/Windows/Fonts/arial.ttf"
UNIT = 254000 / 72
SIZE = 20
# Marks that keep signs at the end of a line with its letters.
HOLD = "\u200f"
# MuPDF names every space so.
FIXED = "\u00a0"


class LettersTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()
        cls.holder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.holder.cleanup)
        cls.work = Path(cls.holder.name)

    def convert(self, document, kind, name="letters"):
        source = self.work / f"{name}.pdf"
        document.save(source)
        words = [self.program, source, self.work / "out", "--to", kind, "--overwrite"]
        run = subprocess.run(words, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.told = run.stdout + run.stderr
        return self.work / "out" / f"{name}.{kind}"

    def lines(self, document):
        return self.convert(document, "txt").read_bytes().decode("utf-8").split()

    def told_text(self, document):
        return self.convert(document, "txt").read_bytes().decode("utf-8").strip().replace("\r\n", "\n").replace(FIXED, " ")

    def texts(self, document):
        """Each text of the CDR: its letters, the place of its start in points from the upper left corner, and its fonts."""
        package = Package(io.BytesIO(self.convert(document, "cdr").read_bytes()))
        self.assertEqual(own_faults(package), [])
        found = []
        for node, kind, _ in objects(package):
            if kind == TEXT and node.name == "obj ":
                record = text_record(node.child("txsm").data)
                _, _, x, _, _, y = record["matrix"]
                [paragraph] = record["paragraphs"]
                place = (x / UNIT + 300, 200 - y / UNIT)
                found.append((paragraph["text"].replace(FIXED, " "), place, paragraph["style"]["character"]))
        self.package = package
        return found[::-1]

    def page(self):
        document = pymupdf.open()
        page = document.new_page(width=600, height=400)
        page.insert_font("F", ARIAL)
        return document, page

    def put(self, page, x, y, seen):
        page.insert_text((x, y), seen, fontname="F", fontfile=ARIAL, fontsize=SIZE)

    def test_a_line_that_is_painted_from_left_to_right(self):
        for seen, read, held in (
            ("םלוע םולש", "שלום עולם", "שלום עולם"),
            (".12.5 ריחמ", "מחיר 12.5.", "מחיר 12.5." + HOLD),
            ("(ןושאר) קרפ", "פרק (ראשון)", "פרק (ראשון)" + HOLD),
        ):
            with self.subTest(read):
                document, page = self.page()
                self.put(page, 100, 100, seen)
                self.assertEqual(self.told_text(document), read)
                [(text, (x, y), fonts)] = self.texts(document)
                self.assertEqual(text, held)
                self.assertAlmostEqual(x, 100, 1)
                self.assertAlmostEqual(y, 100, 1)
                self.assertEqual((fonts["RTL"]["font"], fonts["RTL"]["charset"]), ("Arial", "177"))

    def test_words_and_letters_that_are_painted_from_right_to_left(self):
        font = pymupdf.Font(fontfile=ARIAL)
        words = "שלום לכל העולם".split()
        for by_letter in (False, True):
            with self.subTest(by_letter=by_letter):
                document, page = self.page()
                self.put(page, 0, 0, " ")
                x, shown = 400, []
                for word in words:
                    for part in word if by_letter else [word[::-1]]:
                        x -= font.text_length(part, SIZE)
                        code = "".join(f"{font.has_glyph(ord(letter)):04x}" for letter in part)
                        shown.append(f"1 0 0 1 {x} 300 Tm <{code}> Tj")
                    x -= font.text_length(" ", SIZE)
                document.update_stream(page.get_contents()[0], f"BT /F {SIZE} Tf {' '.join(shown)} ET".encode())
                self.assertEqual(self.told_text(document), " ".join(words))
                [(text, (left, _), _)] = self.texts(document)
                self.assertEqual(text, " ".join(words))
                self.assertAlmostEqual(left, x + font.text_length(" ", SIZE), 1)

    def test_a_line_with_both_directions(self):
        document, page = self.page()
        self.put(page, 100, 100, "The word םולש means peace")
        self.assertEqual(self.told_text(document), "The word שלום means peace")
        texts = self.texts(document)
        self.assertEqual([text.strip() for text, _, _ in texts], ["The word", "שלום", "means peace"])
        self.assertIn("a text for each", self.told)
        font = pymupdf.Font(fontfile=ARIAL)
        self.assertAlmostEqual(texts[1][1][0], 100 + font.text_length("The word ", SIZE), delta=0.1)

    def test_arabic_letters_lose_the_shape_that_their_place_gave_them(self):
        document = pymupdf.open()
        page = document.new_page(width=600, height=400)
        read = "السلام عليكم يا أصدقاء"
        css = '@font-face {font-family: own; src: url("arial.ttf");} p {font-family: own; font-size: 20px; margin: 0;}'
        page.insert_htmlbox((50, 50, 550, 150), f'<p dir="rtl">{read}</p>', css=css, archive="C:/Windows/Fonts")
        self.assertEqual(self.told_text(document), read)
        self.assertEqual([text for text, _, _ in self.texts(document)], [read])
        self.assertEqual(self.texts(document)[0][2]["RTL"]["charset"], "178")

    def test_the_cells_and_columns_of_a_page_that_is_read_from_the_right(self):
        document, page = self.page()
        for row, (name, price) in enumerate((("כיסא", "12.5"), ("שולחן", "240"))):
            self.put(page, 400, 100 + 30 * row, name[::-1])
            self.put(page, 100, 100 + 30 * row, price)
        self.assertEqual(self.told_text(document), "כיסא\t12.5\nשולחן\t240")

    def down(self, columns, widths=None):
        """Lines that run down from the given places; each letter is as high as wide."""
        document = pymupdf.open()
        page = document.new_page(width=600, height=400)
        font = pymupdf.Font("cjk")
        page.insert_font("V", fontbuffer=font.buffer)
        code = "".join(
            f"BT /V {SIZE} Tf 1 0 0 1 {x} {400 - y} Tm <{''.join(f'{font.has_glyph(ord(letter)):04x}' for letter in text)}> Tj ET\n"
            for x, y, text in columns
        )
        page.insert_text((0, 0), " ", fontname="V")
        document.update_stream(page.get_contents()[0], code.encode())
        number = next(xref for xref, *_ in page.get_fonts())
        document.xref_set_key(number, "Encoding", "/Identity-V")
        if widths:
            inner = int(document.xref_get_key(number, "DescendantFonts")[1].strip("[]").split()[0])
            document.xref_set_key(inner, "DW2", widths)
        return document

    def test_lines_that_run_down_the_page(self):
        columns = [(300, 50, "春の海ひねもす"), (260, 50, "のたりのたり")]
        document = self.down(columns)
        self.assertEqual(self.told_text(document), "春の海ひねもす\nのたりのたり")
        texts = self.texts(document)
        self.assertEqual("".join(text for text, _, _ in texts), "春の海ひねもすのたりのたり")
        self.assertIn("written as single letters", self.told)
        for index, (_, (x, y), fonts) in enumerate(texts[:7]):
            self.assertAlmostEqual(x, 300 - SIZE / 2, 0)
            self.assertAlmostEqual(y, 50 + SIZE * (0.88 + index), 1)
            self.assertEqual(fonts["farEast"]["font"], fonts["latin"]["font"])
        groups = [node for node in self.package.root.walk() if node.name == "grp " and node.child("lgob")]
        self.assertEqual(sorted(len([child for child in group.children if child.name == "obj "]) for group in groups), [6, 7])

    def test_other_steps_and_signs_in_lines_that_run_down(self):
        texts = self.texts(self.down([(300, 50, "山、川ー海")], widths="[800 -1500]"))
        self.assertEqual("".join(text for text, _, _ in texts), "山川海")
        for index, (_, (_, y), _) in zip((0, 2, 4), texts):
            self.assertAlmostEqual(y, 50 + SIZE * (0.8 + 1.5 * index), 1)
        self.assertEqual(len([node for node, kind, _ in objects(self.package) if kind == CURVE]), 2)
        self.assertIn("signs in text that runs down the page written as curves", self.told)


if __name__ == "__main__":
    unittest.main()
