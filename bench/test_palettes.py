"""Colour palettes of every kind become every other with their names, groups, printing inks and numbers. The files are made and read
here, from the published descriptions of the kinds. Palettes of pictures are held against pictures whose colours are known.

Needs ffmpeg and ffprobe on the PATH.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
With SUBTITLES_TABLE=<file> how near the colours of pictures come is written there.
"""
import io
import os
import random
import re
import struct
import subprocess
import sys
import tempfile
import unittest
from dataclasses import dataclass
from pathlib import Path

import numpy as np
import pymupdf
from PIL import Image, ImageDraw, ImageFilter
from skimage.color import deltaE_ciede2000, lab2rgb, rgb2lab

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

KINDS = ("ase", "aco", "act", "gpl", "css")


@dataclass
class Swatch:
    name: str
    space: str
    numbers: tuple
    sort: str = "plain"
    group: str = ""


SWATCHES = [
    Swatch("Zemin", "RGB", (250, 245, 235)),
    Swatch("Kırmızı, çok sıcak", "CMYK", (0, 90, 85, 5), "global", "Sıcak renkler"),
    Swatch("Mürekkep 7 C", "Lab", (52, 60, -13), "spot", "Sıcak renkler"),
    Swatch("Синий", "RGB", (18, 24, 156), "plain", "冷色"),
    Swatch("深绿", "CMYK", (100, 20, 70, 40), "spot", "冷色"),
    Swatch("Gri %40", "grey", (60,)),
    Swatch("Black & <white>", "RGB", (0, 0, 0)),
    Swatch("Zemin", "RGB", (255, 254, 253)),
]


# Writers of samples

def two(text: str) -> bytes:
    return (text + "\0").encode("utf-16-be")


def write_ase(swatches: list[Swatch], letter_case: bool = False) -> bytes:
    blocks, group = [], ""
    for swatch in [*swatches, Swatch("", "", ())]:
        if swatch.group != group:
            if group:
                blocks.append((0xC002, b""))
            if swatch.group:
                name = two(swatch.group)
                blocks.append((0xC001, struct.pack(">H", len(name) // 2) + name))
            group = swatch.group
        if not swatch.space:
            break
        name = two(swatch.name)
        space, scale = {"RGB": (b"RGB ", (255,) * 3), "CMYK": (b"CMYK", (100,) * 4), "Lab": (b"Lab " if letter_case else b"LAB ", (100, 1, 1)), "grey": (b"Gray", (100,))}[swatch.space]
        body = struct.pack(">H", len(name) // 2) + name + space + b"".join(struct.pack(">f", number / whole) for number, whole in zip(swatch.numbers, scale))
        blocks.append((1, body + struct.pack(">H", ("global", "spot", "plain").index(swatch.sort))))
    return b"ASEF" + struct.pack(">HHI", 1, 0, len(blocks)) + b"".join(struct.pack(">HI", kind, len(body)) + body for kind, body in blocks)


def write_aco(swatches: list[Swatch], has_names: bool = True) -> bytes:
    def colour(swatch: Swatch) -> bytes:
        numbers = swatch.numbers
        space, values = {"RGB": lambda: (0, [number * 257 for number in numbers]), "CMYK": lambda: (2, [round((100 - number) * 655.35) for number in numbers]),
                         "Lab": lambda: (7, [number * 100 & 0xFFFF for number in numbers]), "grey": lambda: (8, [(100 - numbers[0]) * 100])}[swatch.space]()
        return struct.pack(">5H", space, *(values + [0] * 4)[:4])
    out = struct.pack(">HH", 1, len(swatches)) + b"".join(map(colour, swatches))
    if has_names:
        out += struct.pack(">HH", 2, len(swatches))
        out += b"".join(colour(swatch) + struct.pack(">I", len(two(swatch.name)) // 2) + two(swatch.name) for swatch in swatches)
    return out


def write_act(colours: list[tuple], has_count: bool = True) -> bytes:
    table = b"".join(map(bytes, colours)).ljust(768, b"\0")
    return table + (struct.pack(">HH", len(colours), 0xFFFF) if has_count else b"")


def write_gpl(swatches: list[Swatch]) -> str:
    return "GIMP Palette\nName: Örnek\nColumns: 4\n# a note\n" + "".join(f"{one.numbers[0]:3} {one.numbers[1]:3} {one.numbers[2]:3}\t{one.name}\n" for one in swatches)


# Readers of results

def read_ase(data: bytes) -> list[Swatch]:
    mark, version, low, count = struct.unpack(">4sHHI", data[:12])
    assert (mark, version, low) == (b"ASEF", 1, 0)
    at, group, found = 12, "", []
    for _ in range(count):
        kind, length = struct.unpack(">HI", data[at:at + 6])
        body = data[at + 6:at + 6 + length]
        at += 6 + length
        if kind == 0xC002:
            assert not body
            group = ""
            continue
        letters = struct.unpack(">H", body[:2])[0]
        name = body[2:2 + letters * 2].decode("utf-16-be")
        assert name.endswith("\0")
        if kind == 0xC001:
            group = name[:-1]
            continue
        rest = body[2 + letters * 2:]
        space = rest[:4]
        some, scale = {b"RGB ": ("RGB", (255,) * 3), b"CMYK": ("CMYK", (100,) * 4), b"LAB ": ("Lab", (100, 1, 1)), b"Gray": ("grey", (100,))}[space]
        numbers = struct.unpack(f">{len(scale)}f", rest[4:4 + 4 * len(scale)])
        sort = struct.unpack(">H", rest[4 + 4 * len(scale):])[0]
        found.append(Swatch(name[:-1], some, tuple(number * whole for number, whole in zip(numbers, scale)), ("global", "spot", "plain")[sort], group))
    assert at == len(data)
    return found


def read_aco(data: bytes) -> list[Swatch]:
    def colour(at: int) -> tuple[str, tuple]:
        space, *numbers = struct.unpack(">5H", data[at:at + 10])
        signed = [number - 65536 if number > 32767 else number for number in numbers]
        return {0: lambda: ("RGB", tuple(number / 257 for number in numbers[:3])), 2: lambda: ("CMYK", tuple(100 - number / 655.35 for number in numbers)),
                7: lambda: ("Lab", (numbers[0] / 100, signed[1] / 100, signed[2] / 100)), 8: lambda: ("grey", (100 - numbers[0] / 100,))}[space]()
    version, count = struct.unpack(">HH", data[:4])
    assert version == 1
    first = [colour(4 + at * 10) for at in range(count)]
    at = 4 + count * 10
    assert struct.unpack(">HH", data[at:at + 4]) == (2, count)
    at += 4
    found = []
    for number in range(count):
        space, numbers = colour(at)
        assert (space, numbers) == first[number]
        letters = struct.unpack(">I", data[at + 10:at + 14])[0]
        name = data[at + 14:at + 14 + letters * 2].decode("utf-16-be")
        assert name.endswith("\0")
        found.append(Swatch(name[:-1], space, numbers))
        at += 14 + letters * 2
    assert at == len(data)
    return found


def read_act(data: bytes) -> list[Swatch]:
    assert len(data) == 772
    count = struct.unpack(">H", data[768:770])[0]
    return [Swatch("", "RGB", tuple(data[at * 3:at * 3 + 3])) for at in range(count)]


def read_gpl(data: bytes) -> list[Swatch]:
    head, *lines = data.decode("utf-8").splitlines()
    assert head == "GIMP Palette" and lines[0].startswith("Name: ") and lines[1].startswith("Columns: ")
    found = []
    for line in lines[2:]:
        if not line.startswith("#"):
            numbers, name = line.split("\t")
            found.append(Swatch(name, "RGB", tuple(map(int, numbers.split()))))
    return found


def read_css(data: bytes) -> list[Swatch]:
    """What a browser sees of it: names and colours."""
    found = []
    for name, value in re.findall(r"^  --([\w-]+): ([^;]+);", data.decode("utf-8"), re.M):
        if value.startswith("#"):
            found.append(Swatch(name, "RGB", tuple(bytes.fromhex(value[1:]))))
        elif value.startswith("lab("):
            found.append(Swatch(name, "Lab", tuple(map(float, value[4:-1].split()))))
        else:
            found.append(Swatch(name, "RGB", tuple(float(one.rstrip("%")) * 2.55 for one in value[4:-1].split())))
    return found


READERS = {"ase": read_ase, "aco": read_aco, "act": read_act, "gpl": read_gpl, "css": read_css}


# Pictures whose colours are known

SETS = [
    ([(245, 240, 230), (30, 30, 36), (200, 60, 40), (240, 190, 70)], [0.6, 0.2, 0.1, 0.03]),
    ([(20, 60, 90), (240, 240, 240), (230, 110, 60), (90, 160, 170), (250, 210, 160)], [0.5, 0.15, 0.02, 0.2, 0.1]),
    ([(255, 255, 255), (0, 0, 0), (255, 221, 0)], [0.8, 0.1, 0.01]),
    ([(44, 62, 45), (120, 144, 90), (214, 206, 170), (160, 82, 45), (250, 250, 245), (90, 50, 30)], [0.3, 0.25, 0.2, 0.1, 0.05, 0.05]),
    ([(250, 200, 210), (240, 140, 160), (200, 40, 90), (110, 20, 60), (255, 245, 240)], [0.4, 0.2, 0.1, 0.1, 0.2]),
    ([(18, 18, 20), (60, 62, 70), (130, 134, 145), (220, 222, 228), (0, 122, 255)], [0.5, 0.2, 0.1, 0.1, 0.015]),
    ([(235, 225, 200), (195, 165, 110), (120, 80, 40), (50, 90, 80), (20, 40, 50), (220, 90, 60), (150, 30, 40)], [0.3, 0.2, 0.15, 0.1, 0.1, 0.02, 0.02]),
]


def poster(random_: np.random.Generator, colours: list, shares: list, size: tuple = (600, 400)) -> Image.Image:
    """One ground, and shapes with soft edges."""
    big = Image.new("RGB", (size[0] * 2, size[1] * 2), colours[0])
    draw = ImageDraw.Draw(big)
    for colour, share in list(zip(colours, shares))[1:]:
        left = share * size[0] * size[1] * 4
        while left > 0:
            wide, high = random_.integers(20, 260, 2)
            x, y = random_.integers(0, size[0] * 2 - 20), random_.integers(0, size[1] * 2 - 20)
            is_round = random_.random() < 0.5
            (draw.ellipse if is_round else draw.rectangle)([x, y, x + wide, y + high], fill=colour)
            left -= wide * high * (0.78 if is_round else 1)
    return big.resize(size, Image.LANCZOS)


def photo(random_: np.random.Generator, colours: list, shares: list) -> Image.Image:
    """The same, lit from one side and with grain."""
    dots = np.asarray(poster(random_, colours, shares), float) / 255
    y, x = np.mgrid[:dots.shape[0], :dots.shape[1]]
    light = 0.80 + 0.35 * x / dots.shape[1] + 0.05 * np.sin(y / 40)
    dots = np.where(dots <= 0.04045, dots / 12.92, ((dots + 0.055) / 1.055) ** 2.4) * light[..., None]
    dots = np.clip(dots, 0, 1)
    dots = np.where(dots <= 0.0031308, dots * 12.92, 1.055 * dots ** (1 / 2.4) - 0.055) * 255 + random_.normal(0, 5, dots.shape)
    return Image.fromarray(np.clip(dots, 0, 255).astype(np.uint8)).filter(ImageFilter.GaussianBlur(0.7))


def lab(colours: object) -> np.ndarray:
    return rgb2lab(np.asarray(colours, float).reshape(1, -1, 3) / 255)[0]


def middles(points: np.ndarray, count: int) -> np.ndarray:
    """The best of three runs of k-means in Lab."""
    best = None
    for seed in range(3):
        random_ = np.random.default_rng(seed)
        centres = [points[random_.integers(len(points))]]
        for _ in range(count - 1):
            far = np.min([((points - centre) ** 2).sum(1) for centre in centres], 0)
            centres.append(points[random_.choice(len(points), p=far / far.sum())])
        centres = np.array(centres)
        for _ in range(30):
            own = ((points[:, None] - centres[None]) ** 2).sum(2).argmin(1)
            centres = np.array([points[own == at].mean(0) if (own == at).any() else centres[at] for at in range(count)])
        fault = ((points - centres[own]) ** 2).sum()
        if best is None or fault < best[0]:
            best = fault, centres
    return best[1]


def fault(true: list, found: np.ndarray) -> tuple[float, float, int, int]:
    """How far each true colour is from the nearest found one: on average and at worst, how many are missed, and how many are no true ones."""
    far = deltaE_ciede2000(lab(true)[:, None], found[None])
    return far.min(1).mean(), far.min(1).max(), int((far.min(1) > 10).sum()), int((far.min(0) > 10).sum())


class Palettes(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()

    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def ask(self, *words: object) -> subprocess.CompletedProcess[str]:
        return subprocess.run([self.program, *map(str, words)], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

    def convert(self, source: str | bytes, name: str, to: str) -> tuple[bytes, str]:
        path = self.folder / name
        path.write_bytes(source if isinstance(source, bytes) else source.encode("utf-8"))
        run = self.ask(path, self.folder / "out", "--to", to, "--overwrite")
        self.assertEqual(run.returncode, 0, f"{name} to {to}: {run.stderr}")
        return (self.folder / "out" / f"{path.stem}.{to}").read_bytes(), run.stdout

    def tell(self, *words: str) -> None:
        if table := os.environ.get("SUBTITLES_TABLE"):
            with open(table, "a", encoding="utf-8") as file:
                file.write("\t".join(words) + "\n")

    def same(self, found: list[Swatch], source: list[Swatch], what: str, *, has_all: bool = False, slack: float = 0.01) -> None:
        self.assertEqual(len(found), len(source), what)
        for one, other in zip(found, source):
            self.assertEqual((one.name, one.space), (other.name, other.space), what)
            self.assertTrue(np.allclose(one.numbers, other.numbers, atol=slack), f"{what}: {one} {other}")
            if has_all:
                self.assertEqual((one.sort, one.group), (other.sort, other.group), what)

    def test_ase_and_aco_keep_every_number(self) -> None:
        for source in (write_ase(SWATCHES), write_ase(SWATCHES, letter_case=True)):
            path, said = self.convert(source, "a.ase", "aco")
            self.same(read_aco(path), SWATCHES, "aco")
            self.assertIn("the groups are not there, all colours stand in one row", said)
            self.assertIn("spot colours became ordinary ones", said)
        file, said = self.convert(write_aco(SWATCHES), "a.aco", "ase")
        self.same(read_ase(file), SWATCHES, "ase")
        self.assertNotIn("not there", said)
        # Older files of Photoshop have no names; then a colour is called by its numbers.
        file, _ = self.convert(write_aco(SWATCHES[:2], has_names=False), "old.aco", "ase")
        self.assertEqual([one.name for one in read_ase(file)], ["R=250 G=245 B=235", "C=0 M=90 Y=85 K=5"])

    def test_a_style_sheet_keeps_all_of_an_ase(self) -> None:
        source = write_ase(SWATCHES)
        sheet, said = self.convert(source, "a.ase", "css")
        self.assertNotIn("not there", said)
        back, _ = self.convert(sheet, "back.css", "ase")
        self.assertEqual(back, source)
        seen = read_css(sheet)
        self.assertEqual([one.name for one in seen], ["zemin", "kirmizi-cok-sicak", "murekkep-7-c", "синий", "深绿", "gri-40", "black-white", "zemin-2"])
        self.assertEqual((seen[0].numbers, seen[3].numbers, seen[2].numbers), ((250, 245, 235), (18, 24, 156), (52, 60, -13)))

    def test_kinds_of_a_screen_get_its_colours(self) -> None:
        plain = [one for one in SWATCHES if one.space == "RGB"]
        for to in ("gpl", "act", "css"):
            for name, source in (("a.ase", write_ase(plain)), ("a.aco", write_aco(plain)), ("a.gpl", write_gpl(plain))):
                if name.endswith(to):
                    continue
                file, _ = self.convert(source, name, to)
                found = READERS[to](file)
                self.assertEqual([one.numbers for one in found], [one.numbers for one in plain], f"{name} {to}")
                if to == "gpl":
                    self.assertEqual([one.name for one in found], [one.name for one in plain])
        file, said = self.convert(write_ase(SWATCHES), "a.ase", "gpl")
        self.assertIn("colours of other kinds became RGB, as a screen shows them", said)
        # Lab on white paper as a screen shows it.
        seen = lab([read_gpl(file)[2].numbers])[0]
        # From one white to the other as everybody does it, so not the same numbers.
        self.assertLess(deltaE_ciede2000(seen, lab([tuple(int(round(light * 255)) for light in lab2rgb(np.array([[[52, 60, -13]]], float), illuminant="D50")[0, 0])])[0]), 6)
        self.assertIn("# Group: Sıcak renkler\n", file.decode("utf-8"))
        back, _ = self.convert(file, "back.gpl", "ase")
        self.assertEqual([one.group for one in read_ase(back)], [one.group for one in SWATCHES])

    def test_tables_of_photoshop(self) -> None:
        colours = [(10, 20, 30), (0, 0, 0), (255, 255, 255), (9, 8, 7)]
        for has_count in (True, False):
            file, _ = self.convert(write_act(colours, has_count), "a.act", "gpl")
            self.assertEqual([one.numbers for one in read_gpl(file)], colours)
        many = [(at % 256, at * 7 % 256, at * 13 % 256) for at in range(300)]
        file, said = self.convert(write_gpl([Swatch("", "RGB", one) for one in many]), "many.gpl", "act")
        self.assertIn("only the first 256 colours are there", said)
        self.assertEqual([one.numbers for one in read_act(file)], many[:256])

    def test_sheets_of_other_people(self) -> None:
        text = """@use "sass:math";
// Brand
$brand: #C8102E;
$brand-soft: rgba($brand, .5);
$ink: hsl(222.2 47.4% 11.2%) !default;
$map: ("a": red);
/* Neutrals */
$paper: ivory;
$size: 12px;
"""
        file, _ = self.convert(text, "a.scss", "gpl")
        found = {one.name: one.numbers for one in read_gpl(file)}
        self.assertEqual((found["brand"], found["ink"], found["paper"]), ((200, 16, 46), (15, 23, 42), (255, 255, 240)))
        self.assertNotIn("size", found)
        file, _ = self.convert("@tint: #123;\n@other: @tint;\n", "a.less", "ase")
        self.assertEqual([one.name for one in read_ase(file)], ["tint", "other"])

    def test_a_chart_shows_the_very_colours(self) -> None:
        file, _ = self.convert(write_ase(SWATCHES), "a.ase", "png")
        picture = Image.open(io.BytesIO(file)).convert("RGB")
        have = {colour for _, colour in picture.getcolors(1 << 24)}
        screen = [one.numbers for one in read_gpl(self.convert(write_ase(SWATCHES), "a.ase", "gpl")[0])]
        counts = {colour: count for count, colour in picture.getcolors(1 << 24)}
        for colour in screen:
            self.assertIn(colour, have)
            self.assertGreater(counts[colour], 60_000, colour)
        file, _ = self.convert(write_ase(SWATCHES), "a.ase", "pdf")
        document = pymupdf.open(stream=file)
        self.assertEqual(document.page_count, 1)
        text = document[0].get_text()
        for word in ("Zemin", "Kırmızı, çok sıcak", "Mürekkep 7 C", "Синий", "深绿", "Sıcak renkler", "冷色", "CMYK 0 90 85 5", "Lab 52 60 -13", "#12189C", "K 40", "Spot colour", "8 colours"):
            self.assertIn(word, text.replace("\n", " ") if " " in word else text, word)
        inks = [document.xref_object(xref) for xref in range(1, document.xref_length())]
        self.assertEqual(" ".join(inks).count("/Separation"), 2)
        whole = b"".join(page.read_contents() for page in document)
        self.assertRegex(whole, rb"(?<![\d.])0 0?\.90* 0?\.850* 0?\.050* k")
        self.assertRegex(" ".join(inks), r"/Lab")
        self.assertFalse([font for font in document[0].get_fonts() if font[1] == "n/a"], "every font is embedded")

    def test_large_palettes_take_several_pages(self) -> None:
        many = [Swatch(f"Colour {at}", "RGB", (at % 256, at * 7 % 256, at * 13 % 256), group=f"Group {at // 50}") for at in range(1200)]
        file, _ = self.convert(write_ase(many), "many.ase", "pdf")
        document = pymupdf.open(stream=file)
        text = "".join(page.get_text() for page in document)
        self.assertGreater(document.page_count, 5)
        self.assertTrue(all(f"Colour {at}\n" in text for at in range(1200)))
        for page in document:
            self.assertTrue(all(block[3] <= page.rect.height - 30 for block in page.get_text("blocks")))
        file, said = self.convert(write_ase(many), "many.ase", "png")
        self.assertIn("only the first 600 colours are there", said)
        self.assertLess(Image.open(io.BytesIO(file)).height, 12_000)

    def test_the_colours_of_a_picture(self) -> None:
        random_ = np.random.default_rng(3)
        total = {"ours": [], "k-means": [], "median cut": []}
        for number, (colours, shares) in enumerate(SETS):
            pressed = io.BytesIO()
            poster(random_, colours, shares).save(pressed, "JPEG", quality=70)
            for name, picture in (("poster.png", poster(random_, colours, shares)), ("poster.jpg", Image.open(pressed).convert("RGB")), ("photo.png", photo(random_, colours, shares))):
                data = io.BytesIO()
                if name.endswith("jpg"):
                    data = pressed
                else:
                    picture.save(data, "PNG")
                file, _ = self.convert(data.getvalue(), name, "ase")
                found = read_ase(file)
                self.assertEqual(len({one.name for one in found}), len(found), "every colour has a name of its own")
                points = lab(np.asarray(picture.resize((150, 100), Image.NEAREST)))
                cut = picture.quantize(len(colours), Image.Quantize.MEDIANCUT).getpalette()[:len(colours) * 3]
                rows = {"ours": lab([one.numbers for one in found]), "k-means": middles(points, len(colours)), "median cut": lab(np.array(cut).reshape(-1, 3))}
                for way, some in rows.items():
                    total[way].append((*fault(colours, some), len(some) - len(colours)))
                self.assertLess(total["ours"][-1][1], 5, f"{name} {number}")
        means = {way: np.mean(rows, 0).round(2) for way, rows in total.items()}
        for way, row in means.items():
            self.tell("picture", way, *map(str, row))
        self.assertLess(means["ours"][0], means["k-means"][0])
        self.assertLess(means["ours"][0], means["median cut"][0])
        self.assertEqual(means["ours"][2], 0)

    def test_a_clear_picture_gives_what_can_be_seen(self) -> None:
        picture = Image.new("RGBA", (300, 200), (255, 0, 255, 0))
        ImageDraw.Draw(picture).rectangle([50, 50, 250, 150], fill=(20, 120, 220, 255))
        data = io.BytesIO()
        picture.save(data, "PNG")
        found = read_ase(self.convert(data.getvalue(), "a.png", "ase")[0])
        self.assertEqual([tuple(round(number) for number in one.numbers) for one in found], [(20, 120, 220)])

    def test_broken_files_are_refused(self) -> None:
        random_ = random.Random(5)
        for name, data in (("a.ase", write_ase(SWATCHES)), ("a.aco", write_aco(SWATCHES)), ("a.act", write_act([(1, 2, 3)])), ("a.gpl", write_gpl(SWATCHES[:1]).encode()),
                           ("a.css", self.convert(write_ase(SWATCHES), "a.ase", "css")[0])):
            for turn in range(12):
                broken = bytearray(data[:random_.randrange(len(data))] if turn % 2 else data)
                for _ in range(1 + turn):
                    if broken:
                        broken[random_.randrange(len(broken))] = random_.randrange(256)
                path = self.folder / name
                path.write_bytes(bytes(broken))
                for to in ("css", "pdf") if name != "a.css" else ("ase",):
                    run = self.ask(path, self.folder / "out", "--to", to, "--overwrite")
                    self.assertNotEqual(run.returncode, PANIC, run.stderr)
                    self.assertIn(run.returncode, (0, 1), run.stderr)


if __name__ == "__main__":
    unittest.main()
