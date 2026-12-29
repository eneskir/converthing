"""Makes PostScript files as other programs do: fonts of every kind, pictures, colours, patterns and pages."""
import io
from pathlib import Path

import numpy as np
import reportlab
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.t2CharStringPen import T2CharStringPen
from fontTools.subset import Options, Subsetter
from fontTools.ttLib import TTFont
from PIL import Image

HEAD = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 300 200\n%%EndComments\n"
SAID = "Hello, w\xf6rld 123"


def joined(*parts):
    return b"".join(part if isinstance(part, bytes) else part.encode("latin-1") for part in parts)


def hexed(data):
    text = data.hex()
    return "\n".join(text[at:at + 64] for at in range(0, len(text), 64))


def first_format(as_hex=True):
    """A font of Adobe's first format, its locked part as text or as it is. Also says which file it came from."""
    path = sorted((Path(reportlab.__file__).parent / "fonts").glob("*.pfb"))[0]
    data, parts, at = path.read_bytes(), [], 0
    while data[at] == 0x80 and data[at + 1] in (1, 2):
        size = int.from_bytes(data[at + 2:at + 6], "little")
        parts.append((data[at + 1], data[at + 6:at + 6 + size]))
        at += 6 + size
    locked = b"".join(part for kind, part in parts if kind == 2)
    name = parts[0][1].split(b"/FontName /")[1].split()[0].decode()
    words = f"\n/{name} findfont 30 scalefont setfont 0 0 .6 setrgbcolor 20 120 moveto (Hamburg 123) show showpage\n%%EOF\n"
    return joined(HEAD, parts[0][1], hexed(locked) if as_hex else locked, "\n", parts[-1][1], words), path


def true_type(path):
    font = TTFont(path)
    subset = Subsetter(Options(notdef_outline=True, glyph_names=True, hinting=False))
    subset.populate(text=SAID)
    subset.subset(font)
    order, names = font.getGlyphOrder(), font.getBestCmap()
    for table in [name for name in font.keys() if name not in ("GlyphOrder", "head", "hhea", "hmtx", "maxp", "loca", "glyf", "cvt ", "fpgm", "prep")]:
        del font[table]
    out = io.BytesIO()
    font.save(out)
    data = out.getvalue() + bytes(-len(out.getvalue()) % 4)
    strings = "\n".join(f"<{hexed(data[at:at + 65532])}00>" for at in range(0, len(data), 65532))
    codes = "\n".join(f"dup {ord(letter)} /{names[ord(letter)]} put" for letter in sorted(set(SAID)))
    glyphs = "\n".join(f"/{name} {at} def" for at, name in enumerate(order))
    return joined(HEAD, f"""12 dict begin /FontType 42 def /FontMatrix [1 0 0 1 0 0] def /FontName /Sample42 def /PaintType 0 def
/FontBBox [-1 -1 2 2] def /Encoding 256 array 0 1 255 {{1 index exch /.notdef put}} for
{codes}
def /CharStrings {len(order)} dict dup begin
{glyphs}
end def /sfnts [{strings}] def currentdict end dup /FontName get exch definefont pop
/Sample42 28 selectfont 1 0 0 setrgbcolor 20 130 moveto ({SAID}) show
/Sample42 [28 0 9 20 0 0] selectfont 0 .4 0 0 setcmykcolor 20 80 moveto 5 0 32 ({SAID}) widthshow
20 30 moveto ({SAID}) false charpath 1 setlinewidth 0 setgray stroke showpage
""")


def compact():
    """A font in the compact format, whose letters are boxes of 100, 200 and 300 parts of the size."""
    builder = FontBuilder(1000, isTTF=False)
    names, wide = [".notdef", "A", "B", "C"], {".notdef": 500, "A": 400, "B": 500, "C": 600}
    builder.setupGlyphOrder(names)
    strings = {}
    for at, name in enumerate(names):
        pen = T2CharStringPen(wide[name], None)
        if at:
            for step, (x, y) in enumerate([(50, 0), (50 + 100 * at, 0), (50 + 100 * at, 700), (50, 700)]):
                pen.lineTo((x, y)) if step else pen.moveTo((x, y))
            pen.closePath()
        strings[name] = pen.getCharString()
    builder.setupCharacterMap({65: "A", 66: "B", 67: "C"})
    builder.setupCFF("SampleCFF", {"FullName": "SampleCFF"}, strings, {})
    data = builder.font["CFF "].compile(builder.font)
    return joined(HEAD, f"/FontSetInit /ProcSet findresource begin /SampleCFF {len(data)} StartData ", data,
                  "\n/SampleCFF findfont dup length dict begin {1 index /FID ne {def} {pop pop} ifelse} forall\n"
                  "/Encoding 256 array 0 1 255 {1 index exch /.notdef put} for dup 97 /A put dup 98 /B put dup 99 /C put def\n"
                  "currentdict end /Own exch definefont 50 scalefont setfont 20 100 moveto (abc) show showpage\n")


DRAWN = HEAD + """8 dict begin /FontType 3 def /FontMatrix [.001 0 0 .001 0 0] def /FontBBox [0 0 1000 1000] def
/Encoding 256 array def 0 1 255 {Encoding exch /.notdef put} for Encoding 97 /square put Encoding 98 /ring put Encoding 99 /dots put
/CharProcs 4 dict def CharProcs begin /.notdef {} def /square {0 0 750 750 rectfill} def
/ring {60 setlinewidth 375 375 300 0 360 arc stroke} def
/dots {gsave 750 750 scale 8 8 true [8 0 0 -8 0 8] {<AA55AA55AA55AA55>} imagemask grestore} def end
/BuildGlyph {1000 0 0 0 750 750 setcachedevice exch /CharProcs get exch 2 copy known not {pop /.notdef} if get exec} def
/BuildChar {1 index /Encoding get exch get 1 index /BuildGlyph get exec} def
currentdict end /Shapes exch definefont pop
/Shapes findfont 50 scalefont setfont .8 .1 .1 setrgbcolor 20 120 moveto (abc) show 0 0 1 setrgbcolor 20 40 moveto (cba) show showpage
"""

NAMED = HEAD + """/Helvetica findfont 24 scalefont setfont 20 160 moveto (Helvetica words) show
/Times-BoldItalic findfont dup length dict begin {1 index /FID ne {def} {pop pop} ifelse} forall
/Encoding ISOLatin1Encoding def currentdict end /Again exch definefont 24 scalefont setfont 20 130 moveto (Times w\\366rds) show
/Symbol findfont 24 scalefont setfont 20 70 moveto (abgd) show
/NoSuchFont-Bold findfont 24 scalefont setfont 20 30 moveto (Unknown font) show showpage
"""

PAGES = """%!PS-Adobe-3.0
%%Pages: 2
<< /PageSize [300 200] >> setpagedevice
/Helvetica 30 selectfont 20 100 moveto (Page one) show [6 3] 0 setdash 3 setlinewidth 20 80 moveto 200 80 lineto stroke showpage
<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10
/PaintProc {pop 1 0 0 setrgbcolor 0 0 5 5 rectfill 0 0 1 setrgbcolor 5 5 5 5 rectfill} >> matrix makepattern setpattern
20 20 100 100 rectfill 0 setgray /Helvetica 30 selectfont 140 100 moveto (Page two) show showpage
%%EOF
"""


def tile():
    down, across = np.mgrid[0:60, 0:80]
    return np.stack([across * 255 // 79, down * 255 // 59, (across * 2 + down) % 256], 2).astype("uint8")


def pictures():
    """Four pictures of 80 by 60 above, then a bar in a colour of its own, a paler one, and a run of colours."""
    rgb, photo = tile(), io.BytesIO()
    Image.fromarray(rgb).save(photo, "JPEG", quality=95, subsampling=0)
    lay = "80 60 scale 80 60 8 [80 0 0 -60 0 60]\n"
    return joined(
        HEAD, "/line 80 string def /colour 240 string def gsave 10 110 translate ", lay, "{currentfile line readhexstring pop} image\n",
        hexed(rgb[..., 0].tobytes()), "\ngrestore gsave 110 110 translate ", lay,
        "{currentfile colour readhexstring pop} false 3 colorimage\n", hexed(rgb.tobytes()),
        "\ngrestore gsave 210 110 translate 80 60 scale /DeviceRGB setcolorspace << /ImageType 1 /Width 80 /Height 60\n",
        "/BitsPerComponent 8 /Decode [0 1 0 1 0 1] /ImageMatrix [80 0 0 -60 0 60]\n",
        "/DataSource currentfile /ASCIIHexDecode filter /DCTDecode filter >> image\n", hexed(photo.getvalue()),
        ">\ngrestore gsave 10 20 translate 80 60 scale [/Indexed /DeviceRGB 3 <ff0000 00ff00 0000ff ffff00>] setcolorspace\n",
        "<< /ImageType 1 /Width 4 /Height 2 /BitsPerComponent 2 /Decode [0 3] /ImageMatrix [4 0 0 -2 0 2] /DataSource <1B E4> >>\n",
        "image grestore [/Separation (Special Orange) /DeviceCMYK {0 exch dup .6 mul exch 0}] setcolorspace\n",
        "1 setcolor 110 20 40 60 rectfill .4 setcolor 150 20 40 60 rectfill\n",
        "gsave 210 20 80 60 rectclip << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [210 0 290 0] /Extend [true true]\n",
        "/Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> >> shfill grestore showpage\n")


def banded():
    """A green circle whose clip is cut into flat bands, as LibreOffice does it."""
    words = [HEAD, ".1 .1 scale 0 .5 0 setrgbcolor\n"]
    for row in range(-500, 501):
        half = round((500 ** 2 - row ** 2) ** 0.5)
        left, right, y = 1500 - half, 1500 + half, 1000 + row
        words.append(f"{left} {y} moveto {right} {y} lineto {right} {y} lineto {left} {y} lineto {left} {y} lineto\n")
    return joined(*words, "eoclip newpath 0 0 3000 2000 rectfill showpage\n")
