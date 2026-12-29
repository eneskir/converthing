"""Rare parts of PDF: each file made here has to look as MuPDF draws it, or the report has to name what is different.

Run: python -m unittest discover -s bench
"""

import io
import struct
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
import test_pdf  # noqa: E402
from cdr_check import own_faults, pixels  # noqa: E402
from cdr_draw import compare  # noqa: E402
from cdr_read import Package  # noqa: E402
from patience import HANGS_AFTER  # noqa: E402

BLEED = "/MediaBox [-10 -10 210 110]/TrimBox [0 0 200 100]"
FADE = "/Function <</FunctionType 2/Domain [0 1]/C0 [1 0 0]/C1 [0 0 1]/N 1>>"
ROUND = f"<</ShadingType 3/ColorSpace/DeviceRGB/Coords [100 50 0 100 50 400]/Extend [true true] {FADE}>>"
SMALL_ROUND = f"<</ShadingType 3/ColorSpace/DeviceRGB/Coords [100 50 0 100 50 40]/Background [0 1 0] {FADE}>>"
ACROSS = f"/ShadingType 2/ColorSpace/DeviceRGB/Coords [0 0 200 0]/Extend [true true] {FADE}"
MODES = "/ExtGState <</M <</BM/Multiply>>/H <</ca .5>> >>"
PICTURE = "/Type/XObject/Subtype/Image/BitsPerComponent 8/ColorSpace"
PLACED = "q 100 0 0 50 50 25 cm /X Do Q"
STAR = "100 95 m 128 10 l 55 62 l 145 62 l 72 10 l h"
ALL = "/Pattern cs /P scn 0 0 200 100 re f"

AS_PICTURE = "gradient of a kind that CorelDRAW does not have written as a picture"
BREAKS_OFF = "part of a picture is missing: its data breaks off"
SHAPE = "outline with a gradient or pattern written as a filled shape"


def setUpModule():
    test_pdf.setUpModule()


def pattern(shading):
    return f"/Pattern <</P <</PatternType 2/Shading {shading}>> >>"


def stream(entries, data):
    data = data.encode("latin-1") if isinstance(data, str) else data
    return f"<<{entries}/Length {len(data)}>> stream\n".encode() + data + b"\nendstream"


def form(entries, content):
    return stream(f"/Type/XObject/Subtype/Form/BBox [0 0 200 100]{entries}", content)


def tile(side, step, content):
    return stream(f"/PatternType 1/PaintType 1/TilingType 1/BBox [0 0 {side} {side}]/XStep {step}/YStep {step}/Resources <<>>", content)


def pdf(content, resources="", objects=(), page="/MediaBox [0 0 200 100]"):
    """One page. `objects` get the numbers from 5 on."""
    parts = [
        b"<</Type/Catalog/Pages 2 0 R>>",
        b"<</Type/Pages/Kids [3 0 R]/Count 1>>",
        f"<</Type/Page/Parent 2 0 R/Contents 4 0 R {page}/Resources <<{resources}>> >>".encode(),
        stream("", content),
        *(part.encode() if isinstance(part, str) else part for part in objects),
    ]
    body = b"".join(b"%d 0 obj %s endobj\n" % (number, part) for number, part in enumerate(parts, 1))
    return b"%PDF-1.6\n" + body + b"trailer <</Root 1 0 R>>\n"


def mesh(kind, corners, more="", function=""):
    """A shading of 200 by 100. `corners`: for each part a flag or None, its points and its colours, all from 0 to 1."""
    data = b""
    for flag, points, colors in corners:
        data += b"" if flag is None else bytes([flag])
        data += b"".join(struct.pack(">HH", *(round(part * 65535) for part in point)) for point in points)
        data += bytes(round(part * 255) for color in colors for part in color)
    ranges = "0 1" if function else "0 1 0 1 0 1"
    entries = f"/ShadingType {kind}/ColorSpace/DeviceRGB/BitsPerCoordinate 16/BitsPerComponent 8/BitsPerFlag 8/Decode [0 200 0 100 {ranges}]"
    return pdf("/S sh", "/Shading <</S 5 0 R>>", [stream(entries + more + function, data)])


RED, GREEN, BLUE, YELLOW = (1, 0, 0), (0, 1, 0), (0, 0, 1), (1, 1, 0)
# Once around a patch with bent sides, from its lower left corner.
AROUND = [(0.1, 0.1), (0, 0.4), (0.3, 0.6), (0.1, 0.9), (0.2, 1), (0.4, 0.8), (0.5, 0.9), (0.6, 0.6), (0.4, 0.4), (0.5, 0.1), (0.4, 0), (0.2, 0.2)]
# The rest of one that shares the side from (.5, .9) to (.5, .1).
NEXT = [(0.6, 0.2), (0.8, 0), (0.9, 0.1), (1, 0.4), (0.8, 0.6), (0.9, 0.9), (0.8, 1), (0.6, 0.8)]
INNER = [(0.2, 0.4), (0.25, 0.7), (0.4, 0.6), (0.4, 0.3)]
AS_MESH = ["gradient mesh written as a picture"]

# Name: the file, and what its report says.
SAME = {
    "bleed": (pdf("/Pattern cs /P scn -10 -10 220 120 re f", pattern(ROUND.replace("[100 50 0", "[60 50 0")), page=BLEED), [AS_PICTURE]),
    "round outline": (pdf("/Pattern CS /P SCN 12 w 40 20 120 60 re S", pattern(ROUND)), [SHAPE]),
    "curved outline": (pdf("/Pattern CS /P SCN 9 w 30 20 m 30 120 170 120 170 20 c S", pattern(f"<<{ACROSS}>>")), [SHAPE]),
    "background": (pdf(ALL, pattern(SMALL_ROUND)), []),
    "rings turned and pulled": (pdf("q .9 .5 -.2 .6 20 -20 cm /S sh Q", f"/Shading <</S {ROUND.replace('400]', '70]')}>>"), []),
    "rings from the outside": (pdf(ALL, pattern(ROUND.replace("50 0 100 50 400", "50 70 100 50 20"))), []),
    "rings with a hole": (pdf(ALL, pattern(SMALL_ROUND.replace("50 0", "50 15"))), [AS_PICTURE]),
    "box of a shading": (pdf("/S sh", f"/Shading <</S <<{ACROSS}/BBox [50 20 150 80]>> >>"), []),
    "short gradient": (pdf("/S sh", f"/Shading <</S <</ShadingType 2/ColorSpace/DeviceRGB/Coords [60 0 140 40] {FADE}>> >>"), []),
    "group apart": (
        pdf("0 1 1 rg 0 0 200 100 re f /X Do", "/XObject <</X 5 0 R>>",
            [form(f"/Group <</S/Transparency/I true>>/Resources <<{MODES}>>", "/M gs 1 1 0 rg 50 20 100 60 re f")]),
        [],
    ),
    "opacity of a group of one colour": (
        # The second box runs the other way round and has a hole; the third touches nothing. The last two are one object, each its own way.
        pdf("/H gs /X Do", f"/XObject <</X 5 0 R>>{MODES}", [form(
            "/Group <</S/Transparency>>",
            "0 0 1 rg 20 20 80 60 re f 60 10 m 60 70 l 140 70 l 140 10 l h 110 30 m 130 30 l 130 50 l 110 50 l f 160 20 20 60 re f 30 70 20 25 re 60 95 m 80 95 l 80 60 l 60 60 l h f",
        )]),
        ["objects of one colour joined into one, so that they do not show through each other"],
    ),
    "stamp": (
        pdf(".9 g 0 0 200 100 re f", "", [
            "<</Type/Annot/Subtype/Stamp/Rect [50 20 150 80]/F 4/AP <</N 6 0 R>> >>", form("", "1 0 0 rg 0 0 200 100 re f"),
        ], page="/MediaBox [0 0 200 100]/Annots [5 0 R]"),
        [],
    ),
    "matte": (
        pdf(PLACED, "/XObject <</X 5 0 R>>", [
            stream(f"{PICTURE}/DeviceRGB/Width 1/Height 1/SMask 6 0 R", bytes([128, 0, 0])),
            stream(f"{PICTURE}/DeviceGray/Width 1/Height 1/Matte [0 0 0]", bytes([128])),
        ]),
        [],
    ),
    "picture that breaks off": (
        pdf(PLACED, "/XObject <</X 5 0 R>>", [stream(f"{PICTURE}/DeviceRGB/Width 10/Height 10", bytes([255, 200, 0] * 30))]),
        [BREAKS_OFF],
    ),
    "tiles on each other": (pdf(ALL, "/Pattern <</P 5 0 R>>", [tile(40, 20, "1 0 0 rg 24 24 12 12 re f 0 0 1 rg 2 2 6 6 re f")]), []),
    "very many tiles on each other": (
        pdf(ALL, "/Pattern <</P 5 0 R>>", [tile(10, 5, "0 .6 0 rg 5 5 5 5 re f")]), ["pattern fill written as a picture"],
    ),
    "clip on itself around one object": (pdf(f"{STAR} W n 1 0 0 rg 0 0 200 100 re f"), []),
    "free triangles": (
        mesh(4, [(0, [(0.1, 0.1)], [RED]), (0, [(0.5, 0.9)], [GREEN]), (0, [(0.6, 0.2)], [BLUE]), (1, [(0.9, 0.8)], [YELLOW]), (2, [(0.9, 0.1)], [RED])]),
        AS_MESH,
    ),
    "rows of triangles": (
        mesh(5, [(None, [(x, y + x / 9)], [(x, y, 1 - x)]) for y in (0.1, 0.4, 0.8) for x in (0.1, 0.4, 0.6, 0.9)], "/VerticesPerRow 4"), AS_MESH,
    ),
    "patches": (mesh(6, [(0, AROUND, [RED, GREEN, BLUE, YELLOW]), (2, NEXT, [RED, GREEN])]), AS_MESH),
    "patches with inner points": (mesh(7, [(0, AROUND + INNER, [RED, GREEN, BLUE, YELLOW])]), AS_MESH),
    "patches with a function": (mesh(6, [(0, AROUND, [(0,), (1,), (0.5,), (0.2,)])], function=FADE), AS_MESH),
    "far box": (pdf("/Pattern cs /P scn -9000000 -9000000 18000000 18000000 re f", pattern(f"<<{ACROSS}>>")), []),
}

CHAIN = [form(f"/Resources <</XObject <</X {number} 0 R>> >>", "/X Do") for number in range(6, 32)] + [form("", "50 20 100 60 re f")]
NAMED = {
    "knockout": (
        pdf("/X Do", "/XObject <</X 5 0 R>>",
            [form(f"/Group <</S/Transparency/K true>>/Resources <<{MODES}>>", "/H gs 1 0 0 rg 20 20 99 60 re f 0 0 1 rg 70 20 99 60 re f")]),
        "group whose objects do not show through each other: they do now",
    ),
    "deep": (pdf("/X Do", "/XObject <</X 5 0 R>>", CHAIN), "object inside too many others left out"),
    "dash phase": (pdf("10 w [40 30] 20 d 0 50 m 200 50 l S"), "dashes of an outline start at another place"),
    "many dashes": (pdf(f"2 w [{'20 4 ' * 6}] 0 d 0 50 m 200 50 l S"), "dashes of an outline only about as long"),
    "hard edge": (
        pdf("/S sh", "/Shading <</S <</ShadingType 2/ColorSpace/DeviceGray/Coords [0 0 200 0]/Function <</FunctionType 3/Domain [0 1]"
            "/Bounds [.334]/Encode [0 0 1 1]/Functions [6 0 R 6 0 R]>> >> >>", ["null", "<</FunctionType 2/Domain [0 1]/N 1>>"]),
        "hard edge inside a gradient moved to a whole percent of its length",
    ),
    "comment": (
        pdf("0 0 9 9 re f", "", ["<</Type/Annot/Subtype/Highlight/Rect [50 20 150 80]/AP <</N 6 0 R>> >>", form("", "0 0 200 100 re f")],
            page="/MediaBox [0 0 200 100]/Annots [5 0 R]"),
        "comment left out",
    ),
    "drawn letters": (
        pdf("BT /F 40 Tf 20 20 Td (AAA) Tj ET", "/Font <</F 5 0 R>>", [
            "<</Type/Font/Subtype/Type3/FontBBox [0 0 1000 1000]/FontMatrix [.001 0 0 .001 0 0]/CharProcs <</A 6 0 R>>"
            "/Encoding <</Differences [65/A]>>/FirstChar 65/LastChar 65/Widths [1000]>>",
            stream("", "1000 0 0 0 800 800 d1 0 0 800 800 re f"),
        ]),
        "letters that the file draws itself written as objects",
    ),
    "clip on itself": (
        pdf(f"{STAR} W n 1 0 0 rg 0 0 200 50 re f 0 0 1 rg 0 50 200 50 re f"),
        "clipping path that lies on itself shows holes there",
    ),
}


class Looking(unittest.TestCase):
    def test_jpeg_2000_pictures_are_read_as_other_programs_read_them(self):
        """Pillow's reader, OpenJPEG, is the measure."""
        across, down = np.meshgrid(np.arange(131), np.arange(97))
        waves = [np.sin(across / 9) * 90 + 128, down * 2.5, (across + down) % 97 * 2.5, (across // 9 + down // 7) % 3 * 120]
        four = np.stack(waves, axis=2).astype(np.uint8)
        rgb = Image.fromarray(four[:, :, :3])
        lossy = {"irreversible": True, "quality_mode": "rates", "quality_layers": [40, 12, 4]}
        small = {"tile_size": (64, 50), "precinct_size": (32, 32), "codeblock_size": (16, 8)}
        kinds = {
            "exact": (rgb, {}, "/ColorSpace/DeviceRGB"),
            "grey": (rgb.convert("L"), lossy, "/ColorSpace/DeviceGray"),
            "16 bits": (Image.fromarray(four[:, :, 0].astype(np.uint16) * 257), {}, "/ColorSpace/DeviceGray"),
            "own colours": (rgb, lossy | {"mct": 1}, ""),
            "without a file around it": (rgb, {"no_jp2": True}, "/ColorSpace/DeviceRGB"),
            "tiles that start outside": (rgb, {"offset": (7, 5), "tile_offset": (3, 2), "tile_size": (61, 47)}, ""),
            "opacity inside": (Image.fromarray(four, "RGBA"), {}, "/SMaskInData 1"),
            **{order: (rgb, lossy | small | {"progression": order}, "") for order in ("LRCP", "RLCP", "RPCL", "PCRL", "CPRL")},
        }
        for name, (picture, saving, space) in kinds.items():
            with self.subTest(name), tempfile.TemporaryDirectory() as folder:
                packed = io.BytesIO()
                picture.save(packed, "JPEG2000", **saving)
                theirs = Image.open(packed)
                (width, height), theirs = theirs.size, np.asarray(theirs).astype(int)
                entries = f"/Subtype/Image/Width {width}/Height {height}{space}/Filter/JPXDecode"
                source = Path(folder) / "picture.pdf"
                source.write_bytes(pdf("200 0 0 100 0 0 cm /I Do", "/XObject <</I 5 0 R>>", [stream(entries, packed.getvalue())]))
                done = subprocess.run([str(test_pdf.CONVERTER), str(source), folder], check=True, capture_output=True, text=True, encoding="utf-8")
                self.assertIn("nothing lost", done.stdout)
                package = Package(Path(folder) / "picture.cdr")
                [(width, height, channels, row, data), *more] = [part for chunk in package.root.all("bmp ") for part in pixels(chunk.data)]
                package.zip.close()
                self.assertEqual(len(more), int(name == "opacity inside"))
                rows = np.frombuffer(data, np.uint8).reshape(height, row)[::-1, : width * channels].reshape(height, width, channels)
                if theirs.ndim == 2:
                    theirs = theirs // 257 if name == "16 bits" else theirs
                    ours = 255 - rows[:, :, 3].astype(int)
                else:
                    ours, theirs = rows[:, :, ::-1].astype(int), theirs[:, :, :3]
                self.assertLessEqual(np.abs(ours - theirs).max(), 1)

    def convert(self, data, folder):
        source = Path(folder) / "file.pdf"
        source.write_bytes(data)
        done = subprocess.run([str(test_pdf.CONVERTER), str(source), folder], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(done.returncode, 0, done.stderr)
        package = Package(Path(folder) / "file.cdr")
        self.assertEqual(own_faults(package), [])
        package.zip.close()
        losses = [line.strip().removeprefix("document: ") for line in done.stdout.splitlines()[1:]]
        [share] = compare(source, Path(folder) / "file.cdr", Path(folder))
        return share, losses

    def test_these_look_the_same(self):
        for name, (data, wanted) in SAME.items():
            with self.subTest(name), tempfile.TemporaryDirectory() as folder:
                share, losses = self.convert(data, folder)
                # MuPDF draws the curved sides of a mesh as eight straight ones, and ours has the edge of a picture.
                self.assertLess(share, 0.01 if wanted == AS_MESH else 0.005)
                self.assertEqual(losses, wanted)

    def test_these_are_named_in_the_report(self):
        for name, (data, wanted) in NAMED.items():
            with self.subTest(name), tempfile.TemporaryDirectory() as folder:
                _, losses = self.convert(data, folder)
                self.assertTrue(any(loss.startswith(wanted) for loss in losses), losses)

    def test_room_between_letters_and_words_is_kept(self):
        fonts = {"R": "arial.ttf", "I": "ariali.ttf", "B": "arialbi.ttf"}
        lines = {
            "letters": "/R 18 Tf 2 Tc (Room to breathe) Tj",
            "letters and words, two spaces": "/R 18 Tf 2 Tc 3 Tw (Room  to  breathe) Tj",
            "tight, a space in front": "/R 18 Tf -.6 Tc ( Room to breathe ) Tj",
            "moves for spaces": "/R 18 Tf 2 Tc [(Room) -500 (to) -500 (breathe)] TJ",
            "moves after every letter": "/R 18 Tf [" + " -111.1 ".join(f"({letter})" for letter in "Room to breathe") + "] TJ",
            "pieces": "/R 18 Tf 2 Tc (Room ) Tj (to) Tj ( breathe) Tj",
            "italic": "/I 18 Tf 1 Tc (Room to breathe) Tj",
            "bold italic": "/B 18 Tf (Room to breathe) Tj",
        }
        for name, line in lines.items():
            with self.subTest(name), tempfile.TemporaryDirectory() as folder:
                source, folder = pymupdf.open(), Path(folder)
                page = source.new_page(width=200, height=60)
                for font, file in fonts.items():
                    page.insert_font(font, f"C:/Windows/Fonts/{file}", set_simple=True)
                content = source.get_new_xref()
                source.update_object(content, "<<>>")
                source.update_stream(content, f"0 0 0 1 k BT 10 25 Td {line} ET".encode(), new=True)
                page.set_contents(content)
                share, losses = self.convert(source.tobytes(), folder)
                self.assertEqual(losses, [])
                self.assertLess(share, 0.002)

    def test_fax_pictures_are_read_as_libtiff_writes_them(self):
        """Every length of run in both colours, and noise."""
        width = 2700
        lines = np.zeros((width + 200, width), bool)
        for length in range(width):
            lines[length, length // 3 : length // 3 + length] = True
        lines[width:] = np.random.default_rng(1).random((200, width)) < np.linspace(0, 1, 200)[:, None]
        for lines in (lines, ~lines):
            for packing, settings in (("group3", "/K 0"), ("group4", "/K -1")):
                with self.subTest(packing), tempfile.TemporaryDirectory() as folder:
                    packed = io.BytesIO()
                    Image.fromarray(lines).save(packed, "TIFF", compression=packing, tiffinfo={278: len(lines)})
                    tiff = Image.open(packed)
                    [place], [length] = tiff.tag_v2[273], tiff.tag_v2[279]
                    data = packed.getvalue()[place : place + length]
                    # 0 is white in some of these files, and black in PDF unless it says otherwise.
                    turned = "/BlackIs1 true" if tiff.tag_v2[262] == 1 else ""
                    entries = f"{PICTURE}/DeviceGray/Width {width}/Height {len(lines)}".replace("Component 8", "Component 1")
                    entries += f"/Filter/CCITTFaxDecode/DecodeParms <<{settings}{turned}/Columns {width}>>"
                    source = Path(folder) / "fax.pdf"
                    source.write_bytes(pdf("q 200 0 0 100 0 0 cm /X Do Q", "/XObject <</X 5 0 R>>", [stream(entries, data)]))
                    done = subprocess.run([str(test_pdf.CONVERTER), str(source), folder], check=True, capture_output=True, text=True, encoding="utf-8")
                    self.assertIn("nothing lost", done.stdout)
                    package = Package(Path(folder) / "fax.cdr")
                    [(_, height, channels, row, found)] = pixels(package.root.all("bmp ")[0].data)
                    package.zip.close()
                    black = np.frombuffer(found, np.uint8).reshape(height, row)[::-1, : width * channels].reshape(height, width, channels)[:, :, 3]
                    self.assertTrue(np.array_equal(black < 128, lines))

    def test_two_sources_of_one_name_give_two_results(self):
        with tempfile.TemporaryDirectory() as folder:
            sources, results = Path(folder) / "in", Path(folder) / "out"
            sources.mkdir()
            for ending in ("ai", "pdf"):
                (sources / f"logo.{ending}").write_bytes(pdf("0 0 9 9 re f"))
            subprocess.run([str(test_pdf.CONVERTER), str(sources), str(results)], check=True, capture_output=True)
            self.assertEqual(sorted(path.name for path in results.glob("*.cdr")), ["logo.ai.cdr", "logo.pdf.cdr"])


if __name__ == "__main__":
    unittest.main()
