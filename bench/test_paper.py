"""Makes PDF files of pictures, and reads every one with MuPDF and with the reader of Windows.

Needs ffmpeg and ffprobe on the PATH.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import cv2
import numpy as np
import pymupdf
from PIL import Image, ImageDraw, ImageFont

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import test_look  # noqa: E402
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build, shown, write_procreate  # noqa: E402
from test_pictures import CAMERA, HEIGHT, WIDE, WIDTH, make_samples, notes, scene  # noqa: E402

TURNED = {2: Image.Transpose.FLIP_LEFT_RIGHT, 3: Image.Transpose.ROTATE_180, 4: Image.Transpose.FLIP_TOP_BOTTOM, 5: Image.Transpose.TRANSPOSE,
          6: Image.Transpose.ROTATE_90, 7: Image.Transpose.TRANSVERSE, 8: Image.Transpose.ROTATE_270}
NOTHING = "nothing lost"


def make_more(folder):
    base = Image.fromarray(scene())
    for turn, move in TURNED.items():
        base.transpose(move).save(folder / f"way{turn}.jpg", quality=95, exif=notes(turn), dpi=(100, 100))
    base.convert("L").save(folder / "shade.jpg", quality=95)
    base.convert("L").save(folder / "shade.png")
    base.convert("1").save(folder / "fax.tif", compression="group4", dpi=(204, 98))
    base.convert("P", palette=Image.Palette.ADAPTIVE).save(folder / "few.png", dpi=(200, 200))
    base.save(folder / "steps.jpg", quality=95, progressive=True)
    base.save(folder / "exact.webp", lossless=True)
    base.save(folder / "print300.tif", dpi=(300, 300), icc_profile=WIDE)
    deep = (scene().astype(np.uint16) * 257).byteswap()
    size = f"{WIDTH}x{HEIGHT}"
    subprocess.run(["ffmpeg", "-v", "error", "-f", "rawvideo", "-pix_fmt", "rgb48be", "-s", size, "-i", "-", "-y", folder / "deep.png"],
                   input=deep.tobytes(), check=True)
    ways = [base, base.transpose(Image.Transpose.ROTATE_90), base.convert("L")]
    ways[0].save(folder / "scan.tif", save_all=True, append_images=ways[1:], dpi=(100, 100))
    Image.new("RGB", (1, 1), "red").save(folder / "dot.png")
    whole = (folder / "way6.jpg").read_bytes()
    (folder / "cut.jpg").write_bytes(whole[: len(whole) // 2])


def letter(ink="black", paper="white"):
    """A page with lines of words and with empty lines between them."""
    page = Image.new("RGB", (1240, 1753), paper)
    draw = ImageDraw.Draw(page)
    font = ImageFont.load_default(26)
    for number in range(36):
        words = " ".join(f"{(number * 7919 + place * 104729) % 100003:x}" for place in range(12))
        draw.text((90, 120 + 42 * number), words, ink, font=font)
    return page


class PaperTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program, cls.look = build(), test_look.build()
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.samples = Path(folder.name)
        make_samples(cls.samples)
        make_more(cls.samples)

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.output = Path(folder.name) / "out"

    def convert(self, name):
        output = self.output / name
        words = [self.program, self.samples / name, output, "--to", "pdf"]
        run = subprocess.run(words, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(run.returncode, 0, run.stderr)
        return run.stdout, output / f"{Path(name).stem}.pdf"

    def draw(self, name):
        _, path = self.convert(name)
        return path, self.seen_by_windows(path)

    def read(self, path):
        file = pymupdf.open(path)
        self.addCleanup(file.close)
        self.assertFalse(file.is_repaired)
        self.assertEqual(pymupdf.TOOLS.mupdf_warnings(), "")
        return file

    def made(self, name):
        said, path = self.convert(name)
        return said, self.read(path), path

    def seen_by_windows(self, path):
        picture = path.with_suffix(".webp")
        subprocess.run([self.look, path, "1600", picture], capture_output=True, check=True, timeout=HANGS_AFTER)
        with Image.open(picture) as seen:
            return seen.convert("RGB")

    @staticmethod
    def seen_by_mupdf(page):
        drawn = page.get_pixmap(dpi=144)
        return Image.frombytes("RGB", (drawn.width, drawn.height), drawn.samples)

    def assert_like(self, seen, expected, most=7):
        """`expected` is what stands on the page, upright."""
        height, width = expected.shape[:2]
        self.assertAlmostEqual(seen.width / seen.height, width / height, delta=0.03)
        off = np.abs(np.asarray(seen.resize((width, height))).astype(int) - expected).mean()
        self.assertLess(off, most)

    def test_every_picture_stands_upright_in_both_readers(self):
        names = ["turned.jpg", "turned.png", "turned.webp", "turned.tif", "plain.bmp", "plain.gif", "plain.jp2", "plain.avif", "plain.psd",
                 "phone.heic", "steps.jpg", "exact.webp", "deep.png", "few.png", "solid.png", "print300.tif"]
        names += [f"way{turn}.jpg" for turn in TURNED]
        with ThreadPoolExecutor(4) as pool:
            made = list(pool.map(self.draw, names))
        for name, (path, drawn) in zip(names, made):
            with self.subTest(name):
                file = self.read(path)
                self.assertEqual(len(file), 1)
                self.assert_like(self.seen_by_mupdf(file[0]), scene())
                self.assert_like(drawn, scene())

    def test_a_jpeg_goes_in_as_it_is(self):
        for name in ("turned.jpg", "way6.jpg", "steps.jpg", "shade.jpg", "print.jpg"):
            with self.subTest(name):
                said, file, _ = self.made(name)
                images = file[0].get_images()
                self.assertEqual(len(images), 1)
                self.assertEqual(file.xref_stream_raw(images[0][0]), (self.samples / name).read_bytes())
                self.assertIn(NOTHING, said)

    def test_grey_and_inks_keep_their_look(self):
        with Image.open(self.samples / "print.jpg") as inks:
            inks = np.asarray(inks.convert("RGB")).astype(int)
        grey = np.asarray(Image.fromarray(scene()).convert("L").convert("RGB")).astype(int)
        # Each reader has its own way from inks to light.
        for name, expected, most in (("shade.jpg", grey, 7), ("shade.png", grey, 7), ("print.jpg", inks, 45)):
            with self.subTest(name):
                _, file, path = self.made(name)
                self.assert_like(self.seen_by_mupdf(file[0]), expected, most)
                self.assert_like(self.seen_by_windows(path), expected, most)

    def test_exact_pictures_stay_exact(self):
        for name in ("turned.png", "plain.bmp", "few.png", "exact.webp", "print300.tif"):
            with self.subTest(name):
                _, file, _ = self.made(name)
                kept = pymupdf.Pixmap(file, file[0].get_images()[0][0])
                kept = pymupdf.Pixmap(pymupdf.csRGB, kept) if kept.n != 3 else kept
                kept = np.frombuffer(kept.samples, np.uint8).reshape(kept.height, kept.width, 3)
                with Image.open(self.samples / name) as own:
                    own = np.asarray(own.convert("RGB"))
                self.assertTrue((kept == (np.rot90(own, 3) if name == "turned.png" else own)).all())

    def kept(self, file, number):
        kept = pymupdf.Pixmap(file, number)
        kept = pymupdf.Pixmap(pymupdf.csRGB, kept) if kept.n != 3 else kept
        return np.frombuffer(kept.samples, np.uint8).reshape(kept.height, kept.width, 3)

    def test_two_colours_take_half_of_what_a_fax_takes(self):
        page = letter().convert("1", dither=Image.Dither.NONE)
        black = page.convert("RGB")
        blue = Image.new("RGB", page.size, "#1C3F94")
        blue.paste("#FFF8E0", mask=page)
        page.save(self.samples / "letter.tif", compression="group4", dpi=(150, 150))
        black.save(self.samples / "letter.png")
        blue.save(self.samples / "stamp.png")
        fax = (self.samples / "letter.tif").stat().st_size
        for name, own in (("letter.tif", black), ("letter.png", black), ("stamp.png", blue)):
            with self.subTest(name):
                _, file, path = self.made(name)
                self.assertEqual(file[0].get_images()[0][8], "JBIG2Decode")
                self.assertTrue((self.kept(file, file[0].get_images()[0][0]) == np.asarray(own)).all())
                self.assertLess(path.stat().st_size, fax * 0.7)
                self.assert_like(self.seen_by_windows(path), np.asarray(own.resize((620, 877), Image.Resampling.BOX)))

    def test_what_hides_nothing_is_left_out_and_what_hides_stays(self):
        rng = np.random.default_rng(5)
        screen = letter()
        screen.paste(Image.fromarray(np.repeat(np.repeat(rng.integers(0, 256, (30, 40, 3), np.uint8), 8, 0), 8, 1)), (500, 900))
        screen.putalpha(255)
        screen.save(self.samples / "screen.png", optimize=True)
        _, file, path = self.made("screen.png")
        self.assertEqual(file[0].get_images()[0][1], 0)
        self.assertLess(path.stat().st_size, (self.samples / "screen.png").stat().st_size)
        self.assertTrue((self.kept(file, file[0].get_images()[0][0]) == np.asarray(screen)[..., :3]).all())

        hole = np.asarray(letter("black", "white").convert("L")) < 128
        for name, cover in (("sharp.png", hole * 255), ("soft.png", hole * 200 + 55)):
            with self.subTest(name):
                shape = Image.new("RGB", (1240, 1753), "#1C3F94")
                shape.putalpha(Image.fromarray(cover.astype(np.uint8)))
                shape.save(self.samples / name)
                _, file, path = self.made(name)
                mask = file[0].get_images()[0][1]
                self.assertTrue((self.kept(file, mask)[..., 0] == cover).all())
                expected = Image.new("RGB", shape.size, "white")
                expected.paste(shape, mask=shape.getchannel("A"))
                small = np.asarray(expected.resize((620, 877), Image.Resampling.BOX))
                self.assert_like(self.seen_by_mupdf(file[0]), small)
                self.assert_like(self.seen_by_windows(path), small)

    def test_a_page_is_as_large_as_the_picture_says(self):
        for name, across, down in (("way3.jpg", 100, 100), ("way6.jpg", 100, 100), ("few.png", 200, 200), ("print300.tif", 300, 300),
                                   ("fax.tif", 204, 98), ("plain.bmp", 96, 96), ("dot.png", None, None)):
            with self.subTest(name):
                page = self.made(name)[1][0]
                if across:
                    self.assertAlmostEqual(page.rect.width, WIDTH / across * 72, delta=0.1)
                    self.assertAlmostEqual(page.rect.height, HEIGHT / down * 72, delta=0.1)

    def test_every_kind_of_see_through_picture_becomes_a_pdf(self):
        soft = Image.fromarray(np.dstack([scene(), np.full((HEIGHT, WIDTH), 128, np.uint8)]))
        soft.paste((0, 0, 0, 0), (100, 50, 200, 150))
        hard = Image.new("P", (WIDTH, HEIGHT), 1)
        hard.putpalette([0, 0, 0, 200, 30, 30])
        hard.paste(0, (100, 50, 200, 150))
        deep = np.asarray(soft).astype(np.uint16) * 257
        files = {name: self.samples / name for name in ("palette.png", "still.gif", "grey.png", "veil.webp", "veil.avif", "deeper.png")}
        hard.save(files["palette.png"], transparency=0)
        hard.save(files["still.gif"], transparency=0)
        soft.convert("LA").save(files["grey.png"])
        soft.save(files["veil.webp"], lossless=True)
        soft.save(files["veil.avif"])
        cv2.imwrite(str(files["deeper.png"]), deep[..., [2, 1, 0, 3]])
        for name, file in files.items():
            with self.subTest(name):
                page = self.made(name)[1][0]
                dots = page.get_pixmap(alpha=True, matrix=pymupdf.Matrix(WIDTH / page.rect.width, HEIGHT / page.rect.height))
                solid = np.frombuffer(dots.samples, np.uint8).reshape(dots.height, dots.width, dots.n)[..., -1].astype(int)
                self.assertLess(solid[100, 150], 3)
                self.assertAlmostEqual(solid[20, 250], 255 if file.stem in ("palette", "still") else 128, delta=3)

    def test_see_through_places_stay(self):
        expected = scene()
        expected[:, WIDTH // 2 + 1:] = 255
        for name in ("clear.png", "clear.avif"):
            with self.subTest(name):
                said, file, path = self.made(name)
                self.assertIn(NOTHING, said)
                self.assertGreater(file[0].get_images()[0][1], 0)
                self.assert_like(self.seen_by_mupdf(file[0]), expected)
                self.assert_like(self.seen_by_windows(path), expected)

    def test_every_page_of_a_scan_is_there(self):
        said, file, _ = self.made("scan.tif")
        self.assertIn(NOTHING, said)
        self.assertEqual(len(file), 3)
        grey = np.asarray(Image.fromarray(scene()).convert("L").convert("RGB"))
        for page, expected in zip(file, (scene(), np.rot90(scene()), grey)):
            self.assert_like(self.seen_by_mupdf(page), expected)

    def test_colours_and_notes_come_along_or_are_told_as_lost(self):
        for name, has_profile, keeps_notes in (("turned.jpg", True, True), ("phone.heic", True, True), ("turned.png", True, False),
                                               ("print300.tif", True, None), ("plain.bmp", False, None)):
            with self.subTest(name):
                said, file, path = self.made(name)
                self.assertEqual(b"/ICCBased" in path.read_bytes(), has_profile)
                self.assertEqual(CAMERA in said, keeps_notes is False)

    def test_layers_and_animations_are_told(self):
        for name, words in (("plain.psd", "its layers became one picture"), ("moving.gif", "only the first picture of the animation is there")):
            self.assertIn(words, self.made(name)[0])

    def test_a_procreate_drawing_becomes_a_page_of_its_size(self):
        canvas = shown(write_procreate(self.samples / "art.procreate", 1, profile=WIDE)["composite"], 1)
        _, file, path = self.made("art.procreate")
        self.assertAlmostEqual(file[0].rect.width, canvas.shape[1] / 300 * 72, delta=0.1)
        kept = pymupdf.Pixmap(file, file[0].get_images()[0][0])
        kept = np.frombuffer(kept.samples, np.uint8).reshape(kept.height, kept.width, 3)
        self.assertLessEqual(np.abs(kept.astype(int) - canvas[..., :3]).max(), 1)
        self.assertEqual(self.seen_by_windows(path).size, (round(1600 * canvas.shape[1] / canvas.shape[0]), 1600))

    def test_a_cut_picture_is_told(self):
        said, file, _ = self.made("cut.jpg")
        self.assertIn("parts of the file could not be read", said)
        self.assertEqual(len(file), 1)


if __name__ == "__main__":
    unittest.main()
