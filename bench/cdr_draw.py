"""Draw a CDR file our writer made as a PDF, and compare its look with the file it came from.

Usage: python -X utf8 cdr_draw.py <file.cdr> <out.pdf>
       python -X utf8 cdr_draw.py --compare <folder of AI and PDF files> <folder of their CDR files> <folder for pictures>

The drawing is made from the records alone, with the reader of `cdr_read.py`, so a wrong place, order or colour in the CDR
shows as a difference. It is not what CorelDRAW draws: letters come from the fonts of this computer.
"""

import argparse
import struct
import sys
from pathlib import Path

import numpy as np
import pymupdf

sys.path.insert(0, str(Path(__file__).parent))
from cdr_check import CLIP, COORDINATES, CURVE, FILL, LINEAR, PICTURE, STYLE, TEXT  # noqa: E402
from cdr_check import fountain, ints, pixels, style, subpaths, text_record  # noqa: E402
from cdr_read import Package, loda  # noqa: E402

UNIT = 72 / 254000
# CorelDRAW's numbers for the way an object mixes with what lies under it.
BLENDS = {
    0: "Normal", 9: "Multiply", 11: "Lighten", 12: "Darken", 14: "Color", 15: "Hue", 16: "Saturation", 17: "Luminosity",
    24: "Difference", 28: "Screen", 29: "Overlay", 30: "SoftLight", 31: "HardLight", 33: "ColorDodge", 34: "ColorBurn",
    36: "Exclusion",
}


def color(text, stroke):
    """The PDF operator for a colour written as `CMYK,USER,0,60,100,0,100,...`."""
    model, _, *values = text.split(",")
    parts, scale = {"CMYK": (4, 100), "CMYK100": (4, 255), "RGB255": (3, 255)}[model]
    operator = {4: "k", 3: "rg"}[parts]
    numbers = " ".join(f"{int(value) / scale:.5f}" for value in values[:parts])
    return f"{numbers} {operator.upper() if stroke else operator}"


def path(value):
    out = []
    for part in subpaths(value):
        controls = []
        for index, ((x, y), kind) in enumerate(part):
            if index == 0:
                out.append(f"{x} {y} m")
            elif kind >> 6 == 3:
                controls += [x, y]
            elif kind >> 6 == 2:
                out.append(" ".join(map(str, controls + [x, y])) + " c")
                controls = []
            else:
                out.append(f"{x} {y} l")
        if part[0][1] & 8:
            out.append("h")
    return out


class Drawing:
    def __init__(self, package):
        self.package = package
        setup = package.root.all("mcfg")[0].data
        self.size = struct.unpack_from("<2i", setup, 12)
        self.fonts = {}
        self.fills = {ints(chunk.data)[0]: chunk.data for chunk in package.root.all("fild")}
        self.images = {ints(chunk.data)[0]: chunk.data for chunk in package.root.all("bmp ")}
        groups = [group for part in package.root.all("clpt") for group in part.children]
        self.clips = {ints(group.child("spnd").data)[0]: group for group in groups}

    def pdf(self):
        document = self.document = pymupdf.open()
        self.pictures = {}
        for page in self.package.root.all("page")[1:]:
            size = self.size
            if own := page.child("lgob"):
                size = struct.unpack_from("<2i", loda(own.child("loda").data)[1][19130])
            sheet = document.new_page(width=size[0] * UNIT, height=size[1] * UNIT)
            sheet.insert_text((0, 0), " ")
            self.sheet, self.out, self.fonts, self.names = sheet, [], {}, 0
            self.out.append(f"q {UNIT:.12f} 0 0 {UNIT:.12f} {size[0] * UNIT / 2:.6f} {size[1] * UNIT / 2:.6f} cm")
            layers = [layer for layer in page.child("gobj").children if loda(layer.child("lgob").child("loda").data)[0] == 0]
            for layer in reversed(layers):
                if not layer.child("flgs").data[1] & 1:
                    self.objects(layer)
            self.out.append("Q")
            document.update_stream(sheet.get_contents()[0], "\n".join(self.out).encode("latin-1", "replace"))
        return document

    def objects(self, parent):
        for node in reversed([child for child in parent.children if child.name in ("obj ", "grp ")]):
            if node.name == "grp ":
                self.objects(node)
                continue
            kind, arguments = loda(node.child("lgob").child("loda").data)
            matrix = struct.unpack_from("<6d", node.child("lgob").child("trfl").children[0].data, 40)
            a, c, e, b, d, f = matrix
            self.out.append(f"q {a:.9f} {b:.9f} {c:.9f} {d:.9f} {e:.4f} {f:.4f} cm")
            look = style(arguments[STYLE])
            if look["transparency"]:
                self.mix(look["transparency"])
            if CLIP in arguments:
                self.out += [*path(arguments[COORDINATES]), "W* n"]
                self.objects(self.clips[ints(arguments[CLIP])[0]])
            elif kind == PICTURE:
                self.picture(arguments[COORDINATES])
            elif look["fill"]["type"] == "2":
                self.gradient(look, arguments, ints(node.child("bbox").data))
                self.curve(look, arguments[COORDINATES])
            elif kind == CURVE:
                self.curve(look, arguments[COORDINATES])
            elif kind == TEXT:
                self.text(text_record(node.child("txsm").data))
            self.out.append("Q")

    def resource(self, kind, value):
        """Names something in the page's resources."""
        self.names += 1
        name = f"{kind[0]}{self.names}"
        resources = int(self.document.xref_get_key(self.sheet.xref, "Resources")[1].split()[0])
        self.document.xref_set_key(resources, f"{kind}/{name}", value)
        return name

    def new_object(self, text):
        number = self.document.get_new_xref()
        self.document.update_object(number, text)
        return number

    def mix(self, look):
        opacity = 1 - float(look["uniformTransparency"])
        blend = BLENDS[int(look["mode"])]
        name = self.resource("ExtGState", f"<</ca {opacity} /CA {opacity} /BM /{blend}>>")
        self.out.append(f"/{name} gs")

    def gradient(self, look, arguments, box):
        """Fills the path from the binary record alone; the checker compares it with the style text."""
        record = fountain(self.fills[ints(arguments[FILL])[0]])
        colors = [(at / 100, [part for part in color(f"{text},100,", False).split()[:-1]]) for at, text in record["stops"]]
        space = {4: "DeviceCMYK", 3: "DeviceRGB"}[len(colors[0][1])]
        parts = [
            f"<</FunctionType 2 /Domain [0 1] /C0 [{' '.join(a)}] /C1 [{' '.join(b)}] /N 1>>"
            for (_, a), (_, b) in zip(colors, colors[1:])
        ]
        bounds = " ".join(f"{at}" for at, _ in colors[1:-1])
        function = f"<</FunctionType 3 /Domain [0 1] /Functions [{' '.join(parts)}] /Bounds [{bounds}] /Encode [{'0 1 ' * len(parts)}]>>"
        kind = "/ShadingType 2 /Coords [-0.5 0 0.5 0]" if record["kind"] == LINEAR else "/ShadingType 3 /Coords [0 0 0.5 0 0 0]"
        shading = f"<<{kind} /ColorSpace /{space} /Function {function} /Extend [true true]>>"
        name = self.resource("Shading", f"{self.new_object(shading)} 0 R")
        x, y, a, c, _, b, d, _ = record["place"]
        width, height = box[2] - box[0], box[1] - box[3]
        rule = "" if look["fill"].get("winding") == "1" else "*"
        self.out += ["q", *path(arguments[COORDINATES]), f"W{rule} n"]
        self.out.append(f"{width} 0 0 {height} {(box[0] + box[2]) / 2} {(box[1] + box[3]) / 2} cm")
        self.out.append(f"{a:.12f} {b:.12f} {c:.12f} {d:.12f} {x:.12f} {y:.12f} cm /{name} sh Q")

    def picture(self, value):
        left, top, right, bottom = struct.unpack_from("<4i", value)
        number = struct.unpack_from("<I", value, 48)[0]
        if number not in self.pictures:
            blocks, objects = pixels(self.images[number]), []
            for width, height, channels, row, data in blocks:
                rows = np.frombuffer(data, np.uint8).reshape(height, row)[::-1, : width * channels].reshape(height, width, channels)
                if channels == 3:
                    rows = rows[:, :, ::-1]
                space = {1: "DeviceGray", 3: "DeviceRGB", 4: "DeviceCMYK"}[channels]
                head = f"<</Type /XObject /Subtype /Image /Width {width} /Height {height} /BitsPerComponent 8 /ColorSpace /{space}"
                objects.append((self.new_object(head + ">>"), rows.tobytes()))
            for xref, data in objects:
                self.document.update_stream(xref, data, new=True)
            if len(objects) == 2:
                self.document.xref_set_key(objects[0][0], "SMask", f"{objects[1][0]} 0 R")
            self.pictures[number] = objects[0][0]
        name = self.resource("XObject", f"{self.pictures[number]} 0 R")
        self.out += [*path(value[72:-4]), "W* n", f"{right - left} 0 0 {top - bottom} {left} {bottom} cm /{name} Do"]

    def curve(self, look, value):
        fill, outline = look["fill"], look["outline"]
        paints = fill["type"] == "1"
        if paints:
            self.out.append(color(fill["primaryColor"], False))
        draws = "type" in outline
        if draws:
            self.out.append(color(outline["color"], True))
            self.out.append(f"{outline['width']} w {outline['endCaps']} J {outline['joinType']} j")
            limit = 1 / max(np.sin(np.radians(float(outline["miterLimit"]) / 2)), 1e-3)
            self.out.append(f"{limit:.4f} M")
            dashes = [int(n) * int(outline["width"]) for n in outline["dashDotSpec"].split(",")[1:]]
            self.out.append(f"[{' '.join(map(str, dashes))}] 0 d")
        self.out += path(value)
        rule = "" if fill.get("winding") == "1" else "*"
        self.out.append({(True, True): "B" + rule, (True, False): "f" + rule, (False, True): "S"}.get((paints, draws), "n"))

    def text(self, record):
        for paragraph in record["paragraphs"]:
            character = paragraph["style"]["character"]
            latin = character["latin"]
            name, font = self.font(latin["font"], int(latin["weight"]) << int(latin["italic"]))
            room = {name: int(paragraph["style"]["paragraph"][name]) / 1000 for name in ("interCharSpacing", "interWordSpacing")}
            space = font.glyph_advance(32)
            glyphs = ""
            # As measured in CorelDRAW: room between two letters only, and of a row of spaces one is widened.
            text = paragraph["text"]
            for before, letter, after in zip(" " + text, text, text[1:] + " "):
                back = 0 if " " in (letter, after) else -space * room["interCharSpacing"]
                if letter == " " and (before != " " or glyphs == ""):
                    back = -space * (room["interWordSpacing"] - 1000)
                glyphs += f"<{font.has_glyph(ord(letter)):04x}>{back:.3f}"
            self.out.append(color(character["fill"]["primaryColor"], False))
            self.out.append(f"BT /{name} {latin['size']} Tf [{glyphs}] TJ ET")

    def font(self, family, code):
        key = (family, code)
        if key not in self.fonts:
            weight, italic = divmod(code.bit_length() - 1, 2)
            file = system_font(family, (weight + 1) * 100, bool(italic))
            font = pymupdf.Font(fontfile=file) if file else pymupdf.Font("helv")
            name = f"F{len(self.fonts)}"
            self.sheet.insert_font(name, fontbuffer=font.buffer)
            self.fonts[key] = (name, font)
        return self.fonts[key]


def system_font(family, weight, italic):
    """The file of an installed face, by the names in the registry."""
    import winreg

    wanted = family.replace(" ", "").lower()
    best = None
    for hive in (winreg.HKEY_LOCAL_MACHINE, winreg.HKEY_CURRENT_USER):
        with winreg.OpenKey(hive, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts") as key:
            for index in range(winreg.QueryInfoKey(key)[1]):
                name, file, _ = winreg.EnumValue(key, index)
                face = name.split(" (")[0].replace(" ", "").lower()
                if not face.startswith(wanted) or not str(file).lower().endswith((".ttf", ".otf")):
                    continue
                rest = face[len(wanted) :]
                miss = abs(("bold" in rest) - (weight >= 600)) + abs(("italic" in rest) - italic)
                extra = len(rest.replace("bold", "").replace("italic", "").replace("regular", ""))
                if best is None or (miss, extra) < best[0]:
                    best = ((miss, extra), Path("C:/Windows/Fonts") / file)
    return str(best[1]) if best else None


def picture(document, index, pixels=1000):
    page = document[index]
    scale = pixels / max(page.rect.width, page.rect.height)
    raster = page.get_pixmap(matrix=pymupdf.Matrix(scale, scale), alpha=False, colorspace=pymupdf.csRGB)
    return np.frombuffer(raster.samples, np.uint8).reshape(raster.height, raster.width, 3).astype(np.int16)


def compare(source, result, folder):
    """How much of each page looks different: a pixel counts when a channel is off by more than 24 of 255."""
    original = pymupdf.open(source, filetype="pdf")
    for page in original:
        if page.trimbox != page.cropbox:
            page.set_cropbox(page.trimbox)
    drawn = Drawing(Package(result)).pdf()
    shares = []
    for index in range(len(original)):
        a, b = picture(original, index), picture(pymupdf.open("pdf", drawn.tobytes()), index)
        if abs(a.shape[0] - b.shape[0]) > 1 or abs(a.shape[1] - b.shape[1]) > 1:
            shares.append(1.0)
            continue
        height, width = min(a.shape[0], b.shape[0]), min(a.shape[1], b.shape[1])
        a, b = a[:height, :width], b[:height, :width]
        off = np.abs(a - b).max(axis=2) > 24
        shares.append(float(off.mean()))
        both = np.concatenate([a, b], axis=1).astype(np.uint8)
        raster = pymupdf.Pixmap(pymupdf.csRGB, both.shape[1], height, both.tobytes(), False)
        raster.save(folder / f"{source.stem}-{index + 1}.png")
    return shares


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--compare", action="store_true")
    parser.add_argument("paths", type=Path, nargs="+")
    options = parser.parse_args()
    if not options.compare:
        source, target = options.paths
        Drawing(Package(source)).pdf().save(target)
        return
    sources, results, pictures = options.paths
    pictures.mkdir(parents=True, exist_ok=True)
    files = sorted(file for file in sources.iterdir() if file.suffix.lower() in (".ai", ".pdf"))
    if not files:
        sys.exit("no AI or PDF files")
    for file in files:
        shares = compare(file, results / f"{file.stem}.cdr", pictures)
        print(f"{file.stem}: " + " ".join(f"{share:.2%}" for share in shares), flush=True)


if __name__ == "__main__":
    main()
