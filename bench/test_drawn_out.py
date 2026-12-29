"""Pages become drawings: an SVG that looks like the page in a browser, and a DXF with the lines that a machine cuts."""

from __future__ import annotations

import math
import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np
import pymupdf
from PIL import Image
from reportlab.lib.colors import CMYKColor, Color
from reportlab.pdfbase.pdfmetrics import stringWidth
from reportlab.pdfgen.canvas import Canvas

sys.path.insert(0, str(Path(__file__).resolve().parent))
from ai_make import as_eps, in_both_languages, stream, write_ai  # noqa: E402
from patience import HANGS_AFTER  # noqa: E402
from psd_make import Layer, write_psd  # noqa: E402
from test_converter import PANIC, build  # noqa: E402
from test_drawings import BROWSER, apart  # noqa: E402

KEEP = os.environ.get("KEEP_DRAWINGS")
WIDTH, HEIGHT = 400, 300
SCALE = 2
MM = 72 / 25.4


def artwork(canvas: Canvas) -> None:
    canvas.setFillColorRGB(0.95, 0.9, 0.7)
    canvas.rect(0, 0, WIDTH, HEIGHT, stroke=0, fill=1)
    canvas.linearGradient(20, 200, 150, 280, (Color(1, 0, 0), Color(0, 0, 1)), extend=False)
    canvas.setFillColor(CMYKColor(1, 0.2, 0, 0.1))
    canvas.circle(220, 230, 40, stroke=0, fill=1)
    canvas.setStrokeColorRGB(0, 0.4, 0.2)
    canvas.setLineWidth(6)
    canvas.setDash(14, 6)
    canvas.bezier(290, 190, 310, 300, 370, 160, 385, 285)
    canvas.setDash()
    canvas.saveState()
    cutter = canvas.beginPath()
    cutter.circle(80, 110, 60)
    canvas.clipPath(cutter, stroke=0, fill=0)
    canvas.setFillColorRGB(0.8, 0.1, 0.4)
    canvas.rect(20, 60, 60, 120, stroke=0, fill=1)
    canvas.setFillColorRGB(0.1, 0.6, 0.6)
    canvas.setFillAlpha(0.5)
    canvas.rect(60, 40, 90, 80, stroke=0, fill=1)
    canvas.restoreState()
    canvas.setFillColorRGB(0, 0, 0)
    canvas.setFont("Times-Italic", 34)
    canvas.drawString(170, 110, "Letters & <more>")
    canvas.setFont("Helvetica-Bold", 14)
    canvas.drawString(170, 60, "small words")
    across, down = np.meshgrid(np.arange(60), np.arange(40))
    dots = np.stack([across * 4, down * 6, np.full_like(across, 120)], axis=-1).astype(np.uint8)
    canvas.drawInlineImage(Image.fromarray(dots), 300, 30, 80, 60)


class DrawnOut(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()
        cls.held = tempfile.TemporaryDirectory()
        cls.room = Path(KEEP) / "out" if KEEP else Path(cls.held.name)
        cls.room.mkdir(exist_ok=True, parents=True)

    @classmethod
    def tearDownClass(cls) -> None:
        cls.held.cleanup()

    def convert(self, source: Path, ending: str, *more: str) -> tuple[Path, str]:
        folder = self.room / "made"
        done = subprocess.run([str(self.program), str(source), str(folder), "--to", ending, "--overwrite", *more],
                              capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertNotEqual(done.returncode, PANIC, done.stderr)
        self.assertEqual(done.returncode, 0, done.stderr)
        return folder / f"{source.stem}.{ending}", done.stdout

    def paper(self, name: str, *pages: object) -> Path:
        path = self.room / f"{name}.pdf"
        canvas = Canvas(str(path), pagesize=(WIDTH, HEIGHT))
        for draw in pages:
            draw(canvas)
            canvas.showPage()
        canvas.save()
        return path

    def in_a_browser(self, path: Path, size: tuple[int, int] = (WIDTH, HEIGHT)) -> np.ndarray:
        width, height = size
        shot = path.with_suffix(".shot.png")
        look = f'<!doctype html><style>body{{margin:0}}</style><img src="{path.name}" width={width} height={height}>'
        path.with_suffix(".html").write_text(look, encoding="utf-8")
        subprocess.run([BROWSER, "--headless=new", "--disable-gpu", "--no-first-run", f"--user-data-dir={self.room / 'browser'}", "--hide-scrollbars",
                        f"--force-device-scale-factor={SCALE}", f"--window-size={WIDTH + 200},{HEIGHT + 200}", f"--screenshot={shot}",
                        path.with_suffix(".html").as_uri()], capture_output=True, timeout=HANGS_AFTER)
        with Image.open(shot) as picture:
            return np.asarray(picture.convert("RGB"))[:height * SCALE, :width * SCALE]

    def on_paper(self, path: Path) -> np.ndarray:
        with pymupdf.open(path) as paper:
            dots = paper[0].get_pixmap(matrix=pymupdf.Matrix(SCALE, SCALE), alpha=False)
        return np.frombuffer(dots.samples, np.uint8).reshape(dots.height, dots.width, 3)

    def test_an_svg_looks_like_the_page_and_tells_what_changed(self) -> None:
        if not BROWSER.exists():
            self.skipTest("no browser is here")
        source = self.paper("artwork", artwork)
        made, told = self.convert(source, "svg")
        wanted, found = self.on_paper(source), self.in_a_browser(made)
        if KEEP:
            both = np.concatenate([wanted, found, 255 - np.abs(wanted.astype(int) - found).astype(np.uint8)], axis=1)
            Image.fromarray(both).save(self.room / "artwork both.png")
        # The print colour is made visible by a better profile than the one of the other reader.
        disc = np.s_[(HEIGHT - 275) * SCALE:(HEIGHT - 185) * SCALE, 175 * SCALE:265 * SCALE]
        for dots in (wanted := wanted.copy(), found := found.copy()):
            dots[disc] = 0
        # The other reader has letters of its own that only stand as far apart.
        line = np.s_[(HEIGHT - 140) * SCALE:(HEIGHT - 95) * SCALE, 165 * SCALE:]
        self.assertLess(np.abs(wanted[line].mean(axis=(0, 1)) - found[line].mean(axis=(0, 1))).max(), 4)
        for dots in (wanted, found):
            dots[line] = 0
        mean, most = apart(wanted, found)
        self.assertTrue(mean < 2.5 and most < 45, f"{mean:.2f} {most:.0f}")
        self.assertIn("CMYK", told)
        text = made.read_text(encoding="utf-8")
        self.assertIn('width="400pt"', text)
        self.assertIn("Letters &amp; &lt;more&gt;", text)

    def test_every_page_gets_a_drawing(self) -> None:
        source = self.paper("three", artwork, lambda canvas: canvas.circle(50, 50, 20), lambda canvas: canvas.rect(5, 5, 9, 9))
        for ending in ("svg", "dxf"):
            with self.subTest(ending):
                self.convert(source, ending)
                files = sorted(path.name for path in (self.room / "made" / "three").glob(f"*.{ending}"))
                self.assertEqual(files, [f"three-{number}.{ending}" for number in (1, 2, 3)])

    def dxf(self, path: Path) -> list[tuple[str, list[tuple[int, str]]]]:
        lines = path.read_text(encoding="ascii").splitlines()
        tags = [(int(code), value) for code, value in zip(lines[::2], lines[1::2], strict=True)]
        start = next(at for at, tag in enumerate(tags) if tag == (2, "ENTITIES"))
        things: list[tuple[str, list[tuple[int, str]]]] = []
        for code, value in tags[start + 1:]:
            if code == 0:
                if value == "ENDSEC":
                    break
                things.append((value, []))
            else:
                things[-1][1].append((code, value))
        return things

    def test_a_machine_gets_true_measures_arcs_and_no_line_twice(self) -> None:
        def draw(canvas: Canvas) -> None:
            canvas.setLineWidth(0.25 * MM)
            canvas.setStrokeColorRGB(1, 0, 0)
            canvas.circle(50 * MM, 50 * MM, 20 * MM)
            canvas.circle(50 * MM, 50 * MM, 20 * MM)
            canvas.roundRect(80 * MM, 30 * MM, 40 * MM, 30 * MM, 5 * MM)
            canvas.setStrokeColorRGB(0, 0, 1)
            canvas.setDash(3 * MM, 2 * MM)
            canvas.line(10 * MM, 10 * MM, 130 * MM, 10 * MM)

        made, _ = self.convert(self.paper("cut", draw), "dxf")
        things = self.dxf(made)
        self.assertEqual([kind for kind, _ in things], ["CIRCLE", "LWPOLYLINE", "LWPOLYLINE"])
        circle = dict(things[0][1])
        self.assertAlmostEqual(float(circle[10]), 50, delta=0.02)
        self.assertAlmostEqual(float(circle[40]), 20, delta=0.02)
        self.assertEqual((circle[62], circle[370]), ("1", "25"))
        box = things[1][1]
        across = [float(value) for code, value in box if code == 10]
        self.assertAlmostEqual(max(across) - min(across), 40, delta=0.02)
        bulges = [float(value) for code, value in box if code == 42]
        self.assertEqual(len(bulges), 4, box)
        for bulge in bulges:
            self.assertAlmostEqual(abs(bulge), math.tan(math.pi / 8), delta=0.002)
        self.assertEqual((dict(things[2][1])[62], dict(things[2][1])[6]), ("5", "DASHED1"))
        self.assertRegex(made.read_text(encoding="ascii"), re.compile(r"9\n\$INSUNITS\n70\n4\n"))

    def test_the_lines_of_a_whole_page_lie_on_the_page(self) -> None:
        source = self.paper("outline", artwork)
        made, told = self.convert(source, "dxf")
        self.assertIn("pictures left out", told)
        text = made.read_text(encoding="cp1252")
        self.assertTrue("\nTimes New Roman Italic\n" in text and "\ntimesi.ttf\n" in text and "\nArial Bold\n" in text)
        back, _ = self.convert(made, "pdf")
        with pymupdf.open(back) as paper:
            # Around it is room for half of the widest line, 6 points, and the last letter leans out of its own place.
            wide = 170 + stringWidth("Letters & <more>", "Times-Italic", 34) + 34 * 0.3
            self.assertTrue(paper[0].rect.width <= wide + 6 and paper[0].rect.height <= HEIGHT + 6, paper[0].rect)
            # The page, two cut pieces, a disc, the band and one dashed line.
            self.assertEqual(len(paper[0].get_drawings()), 6)
        # Of the areas in the round cut-out nothing lies outside of it.
        for _, tags in self.dxf(made):
            across, up = ([float(value) * MM for code, value in tags if code == part] for part in (10, 20))
            if across and max(across) < 145 and max(up) < 175:
                for x, y in zip(across, up, strict=True):
                    self.assertLess(math.hypot(x - 80, y - 110), 60.1)

    def test_files_of_illustrator_too(self) -> None:
        if not BROWSER.exists():
            self.skipTest("no browser is here")
        words, theirs = in_both_languages()
        page = write_ai(self.room / "both.pdf", b"", **theirs)
        write_ai(self.room / "own.ai", words)
        (self.room / "printed.eps").write_bytes(as_eps(words))
        wanted = self.on_paper(page)
        for name in ("own.ai", "printed.eps"):
            with self.subTest(name):
                made, told = self.convert(self.room / name, "svg")
                found = self.in_a_browser(made, (300, 200))
                if KEEP:
                    both = np.concatenate([wanted, found, 255 - np.abs(wanted.astype(int) - found).astype(np.uint8)], axis=1)
                    Image.fromarray(both).save(self.room / f"{name} both.png")
                # Four large dots are drawn soft by one and hard by the other.
                seen = found.copy()
                seen[20 * SCALE:60 * SCALE, 150 * SCALE:190 * SCALE] = wanted[20 * SCALE:60 * SCALE, 150 * SCALE:190 * SCALE]
                mean, most = apart(wanted, seen)
                self.assertTrue(mean < 2.5 and most < 45, f"{mean:.2f} {most:.0f} {told}")
                text = made.read_text(encoding="utf-8")
                self.assertFalse("CorelDRAW" in told or "opacity or blend" in told or "dashes" in told, told)
                self.assertTrue('inkscape:label="Under"' in text and 'inkscape:label="Over"' in text)
                made, told = self.convert(self.room / name, "dxf")
                self.assertIn("pictures left out", told)
                layers = {dict(tags)[8] for _, tags in self.dxf(made)}
                self.assertEqual(layers, {"Under", "Over", "Secret"})
                # One that is hidden is there, but switched off, and a locked one stays locked.
                table = made.read_text(encoding="cp1252")
                self.assertIn("\n2\nSecret\n70\n0\n62\n-7\n", table)
                self.assertIn("\n2\nUnder\n70\n4\n62\n7\n", table)

    def test_what_mixes_as_one_does_so_in_a_browser(self) -> None:
        if not BROWSER.exists():
            self.skipTest("no browser is here")
        # A group seen through as one, one that multiplies, shapes under a mask of light and under one of paint, dashes that
        # begin inside one, and a cut whose two parts lie on each other.
        page = (b"0.8 0.9 1 rg 0 0 300 200 re f /Half gs /Pair Do /Whole gs /Times gs /Pair2 Do /Whole gs "
                b"q /Fade gs 0.8 0.2 0 rg 10 100 80 80 re f 0 0.4 0 rg 50 120 80 40 re f Q "
                b"q /Holes gs 0.4 0 0.6 rg 150 100 60 80 re f Q "
                b"q 220 100 60 60 re 240 120 50 60 re W n 1 0.6 0 rg 200 90 100 100 re f Q "
                b"0 G 4 w [16 8] 6 d 10 90 m 290 90 l S")
        form = b"/Type/XObject/Subtype/Form/BBox[0 0 300 200]/Group<</S/Transparency/CS/DeviceRGB>>"
        extra = [stream(form, b"1 0 0 rg 20 20 50 50 re f 0 0.6 0 rg 45 35 50 40 re f"),
                 stream(form, b"1 0.8 0 rg 150 20 50 50 re f 0 0.8 1 rg 175 35 50 40 re f"),
                 stream(form + b"/Resources<</Shading<</S<</ShadingType 2/ColorSpace/DeviceGray/Coords[10 0 130 0]"
                        b"/Function<</FunctionType 2/Domain[0 1]/C0[1]/C1[0]/N 1>>>>>>>>", b"/S sh"),
                 stream(form, b"0.5 g 180 140 m 210 140 l 180 175 l h 155 105 20 20 re f")]
        more = ("/ExtGState<</Half<</ca 0.5>>/Whole<</ca 1/BM/Normal/SMask/None>>/Times<</BM/Multiply>>"
                "/Fade<</SMask<</S/Luminosity/G #2>>>>/Holes<</SMask<</S/Alpha/G #3>>>>>>/XObject<</Pair #0/Pair2 #1>>")
        source = write_ai(self.room / "mixed.pdf", b"", page, more=more, extra=extra)
        made, told = self.convert(source, "svg")
        self.assertIn("nothing lost", told)
        wanted, found = self.on_paper(source), self.in_a_browser(made, (300, 200))
        if KEEP:
            both = np.concatenate([wanted, found, 255 - np.abs(wanted.astype(int) - found).astype(np.uint8)], axis=1)
            Image.fromarray(both).save(self.room / "mixed both.png")
        mean, most = apart(wanted, found)
        self.assertTrue(mean < 1 and most < 30, f"{mean:.2f} {most:.0f}")
        text = made.read_text(encoding="utf-8")
        self.assertEqual((text.count("<mask "), text.count("<image")), (2, 0))

    def test_the_layers_of_photoshop_stay_layers(self) -> None:
        if not BROWSER.exists():
            self.skipTest("no browser is here")
        down, across = np.mgrid[:150, :200]
        ground = np.dstack([across / 200, down / 150, np.full(down.shape, 0.4)])
        solid = np.clip(1.4 - np.hypot(across[:80, :90] - 45, down[:80, :90] - 40) / 32, 0, 1)
        disc = Layer("Disc", np.dstack([np.full(solid.shape, value) for value in (0.9, 0.2, 0.1)]), solid, 60, 30, opacity=180)
        source = self.room / "photo.psd"
        write_psd(source, (200, 150), [Layer("Ground", ground), disc, Layer("Away", ground, hidden=True)])
        made, _ = self.convert(source, "svg")
        text = made.read_text(encoding="utf-8")
        self.assertTrue('inkscape:label="Ground"' in text and 'inkscape:label="Disc"' in text)
        picture, _ = self.convert(source, "png")
        shot = Image.fromarray(self.in_a_browser(made, (200, 150))).resize((200, 150), Image.BOX)
        with Image.open(picture) as wanted:
            mean = np.abs(np.asarray(wanted.convert("RGB")).astype(int) - np.asarray(shot)).mean()
        self.assertLess(mean, 2)

    def test_it_comes_back_as_it_was(self) -> None:
        source = self.room / "there.svg"
        source.write_text('<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="60mm" viewBox="0 0 100 60" fill="none" stroke="#f00" stroke-width=".25">'
                          '<g id="Kesim"><path d="M10 10h50v30H10z"/><circle cx="80" cy="30" r="12"/></g></svg>', encoding="utf-8")
        made, _ = self.convert(source, "dxf")
        self.assertEqual([kind for kind, _ in self.dxf(made)], ["LWPOLYLINE", "CIRCLE"])
        back, _ = self.convert(made, "svg")
        text = back.read_text(encoding="utf-8")
        self.assertIn('inkscape:label="Kesim"', text)
        self.assertIn('width="82.25mm"', text)


if __name__ == "__main__":
    unittest.main()
