"""Tests text taken out of documents and read from pictures, against the words the samples were made of."""

import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np
import pymupdf
from PIL import Image, ImageDraw, ImageFilter, ImageFont

sys.path.insert(0, str(Path(__file__).parent))

from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402

FONTS = Path("C:/Windows/Fonts")
TURKISH = """Sayın yetkili, kiraladığım dairenin ısıtma sistemi geçen haftadan beri çalışmıyor. Görevliye iki kez haber verdim, ancak kimse gelmedi. Çocuklar üşüyor, küçük odanın duvarında küf oluştu. İlgili maddeye göre onarımın on beş gün içinde yapılması gerekiyor.
Öğleden sonra saat 14.30'da evde olacağım. Ustanın önce kazanın basıncını, sonra ışıklı düğmenin altındaki sigortayı ölçmesini rica ederim. Toplam tutar 1.284,50 lirayı geçmemeli; fişin aslını ve ödeme belgesini saklayın."""
ENGLISH = """Dear Sir or Madam, the heating in the flat I rent has not worked since last week. I told the caretaker twice, but nobody came. The children are cold, and mould has grown on the wall of the small room. Under clause 7 the repair is due within fifteen days.
I will be at home at 2:30 in the afternoon. Please have the plumber measure the pressure of the boiler first, then the fuse below the lit switch. The total must not exceed 1,284.50; keep the original receipt and the proof of payment."""
LEFT = ["The council met on Monday", "evening to discuss the new", "library. Most of the people", "who came were in favour of", "a longer opening time."]
RIGHT = ["A second group had written", "a letter about the bridge.", "It has been closed since the", "storm in March, and nobody", "knows when it will open."]
CELLS = [["Article", "Pieces", "Price"], ["Chair, oak", "12", "1,240.00"], ["Table lamp", "4", "96.50"], ["Shelf", "7", "310.75"]]


def printed(text: str, font: str = "times.ttf", dots: int = 200, size: float = 11) -> Image.Image:
    """A page 8.27 inches wide with this text, broken into lines."""
    face = ImageFont.truetype(str(FONTS / font), round(size * dots / 72))
    picture = Image.new("L", (round(8.27 * dots), round(6 * dots)), 255)
    pen, top = ImageDraw.Draw(picture), 0.8 * dots
    for paragraph in text.split("\n"):
        line = ""
        for word in [*paragraph.split(), None]:
            if word is None or pen.textlength(f"{line} {word}", font=face) > 6.67 * dots:
                pen.text((0.8 * dots, top), line, font=face, fill=20)
                top += round(size * 1.35 * dots / 72)
                line = word or ""
            else:
                line = f"{line} {word}".strip()
        top += round(size * 0.7 * dots / 72)
    return picture


def noisy(picture: Image.Image, scale: float, base: float, noise: float) -> Image.Image:
    dots = np.asarray(picture).astype(float)
    dots = base + (dots - 255) * scale + np.random.default_rng(1).normal(0, noise, dots.shape)
    return Image.fromarray(np.clip(dots, 0, 255).astype(np.uint8))


def in_shadow(picture: Image.Image) -> Image.Image:
    dots = np.asarray(picture).astype(float)
    down, across = np.mgrid[: dots.shape[0], : dots.shape[1]]
    light = 0.35 + 0.6 * across / dots.shape[1] * (0.5 + 0.5 * down / dots.shape[0])
    return Image.fromarray((dots * light).astype(np.uint8))


def plain(text: str) -> str:
    return re.sub(r"\s+", " ", text.replace("’", "'").replace("‘", "'")).strip()


def wrong(wanted: str, read: str) -> float:
    """The share of letters that must change to make one of the other."""
    wanted, read = plain(wanted), plain(read)
    last = list(range(len(read) + 1))
    for row, letter in enumerate(wanted, 1):
        this = [row]
        for column, other in enumerate(read, 1):
            this.append(min(last[column] + 1, this[-1] + 1, last[column - 1] + (letter != other)))
        last = this
    return last[-1] / len(wanted)


class TextTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()
        cls.folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.folder.cleanup)
        cls.work = Path(cls.folder.name)

    def run_for(self, source: Path, *wish: str):
        words = [self.program, source, self.work / "out", *wish, "--overwrite"]
        return subprocess.run(words, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

    def ask(self, source: Path):
        run = self.run_for(source, "--to", "txt")
        result = self.work / "out" / f"{source.stem}.txt"
        return run, result.read_bytes().decode("utf-8") if run.returncode == 0 else None

    def searchable(self, source: Path) -> Path:
        run = self.run_for(source, "--to", "pdf", "--searchable")
        self.assertEqual(run.returncode, 0, run.stderr)
        return self.work / "out" / f"{source.stem}.pdf"

    def text_of(self, source: Path) -> str:
        run, text = self.ask(source)
        self.assertEqual(run.returncode, 0, run.stderr)
        return text

    def read(self, picture: Image.Image, name: str, **words) -> str:
        path = self.work / name
        picture.save(path, **words)
        return self.text_of(path)

    def test_printed_pages_are_read(self):
        worn = {
            "clean": lambda page: page,
            "scanned": lambda page: noisy(page.filter(ImageFilter.GaussianBlur(0.8)), 0.92, 235, 8),
            "faded": lambda page: noisy(page, 0.25, 190, 5),
            "in shadow": in_shadow,
            "leaning": lambda page: page.rotate(3, expand=True, fillcolor=255, resample=Image.Resampling.BICUBIC),
        }
        for text, most in ((TURKISH, 0.02), (ENGLISH, 0.005)):
            for name, wear in worn.items():
                with self.subTest(name, text=text[:10]):
                    self.assertLess(wrong(text, self.read(wear(printed(text)), "page.png")), most)

    def test_small_pictures_are_read_too(self):
        for text in (TURKISH, ENGLISH):
            with self.subTest(text[:10]):
                self.assertLess(wrong(text, self.read(printed(text, "arial.ttf", 96), "small.png")), 0.02)

    def test_a_page_is_read_whichever_way_it_lies(self):
        for name, text in (("letter", TURKISH), ("table", "Kod 1204 Adet 12 Fiyat 1.240,00\nKod 1310 Adet 4 Fiyat 96,50")):
            for degrees in (90, 180, 270):
                with self.subTest(name, degrees=degrees):
                    self.assertLess(wrong(text, self.read(printed(text).rotate(degrees, expand=True), "turned.png")), 0.02)
        upright = Image.Exif()
        upright[0x0112] = 6
        photo = self.read(printed(ENGLISH).rotate(90, expand=True), "photo.jpg", exif=upright, quality=92)
        self.assertLess(wrong(ENGLISH, photo), 0.005)

    def test_columns_and_tables_keep_their_order(self):
        def page(lines):
            picture = Image.new("L", (1654, 1200), 255)
            pen, face = ImageDraw.Draw(picture), ImageFont.truetype(str(FONTS / "times.ttf"), 31)
            for left, top, text in lines:
                pen.text((left, top), text, font=face, fill=20)
            return picture

        def document(lines, name):
            with pymupdf.open() as made:
                sheet = made.new_page(width=1654 * 0.36, height=1200 * 0.36)
                for left, top, text in reversed(lines):
                    sheet.insert_text((left * 0.36, top * 0.36 + 10), text, fontsize=11, fontname="tiro")
                made.save(self.work / name)
            return self.text_of(self.work / name)

        columns = [(300, 160, "Two matters for the spring")]
        columns += [(160, 280 + row * 40, text) for row, text in enumerate(LEFT)] + [(880, 280 + row * 40, text) for row, text in enumerate(RIGHT)]
        wanted = "Two matters for the spring\n\n" + "\n".join(LEFT) + "\n\n" + "\n".join(RIGHT) + "\n"
        self.assertLess(wrong(wanted, self.read(page(columns), "columns.png")), 0.01)
        self.assertEqual(document(columns, "columns.pdf").replace("\r\n", "\n"), wanted)

        table = [(160 + column * 520, 160 + row * 50, cell) for row, cells in enumerate(CELLS) for column, cell in enumerate(cells)]
        rows = self.read(page(table), "table.png").replace("\r\n", "\n").splitlines()
        self.assertEqual([len(row.split("\t")) for row in rows], [3, 3, 3, 3])
        self.assertEqual(document(table, "table.pdf").replace("\r\n", "\n"), "".join("\t".join(cells) + "\n" for cells in CELLS))

    def test_a_document_gives_its_own_text_and_only_scans_are_read(self):
        path = self.work / "mixed.pdf"
        scan = self.work / "scan.png"
        printed(ENGLISH).save(scan, dpi=(200, 200))
        with pymupdf.open() as made:
            words = made.new_page()
            words.insert_textbox((60, 60, 540, 400), TURKISH, fontsize=11, fontname="F0", fontfile=str(FONTS / "arial.ttf"))
            scanned = made.new_page(width=595, height=432)
            scanned.insert_image(scanned.rect, filename=str(scan))
            scanned.insert_text((40, 420), "Page 2 of 3", fontsize=8)
            made.new_page()
            made.save(path)
        run, text = self.ask(path)
        self.assertIn("read from a picture, so letters may be wrong", run.stdout)
        self.assertIn("no text was found on 1 page", run.stdout)
        self.assertIn(plain(TURKISH), plain(text))
        self.assertLess(wrong(f"{TURKISH} {ENGLISH} Page 2 of 3", text), 0.005)
        with pymupdf.open(path) as made:
            made.delete_pages([1, 2])
            made.save(self.work / "words.pdf")
        run, text = self.ask(self.work / "words.pdf")
        self.assertIn("nothing lost", run.stdout)
        self.assertEqual(plain(text), plain(TURKISH))

    def test_text_that_nobody_sees_is_taken_and_hidden_layers_are_not(self):
        path = self.work / "layers.pdf"
        with pymupdf.open() as made:
            page = made.new_page()
            page.insert_text((60, 60), "Seen by all", fontsize=12)
            page.insert_text((60, 90), "Read by a scanner", fontsize=12, render_mode=3)
            page.insert_text((60, 120), "Switched off", fontsize=12, oc=made.add_ocg("Notes", on=False))
            page.insert_text((60, 700), "Runs up", fontsize=12, rotate=90)
            made.save(path)
        self.assertEqual(self.text_of(path).split("\r\n"), ["Seen by all", "", "Read by a scanner", "", "Runs up", ""])

    def test_a_picture_without_text_leaves_no_file(self):
        path = self.work / "lake.png"
        Image.effect_noise((900, 600), 20).filter(ImageFilter.GaussianBlur(6)).save(path)
        run, _ = self.ask(path)
        self.assertEqual(run.returncode, 1)
        self.assertIn("there is no text in this file", run.stderr)
        self.assertFalse((self.work / "out" / "lake.txt").exists())

    def test_a_picture_of_few_dots_is_read_too(self):
        path = self.work / "few.png"
        for name, words in (("English", ENGLISH), ("Turkish", TURKISH)):
            with self.subTest(name):
                printed(words, dots=72).save(path)
                _, text = self.ask(path)
                self.assertLess(wrong(words, text), 0.05)

    def scans(self, name: str) -> Path:
        """A page for each way a page can be turned, cut out of a larger sheet, and one of text."""
        scan = self.work / "scan.png"
        with pymupdf.open() as made:
            for turn in (0, 90, 180, 270):
                printed(ENGLISH).rotate(turn, expand=True).save(scan, dpi=(200, 200))
                width, height = (595, 432) if turn % 180 == 0 else (432, 595)
                page = made.new_page(width=width + 100, height=height + 60)
                page.insert_image((30, 20, 30 + width, 20 + height), filename=str(scan))
                page.set_cropbox((30, 20, 30 + width, 20 + height))
                page.set_rotation(turn)
            words = made.new_page()
            words.insert_text((60, 60), "This page is text", fontsize=12)
            words.insert_link({"kind": pymupdf.LINK_GOTO, "from": pymupdf.Rect(50, 40, 200, 70), "page": 0, "to": pymupdf.Point(0, 0)})
            made.save(self.work / name)
        return self.work / name

    def test_the_text_of_scans_can_be_found_where_it_stands(self):
        source = self.scans("scans.pdf")
        with pymupdf.open(self.searchable(source)) as made, pymupdf.open(source) as before:
            self.assertFalse(made.is_repaired)
            self.assertEqual(len(made), 5)
            for number in range(5):
                with self.subTest(number):
                    pictures = [document[number].get_pixmap(dpi=100) for document in (before, made)]
                    self.assertEqual(*[picture.samples for picture in pictures])
            for number in range(4):
                with self.subTest(number):
                    page = made[number]
                    self.assertLess(wrong(ENGLISH, page.get_text()), 0.01)
                    ((left, top, right, bottom),) = [tuple(box * page.rotation_matrix) for box in page.search_for("caretaker")]
                    # Where the word stands in the picture, in points.
                    for found, wanted in zip((left, right, (top + bottom) / 2), (469, 511, 65)):
                        self.assertAlmostEqual(found, wanted, delta=2)
            self.assertEqual(made[4].get_text().strip(), "This page is text")
            self.assertEqual([link["page"] for link in made[4].get_links()], [0])

    def test_other_readers_take_the_searchable_file(self):
        made = self.searchable(self.scans("others.pdf"))
        run = self.run_for(made, "--to", "png")
        self.assertEqual(run.returncode, 0, run.stderr)
        with pymupdf.open(made) as document:
            (reference,) = {font[0] for font in document[0].get_fonts()}
            _, kind, _, program = document.extract_font(reference)
            self.assertEqual(kind, "ttf")
            self.assertEqual(pymupdf.Font(fontbuffer=program).glyph_count, 1)
        run, text = self.ask(made)
        self.assertIn("nothing lost", run.stdout)
        self.assertEqual(plain(text).count("caretaker"), 4)

    def test_a_photo_becomes_a_searchable_page(self):
        path = self.work / "letter.jpg"
        printed(TURKISH).save(path, quality=92, dpi=(200, 200))
        with pymupdf.open(self.searchable(path)) as made:
            self.assertLess(wrong(TURKISH, made[0].get_text()), 0.02)
            self.assertEqual(len(made[0].search_for("ısıtma")), 1)
            self.assertEqual(len(made[0].get_images()), 1)

    def test_what_has_its_text_or_is_signed_stays_as_it_is(self):
        with pymupdf.open() as made:
            made.new_page().insert_text((60, 60), "Text", fontsize=12)
            made.save(self.work / "text.pdf")
            made.new_page()
            made.xref_set_key(made[0].xref, "Signed", "<</ByteRange[0 1 2 3]>>")
            made.save(self.work / "signed.pdf")
        for name, words in (("text.pdf", "can be found and copied already"), ("signed.pdf", "the PDF is signed")):
            with self.subTest(name):
                run = self.run_for(self.work / name, "--searchable")
                self.assertEqual(run.returncode, 1)
                self.assertIn(words, run.stderr)
                self.assertFalse((self.work / "out" / name).exists())


if __name__ == "__main__":
    unittest.main()
