"""Makes PDF files fit a number of bytes, and compares every page with MuPDF.

Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
import io
import re
import subprocess
import sys
import tempfile
import unittest
import zlib
from pathlib import Path

import numpy as np
import pymupdf
from PIL import Image

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402
from test_fit import grainy  # noqa: E402

MB = 1_000_000
A4 = (595, 842)
WORDS = "Every line of this page stays a line of text that can be searched and copied. "


def packed(picture, **how):
    out = io.BytesIO()
    Image.fromarray(picture).save(out, **how)
    return out.getvalue()


def scan(path, pages=6):
    """Sheets as a scanner gives them: one large picture each, with the words it read lying unseen on top."""
    with pymupdf.open() as file:
        for number in range(pages):
            with pymupdf.open() as drawn:
                sheet = drawn.new_page(width=A4[0], height=A4[1])
                sheet.insert_textbox((60, 60, 540, 780), WORDS * 25, fontsize=14)
                dots = sheet.get_pixmap(dpi=250)
            paper = np.frombuffer(dots.samples, np.uint8).reshape(dots.height, dots.width, 3)
            grain = np.random.default_rng(number).normal(0, 5, (*paper.shape[:2], 1))
            picture = np.clip(paper * 0.94 + grain, 0, 255).astype(np.uint8)
            page = file.new_page(width=A4[0], height=A4[1])
            page.insert_image(page.rect, stream=packed(picture, format="JPEG", quality=94))
            page.insert_text((60, 80), f"sheet {number + 1}", fontsize=14, render_mode=3)
        file.save(path)


def mixed(path):
    """Text and lines beside pictures of every kind a program may put into a PDF."""
    photo = grainy(1600, 1000, 2)
    soft = np.dstack([photo, np.tile(np.linspace(0, 255, 1600).astype(np.uint8), (1000, 1))])
    logo = np.full((300, 900, 3), 255, np.uint8)
    logo[50:250, 100:800] = (200, 30, 40)
    few = io.BytesIO()
    Image.fromarray(photo).convert("P", palette=Image.Palette.ADAPTIVE, colors=200).save(few, "PNG")
    inks = io.BytesIO()
    Image.fromarray(photo).convert("CMYK").save(inks, "JPEG", quality=95)
    streams = [
        packed(photo, format="JPEG", quality=95), packed(photo, format="PNG"), packed(soft, format="PNG"), packed(logo, format="PNG"),
        few.getvalue(), inks.getvalue(), packed(photo[..., 0], format="JPEG", quality=95), packed(photo[..., 0], format="PNG"),
        packed(photo, format="JPEG2000", quality_mode="rates", quality_layers=[6]),
    ]
    with pymupdf.open() as file:
        for number, stream in enumerate(streams, 1):
            page = file.new_page(width=A4[0], height=A4[1])
            page.insert_text((60, 60), f"Picture {number}", fontsize=24)
            page.insert_textbox((60, 80, 540, 300), WORDS * 5, fontsize=11)
            page.draw_line((60, 320), (540, 320), color=(1, 0, 0), width=2)
            page.insert_image((60, 340, 540, 640), stream=stream)
        file.set_toc([[1, f"Picture {number}", number] for number in range(1, len(streams) + 1)])
        file.save(path)


RGB = "/ColorSpace/DeviceRGB/BitsPerComponent 8"
GREY = "/ColorSpace/DeviceGray/BitsPerComponent 8"
JPEG, FLATE = "/Filter/DCTDecode", "/Filter/FlateDecode"


def by_hand(path, pictures, content, size=A4, note=""):
    """A page that draws pictures given as entries, data, width and height. The first is `/P0`, and `{0}` in entries its number."""
    with pymupdf.open() as file:
        page = file.new_page(width=size[0], height=size[1])
        numbers = []
        for entries, data, width, high in pictures:
            number = file.get_new_xref()
            numbers.append(number)
            file.update_object(number, f"<</Type/XObject/Subtype/Image/Width {width}/Height {high}{entries.format(*numbers)}>>")
            file.update_stream(number, data, new=True, compress=False)
            # MuPDF takes what it is given for unpacked.
            file.xref_set_key(number, "Filter", re.search("/Filter(/[A-Za-z]+)", entries)[1])
        named = "".join(f"/P{index} {number} 0 R" for index, number in enumerate(numbers))
        body = file.get_new_xref()
        file.update_object(body, "<<>>")
        file.update_stream(body, content.encode(), new=True)
        file.xref_set_key(page.xref, "Contents", f"{body} 0 R")
        file.xref_set_key(page.xref, "Resources", f"<</XObject<<{named}>>>>")
        if note:
            look = file.get_new_xref()
            file.update_object(look, f"<</Type/XObject/Subtype/Form/BBox[0 0 1 1]/Resources<</XObject<<{named}>>>>>>")
            file.update_stream(look, b"/P0 Do", new=True)
            file.xref_set_key(page.xref, "Annots", f"[<</Type/Annot/Subtype/Highlight/F 4/Rect[{note}]/AP<</N {look} 0 R>>>>]")
        file.save(path)


def plain(file, number):
    """The dots of a picture, however it is packed."""
    dots = pymupdf.Pixmap(file, number)
    return (dots if dots.n == 3 else pymupdf.Pixmap(pymupdf.csRGB, dots)).samples


def seen(page):
    """The page as an eye sees it from some way off. A reader that draws it small leaves dots out instead of mixing them."""
    dots = page.get_pixmap(dpi=250)
    high, wide = dots.height // 5, dots.width // 5
    return np.frombuffer(dots.samples, np.uint8).reshape(dots.height, dots.width, 3)[:high * 5, :wide * 5].reshape(high, 5, wide, 5, 3).mean((1, 3))


class ThinTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.samples = Path(folder.name)
        scan(cls.samples / "scan.pdf")
        mixed(cls.samples / "mixed.pdf")

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.output = Path(folder.name) / "out"

    def run_on(self, path, limit, *more):
        words = [self.program, path, self.output, "--under", f"{-(-limit // 1000)}KB", *more]
        return subprocess.run(words, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

    def fit(self, name, limit):
        path = self.samples / name
        before = path.read_bytes()
        run = self.run_on(path, limit, "--overwrite")
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(path.read_bytes(), before)
        made = self.output / name
        self.assertLessEqual(made.stat().st_size, limit + 999)
        return made, run.stdout

    def compare(self, one, other, most):
        """How much the pages differ in the mean."""
        with pymupdf.open(one) as a, pymupdf.open(other) as b:
            self.assertFalse(b.is_repaired)
            self.assertEqual((len(a), a.get_toc()), (len(b), b.get_toc()))
            for number, (first, second) in enumerate(zip(a, b), 1):
                self.assertEqual(first.get_text(), second.get_text())
                self.assertEqual(first.rect, second.rect)
                self.assertLess(np.abs(seen(first) - seen(second)).mean(), most, f"page {number}")

    def test_a_scan_fits_and_keeps_its_words(self):
        whole = (self.samples / "scan.pdf").stat().st_size
        for part in (2, 5, 12):
            limit = whole // part
            made, told = self.fit("scan.pdf", limit)
            self.assertGreater(made.stat().st_size, limit * 0.85, told)
            self.assertIn("its pictures are packed tighter", told)
            self.compare(self.samples / "scan.pdf", made, 4)

    def test_text_and_lines_stay_and_every_kind_of_picture_gets_lighter(self):
        whole = (self.samples / "mixed.pdf").stat().st_size
        made, told = self.fit("mixed.pdf", whole // 8)
        self.compare(self.samples / "mixed.pdf", made, 3)
        with pymupdf.open(self.samples / "mixed.pdf") as before, pymupdf.open(made) as after:
            for one, other in zip(before, after):
                self.assertEqual(len(one.get_drawings()), len(other.get_drawings()))
                self.assertEqual([font[3] for font in one.get_fonts()], [font[3] for font in other.get_fonts()])
                (first,), (second,) = one.get_images(), other.get_images()
                dots = [plain(file, picture[0]) for file, picture in ((before, first), (after, second))]
                # The logo is light without losing a dot; a picture of few colours can be.
                if one.number != 4:
                    self.assertEqual(dots[0] == dots[1], one.number == 3, (one.number, told))
                self.assertEqual(bool(first[1]), bool(second[1]))

    def test_a_file_a_little_too_large_loses_next_to_nothing(self):
        limit = (self.samples / "scan.pdf").stat().st_size * 95 // 100
        made, told = self.fit("scan.pdf", limit)
        self.assertGreater(made.stat().st_size, limit * 0.75, told)
        self.compare(self.samples / "scan.pdf", made, 0.8)

    def test_what_can_be_packed_better_loses_nothing(self):
        with pymupdf.open() as drawn:
            sheet = drawn.new_page(width=A4[0], height=A4[1])
            rng = np.random.default_rng(4)
            sheet.insert_textbox((60, 60, 540, 780), " ".join(f"{number:x}" for number in rng.integers(1 << 28, size=300)), fontsize=14)
            dots = sheet.get_pixmap(dpi=250)
        paper = np.frombuffer(dots.samples, np.uint8).reshape(dots.height, dots.width, 3)
        high, wide = paper.shape[:2]
        screen = paper.copy()
        screen[300:900, 200:1500] = np.repeat(np.linspace((20, 90, 200), (90, 200, 250), 600)[:, None], 1300, 1).astype(np.uint8)
        dark = paper[..., 0] < 128
        fax, turned = np.packbits(~dark, axis=1).tobytes(), np.packbits(dark, axis=1).tobytes()
        two = "/ColorSpace/DeviceGray/BitsPerComponent 1" + FLATE
        ink = np.full((high, wide, 3), (28, 63, 148), np.uint8)
        page, over = "q 595 0 0 842 0 0 cm /P0 Do Q", "q 595 0 0 842 0 0 cm /P1 Do Q"
        kinds = {
            "a screen": ([(RGB + FLATE, zlib.compress(screen.tobytes()), wide, high)], page, "FlateDecode", 0.95),
            "a fax": ([(two, zlib.compress(fax), wide, high)], page, "JBIG2Decode", 0.6),
            "a turned fax": ([(two + "/Decode[1 0]", zlib.compress(turned), wide, high)], page, "JBIG2Decode", 0.6),
            "grey for black and white": ([(GREY + FLATE, zlib.compress((~dark * 255).astype(np.uint8).tobytes()), wide, high)], page, "JBIG2Decode", 0.4),
            "a sharp mask": ([(GREY + FLATE, zlib.compress((dark * 255).astype(np.uint8).tobytes()), wide, high),
                              (RGB + FLATE + "/SMask {0} 0 R", zlib.compress(ink.tobytes()), wide, high)], over, "JBIG2Decode", 0.5),
        }
        for name, (pictures, content, way, part) in kinds.items():
            with self.subTest(name):
                path = self.samples / f"{name}.pdf"
                by_hand(path, pictures, content)
                made, told = self.fit(path.name, int(path.stat().st_size * part))
                self.assertIn("nothing lost", told)
                self.compare(path, made, 1e-9)
                with pymupdf.open(path) as before, pymupdf.open(made) as after:
                    (*_, first), (*_, second) = before[0].get_images(), after[0].get_images()
                    self.assertEqual(plain(before, first[0]), plain(after, second[0]))
                    packed_as = after.xref_get_key(second[1] or second[0], "Filter")[1]
                    self.assertEqual(packed_as, f"/{way}")
                for file, folder in ((path, "before"), (made, "after")):
                    words = [self.program, file, self.output / folder / name, "--to", "png"]
                    run = subprocess.run(words, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
                    self.assertEqual(run.returncode, 0, run.stderr)
                one, other = (np.asarray(Image.open(next((self.output / folder / name).rglob("*.png"))).convert("RGB")).astype(int)
                              for folder in ("before", "after"))
                self.assertLess(np.abs(one - other).mean(), 0.5)

    def test_a_mask_stays_as_fine_as_the_largest_picture_with_it_needs(self):
        path, side = self.samples / "shared.pdf", 1000
        stripes = np.tile(np.where(np.arange(side) // 7 % 2, 255, 0), (side, 1)) - np.random.default_rng(1).integers(0, 30, (side, side))
        photo = zlib.compress(grainy(side, side, 2).tobytes())
        mask = (GREY + FLATE, zlib.compress(np.clip(stripes, 0, 255).astype(np.uint8).tobytes()), side, side)
        own = (RGB + FLATE + "/SMask {0} 0 R", photo, side, side)
        by_hand(path, [mask, own, own], "q 24 0 0 24 20 800 cm /P1 Do Q q 500 0 0 500 40 150 cm /P2 Do Q")
        made, _ = self.fit("shared.pdf", path.stat().st_size // 5)
        self.compare(path, made, 3)

    def test_pictures_of_rare_kinds_and_in_pieces_get_lighter(self):
        photo = grainy(1500, 1000, 2)
        fine = packed(photo, format="JPEG2000", quality_mode="rates", quality_layers=[4])
        dots = np.random.default_rng(2).random((3000, 2100)) * 255 < np.linspace(0, 255, 2100)
        whole = "q 500 0 0 333 40 300 cm /P0 Do Q"
        table = "".join(f"{255 - shade * 2:02x}" * 3 for shade in range(128))
        strips = [(RGB + JPEG, packed(photo[top:top + 4, side:side + 500], format="JPEG", quality=88), 500, 4)
                  for top in range(0, 1000, 4) for side in (0, 500, 1000)]
        self.assertLess(max(len(data) for _, data, _, _ in strips), 4096)
        laid = "".join(
            f"q 167 0 0 1.4 {40 + 167 * (index % 3)} {640 - 1.332 * (index // 3):.3f} cm /P{index} Do Q " for index in range(len(strips))
        )
        two = "/ColorSpace/DeviceGray/BitsPerComponent 1" + FLATE
        turned = f"/ColorSpace[/Indexed/DeviceRGB 127<{table}>]/BitsPerComponent 8/Decode[127 -128]" + FLATE
        kinds = {
            "jpx": ([("/Filter/JPXDecode", fine, 1500, 1000)], whole, 4),
            "two colours": ([(two, zlib.compress(np.packbits(dots, axis=1).tobytes()), 2100, 3000)], whole, 4),
            "table": ([(turned, zlib.compress((photo[..., 0] // 2).tobytes()), 1500, 1000)], whole, 4),
            "strips": (strips, laid, 3),
        }
        for name, (pictures, content, part) in kinds.items():
            with self.subTest(name):
                path = self.samples / f"{name}.pdf"
                by_hand(path, pictures, content)
                made, _ = self.fit(path.name, path.stat().st_size // part)
                self.compare(path, made, 6)

    def test_an_entry_that_never_counted_does_not_begin_to(self):
        path = self.samples / "range.pdf"
        fine = packed(grainy(1500, 1000, 2), format="JPEG2000", quality_mode="rates", quality_layers=[4])
        by_hand(path, [(RGB + "/Filter/JPXDecode/Decode[1 0 1 0 1 0]", fine, 1500, 1000)], "q 500 0 0 333 40 300 cm /P0 Do Q")
        made, _ = self.fit("range.pdf", path.stat().st_size // 4)
        with pymupdf.open(made) as file:
            number = file[0].get_images()[0][0]
            self.assertEqual(file.xref_get_key(number, "Filter")[1], "/DCTDecode")
            self.assertEqual(file.xref_get_key(number, "Decode")[0], "null")

    def test_a_page_of_a_point_for_each_dot_gets_as_light_as_a_sheet(self):
        photo = packed(grainy(3000, 2120, 2), format="JPEG", quality=92)
        for name, size in (("sheet", (842, 595)), ("huge", (3000, 2120))):
            path = self.samples / f"{name}.pdf"
            by_hand(path, [(RGB + JPEG, photo, 3000, 2120)], f"q {size[0]} 0 0 {size[1]} 0 0 cm /P0 Do Q", size)
            self.fit(path.name, len(photo) // 60)

    def test_a_picture_that_a_note_shows_large_stays_fine(self):
        path = self.samples / "note.pdf"
        photo = packed(grainy(1500, 1000, 2), format="JPEG", quality=95)
        by_hand(path, [(RGB + JPEG, photo, 1500, 1000)], "q 30 0 0 20 20 800 cm /P0 Do Q", note="40 300 540 633")
        made, _ = self.fit("note.pdf", len(photo) // 2)
        with pymupdf.open(made) as file:
            self.assertGreater(file[0].get_images()[0][2], 900)

    def test_what_a_mask_hides_does_not_darken_the_edge(self):
        path = self.samples / "cut out.pdf"
        y, x = np.mgrid[:1200, :1600]
        shape = (x // 100 + y // 100) % 2 == 0
        shades = np.array([250, 210, 40]) - np.random.default_rng(1).integers(0, 40, (1200, 1600, 1))
        colours = np.where(shape[..., None], shades, 0).astype(np.uint8)
        mask = (GREY + FLATE, zlib.compress((shape * 255).astype(np.uint8).tobytes()), 1600, 1200)
        picture = (RGB + FLATE + "/SMask {0} 0 R", zlib.compress(colours.tobytes()), 1600, 1200)
        by_hand(path, [mask, picture], "q 500 0 0 375 40 300 cm /P1 Do Q")
        made, _ = self.fit("cut out.pdf", 40_000)
        with pymupdf.open(path) as before, pymupdf.open(made) as after:
            one, other = (np.frombuffer(file[0].get_pixmap(dpi=200).samples, np.uint8).astype(int) for file in (before, after))
        self.assertLess(((one - other).reshape(-1, 3).mean(1) > 40).mean(), 0.0005)

    def test_pictures_that_say_themselves_where_they_are_clear_get_lighter(self):
        y, x = np.mgrid[:1000, :1500]
        shows = ((x - 750) ** 2 / 2 + (y - 500) ** 2) < 400**2
        photo = np.clip(grainy(1500, 1000, 2), 8, 255)
        keyed = np.where(shows[..., None], photo, 0).astype(np.uint8)
        solid = np.clip(255 - np.hypot((x - 750) / 1.4, y - 500) / 2, 0, 255)
        matte = np.array([40, 120, 200])
        mixed = np.round(matte + (photo - matte) * solid[..., None] / 255).astype(np.uint8)
        soft = np.dstack([photo, solid.astype(np.uint8)]).astype(np.uint8)
        own = packed(soft, format="JPEG2000", quality_mode="rates", quality_layers=[4])
        told = "/Matte[" + " ".join(f"{part / 255:.6f}" for part in matte) + "]"
        kinds = {
            "a key": ([(RGB + FLATE + "/Mask[0 3 0 3 0 3]", zlib.compress(keyed.tobytes()), 1500, 1000)], 0),
            "own": ([("/SMaskInData 1/Filter/JPXDecode", own, 1500, 1000)], 0),
            "matte": ([(GREY + FLATE + told, zlib.compress(solid.astype(np.uint8).tobytes()), 1500, 1000),
                       (RGB + FLATE + "/SMask {0} 0 R", zlib.compress(mixed.tobytes()), 1500, 1000)], 1),
        }
        for name, (pictures, shown) in kinds.items():
            with self.subTest(name):
                path = self.samples / f"{name}.pdf"
                content = "0.9 0.8 0.2 rg 0 0 595 842 re f q 500 0 0 333 40 300 cm "
                by_hand(path, pictures, f"{content}/P{shown} Do Q")
                made, _ = self.fit(path.name, path.stat().st_size // 6)
                # MuPDF leaves the matte in the colours and PDFium knows no opacity in JPEG 2000, so the same is said plainly.
                clear = (shows * 255 if name == "a key" else solid).astype(np.uint8)
                plainly = self.samples / f"{name} plainly.pdf"
                mask = (GREY + FLATE, zlib.compress(clear.tobytes()), 1500, 1000)
                colors = (RGB + FLATE + "/SMask {0} 0 R", zlib.compress(photo.astype(np.uint8).tobytes()), 1500, 1000)
                by_hand(plainly, [mask, colors], content + "/P1 Do Q")
                self.compare(plainly, made, 3)
                with pymupdf.open(made) as file:
                    [picture] = [each for each in file[0].get_images(full=True) if each[8] == "DCTDecode"]
                    self.assertTrue(picture[1])
                    self.assertEqual(file.xref_get_key(picture[0], "Mask")[0], "null")
                    self.assertEqual(file.xref_get_key(picture[1], "Matte")[0], "null")

    def test_a_lighter_file_stays_locked_against_changes(self):
        photo = packed(grainy(1500, 1000, 4), format="JPEG", quality=95)
        by_hand(self.samples / "free.pdf", [(RGB + JPEG, photo, 1500, 1000)], "q 500 0 0 333 40 300 cm /P0 Do Q")
        rights = pymupdf.PDF_PERM_PRINT | pymupdf.PDF_PERM_ACCESSIBILITY
        path = self.samples / "kept.pdf"
        with pymupdf.open(self.samples / "free.pdf") as file:
            file.save(path, encryption=pymupdf.PDF_ENCRYPT_AES_128, owner_pw="owner", permissions=rights)
        made, _ = self.fit("kept.pdf", path.stat().st_size // 4)
        self.compare(path, made, 3)
        with pymupdf.open(path) as before, pymupdf.open(made) as file:
            self.assertFalse(file.needs_pass)
            self.assertEqual((file.permissions, file.metadata["encryption"]), (before.permissions, before.metadata["encryption"]))

    def test_pictures_that_no_page_shows_go_first(self):
        shown, other = (packed(grainy(900, 600, seed), format="JPEG", quality=92) for seed in (2, 3))
        path = self.samples / "listed.pdf"
        pictures = [(RGB + JPEG, shown, 900, 600), (RGB + JPEG, other, 900, 600), (RGB + JPEG, other[:-9] + bytes(9), 900, 600)]
        by_hand(path, pictures, "q 300 0 0 200 40 300 cm /P0 Do Q")
        with pymupdf.open(path) as file:
            # A button that shows the last one while it is pressed.
            down = file.get_new_xref()
            last = int(re.search(r"/P2 (\d+) 0 R", file.xref_object(file[0].xref, compressed=True))[1])
            file.update_object(down, f"<</Type/XObject/Subtype/Form/BBox[0 0 1 1]/Resources<</XObject<</P2 {last} 0 R>>>>>>")
            file.update_stream(down, b"/P2 Do", new=True)
            file.xref_set_key(file[0].xref, "Annots", f"[<</Type/Annot/Subtype/Widget/Rect[0 0 9 9]/AP<</D {down} 0 R>>>>]")
            file.saveIncr()
        made, told = self.fit("listed.pdf", path.stat().st_size - len(other) // 2)
        self.assertIn("pictures that no page shows are not there", told)
        self.assertNotIn("packed tighter", told)
        self.compare(path, made, 1e-9)
        with pymupdf.open(made) as file:
            streams = [file.xref_stream_raw(number) for number in range(1, file.xref_length()) if file.xref_is_image(number)]
        self.assertEqual(sorted(map(len, streams)), sorted([len(shown), len(other)]))

    def test_windows_draws_the_lighter_file_like_the_whole_one(self):
        made, _ = self.fit("mixed.pdf", (self.samples / "mixed.pdf").stat().st_size // 8)
        for path, folder in ((self.samples / "mixed.pdf", "before"), (made, "after")):
            words = [self.program, path, self.output / folder, "--to", "png"]
            run = subprocess.run(words, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
            self.assertEqual(run.returncode, 0, run.stderr)
        pages = sorted((self.output / "before").rglob("*.png"))
        self.assertEqual(len(pages), 9)
        for page in pages:
            pair = (Image.open(self.output / folder / page.relative_to(self.output / "before")) for folder in ("before", "after"))
            one, other = (np.asarray(picture.convert("RGB").reduce(6)).astype(float) for picture in pair)
            self.assertLess(np.abs(one - other).mean(), 3, page.name)

    def test_a_file_that_fits_stays_byte_for_byte(self):
        whole = (self.samples / "scan.pdf").read_bytes()
        made, told = self.fit("scan.pdf", len(whole))
        self.assertEqual(made.read_bytes(), whole)
        self.assertIn("nothing lost", told)

    def test_what_a_program_kept_for_itself_goes_first(self):
        path = self.samples / "own.pdf"
        with pymupdf.open(self.samples / "scan.pdf") as file:
            data = file.get_new_xref()
            file.update_object(data, "<<>>")
            file.update_stream(data, np.random.default_rng(1).bytes(3 * MB), compress=False)
            file.xref_set_key(file[0].xref, "PieceInfo", f"<</Illustrator<</Private {data} 0 R>>>>")
            file.save(path)
        made, told = self.fit("own.pdf", (self.samples / "scan.pdf").stat().st_size + MB)
        self.assertIn("what its program kept in it for editing is not there", told)
        self.assertNotIn("pictures", told)
        self.compare(path, made, 0.01)

    def test_no_file_is_left_when_it_cannot_get_that_small(self):
        run = self.run_on(self.samples / "scan.pdf", 9000)
        self.assertEqual(run.returncode, 1)
        needed = re.search(r"it needs about ([\d.]+) (KB|MB)", run.stderr)
        self.assertTrue(needed, run.stderr)
        self.assertEqual([path for path in self.output.rglob("*") if path.is_file()], [])
        # With just that much it works.
        self.fit("scan.pdf", int(float(needed[1]) * {"KB": 1000, "MB": MB}[needed[2]]))

    def test_signed_and_locked_files_are_left_alone(self):
        signed, locked = self.samples / "signed.pdf", self.samples / "locked.pdf"
        with pymupdf.open(self.samples / "scan.pdf") as file:
            file.save(locked, encryption=pymupdf.PDF_ENCRYPT_AES_256, user_pw="a", owner_pw="b")
            value = file.get_new_xref()
            file.update_object(value, "<</Type/Sig/Filter/Adobe.PPKLite/ByteRange[0 10 20 30]/Contents<00>>>")
            file.xref_set_key(file.pdf_catalog(), "AcroForm", f"<</SigFlags 3/Fields[<</FT/Sig/T(a)/V {value} 0 R>>]>>")
            file.save(signed)
        for path, why in ((signed, "is signed"), (locked, "is protected")):
            run = self.run_on(path, MB)
            self.assertEqual(run.returncode, 1)
            self.assertIn(why, run.stderr)

    def test_a_picture_becomes_a_light_page(self):
        photo = self.samples / "photo.jpg"
        photo.write_bytes(packed(grainy(3000, 2000, 2), format="JPEG", quality=95))
        run = self.run_on(photo, 300_000, "--to", "pdf")
        self.assertEqual(run.returncode, 0, run.stderr)
        made = self.output / "photo.pdf"
        self.assertLessEqual(made.stat().st_size, 300_000)
        with pymupdf.open(made) as file:
            self.assertEqual(len(file), 1)

    def test_many_files_become_one_light_file(self):
        photo, made = self.samples / "beach.jpg", self.output / "all.pdf"
        photo.write_bytes(packed(grainy(3000, 2000, 2), format="JPEG", quality=95))
        limit = (photo.stat().st_size + (self.samples / "scan.pdf").stat().st_size) // 6
        words = [self.program, "bind", made, photo, self.samples / "scan.pdf", "--under", f"{limit // 1000}KB"]
        run = subprocess.run(words, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertLessEqual(made.stat().st_size, limit)
        self.assertEqual([path.name for path in self.output.iterdir()], ["all.pdf"])
        with pymupdf.open(made) as file:
            self.assertEqual((len(file), file[6].get_text().strip()), (7, "sheet 6"))


if __name__ == "__main__":
    unittest.main()
