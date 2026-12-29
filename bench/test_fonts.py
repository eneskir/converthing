"""Fonts go into WOFF and come back byte for byte, are taken out of WOFF2, and are shown on a sheet. fontTools, which writes and
reads all of these kinds, makes the samples and checks the results; its fonts are drawn by hand here.

Needs fontTools and brotli for Python, and Windows for its fonts, of which none is kept.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
With SUBTITLES_TABLE=<file> how large the results are is written there.
"""
import io
import os
import random
import struct
import subprocess
import sys
import tempfile
import unittest
import zlib
from pathlib import Path

import numpy as np
import pymupdf
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.pens.t2CharStringPen import T2CharStringPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTCollection, TTFont, newTable
from PIL import Image

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

WINDOWS = Path(os.environ.get("SystemRoot", "C:/Windows")) / "Fonts"
OF_WINDOWS = ("arial.ttf", "times.ttf", "consola.ttf", "verdana.ttf", "comic.ttf", "webdings.ttf", "bahnschrift.ttf", "seguiemj.ttf")
LETTERS = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789ÇĞİÖŞÜçğıöşü"


def drawn(has_curves: bool, family: str = "Örnek Yazı") -> bytes:
    """A font whose letters are steps and holes, each another one."""
    names = [".notdef", "space", "accent", *(f"g{ord(letter):04X}" for letter in LETTERS)]
    builder = FontBuilder(1000, isTTF=not has_curves)
    builder.setupGlyphOrder(names)
    builder.setupCharacterMap({32: "space"} | {ord(letter): f"g{ord(letter):04X}" for letter in LETTERS} | {0x301: "accent"})
    made = {f"g{ord(letter):04X}": plain for letter, plain in zip("ÇĞİÖŞÜçğıöşü", "CGIOSUcgiosu")}
    glyphs, widths = {}, {}
    for number, name in enumerate(names):
        width = 400 + number * 7
        pen = T2CharStringPen(width, None) if has_curves else TTGlyphPen(glyphs)
        if name in made and not has_curves:
            pen.addComponent(f"g{ord(made[name]):04X}", (1, 0, 0, 1, 0, 0))
            pen.addComponent("accent", (0.5, 0, 0, 0.5, 30, 400))
        elif name != "space":
            step = 60 + number * 5
            pen.moveTo((50, 0))
            pen.lineTo((50, 700))
            if has_curves:
                pen.curveTo((120, 760), (200, 760), (250, 700))
            else:
                pen.qCurveTo((200, 760), (250, 700))
            pen.lineTo((50 + step, 0))
            pen.closePath()
        glyphs[name] = pen.getCharString() if has_curves else pen.glyph()
        widths[name] = (width, 50)
    if has_curves:
        builder.setupCFF("OrnekYazi", {"FullName": "Ornek Yazi"}, glyphs, {})
    else:
        builder.setupGlyf(glyphs)
    builder.setupHorizontalMetrics(widths)
    builder.setupHorizontalHeader(ascent=800, descent=-200)
    builder.setupNameTable({"familyName": family, "styleName": "Regular", "fullName": family, "psName": "OrnekYazi"})
    builder.setupOS2(sTypoAscender=800, usWinAscent=800, usWinDescent=200)
    builder.setupPost()
    out = io.BytesIO()
    builder.save(out)
    return out.getvalue()


def tables(data: bytes) -> dict[str, tuple[int, bytes]]:
    """The tables of a font after its own directory, with the sums that it tells of them."""
    count = struct.unpack(">H", data[4:6])[0]
    found = {}
    for at in range(count):
        tag, told, place, length = struct.unpack(">4sIII", data[12 + at * 16:28 + at * 16])
        found[tag.decode()] = told, data[place:place + length]
    return found


def total(data: bytes) -> int:
    data += b"\0" * (-len(data) % 4)
    return sum(struct.unpack(f">{len(data) // 4}I", data)) & 0xFFFFFFFF


def outlines(font: TTFont) -> dict[str, list]:
    glyphs = font.getGlyphSet()
    found = {}
    for name in font.getGlyphOrder():
        pen = DecomposingRecordingPen(glyphs)
        glyphs[name].draw(pen)
        found[name] = pen.value
    return found


class Fonts(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()

    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def ask(self, *words: object) -> subprocess.CompletedProcess[str]:
        return subprocess.run([self.program, *map(str, words)], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

    def convert(self, source: bytes, name: str, to: str) -> tuple[bytes, str]:
        path = self.folder / name
        path.write_bytes(source)
        run = self.ask(path, self.folder / "out", "--to", to, "--overwrite")
        self.assertEqual(run.returncode, 0, f"{name} to {to}: {run.stderr}")
        return (self.folder / "out" / f"{path.stem}.{to}").read_bytes(), run.stdout

    def tell(self, *words: str) -> None:
        if table := os.environ.get("SUBTITLES_TABLE"):
            with open(table, "a", encoding="utf-8") as file:
                file.write("\t".join(words) + "\n")

    def fonts(self) -> dict[str, bytes]:
        found = {"drawn.ttf": drawn(False), "drawn.otf": drawn(True)}
        return found | {name: (WINDOWS / name).read_bytes() for name in OF_WINDOWS if (WINDOWS / name).exists()}

    def test_a_font_comes_back_byte_for_byte(self) -> None:
        ours = theirs = 0
        for name, source in self.fonts().items():
            with self.subTest(name):
                packed, said = self.convert(source, name, "woff")
                self.assertIn("nothing lost", said) if "DSIG" not in tables(source) else None
                back, _ = self.convert(packed, "back.woff", name[-3:])
                self.assertEqual(back, source)
                # As browsers check it.
                self.assertEqual(struct.unpack(">4s", packed[:4])[0], b"wOFF")
                self.assertEqual(struct.unpack(">I", packed[8:12])[0], len(packed))
                self.assertEqual(struct.unpack(">I", packed[16:20])[0], len(source))
                font = TTFont(io.BytesIO(packed), checkChecksums=2)
                self.assertEqual(font.flavor, "woff")
                for tag, (_, table) in tables(source).items():
                    self.assertEqual(font.reader[tag], table, tag)
                other = TTFont(io.BytesIO(source), recalcTimestamp=False, recalcBBoxes=False)
                other.flavor = "woff"
                out = io.BytesIO()
                other.save(out, reorderTables=None)
                ours, theirs = ours + len(packed), theirs + len(out.getvalue())
                self.assertLessEqual(len(packed), len(out.getvalue()))
        self.tell("WOFF bytes", f"ours {ours}", f"fontTools with zlib {theirs}", f"{100 - ours * 100 / theirs:.2f} % less")

    def test_woff2_is_unpacked(self) -> None:
        for name, source in self.fonts().items():
            with self.subTest(name):
                font = TTFont(io.BytesIO(source), recalcTimestamp=False, recalcBBoxes=False)
                font.flavor = "woff2"
                out = io.BytesIO()
                font.save(out)
                expected = TTFont(io.BytesIO(out.getvalue()))
                back, _ = self.convert(out.getvalue(), "packed.woff2", name[-3:])
                found = TTFont(io.BytesIO(back), checkChecksums=2)
                own = tables(back)
                self.assertEqual(total(back), 0xB1B0AFBA)
                for tag, (told, table) in own.items():
                    if tag != "head":
                        self.assertEqual(told, total(table), tag)
                self.assertEqual(set(own), set(tables(source)) - {"DSIG"})
                for tag in set(own) - {"glyf", "loca", "head", "hmtx"}:
                    self.assertEqual(own[tag][1], expected.reader[tag], tag)
                self.assertEqual(found["hmtx"].metrics, expected["hmtx"].metrics)
                self.assertEqual(outlines(found), outlines(TTFont(io.BytesIO(source))))
                # And from there into WOFF, for browsers that are too old.
                packed, _ = self.convert(out.getvalue(), "packed.woff2", "woff")
                self.assertEqual({tag: TTFont(io.BytesIO(packed)).reader[tag] for tag in own}, {tag: table for tag, (_, table) in own.items()})

    def test_every_way_that_brotli_packs_is_read(self) -> None:
        import brotli
        source = drawn(False)
        random_ = random.Random(4)
        words = b" the of and to in is you that it he for was on are as with his they at be this from I have or by one had not but what all".split()
        text = b" ".join(random_.choice(words) for _ in range(60_000))
        noise = random_.randbytes(90_000)
        for quality in range(12):
            for window in (10, 16, 22, 24):
                font = TTFont(io.BytesIO(source))
                font["TEST"] = newTable("TEST")
                font["TEST"].data = (text[:70_000], noise, b"\0" * 300_000, text + noise[:999] + text)[(quality + window) % 4]
                keep = brotli.compress
                try:
                    brotli.compress = lambda data, mode=brotli.MODE_FONT, **_: keep(data, mode=mode if quality % 2 else brotli.MODE_TEXT, quality=quality, lgwin=window)
                    font.flavor = "woff2"
                    out = io.BytesIO()
                    font.save(out)
                finally:
                    brotli.compress = keep
                back, _ = self.convert(out.getvalue(), "a.woff2", "ttf")
                self.assertEqual(tables(back)["TEST"][1], font["TEST"].data, f"{quality} {window}")

    def test_the_first_font_of_a_collection(self) -> None:
        collection = TTCollection()
        collection.fonts = [TTFont(io.BytesIO(drawn(False, name))) for name in ("Bir", "İki")]
        out = io.BytesIO()
        collection.save(out)
        packed, said = self.convert(out.getvalue(), "two.ttc", "woff")
        self.assertIn("only the first of the 2 fonts in the file is there", said)
        self.assertEqual(TTFont(io.BytesIO(packed))["name"].getDebugName(1), "Bir")

    def test_wrong_outlines_are_refused(self) -> None:
        packed, _ = self.convert(drawn(True), "a.otf", "woff")
        (self.folder / "a.woff").write_bytes(packed)
        run = self.ask(self.folder / "a.woff", self.folder / "out", "--to", "ttf")
        self.assertNotEqual(run.returncode, 0)
        self.assertIn("the outlines of this font are those of a OTF font, so choose that".replace("a OTF", "an OTF") if "an OTF" in run.stderr else "OTF font", run.stderr)

    def test_a_sheet_shows_the_letters(self) -> None:
        for name, source in (("drawn.ttf", drawn(False)), ("drawn.otf", drawn(True)), ("drawn.woff", self.convert(drawn(False), "x.ttf", "woff")[0])):
            with self.subTest(name):
                data, _ = self.convert(source, name, "pdf")
                document = pymupdf.open(stream=data)
                text = "".join(page.get_text() for page in document)
                self.assertIn(f"{len(LETTERS) + 1} letters", text)
                for letter in LETTERS:
                    self.assertIn(f"{ord(letter):04X}\n", text)
                data, _ = self.convert(source, name, "png")
                picture = np.asarray(Image.open(io.BytesIO(data)).convert("L"))
                self.assertEqual(picture.shape[1], 1785)
                self.assertTrue(0.02 < (picture < 128).mean() < 0.4)
                # Nothing runs over the edge.
                self.assertTrue((picture[:, :100] == 255).all() and (picture[:, -100:] == 255).all())

    def test_large_fonts_take_several_pages(self) -> None:
        if not (WINDOWS / "arial.ttf").exists():
            self.skipTest("no Arial here")
        data, said = self.convert((WINDOWS / "arial.ttf").read_bytes(), "a.ttf", "pdf")
        document = pymupdf.open(stream=data)
        self.assertGreater(document.page_count, 20)
        self.assertLess(len(data), 6 << 20)
        for page in document:
            self.assertTrue(all(block[3] <= page.rect.height - 30 for block in page.get_text("blocks")))
        data, said = self.convert((WINDOWS / "arial.ttf").read_bytes(), "a.ttf", "png")
        self.assertIn("of its letters did not find room", said)

    def test_broken_fonts_are_refused(self) -> None:
        random_ = random.Random(9)
        source = drawn(False)
        two = TTFont(io.BytesIO(source))
        two.flavor = "woff2"
        out = io.BytesIO()
        two.save(out)
        for name, data in (("a.ttf", source), ("a.woff", self.convert(source, "x.ttf", "woff")[0]), ("a.woff2", out.getvalue())):
            for turn in range(24):
                broken = bytearray(data[:random_.randrange(4, len(data))] if turn % 3 == 0 else data)
                for _ in range(turn % 5 + 1):
                    broken[random_.randrange(4, len(broken)) if turn % 2 else random_.randrange(4, min(len(broken), 300))] = random_.randrange(256)
                (self.folder / name).write_bytes(broken)
                for to in ("pdf", "woff" if name != "a.woff" else "ttf"):
                    run = self.ask(self.folder / name, self.folder / "out", "--to", to, "--overwrite")
                    self.assertNotEqual(run.returncode, PANIC, run.stderr)
                    self.assertIn(run.returncode, (0, 1), run.stderr)
        # A small file that says it is a huge one.
        bomb = zlib.compress(b"\0" * 50_000_000, 9)
        head = struct.pack(">4sIIHHIHHIIIII", b"wOFF", 0x10000, 64 + len(bomb), 1, 0, 28 + 50_000_000, 1, 0, 0, 0, 0, 0, 0)
        (self.folder / "a.woff").write_bytes(head + struct.pack(">4sIIII", b"glyf", 64, len(bomb), 0xFFFFFFF0, 0) + bomb)
        run = self.ask(self.folder / "a.woff", self.folder / "out", "--to", "ttf", "--overwrite")
        self.assertEqual(run.returncode, 1, run.stderr)
        self.assertNotEqual(run.returncode, PANIC, run.stderr)


if __name__ == "__main__":
    unittest.main()
