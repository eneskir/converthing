"""Opens PostScript files of other programs, and the EPS files of this one.

Needs ffmpeg and ffprobe on the PATH.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
import random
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
import eps_make as make  # noqa: E402
from cdr_check import own_faults  # noqa: E402
from cdr_read import Package  # noqa: E402
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402

ARIAL = Path("C:/Windows/Fonts/arial.ttf")


def dots(page, scale=2):
    sight = page.get_pixmap(matrix=pymupdf.Matrix(scale, scale))
    return np.frombuffer(sight.samples, np.uint8).reshape(sight.height, sight.width, 3).astype(int)


def share(one, other, more_than=70):
    return (np.abs(one - other).max(axis=2) > more_than).mean()


class PostScriptTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()

    def setUp(self):
        holder = tempfile.TemporaryDirectory()
        self.addCleanup(holder.cleanup)
        self.folder = Path(holder.name)
        self.output = self.folder / "out"

    def ask(self, path, to):
        command = [self.program, path, self.output, "--to", to, "--overwrite"]
        return subprocess.run(command, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

    def opened(self, data, name="a.eps", losses=0):
        """The file as a PDF. Only so much may be told about it."""
        path = self.folder / name
        path.write_bytes(data if isinstance(data, bytes) else data.encode("latin-1"))
        run = self.ask(path, "pdf")
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(len(run.stdout.strip().splitlines()) - 1, losses, run.stdout)
        return pymupdf.open("pdf", (self.output / f"{path.stem}.pdf").read_bytes())

    def said(self, page):
        return [line.strip() for line in page.get_text().splitlines() if line.strip()]

    def test_text_in_fonts_of_every_kind_stays_text(self):
        for as_hex in (True, False):
            data, font = make.first_format(as_hex)
            with self.subTest("the first format", as_hex=as_hex):
                document = self.opened(data)
                page = document[0]
                self.assertEqual((self.said(page), page.rect.width, page.rect.height), (["Hamburg 123"], 300, 200))
                self.assertIn("Type1", [kind for _, _, kind, *_ in page.get_fonts()])
                own = pymupdf.open()
                own.new_page(width=300, height=200).insert_text((20, 80), "Hamburg 123", fontsize=30, fontname="own", fontfile=str(font), color=(0, 0, .6))
                self.assertLess(share(dots(page), dots(own[0])), 0.002)
        with self.subTest("TrueType"):
            page = self.opened(make.true_type(ARIAL))[0]
            self.assertEqual(self.said(page), [make.SAID] * 2)
            own = pymupdf.open()
            own.new_page(width=300, height=200).insert_text((20, 70), make.SAID, fontsize=28, fontname="own", fontfile=str(ARIAL), color=(1, 0, 0))
            above = slice(0, 200)
            self.assertLess(share(dots(page)[above], dots(own[0])[above]), 0.002)
            self.assertGreater((dots(page)[300:360] < 60).all(axis=2).sum(), 500, "the outlined line")
        with self.subTest("the compact format"):
            page = self.opened(make.compact())[0]
            self.assertEqual(self.said(page), ["ABC"])
            row = dots(page)[160, :, 0] < 128
            edges = np.flatnonzero(np.diff(row.astype(int))) / 2
            places = [22.5, 27.5, 42.5, 52.5, 67.5, 82.5]
            self.assertEqual(len(edges), 6)
            self.assertLess(np.abs(edges - places).max(), 1)
        with self.subTest("drawn by the program"):
            page = self.opened(make.DRAWN)[0]
            seen = dots(page)
            for at, colour in ((135, (204, 26, 26)), (55, (0, 0, 255))):
                for place in range(3):
                    cell = seen[(200 - at - 25) * 2:(200 - at + 25) * 2, (20 + place * 50) * 2:(20 + place * 50 + 40) * 2]
                    self.assertGreater((np.abs(cell - colour).max(axis=2) < 40).sum(), 500, (at, place))
        with self.subTest("only named"):
            page = self.opened(make.NAMED)[0]
            self.assertEqual(self.said(page), ["Helvetica words", "Times wörds", "αβγδ", "Unknown font"])

    def test_pictures_and_colours_are_what_they_were(self):
        document = self.opened(make.pictures())
        seen, tile = dots(document[0], 1), make.tile().astype(int)
        grey = np.repeat(tile[..., :1], 3, axis=2)
        for left, expected, most in ((10, grey, 2), (110, tile, 2), (210, tile, 24)):
            self.assertLessEqual(np.abs(seen[30:90, left:left + 80] - expected).max(), most, left)
        for at, colour in enumerate([(255, 0, 0), (0, 255, 0), (0, 0, 255), (255, 255, 0)]):
            self.assertEqual(tuple(seen[135, 20 + 20 * at]), colour)
            self.assertEqual(tuple(seen[165, 80 - 20 * at]), colour)
        self.assertGreater(seen[150, 170].min(), seen[150, 130].min() + 60)
        whole = "".join(document.xref_object(at) for at in range(1, document.xref_length()))
        self.assertIn("/Special#20Orange", whole)
        self.assertGreater(seen[150, 212][0], 240)
        self.assertGreater(seen[150, 287][2], 240)

    def test_pages_patterns_and_clips(self):
        document = self.opened(make.PAGES, "pages.ps")
        self.assertEqual([self.said(page) for page in document], [["Page one"], ["Page two"]])
        self.assertEqual({(page.rect.width, page.rect.height) for page in document}, {(300, 200)})
        seen = dots(document[1], 1)[80:180, 20:120]
        self.assertAlmostEqual((seen[..., 0] > 200).mean() - (seen.min(axis=2) > 200).mean(), 0.25, delta=0.02)
        seen = dots(self.opened(make.banded())[0])
        self.assertAlmostEqual((seen[..., 0] < 128).sum() / 4, np.pi * 50 ** 2, delta=60)

    def test_what_this_program_writes_comes_back(self):
        """Also as a CorelDRAW file with text, which the way over a PDF is made for."""
        source = pymupdf.open()
        page = source.new_page(width=300, height=200)
        page.draw_rect((20, 20, 120, 90), color=(0, 0, 0), fill=(1, .5, 0), width=3)
        page.draw_circle((200, 60), 40, color=(0, 0, 1), fill=(.7, .9, 1), dashes="[6 3] 0")
        page.insert_image((20, 110, 100, 170), pixmap=pymupdf.Pixmap(pymupdf.csRGB, 80, 60, make.tile().tobytes(), False))
        page.insert_text((120, 150), "Some words", fontsize=24, fontname="own", fontfile=str(ARIAL))
        path = self.folder / "own.pdf"
        source.save(path)
        self.assertEqual(self.ask(path, "eps").returncode, 0)
        back = self.opened((self.output / "own.eps").read_bytes(), "back.eps")
        self.assertLess(share(dots(back[0]), dots(page)), 0.002)
        path = self.folder / "words.eps"
        path.write_bytes(make.true_type(ARIAL))
        self.assertEqual(self.ask(path, "cdr").returncode, 0)
        package = Package(self.output / "words.cdr")
        self.assertEqual(own_faults(package), [])
        self.assertEqual(self.ask(path, "png").returncode, 0)
        self.assertEqual(Image.open(self.output / "words.png").size, (1250, 833))

    def test_programs_without_an_end_and_broken_ones_do_no_harm(self):
        endless = {"loop": "{} loop", "itself": "/f {f f} def f", "room": "{65535 string} loop", "many": "0 1 1e9 {pop} for",
                   "deep": "{gsave} loop", "words": "0 {dup 1 add dup 20 string cvs cvn 0 def} loop"}
        for name, words in endless.items():
            with self.subTest(name):
                path = self.folder / f"{name}.eps"
                path.write_text(make.HEAD + words, newline="\n")
                run = self.ask(path, "pdf")
                self.assertEqual((run.returncode, run.stdout), (1, ""))
                self.assertIn("could not be read", run.stderr)
        document = self.opened(make.HEAD + "0 0 50 50 rectfill no-such-word 0 0 90 90 rectfill", losses=1)
        self.assertLess(dots(document[0], 1)[170, 20].max(), 10)
        self.assertGreater(dots(document[0], 1)[130, 70].min(), 250)
        chance = random.Random(11)
        samples = [make.first_format()[0], make.true_type(ARIAL), make.compact(), make.pictures(), make.DRAWN.encode(), make.PAGES.encode()]
        many = self.folder / "many"
        many.mkdir()
        for number in range(90):
            data = bytearray(samples[number % len(samples)])
            for _ in range(chance.choice((1, 4, 40))):
                at = chance.randrange(60, len(data))
                data[at:at + chance.choice((0, 1, 1, 9))] = bytes(chance.randrange(256) for _ in range(chance.choice((0, 1, 1, 5))))
            path = many / f"{number}.eps"
            path.write_bytes(data)
            run = self.ask(path, "pdf")
            self.assertIn(run.returncode, (0, 1), (number, run.stderr))
            self.assertNotIn("broke off", run.stderr, number)
            self.assertNotIn("panicked", run.stderr, number)


if __name__ == "__main__":
    unittest.main()
