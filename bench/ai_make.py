"""Writes files as Illustrator does: a page for other programs, and beside it the drawing in Illustrator's own words."""
import base64
import subprocess
import zlib
from pathlib import Path

EXCUSE = ["This is an Adobe Illustrator File that was", "saved without PDF Content."]
HEAD = b"""%!PS-Adobe-3.0
%%Creator: Adobe Illustrator(R) 24.0
%%Title: (sample)
"""
SETUP = b"""%%BoundingBox: 0 0 300 200
%AI3_Cropmarks: 0 0 300 200
%AI9_ColorModel: 1
%%EndComments
%%BeginProlog
%%EndProlog
%%BeginSetup
"""
GRADIENT = b"""%AI5_BeginGradient: (Dawn)
(Dawn) 0 2 Bd
[
2 %_Br
[
0 0 1 0 1 1 0 2 1 6 50 100 %_BS
%_0 0 1 0 1 1 0 2 1 6 50 100 Bs
1 1 0 0 0 0 1 2 1 6 50 0 %_BS
%_1 1 0 0 0 0 1 2 1 6 50 0 Bs
BD
%AI5_EndGradient
"""
END = b"""%%PageTrailer
%%Trailer
%%EOF
"""


def text_of(page) -> bytes:
    lines = "".join(f"({line}) Tj 0 -14 Td " for line in page)
    return f"BT /F 12 Tf 40 600 Td {lines} ET".encode()


def write_ai(path: Path, private: bytes | list[bytes], page: bytes = b"", size=(300, 200), filters="", more="", extra=()) -> Path:
    """`private` is the drawing, whole or in parts, packed already when `filters` says so; `page` is what other programs see.

    `more` are resources of the page. They name the objects in `extra` as #0, #1 and so on.
    """
    parts = [private] if isinstance(private, bytes) else private
    for number in range(len(extra)):
        more = more.replace(f"#{number}", f"{9 + len(parts) + number} 0 R")
    objects = [
        b"<</Type/Catalog/Pages 2 0 R>>",
        b"<</Type/Pages/Kids[3 0 R]/Count 1>>",
        f"<</Type/Page/Parent 2 0 R/MediaBox[0 0 {size[0]} {size[1]}]/Contents 4 0 R/PieceInfo<</Illustrator 6 0 R>>"
        f"/Resources<</Font<</F 5 0 R>>{more}>>>>".encode(),
        b"<</Length %d>>\nstream\n%s\nendstream" % (len(page), page),
        b"<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>",
        b"<</Private 7 0 R/LastModified(D:20260101000000Z)>>",
        b"<</AIMetaData 8 0 R/NumBlock %d/RoundtripVersion 24/ContainerVersion 12/CreatorVersion 25%s>>"
        % (len(parts), b"".join(b"/AIPrivateData%d %d 0 R" % (number + 1, number + 9) for number in range(len(parts)))),
        b"<</Length 15>>\nstream\n%!PS-Adobe-3.0 \nendstream",
        *(b"<</Length %d%s>>\nstream\n%s\nendstream" % (len(part), filters.encode(), part) for part in parts),
        *(body.replace(b"#2", b"%d 0 R" % (11 + len(parts))) for body in extra),
    ]
    out, places = b"%PDF-1.6\n%\xe2\xe3\xcf\xd3\n", []
    for number, body in enumerate(objects):
        places.append(len(out))
        out += b"%d 0 obj\n%s\nendobj\n" % (number + 1, body)
    index = len(out)
    out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(objects) + 1)
    out += b"".join(b"%010d 00000 n \n" % place for place in places)
    out += b"trailer\n<</Size %d/Root 1 0 R>>\nstartxref\n%d\n%%%%EOF\n" % (len(objects) + 1, index)
    path.write_bytes(out)
    return path


def layer(name: str, *inside: bytes, shown=1, locked=0) -> bytes:
    head = f"%AI5_BeginLayer\n{shown} 1 {1 - locked} 1 0 0 1 0 79 128 255 0 50 0 Lb\n({name}) Ln\n0 AE\n".encode()
    return head + b"".join(inside) + b"LB\n%AI5_EndLayer--\n"


def drawing(*layers: bytes, setup=GRADIENT) -> bytes:
    return HEAD + SETUP + setup + b"%%EndSetup\n" + b"".join(layers) + END


def zstandard(folder: Path, data: bytes) -> bytes:
    """Packed by the tar of Windows, which shares no code with ours."""
    (folder / "words").write_bytes(data)
    archive = folder / "words.zst"
    subprocess.run(["C:/Windows/System32/tar.exe", "--zstd", "--format=raw", "-cf", archive, "-C", folder, "words"], check=True)
    return archive.read_bytes()


def ways_to_keep(folder: Path, whole: bytes) -> dict:
    """The same drawing in each form that programs have written: name -> parts, filters."""
    packed = zlib.compress(whole)
    half = len(packed) // 2
    return {
        "plain": ([whole], ""),
        "deflated": ([packed], "/Filter/FlateDecode"),
        "hexed": ([whole.hex().encode() + b">"], "/Filter/ASCIIHexDecode"),
        "in letters": ([base64.a85encode(packed) + b"~>"], "/Filter[/ASCII85Decode/FlateDecode]"),
        "version 12": ([b"%AI12_CompressedData" + packed[:half], packed[half:]], ""),
        "version 24": ([b"%AI24_ZStandard_Data" + zstandard(folder, whole)], ""),
    }


def rect(left, bottom, right, top) -> bytes:
    return f"{left} {bottom} m\n{right} {bottom} L\n{right} {top} L\n{left} {top} L\n{left} {bottom} L\n".encode()


def stream(head: bytes, data: bytes) -> bytes:
    return b"<<%s/Length %d>>\nstream\n%s\nendstream" % (head, len(data), data)


def in_both_languages() -> tuple[bytes, dict]:
    """One drawing: in Illustrator's words, and as what `write_ai` needs for the same as a page."""
    dots, solid = bytes([255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0]), bytes([255, 255, 255, 0])
    pairs = [
        # Light, and half of a spot colour.
        (b"0 1 1 0 1 0 0 Xa\n0 1 0 0 0 Xy\n" + rect(10, 10, 60, 60) + b"f\n", b"1 0 0 rg 10 10 50 50 re f"),
        (b"0 0.5 1 0 1 0.5 0 (Copper) 0.5 1 Xx\n" + rect(70, 10, 120, 60) + b"f\n", b"/Copper cs 0.5 scn 70 10 50 50 re f"),
        # A group that is seen through as one.
        (b"u\n0 1 0 0 0 Xy\n1 0 1 0 0 0.6 0 Xa\n" + rect(130, 10, 170, 50) + b"f\n1 1 0 0 0 0 1 Xa\n"
         + rect(150, 30, 180, 60) + b"f\nU\n0 0.5 1 0 0 Xy\n6 () XW\n0 1 0 0 0 Xy\n", b"/Half gs /Both Do /Whole gs"),
        # A ring.
        (b"*u\n0 0 0 1 0 0 0 Xa\n0 XR\n" + rect(190, 10, 240, 60) + b"f\n200 20 m\n200 50 L\n230 50 L\n230 20 L\n200 20 L\nf\n*U\n",
         b"0 g 190 10 50 50 re 200 20 m 200 50 l 230 50 l 230 20 l h f"),
        # Dashes with round ends.
        (b"1 0 1 0 0 0.6 0 XA\n6 w\n1 J\n1 j\n[12 10] 0 d\n10 80 m\n60 110 110 110 160 80 C\nS\n[] 0 d\n",
         b"0 0.6 0 RG 6 w 1 J 1 j [12 10] 0 d 10 80 m 60 110 110 110 160 80 c S [] 0 d"),
        # What a path cuts off. It comes last.
        (b"q\n0 1 1 0 1 0 0 Xa\n" + rect(170, 70, 290, 120) + b"f\n0 0 1 0 1 1 0 Xa\n" + rect(200, 60, 230, 130) + b"f\n"
         + b"180 75 m\n280 75 L\n230 118 L\n180 75 L\nW\nn\nQ\n",
         b"q 180 75 m 280 75 l 230 118 l h W n 1 0 0 rg 170 70 120 50 re f 1 1 0 rg 200 60 30 70 re f Q"),
        (rect(10, 140, 130, 180) + b"1 Bb\n1 (Dawn) 0 0 0 1 1 0 0 1 0 0 1 Bg\n120 0 0 40 10 140 Xm\nf\n0 BB\n",
         b"q 10 140 120 40 re W n /Dawn sh Q"),
        # The dots of a picture, and behind them how solid each is.
        (b"%AI5_BeginRaster\n() 1 XG\n/DeviceRGB XN\n[ 20 0 0 20 150 180 ] 2 2 0 Xh\n[ 20 0 0 20 150 180 ] 0 0 2 2 2 2 8 3 1 14 1 0 3 3 0 0\n"
         b"%%BeginData: 16\nXI\n" + dots + solid + b"\n%%EndData\nXH\n%AI5_EndRaster\nN\n", b"q 40 0 0 40 150 140 cm /Dots Do Q"),
    ]
    under = b"0 0 0 0.1 0.9 0.9 0.9 Xa\n0 1 0 0 0 Xy\n" + rect(0, 0, 300, 200) + b"f\n"
    secret = b"0 1 1 0 1 0 0 Xa\n" + rect(0, 0, 300, 200) + b"f\n"
    words = drawing(
        layer("Under", under, locked=1),
        layer("Over", *(ours for ours, _ in pairs[:4]), layer("Deep", *(ours for ours, _ in pairs[4:]), locked=1)),
        layer("Secret", secret, shown=0),
    )
    page = b"\n".join([b"0.9 g 0 0 300 200 re f", *(theirs for _, theirs in pairs)])
    more = (
        "/ColorSpace<</Copper[/Separation/Copper/DeviceRGB<</FunctionType 2/Domain[0 1]/C0[1 1 1]/C1[1 0.5 0]/N 1>>]>>"
        "/ExtGState<</Half<</ca 0.5>>/Whole<</ca 1>>>>"
        "/Shading<</Dawn<</ShadingType 2/ColorSpace/DeviceRGB/Coords[10 0 130 0]"
        "/Function<</FunctionType 2/Domain[0 1]/C0[0 0 1]/C1[1 1 0]/N 1>>>>>>"
        "/XObject<</Both #0/Dots #1>>"
    )
    both = b"0 0.6 0 rg 130 10 40 40 re f 0 0 1 rg 150 30 30 30 re f"
    extra = [
        stream(b"/Type/XObject/Subtype/Form/BBox[0 0 300 200]/Group<</S/Transparency>>", both),
        stream(b"/Type/XObject/Subtype/Image/Width 2/Height 2/BitsPerComponent 8/ColorSpace/DeviceRGB/SMask #2", dots),
        stream(b"/Type/XObject/Subtype/Image/Width 2/Height 2/BitsPerComponent 8/ColorSpace/DeviceGray", solid),
    ]
    return words, {"page": page, "more": more, "extra": extra}


def old_drawing(*inside: bytes, size=(300, 200)) -> bytes:
    """A whole file as Illustrator wrote it before version 9."""
    wide, high = size
    head = f"""%!PS-Adobe-3.0
%%Creator: Adobe Illustrator(R) 8.0
%%BoundingBox: 5 5 {wide - 5} {high - 5}
%AI5_ArtSize: {wide} {high}
%AI3_TemplateBox: {wide / 2} {high / 2} {wide / 2} {high / 2}
%%EndComments
%%BeginProlog
/m {{moveto}} def 0 0 m 99 99 L S
%%EndProlog
%%BeginSetup
%AI3_BeginEncoding: _ArialMT ArialMT
[/_ArialMT/ArialMT 0 0 1 TZ
%AI3_EndEncoding
%%EndSetup
"""
    return head.encode() + b"".join(inside) + END


def old_text(x, y, size, *lines: str, align=0) -> bytes:
    said = "".join(f"({line}{chr(13) if number + 1 < len(lines) else ''}) Tx\n" for number, line in enumerate(lines))
    return (f"0 To\n1 0 0 1 {x} {y} 0 Tp\nTP\n0 Tr\n0 0 0 Xa\n/_ArialMT {size} Tf\n0 Ts\n100 Tz\n0 Tt\n{align} Ta\n"
            f"{size * 1.5} 0 Tl\n{said}TO\n").encode()


def as_eps(own: bytes, for_dos=False) -> bytes:
    """For printers, and behind that for Illustrator, as letters on lines of their own."""
    letters = base64.a85encode(zlib.compress(own)) + b"~>"
    lines = b"".join(b"%" + letters[at:at + 75] + b"\n" for at in range(0, len(letters), 75))
    words = (b"%!PS-Adobe-3.1 EPSF-3.0\n%%Creator: Adobe Illustrator(R) 24.0\n%%BoundingBox: 0 0 50 50\n%%EndComments\n"
             b"/m {moveto} def 1 1 m 40 40 L S showpage\n%%EOF\n%AI9_PrintingDataEnd\n%AI9_PrivateDataBegin\n"
             b"%AI9_DataStream\n" + lines + b"%AI9_PrivateDataEnd\n")
    if not for_dos:
        return words
    return bytes([0xC5, 0xD0, 0xD3, 0xC6]) + (32).to_bytes(4, "little") + len(words).to_bytes(4, "little") + bytes(20) + words + b"II*\0"


def set_text(text: str, font: str, size: float, place, glyphs, width: float) -> tuple[bytes, bytes]:
    """A line of text as versions from 11 on keep it: what stands in the setup, and what stands in the drawing.

    Its colour is that of a style, red, as Illustrator does it.
    """
    def wide(letters: str) -> bytes:
        return b"<feff" + letters.encode("utf-16-be").hex().encode() + b">"

    count = len(text) + 1
    document = b"".join([
        b"/0 <</1 <</0 [<</0 <</0 <</0 ", wide(font), b">>>>>>]>>/5 <</0 [<</0 <</6 <</0 0/1 12.0/56 true>>>>>>]>>",
        b"/8 <</0 [<</0 <</2 <</2 [1 0 0 1 %g %g]>>>>>>]>>>>" % (place[0], -place[1]),
        b"/1 <</1 [<</0 <</0 ", wide(text + chr(13)), b"/6 <</0 [<</0 <</0 <</6 <</1 %g/53 <</5 (Alarm)/0 <</0 1/1 [1 0 0 1]>>>>" % size,
        b">>>>>>/1 %d>>]>>>>/1 <</0 [<</0 0>>]/2 [<</99 /PC/6 [<</99 /F/10 0/0 <</0 [0 0]>>/6 [<</99 /L/6 [" % count,
        b"<</99 /S/15 <</0 %d>>/20 0/6 [<</99 /G/5 [%s 3]/1 [0 0 %g 0]/10 <</0 [<<>>]>>>>]>>" % (
            count, " ".join(map(str, glyphs)).encode(), width),
        b"]>>]>>]>>]>>>>]>>",
    ])
    letters = base64.a85encode(document) + b"~>"
    lines = b"".join(b"%" + letters[at:at + 75] + b"\n" for at in range(0, len(letters), 75))
    setup = (b"%AI9_BeginArtStyles\n/KnownStyle :\n(Alarm) /Name ,\n/SimpleStyle :\n0 O\n0 1 1 0 1 0 0 Xa\n0 1 0 0 0 Xy\n0 1 Xd\n/Paint ;\n/Def ;\n"
             b"%AI9_EndArtStyles\n%AI11_BeginTextDocument\n/AI11TextDocument : /ASCII85Decode ,\n" + lines + b";\n%AI11_EndTextDocument\n")
    return setup, b"/AI11Text :\n0 /FreeUndo ,\n0 /FrameIndex ,\n0 /StoryIndex ,\n2 /TextAntialiasing ,\n;\n"
