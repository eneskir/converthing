"""Comics become PDF and pictures, and a PDF becomes a comic whose photos are the very same photos."""

from __future__ import annotations

import io
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

import pymupdf
from PIL import Image, ImageDraw

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402
from test_packed import rared, tarred, zipped  # noqa: E402

WIDTH, HEIGHT = 320, 480


def page(number: int, kind: str = "JPEG", turned: int = 0) -> bytes:
    """A page whose colour tells its number."""
    picture = Image.new("RGB", (WIDTH, HEIGHT), (number * 20 % 256, 90, 200 - number * 15))
    ImageDraw.Draw(picture).rectangle((20, 20, 120, 60), fill="white")
    out = io.BytesIO()
    about = Image.Exif()
    if turned:
        about[0x0112] = turned
    picture.save(out, kind, **({"quality": 90, "exif": about} if kind == "JPEG" else {}))
    return out.getvalue()


# As people name them: neither letters nor the order in the archive tell which one comes first.
COMIC = {f"Book/page {number}.{'png' if number == 3 else 'jpg'}": page(number, "PNG" if number == 3 else "JPEG") for number in (10, 1, 2, 3, 9)}
REST = {"__MACOSX/Book/._page 1.jpg": b"\0\5\x16\7", "Thumbs.db": b"x", "ComicInfo.xml": b"<ComicInfo/>"}


class Comics(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()

    def setUp(self) -> None:
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        self.room = Path(room.name)

    def run_program(self, *said: object) -> subprocess.CompletedProcess[str]:
        run = subprocess.run([self.program, *map(str, said)], capture_output=True, encoding="utf-8", errors="replace", timeout=HANGS_AFTER)
        self.assertNotEqual(run.returncode, PANIC, run.stderr)
        return run

    def convert(self, source: Path, *said: str) -> Path:
        out = self.room / f"out{len(list(self.room.iterdir()))}"
        run = self.run_program(source, out, *said)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.told = run.stdout + run.stderr
        (made,) = out.iterdir()
        return made

    def test_a_comic_becomes_a_book_in_the_order_people_count(self) -> None:
        sources = [
            zipped(self.room / "a.cbz", {**REST, **COMIC}),
            tarred(self.room / "a.cbt", COMIC),
            rared(self.room / "a.cbr", COMIC)[0],
            zipped(self.room / "b.cbr", COMIC),
            zipped(self.room / "c.zip", COMIC),
        ]
        for source in sources:
            with self.subTest(source.name):
                made = self.convert(source, "--to", "pdf")
                book = pymupdf.open(made)
                self.assertEqual(len(book), len(COMIC))
                for sheet, number in zip(book, (1, 2, 3, 9, 10)):
                    drawn = sheet.get_pixmap(matrix=pymupdf.Matrix(WIDTH / sheet.rect.width, HEIGHT / sheet.rect.height))
                    wanted = Image.open(io.BytesIO(COMIC[f"Book/page {number}.{'png' if number == 3 else 'jpg'}"])).convert("RGB").getpixel((200, 300))
                    for one, other in zip(drawn.pixel(200, 300), wanted):
                        self.assertLessEqual(abs(one - other), 4, number)
                    self.assertAlmostEqual(sheet.rect.width / sheet.rect.height, WIDTH / HEIGHT, places=2)
                book.close()
                self.assertNotIn("not a picture", self.told)

    def test_there_and_back_gives_the_same_photos(self) -> None:
        photos = {f"{number}.jpg": page(number) for number in range(1, 13)}
        book = self.convert(zipped(self.room / "a.cbz", photos), "--to", "pdf")
        made = self.convert(book, "--to", "cbz")
        with zipfile.ZipFile(made) as archive:
            self.assertIsNone(archive.testzip())
            self.assertEqual(archive.namelist(), [f"{number:03}.jpg" for number in range(1, 13)])
            for number, name in enumerate(archive.namelist(), 1):
                shown = Image.open(io.BytesIO(archive.read(name)))
                self.assertEqual(shown.tobytes(), Image.open(io.BytesIO(photos[f"{number}.jpg"])).tobytes(), name)

    def test_what_a_comic_tells_of_itself_goes_there_and_back(self) -> None:
        about = (
            '<?xml version="1.0"?><ComicInfo><Title>Fırtına</Title><Series>Deniz &amp; Ay</Series><Number>3</Number><Writer>Biri</Writer>'
            '<Manga>YesAndRightToLeft</Manga><Pages><Page Image="0" Type="FrontCover"/><Page Image="2" Bookmark="İkinci bölüm"/></Pages></ComicInfo>'
        )
        source = zipped(self.room / "a.cbz", {**COMIC, "ComicInfo.xml": about.encode()})
        book = self.convert(source, "--to", "pdf")
        with pymupdf.open(book) as pages:
            self.assertEqual(len(pages), len(COMIC))
            self.assertIn("Fırtına", pages.metadata["title"])
            self.assertIn("Deniz & Ay", pages.metadata["title"])
            self.assertEqual(pages.metadata["author"], "Biri")
            self.assertIn("R2L", pages.xref_get_key(pages.pdf_catalog(), "ViewerPreferences")[1])
            self.assertEqual([(name, at) for _, name, at in pages.get_toc()], [("İkinci bölüm", 3)])
        back = self.convert(book, "--to", "cbz")
        with zipfile.ZipFile(back) as comic:
            told = comic.read("ComicInfo.xml").decode("utf-8")
        for words in ("YesAndRightToLeft", "Biri", "İkinci bölüm", "Fırtına"):
            self.assertIn(words, told)

    def test_pictures_and_pages_become_one_comic(self) -> None:
        still = {"1.jpg": page(1), "2.png": page(2, "PNG"), "3.webp": page(3, "WEBP"), "turned.jpg": page(4, turned=6)}
        for name, data in still.items():
            (self.room / name).write_bytes(data)
        book = pymupdf.open()
        for number in range(5, 7):
            book.new_page(width=WIDTH, height=HEIGHT).insert_text((40, 300), f"Page {number}", fontsize=40)
        book.save(self.room / "book.pdf")
        book.close()
        made = self.room / "all.cbz"
        run = self.run_program("bind", made, *(self.room / name for name in still), f"{self.room / 'book.pdf'}:2", f"{self.room / '1.jpg'}@90")
        self.assertEqual(run.returncode, 0, run.stderr)
        with zipfile.ZipFile(made) as archive:
            self.assertIsNone(archive.testzip())
            self.assertEqual(archive.namelist(), ["001.jpg", "002.png", "003.webp", "004.jpg", "005.jpg", "006.jpg"])
            pages = [archive.read(name) for name in archive.namelist()]
        self.assertEqual(pages[1:3], [still["2.png"], still["3.webp"]])
        shown = [Image.open(io.BytesIO(data)).convert("RGB") for data in pages]
        self.assertEqual(shown[0].tobytes(), Image.open(io.BytesIO(still["1.jpg"])).tobytes())
        self.assertEqual([one.size for one in (shown[3], shown[5])], [(HEIGHT, WIDTH)] * 2)
        self.assertGreater(shown[4].size[0], WIDTH * 2)
        # The white corner of the page went from the upper left to the upper right.
        self.assertTrue(min(shown[5].getpixel((HEIGHT - 40, 70))) > 240 > max(shown[5].getpixel((40, 70))[1:]))
        again = self.run_program("bind", made, self.room / "1.jpg")
        self.assertIn("exists", again.stderr)
        self.assertNotEqual(self.run_program("bind", self.room / "b.cbz", self.room / "1.jpg", "--searchable").returncode, 0)
        self.assertEqual([path.name for path in self.room.glob("*.pages*")], [])

    def test_pages_that_are_more_than_a_photo_are_drawn(self) -> None:
        book = pymupdf.open()
        for number in range(3):
            sheet = book.new_page(width=WIDTH, height=HEIGHT)
            sheet.insert_image(sheet.rect, stream=page(number, turned=6 if number == 2 else 0))
            if number == 1:
                sheet.insert_text((40, 300), "Bang!", fontsize=40)
        book.save(self.room / "a.pdf")
        book.close()
        made = self.convert(self.room / "a.pdf", "--to", "cbz")
        with zipfile.ZipFile(made) as archive:
            pages = [Image.open(io.BytesIO(archive.read(name))).convert("RGB") for name in archive.namelist()]
        self.assertEqual(pages[0].size, (WIDTH, HEIGHT))
        self.assertGreater(pages[1].size[0], WIDTH * 2)
        dark = pages[1].resize((WIDTH, HEIGHT)).convert("L").crop((40, 260, 200, 305)).getextrema()[0]
        self.assertLess(dark, 40)
        # The notes of the photo say that it lies on its side, but the PDF shows it upright.
        self.assertGreater(pages[2].size[1], pages[2].size[0])
        self.assertNotIn(0x0112, pages[2].getexif())

    def test_what_a_comic_is_and_what_is_offered(self) -> None:
        def offers(source: Path) -> str:
            return self.run_program(source, self.room / "none", "--to", "exe").stderr

        comic = zipped(self.room / "a.cbr", COMIC)
        self.assertIn("comic", offers(comic))
        self.assertIn("cbz", offers(zipped(self.room / "a.zip", COMIC)))
        letters = zipped(self.room / "b.zip", {"a.txt": b"hello", "b.csv": b"1;2"})
        told = offers(letters).split("become")[-1]
        self.assertNotIn("cbz", told)
        self.assertNotIn("pdf", told)
        run = self.run_program(letters, self.room / "none", "--to", "pdf")
        self.assertNotEqual(run.returncode, 0)
        self.assertIn("picture", run.stderr)
        self.assertFalse((self.room / "none").exists() and any((self.room / "none").iterdir()))

    def test_packed_anew_and_unpacked(self) -> None:
        made = self.convert(rared(self.room / "a.cbr", COMIC)[0], "--to", "cbz")
        with zipfile.ZipFile(made) as archive:
            self.assertEqual({name: archive.read(name) for name in archive.namelist()}, COMIC)
        folder = self.convert(made, "--unpack")
        self.assertEqual((folder / "Book" / "page 10.jpg").read_bytes(), COMIC["Book/page 10.jpg"])

    def test_files_that_are_no_pages_are_told(self) -> None:
        self.convert(zipped(self.room / "a.cbz", {**COMIC, "read me.txt": b"scanned by"}), "--to", "pdf")
        self.assertIn("what is not a picture is not in it", self.told)


if __name__ == "__main__":
    unittest.main()
