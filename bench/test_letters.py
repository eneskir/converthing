"""Letters that have to become curves, from fonts made here, compared with MuPDF's drawing of the same file.

Run: python -m unittest discover -s bench
"""

import io
import random
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.t2CharStringPen import T2CharStringPen
from fontTools.pens.ttGlyphPen import TTGlyphPen

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import test_pdf  # noqa: E402
from cdr_check import CURVE, objects, own_faults  # noqa: E402
from cdr_draw import compare  # noqa: E402
from cdr_read import Package  # noqa: E402
from patience import HANGS_AFTER  # noqa: E402


def setUpModule():
    test_pdf.setUpModule()


def ring(pen, curved):
    """A drop with a square hole, 500 wide."""
    pen.moveTo((250, 0))
    if curved == "quadratic":
        pen.qCurveTo((500, 0), (500, 350), (250, 700))
        pen.qCurveTo((0, 350), (0, 0), (250, 0))
    else:
        pen.curveTo((500, 0), (500, 350), (250, 700))
        pen.curveTo((0, 350), (0, 0), (250, 0))
    pen.closePath()
    pen.moveTo((200, 150))
    for corner in ((200, 300), (300, 300), (300, 150)):
        pen.lineTo(corner)
    pen.closePath()


def stairs(pen):
    pen.moveTo((50, 0))
    for corner in ((50, 600), (250, 600), (250, 300), (450, 300), (450, 0)):
        pen.lineTo(corner)
    pen.closePath()


def built(is_true_type):
    order = [".notdef", "g1", "g2", "g3"]
    font = FontBuilder(1000, isTTF=is_true_type)
    font.setupGlyphOrder(order)
    font.setupCharacterMap({0xF041: "g1", 0xF042: "g2", 0xF043: "g3"})
    glyphs = {}
    for name in order:
        pen = TTGlyphPen(glyphs) if is_true_type else T2CharStringPen(600, None)
        if name == "g1":
            ring(pen, "quadratic" if is_true_type else "cubic")
        elif name == "g2":
            stairs(pen)
        elif name == "g3" and is_true_type:
            pen.addComponent("g1", (0.5, 0, 0, 0.5, 0, 0))
            pen.addComponent("g2", (0.5, 0.1, -0.1, 0.5, 260, 300))
        elif name == "g3":
            stairs(pen)
        glyphs[name] = pen.glyph() if is_true_type else pen.getCharString()
    if is_true_type:
        font.setupGlyf(glyphs)
    else:
        font.setupCFF("Test", {}, glyphs, {})
    font.setupHorizontalMetrics({name: (600, 0) for name in order})
    font.setupHorizontalHeader()
    font.setupNameTable({"familyName": "Test", "styleName": "Regular"})
    font.setupOS2()
    font.setupPost()
    out = io.BytesIO()
    font.save(out)
    return out.getvalue() if is_true_type else font.font.getTableData("CFF ")


def locked(data, key):
    out = bytearray()
    for byte in data:
        out.append(byte ^ (key >> 8))
        key = ((out[-1] + key) * 52845 + 22719) & 0xFFFF
    return bytes(out)


def type1():
    """With a flat curve, a hint routine and an accented letter, which only this format writes in ways of its own."""

    def code(*steps):
        words = {"hsbw": [13], "rmoveto": [21], "hmoveto": [22], "vmoveto": [4], "rlineto": [5], "hlineto": [6], "vlineto": [7]}
        words |= {"rrcurveto": [8], "vhcurveto": [30], "hvcurveto": [31], "closepath": [9], "endchar": [14], "callsubr": [10]}
        words |= {"return": [11], "seac": [12, 6], "div": [12, 12], "callothersubr": [12, 16], "pop": [12, 17]}
        words |= {"setcurrentpoint": [12, 33], "hstem": [1]}
        out = bytearray()
        for step in steps:
            if isinstance(step, str):
                out += bytes(words[step])
            elif -107 <= step <= 107:
                out.append(step + 139)
            else:
                out += b"\xff" + step.to_bytes(4, "big", signed=True)
        return locked(bytes(4) + bytes(out), 4330)

    routines = [
        code(3, 0, "callothersubr", "pop", "pop", "setcurrentpoint", "return"),
        code(0, 1, "callothersubr", "return"),
        code(0, 2, "callothersubr", "return"),
        code("return"),
        code(0, 20, "hstem", "return"),
    ]
    flat = [100, 0, 1, "callsubr"]
    # The middle, then six points.
    for x, y in ((250, 0), (-150, 0), (50, -20), (100, 0), (100, 0), (50, 20), (100, 0)):
        flat += [x, y, "rmoveto", 2, "callsubr"]
    # The first letter names a wrong point after its flat curve (500 for 550), which other programs pass over.
    glyphs = {
        ".notdef": code(0, 600, "hsbw", "endchar"),
        "g1": code(50, 600, "hsbw", 0, "hmoveto", *flat[2:], 50, 500, 0, 0, "callsubr", 4, 1, 3, "callothersubr", "pop", "callsubr",
                   300, "vlineto", -500, "hlineto", "closepath", "endchar"),
        "g2": code(0, 600, "hsbw", 100, 200, "rmoveto", 300, 100, 100, 200, "vhcurveto", 200, 100, -100, -300, "hvcurveto", "closepath",
                   "endchar"),
        "A": code(30, 600, "hsbw", 0, "hmoveto", 500, "hlineto", -500, 2, "div", 500, "rlineto", "closepath", "endchar"),
        "acute": code(100, 300, "hsbw", 550, "vmoveto", 100, "hlineto", 50, 100, "rlineto", -100, "hlineto", "closepath", "endchar"),
        "g3": code(30, 600, "hsbw", 100, 250, 40, 65, 194, "seac"),
    }
    inner = b"dup /Private 8 dict dup begin /RD {string currentfile exch readstring pop} def /ND {def} def /NP {put} def\n"
    inner += b"/BlueValues [] def /password 5839 def /MinFeature {16 16} def /lenIV 4 def\n/Subrs %d array\n" % len(routines)
    inner += b"".join(b"dup %d %d RD %s NP\n" % (at, len(data), data) for at, data in enumerate(routines))
    inner += b"ND 2 index /CharStrings %d dict dup begin\n" % len(glyphs)
    inner += b"".join(b"/%s %d RD %s ND\n" % (name.encode(), len(data), data) for name, data in glyphs.items())
    inner += b"end end readonly put noaccess put dup /FontName get exch definefont pop mark currentfile closefile\n"
    codes = b"dup 65 /g1 put dup 66 /g2 put dup 67 /g3 put readonly def\n"
    start = b"%!PS-AdobeFont-1.0: Test\n11 dict begin /FontInfo 1 dict dup begin end readonly def /FontName /Test def\n"
    start += b"/PaintType 0 def /FontType 1 def /FontMatrix [0.001 0 0 0.001 0 0] readonly def\n"
    start += b"/Encoding 256 array 0 1 255 {1 index exch /.notdef put} for\n" + codes
    start += b"/FontBBox {0 -100 700 800} readonly def currentdict end currentfile eexec\n"
    rest = locked(b"abcd" + inner, 55665)
    return start + rest + b"\n" + b"0" * 64 + b"\ncleartomark\n", len(start), len(rest)


def fonts():
    """For each kind: the font objects and how the text ABC is written."""
    simple = "/FirstChar 65/LastChar 67/Widths [600 600 600]/FontDescriptor 7 0 R"
    about = "<</Type/FontDescriptor/FontName/Test/Flags 4/FontBBox [0 -100 700 800]/ItalicAngle 0/Ascent 800/Descent -100/CapHeight 700/StemV 80"
    names = "/Encoding <</Differences [65/g1/g2/g3]>>"
    large = "<</Type/Font/Subtype/Type0/BaseFont/Test/Encoding/Identity-H/DescendantFonts [9 0 R]>>"
    inner = "<</Type/Font/Subtype/CIDFontType2/BaseFont/Test/CIDSystemInfo <</Registry(Adobe)/Ordering(Identity)/Supplement 0>>/DW 600"
    true_type, compact = built(True), built(False)
    old, first, second = type1()
    return {
        "TrueType": (f"<</Type/Font/Subtype/TrueType/BaseFont/Test{simple}>>", f"{about}/FontFile2 8 0 R>>", "", true_type, "null", "(ABC)"),
        "TrueType, two bytes": (large, f"{about}/FontFile2 8 0 R>>", "", true_type, f"{inner}/FontDescriptor 7 0 R/CIDToGIDMap/Identity>>",
                                "<000100020003>"),
        "compact": (f"<</Type/Font/Subtype/Type1/BaseFont/Test{simple}{names}>>", f"{about}/FontFile3 8 0 R>>", "/Subtype/Type1C", compact,
                    "null", "(ABC)"),
        "Type 1": (f"<</Type/Font/Subtype/Type1/BaseFont/Test{simple}>>", f"{about}/FontFile 8 0 R>>",
                   f"/Length1 {first}/Length2 {second}/Length3 77", old, "null", "(ABC)"),
    }


def pdf(font, content):
    outer, about, settings, program, inner, _ = font
    shading = "<</ShadingType 2/ColorSpace/DeviceRGB/Coords [0 0 200 0]/Extend [true true]/Function <</FunctionType 2/Domain [0 1]/C0 [1 0 0]/C1 [0 0 1]/N 1>>>>"
    parts = [
        "<</Type/Catalog/Pages 2 0 R>>",
        "<</Type/Pages/Kids [3 0 R]/Count 1/MediaBox [0 0 200 100]>>",
        f"<</Type/Page/Parent 2 0 R/Contents 4 0 R/Resources <</Font <</F 5 0 R>>/Pattern <</P 6 0 R>>/Shading <</S {shading}>>>>>>",
        f"<</Length {len(content)}>> stream\n{content}\nendstream",
        outer,
        f"<</Type/Pattern/PatternType 2/Shading {shading}>>",
        about,
        f"<</Length {len(program)}{settings}>> stream\n".encode() + program + b"\nendstream",
        inner,
    ]
    parts = [part if isinstance(part, bytes) else part.encode() for part in parts]
    body = b"".join(b"%d 0 obj %s endobj\n" % (number, part) for number, part in enumerate(parts, 1))
    return b"%PDF-1.6\n" + body + b"trailer <</Root 1 0 R>>\n"


class Letters(unittest.TestCase):
    def test_curves_look_like_the_letters(self):
        for kind, font in fonts().items():
            text = font[-1]
            pages = {
                "letters the file does not name written as curves": f"BT /F 80 Tf 15 25 Td 0 .3 .6 rg {text} Tj ET",
                "text with a gradient written as curves": f"/Pattern cs /P scn BT /F 80 Tf 15 25 Td {text} Tj ET",
                "nothing lost": f"q BT /F 80 Tf 7 Tr 15 25 Td {text} Tj ET /S sh Q",
            }
            for loss, content in pages.items():
                with self.subTest(kind, loss=loss), tempfile.TemporaryDirectory() as folder:
                    source = Path(folder) / "letters.pdf"
                    source.write_bytes(pdf(font, content))
                    command = [str(test_pdf.CONVERTER), str(source), folder]
                    done = subprocess.run(command, check=True, capture_output=True, text=True, encoding="utf-8")
                    self.assertIn(loss, done.stdout)
                    package = Package(Path(folder) / "letters.cdr")
                    self.assertEqual(own_faults(package), [])
                    package.zip.close()
                    [share] = compare(source, Path(folder) / "letters.cdr", Path(folder))
                    self.assertLess(share, 0.005)

    def test_all_text_becomes_curves_when_asked(self):
        for kind, font in fonts().items():
            text = font[-1]
            contents = {
                "plain": f"BT /F 80 Tf 15 25 Td 0 .3 .6 rg {text} Tj ET",
                "outlined": f"BT /F 80 Tf 1 Tr 4 w 1 0 0 RG 15 25 Td {text} Tj ET",
                "filled and outlined": f"BT /F 40 Tf 2 Tr 3 w 0 0 1 RG 1 1 0 rg 1.4 .3 -.2 1 25 35 Tm {text} Tj ET",
                "in pieces": f"BT /F 40 Tf .5 g 15 25 Td [{text} -300 {text}] TJ ET",
            }
            for look, content in contents.items():
                with self.subTest(kind, look=look), tempfile.TemporaryDirectory() as folder:
                    source = Path(folder) / "letters.pdf"
                    source.write_bytes(pdf(font, content))
                    command = [str(test_pdf.CONVERTER), str(source), folder, "--text-as-curves"]
                    done = subprocess.run(command, check=True, capture_output=True, text=True, encoding="utf-8")
                    self.assertIn("nothing lost", done.stdout)
                    package = Package(Path(folder) / "letters.cdr")
                    self.assertEqual(own_faults(package), [])
                    self.assertEqual({kind for _, kind, _ in objects(package)}, {CURVE})
                    package.zip.close()
                    [share] = compare(source, Path(folder) / "letters.cdr", Path(folder))
                    self.assertLess(share, 0.005)

    def test_text_whose_font_is_missing_stays_text(self):
        with tempfile.TemporaryDirectory() as folder:
            source = Path(folder) / "letters.pdf"
            missing = "<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>", "null", "", b"", "null", "(ABC)"
            source.write_bytes(pdf(missing, "BT /F 80 Tf 15 25 Td (ABC) Tj ET"))
            command = [str(test_pdf.CONVERTER), str(source), folder, "--text-as-curves"]
            done = subprocess.run(command, check=True, capture_output=True, text=True, encoding="utf-8")
            self.assertIn("text left as text: the file does not bring its font along", done.stdout)

    def test_damaged_fonts_never_stop_the_others(self):
        random.seed(5)
        with tempfile.TemporaryDirectory() as folder:
            sources, results = Path(folder) / "in", Path(folder) / "out"
            sources.mkdir()
            count = 0
            for font in fonts().values():
                whole = pdf(font, f"BT /F 80 Tf 15 25 Td {font[-1]} Tj ET")
                start, length = whole.index(font[3]), len(font[3])
                for _ in range(120):
                    data = bytearray(whole)
                    for _ in range(random.randint(1, 6)):
                        data[start + random.randrange(length)] = random.choice((0, 1, 127, 128, 255, random.randrange(256)))
                    (sources / f"{count}.pdf").write_bytes(data)
                    count += 1
            done = subprocess.run([str(test_pdf.CONVERTER), str(sources), str(results)], capture_output=True, timeout=HANGS_AFTER)
            self.assertNotIn(b"panicked", done.stderr)
            self.assertEqual(len(list(results.glob("*.cdr"))), count, done.stderr[-500:])


if __name__ == "__main__":
    unittest.main()
