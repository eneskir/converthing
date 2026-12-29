"""Converts files whose drawing Illustrator keeps in its own words beside a page that shows less, or nothing.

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
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer
from PIL import Image

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from ai_make import (  # noqa: E402
    EXCUSE, as_eps, drawing, in_both_languages, layer, old_drawing, old_text, rect, set_text,
    text_of, ways_to_keep, write_ai)
from cdr_check import own_faults  # noqa: E402
from cdr_draw import compare  # noqa: E402
from cdr_read import Package  # noqa: E402
from patience import HANGS_AFTER  # noqa: E402
from test_art import layers  # noqa: E402
from test_converter import build  # noqa: E402
from test_layers import Drawn  # noqa: E402

KEPT_BACK = "only Illustrator can read the drawing behind them"
# What a program that is newer than this one may write.
UNREADABLE = b"%!PS-Adobe-3.0\n%%Creator: Adobe Illustrator(R) 99.0\n%AI99_UnheardOf\n" + bytes(range(256)) * 20


# The names of the layers in the sample, and of those that are hidden and locked.
LAYERS = (["Deep", "Over", "Secret", "Under"], ["Secret"], ["Deep", "Under"])


def drawn(path):
    """The first page at 300 dots per inch. MuPDF adds a row for a third of a dot; the size of a picture is rounded."""
    page = pymupdf.open(path)[0]
    sight = page.get_pixmap(dpi=300)
    dots = np.frombuffer(sight.samples, np.uint8).reshape(sight.height, sight.width, 3).astype(int)
    return dots[: round(page.rect.height * 300 / 72), : round(page.rect.width * 300 / 72)]


class IllustratorTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()

    def setUp(self):
        holder = tempfile.TemporaryDirectory()
        self.addCleanup(holder.cleanup)
        self.folder = Path(holder.name)
        self.output = self.folder / "out"

    def ask(self, path, *more):
        command = [self.program, path, self.output, *more]
        return subprocess.run(command, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

    def test_a_drawing_that_nobody_can_read_is_never_called_whole(self):
        for page in (b"", b"1 0 0 1 0 0 cm\r\n", text_of(EXCUSE)):
            for name in ("a.ai", "a.pdf"):
                path = write_ai(self.folder / name, UNREADABLE, page)
                goals = [["--to", kind] for kind in ("cdr", "png", "jpg", "webp", "txt")]
                for goal in goals + [["--searchable"], ["--under", "1MB", "--to", "pdf"]] * (name == "a.pdf"):
                    with self.subTest(page=page[:20], name=name, goal=goal):
                        run = self.ask(path, *goal)
                        self.assertEqual((run.returncode, run.stdout), (1, ""))
                        self.assertIn(KEPT_BACK, run.stderr)
                self.assertFalse(self.output.exists() and any(self.output.iterdir()))
        bound = subprocess.run([self.program, "bind", self.output / "b.pdf", path], capture_output=True, text=True, encoding="utf-8")
        self.assertEqual(bound.returncode, 1)
        self.assertIn(KEPT_BACK, bound.stderr)

    def test_a_page_that_shows_something_is_taken_as_it_is(self):
        path = write_ai(self.folder / "a.ai", UNREADABLE, b"1 0 0 rg 10 10 50 50 re f")
        for kind in ("cdr", "png"):
            run = self.ask(path, "--to", kind)
            self.assertEqual((run.returncode, run.stderr), (0, ""))

    def told(self, run):
        self.assertEqual(run.returncode, 0, run.stderr)
        return sorted(line.strip().removeprefix("document: ") for line in run.stdout.splitlines()[1:])

    def test_a_drawing_in_its_own_words_becomes_what_its_page_would_become(self):
        words, theirs = in_both_languages()
        page = write_ai(self.folder / "page.pdf", b"", **theirs)
        by_page = self.told(self.ask(page, "--to", "cdr"))
        usual = compare(page, self.output / "page.cdr", self.folder)[0]
        self.told(self.ask(page, "--to", "png"))
        size = Image.open(self.output / "page.png").size
        sight = drawn(page)
        for name, (parts, filters) in ways_to_keep(self.folder, words).items():
            with self.subTest(name):
                path = write_ai(self.folder / f"{name}.pdf", parts, filters=filters)
                told = self.told(self.ask(path, "--to", "cdr"))
                self.assertEqual(sorted(loss.removeprefix("Over: ") for loss in told), sorted([*by_page, "lock of a layer left out"]))
                result = self.output / f"{name}.cdr"
                package = Package(result)
                self.assertEqual(own_faults(package), [])
                names = b"".join(node.data for node in package.root.all("loda"))
                package.zip.close()
                for said in ("Under", "Over", "Deep", "Secret"):
                    self.assertIn(said.encode("utf-16-le"), names)
                self.assertLess(compare(page, result, self.folder)[0], usual + 0.005)
                self.told(self.ask(path, "--to", "png"))
                seen = np.asarray(Image.open(self.output / f"{name}.png").convert("RGB")).astype(int)
                self.assertEqual((seen.shape[1], seen.shape[0]), size)
                self.assertEqual(seen.shape, sight.shape)
                self.assertLess((np.abs(seen - sight).max(axis=2) > 24).mean(), 0.01)

    def test_its_layers_stay_layers_when_it_is_bound(self):
        path = write_ai(self.folder / "own.ai", in_both_languages()[0])
        run = subprocess.run([self.program, "bind", self.folder / "bound.pdf", path], capture_output=True, text=True, encoding="utf-8")
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(layers(self.folder / "bound.pdf"), LAYERS)

    def test_a_pdf_of_it_shows_the_drawing(self):
        words, theirs = in_both_languages()
        sight = drawn(write_ai(self.folder / "page.pdf", b"", **theirs))
        ways = {"a.ai": ("--to", "pdf"), "a.pdf": ("--under", "1MB", "--to", "pdf")}
        for name, goal in ways.items():
            for page in (b"", text_of(EXCUSE)):
                with self.subTest(name=name, page=page[:20]):
                    path = write_ai(self.folder / name, words, page)
                    self.assertEqual(self.told(self.ask(path, *goal, "--overwrite")), [])
                    result = self.output / "a.pdf"
                    seen = drawn(result)
                    self.assertEqual(seen.shape, sight.shape)
                    self.assertLess((np.abs(seen - sight).max(axis=2) > 24).mean(), 0.01)
                    self.assertEqual(layers(result), LAYERS)

    def test_locked_and_hidden_layers_stay_so_in_a_cdr(self):
        path = write_ai(self.folder / "own.ai", in_both_languages()[0])
        self.assertIn("Over: lock of a layer left out", self.told(self.ask(path, "--to", "cdr")))
        [page] = self.layers_of("own.cdr")
        found = [(layer["name"], layer["seen"], layer["locked"]) for layer in page]
        self.assertEqual(found, [("Under", True, True), ("Over", True, False), ("Secret", False, False)])
        self.assertIn("Deep", [item["name"] for item in page[1]["items"]])

    def layers_of(self, name):
        art = Drawn(self.output / name)
        art.package.zip.close()
        return art.pages

    def test_locks_of_single_objects_are_told(self):
        loose = b"1 A\n" + rect(10, 10, 60, 60) + b"f\nu\n" + rect(70, 10, 120, 60) + b"f\n" + rect(130, 10, 170, 50) + b"f\nU\n0 A\n"
        free = rect(180, 10, 200, 60) + b"f\n"
        path = write_ai(self.folder / "own.ai", drawing(layer("Loose", b"0 0 0 1 0 0 0 Xa\n" + loose + free), layer("Fixed", loose, locked=1)))
        self.assertEqual(self.told(self.ask(path, "--to", "cdr")), ["Loose: lock of an object left out (2 times)"])
        self.assertEqual([layer["locked"] for layer in self.layers_of("own.cdr")[0]], [False, True])
        # Nothing can be changed by accident in a picture.
        self.assertEqual(self.told(self.ask(path, "--to", "png")), ["its layers became one picture"])

    def test_its_own_drawing_goes_before_the_same_as_a_page(self):
        words, theirs = in_both_languages()
        by_page = self.told(self.ask(write_ai(self.folder / "page.ai", UNREADABLE, **theirs), "--to", "cdr"))
        [[page]] = self.layers_of("page.cdr")
        for name in ("both.ai", "both.pdf"):
            told = self.told(self.ask(write_ai(self.folder / name, words, **theirs), "--to", "cdr", "--overwrite"))
            self.assertEqual(sorted(loss.removeprefix("Over: ") for loss in told), sorted([*by_page, "lock of a layer left out"]))
            [own] = self.layers_of("both.cdr")
            self.assertEqual([(layer["name"], layer["seen"]) for layer in own], [("Under", True), ("Over", True), ("Secret", False)])
        usual = compare(self.folder / "page.ai", self.output / "page.cdr", self.folder)[0]
        self.assertLess(compare(self.folder / "both.pdf", self.output / "both.cdr", self.folder)[0], usual + 0.005)
        # Somebody drew on the page since, or its font is missing here: what the page shows counts.
        arial = pymupdf.Font(fontfile="C:/Windows/Fonts/arial.ttf")
        setup, inside = set_text("Tidy", "NobodyHasThis-Regular", 30, (20, 120), [arial.has_glyph(ord(letter)) for letter in "Tidy"], 60)
        cases = {
            "changed": (words, theirs | {"page": theirs["page"] + b"\n0 0 1 rg 270 170 9 9 re f"}),
            "gone": (words, theirs | {"page": theirs["page"].replace(b"/Dots Do", b"")}),
            "font": (drawing(layer("Words", inside), setup=setup), {"page": b"BT 1 0 0 rg /F 30 Tf 20 120 Td (Tidy) Tj ET"}),
        }
        for name, (words, shown) in cases.items():
            with self.subTest(name):
                self.told(self.ask(write_ai(self.folder / f"{name}.ai", words, **shown), "--to", "cdr"))
                self.assertEqual([layer["name"] for layer in self.layers_of(f"{name}.cdr")[0]], [page["name"]])

    def test_old_files_and_eps_become_what_they_show(self):
        red = b"1 0 0 Xa\n" + rect(20, 20, 120, 60) + b"f\n"
        old = old_drawing(layer("Signs", red, old_text(20, 150, 20, "First line", "second"), old_text(280, 90, 12, "right", align=2)))
        paper = pymupdf.open()
        page = paper.new_page(width=300, height=200)
        page.draw_rect(pymupdf.Rect(20, 140, 120, 180), fill=(1, 0, 0), color=None)
        arial = {"fontname": "arial", "fontfile": "C:/Windows/Fonts/arial.ttf"}
        page.insert_text((20, 50), "First line", fontsize=20, **arial)
        page.insert_text((20, 80), "second", fontsize=20, **arial)
        wide = pymupdf.Font(fontfile=arial["fontfile"]).text_length("right", 12)
        page.insert_text((280 - wide, 110), "right", fontsize=12, **arial)
        paper.save(self.folder / "page.pdf")
        words, theirs = in_both_languages()
        write_ai(self.folder / "both.pdf", b"", **theirs)
        cases = {"old.ai": (old, "page.pdf"), "old.eps": (old, "page.pdf"), "of old.eps": (as_eps(old), "page.pdf"),
                 "new.eps": (as_eps(words), "both.pdf"), "dos.eps": (as_eps(words, for_dos=True), "both.pdf")}
        # How far a CDR of the page itself is from the page.
        usual = {}
        for page in ("page.pdf", "both.pdf"):
            self.told(self.ask(self.folder / page, "--to", "cdr"))
            usual[page] = compare(self.folder / page, self.output / page.replace(".pdf", ".cdr"), self.folder)[0]
        for name, (data, page) in cases.items():
            with self.subTest(name):
                path = self.folder / name
                path.write_bytes(data)
                self.output = self.folder / f"out of {name}"
                self.told(self.ask(path, "--to", "cdr"))
                share = compare(self.folder / page, self.output / f"{path.stem}.cdr", self.folder)[0]
                self.assertLess(share, usual[page] + 0.005)
                self.assertEqual(self.told(self.ask(path, "--to", "png")), ["its layers became one picture"])
        run = self.ask(self.folder / "old.ai", "--to", "txt")
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual((self.output / "old.txt").read_text(encoding="utf-8").split(), "First line second right".split())

    def test_text_stays_text_in_its_own_font_and_colour(self):
        file, said = "C:/Windows/Fonts/arial.ttf", "Tidy AVA"
        font = pymupdf.Font(fontfile=file)
        glyphs, wide = [font.has_glyph(ord(letter)) for letter in said], font.text_length(said, 30)
        for name, missing in (("ArialMT", False), ("NobodyHasThis-Regular", True)):
            setup, inside = set_text(said, name, 30, (20, 120), glyphs, wide)
            path = write_ai(self.folder / f"{name}.pdf", drawing(layer("Words", inside), setup=setup))
            told = self.told(self.ask(path, "--to", "cdr"))
            lost = [f"Words: letters of {name} drawn with Arial: the font is not on this computer"]
            self.assertEqual(told, lost if missing else [])
            paper = pymupdf.open()
            page = paper.new_page(width=300, height=200)
            page.insert_text((20, 80), said, fontsize=30, fontname="arial", fontfile=file, color=(1, 0, 0))
            paper.save(self.folder / "page.pdf")
            seen = drawn(self.folder / "page.pdf")
            self.told(self.ask(path, "--to", "png"))
            ours = np.asarray(Image.open(self.output / f"{name}.png").convert("RGB")).astype(int)
            self.assertEqual(seen.shape, ours.shape)
            self.assertLess((np.abs(seen - ours).max(axis=2) > 60).mean(), 0.004)
            self.told(self.ask(path, "--to", "txt"))
            self.assertEqual((self.output / f"{name}.txt").read_text(encoding="utf-8").strip(), said)

    def test_a_font_for_all_weights_gives_the_weight_that_is_asked(self):
        # Windows brings it along, and says its weights only in one file.
        file, said = "C:/Windows/Fonts/bahnschrift.ttf", "Tidy AVA"
        with TTFont(file) as whole:
            bold = instancer.instantiateVariableFont(whole, {"wght": 700, "wdth": 75})
        bold.save(self.folder / "bold.ttf")
        font = pymupdf.Font(fontfile=str(self.folder / "bold.ttf"))
        glyphs, wide = [font.has_glyph(ord(letter)) for letter in said], font.text_length(said, 30)
        paper = pymupdf.open()
        page = paper.new_page(width=300, height=200)
        page.insert_text((20, 80), said, fontsize=30, fontname="bold", fontfile=str(self.folder / "bold.ttf"), color=(1, 0, 0))
        paper.save(self.folder / "page.pdf")
        seen = drawn(self.folder / "page.pdf")
        for name in ("Bahnschrift-BoldCondensed", "Bahnschrift_700wght_75wdth"):
            with self.subTest(name):
                setup, inside = set_text(said, name, 30, (20, 120), glyphs, wide)
                path = write_ai(self.folder / f"{name}.pdf", drawing(layer("Words", inside), setup=setup))
                self.assertEqual(self.told(self.ask(path, "--to", "cdr")), [])
                self.told(self.ask(path, "--to", "png"))
                ours = np.asarray(Image.open(self.output / f"{name}.png").convert("RGB")).astype(int)
                self.assertEqual(seen.shape, ours.shape)
                self.assertLess((np.abs(seen - ours).max(axis=2) > 60).mean(), 0.002)
                self.told(self.ask(path, "--to", "txt"))
                self.assertEqual((self.output / f"{name}.txt").read_text(encoding="utf-8").strip(), said)
        setup, inside = set_text(said, "Bahnschrift-Heavy", 30, (20, 120), glyphs, wide)
        path = write_ai(self.folder / "heavy.pdf", drawing(layer("Words", inside), setup=setup))
        lost = "Words: letters of Bahnschrift-Heavy drawn with Arial: the font is not on this computer"
        self.assertEqual(self.told(self.ask(path, "--to", "cdr")), [lost])

    def test_what_draws_nothing_is_refused_with_a_reason(self):
        for name, data in (("newer.ai", UNREADABLE), ("nothing.ai", old_drawing())):
            with self.subTest(name):
                path = self.folder / name
                path.write_bytes(data)
                run = self.ask(path, "--to", "cdr")
                self.assertEqual(run.returncode, 1)
                self.assertIn("the drawing in this PostScript file could not be read", run.stderr)

    def test_what_breaks_off_is_shown_and_told(self):
        words, _ = in_both_languages()
        for name, share in (("half", 0.6), ("most", 0.9)):
            path = write_ai(self.folder / f"{name}.pdf", words[: int(len(words) * share)])
            told = self.told(self.ask(path, "--to", "cdr"))
            self.assertIn("the end of the drawing is missing: its data breaks off", told)

    def test_an_empty_drawing_is_empty_and_what_it_lacks_is_told(self):
        path = write_ai(self.folder / "empty.pdf", drawing(layer("One")))
        self.assertEqual(self.told(self.ask(path, "--to", "cdr")), [])
        link = b"%AI5_BeginPlace\n[ 1 0 0 1 10 10 ] 50 50 0 (gone.jpg) XG\n%AI5_EndPlace\n"
        path = write_ai(self.folder / "linked.pdf", drawing(layer("One", b"0 1 1 0 1 0 0 Xa\n", rect(0, 0, 9, 9), b"f\n", link)))
        self.assertEqual(self.told(self.ask(path, "--to", "cdr")), ["One: linked picture left out: the file holds only its name"])

    def test_damaged_and_hostile_drawings_do_no_harm(self):
        words, _ = in_both_languages()
        chance = random.Random(7)
        many = self.folder / "many"
        many.mkdir()
        for number in range(80):
            data = bytearray(words)
            for _ in range(chance.choice((1, 4, 40))):
                at = chance.randrange(len(data))
                if chance.random() < 0.5:
                    data[at] = chance.randrange(256)
                else:
                    del data[at:at + chance.randrange(60)]
            write_ai(many / f"{number}.pdf", bytes(data))
        deep = [b"u\n" * 200_000, b"q\n" * 200_000, b"*u\n" * 200_000, b"[" * 200_000, b"(" * 200_000]
        deep += [b"%AI5_BeginLayer\n1 1 1 1 0 0 1 0 79 128 255 0 50 0 Lb\n" * 100_000]
        huge = b"() 1 XG\n/DeviceCMYK XN\n[ 1 0 0 1 0 0 ] 9 9 0 Xh\n[ 1 0 0 1 0 0 ] 0 0 15000 15000 9 9 8 4 1 18 1 0 4 4 0 0\n%%BeginData: 9\nXI\nabc\n%%EndData\nXH\n"
        deep += [huge * 300, rect(-1e308, -1e308, 1e308, 1e308) + b"f\n", b"nan inf m 1e999 0 L S\n"]
        for number, inside in enumerate(deep):
            write_ai(many / f"deep-{number}.pdf", drawing(layer("One", rect(0, 0, 9, 9), b"f\n", inside)))
        for number, data in enumerate((b"%AI24_ZStandard_Data", b"%AI24_ZStandard_Data" + bytes(range(256)), b"%AI12_CompressedData123", b"")):
            write_ai(many / f"packed-{number}.pdf", data)
        run = self.ask(many, "--to", "cdr")
        self.assertIn(run.returncode, (0, 1), run.stderr[-2000:])
        self.assertNotIn("panicked", run.stderr)
        self.assertGreater(len(list(self.output.glob("*.cdr"))), 60)


if __name__ == "__main__":
    unittest.main()
