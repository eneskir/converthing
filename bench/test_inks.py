"""Converts pictures and pages whose colours are inks, packed in every way, and compares them with what LittleCMS makes of the
profile they carry, or of ours if they carry none.

Needs ffmpeg and ffprobe on the PATH.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
import io
import struct
import subprocess
import sys
import tempfile
import unittest
import zlib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
import pymupdf
from PIL import Image, ImageCms
from scipy.ndimage import binary_dilation
from skimage.color import deltaE_ciede2000, rgb2lab

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402

WIDTH, HEIGHT = 330, 210
COATED = (HERE.parent / "core/src/coated.icc").read_bytes()
SCREEN = "print colours (CMYK) became screen colours"
# In CIEDE2000, where 1 is hardly seen. JPEGs blur a little.
UNSEEN = 1.5
INKS = np.array([(1, 0, 0, 0), (0, 1, 0, 0), (1, 0, 1, 0), (1, 0.8, 0.2, 0.4), (0, 0, 0, 0.5)])


def other_profile():
    """Ours with green for blue and red for yellow, so that nobody can take it for another."""
    begin = COATED.index(b"mft2")
    side = COATED[begin + 10]
    grid = begin + 52 + 4 * 256 * 2
    colours = np.frombuffer(COATED[grid : grid + side**4 * 6], ">u2").reshape(-1, 3)[:, [0, 2, 1]]
    return COATED[:grid] + colours.tobytes() + COATED[grid + side**4 * 6 :]


OTHER = other_profile()


def display_p3():
    """The colours of the pictures that telephones take."""
    profile = bytearray(ImageCms.ImageCmsProfile(ImageCms.createProfile("sRGB")).tobytes().replace(b"sRGB", b"Wide"))
    profile = bytearray(bytes(profile).replace("sRGB".encode("utf-16-be"), "Wide".encode("utf-16-be")))
    lights = {b"rXYZ": (0.5151, 0.2412, -0.0011), b"gXYZ": (0.2920, 0.6922, 0.0419), b"bXYZ": (0.1571, 0.0666, 0.7841)}
    for entry in range(132, 132 + 12 * struct.unpack(">I", profile[128:132])[0], 12):
        name, place, _ = struct.unpack(">4sII", profile[entry : entry + 12])
        if name in lights:
            profile[place + 8 : place + 20] = struct.pack(">3i", *(round(light * 65536) for light in lights[name]))
    return bytes(profile)


STRONG = display_p3()


def strips():
    y, x = np.mgrid[:HEIGHT, :WIDTH]
    return INKS[x // (WIDTH // 5)] * (1 - (y // (HEIGHT // 3))[..., None] * 0.3)


INK = np.round(strips() * 255).astype(np.uint8)
FINE = np.round(strips() * 65535).astype(np.uint16)
SEEN = np.where(np.arange(WIDTH) < 100, 128, 255).astype(np.uint8) * np.ones((HEIGHT, 1), np.uint8)


def on_screen(profile):
    exact = 0x0040 | 0x0100
    flags = ImageCms.Flags.BLACKPOINTCOMPENSATION | exact
    source = ImageCms.ImageCmsProfile(io.BytesIO(profile))
    screen = ImageCms.createProfile("sRGB")
    picture = Image.fromarray(INK, "CMYK")
    return np.asarray(ImageCms.profileToProfile(picture, source, screen, renderingIntent=1, outputMode="RGB", flags=flags))


def tiff(blocks, end="<", profile=b"", **tags):
    """A TIFF of these packed blocks. Tags are given as t and their number."""
    named = {int(name[1:]): value if isinstance(value, list) else [value] for name, value in tags.items()}
    tiled = 322 in named
    places = [int(place) for place in np.cumsum([8] + [len(block) for block in blocks])[:-1]]
    channels = named.setdefault(277, [4])[0]
    named = {256: [WIDTH], 257: [HEIGHT], 258: [8] * channels, 262: [5], 278: [HEIGHT]} | named
    named |= {324 if tiled else 273: places, 325 if tiled else 279: [len(block) for block in blocks]}
    body = b"".join(blocks)
    body += bytes(len(body) % 2)
    entries, later, first = b"", b"", 8 + len(body)
    behind = first + 2 + 12 * (len(named) + bool(profile)) + 4
    for name in sorted([*named, *([34675] if profile else [])]):
        is_profile = name == 34675
        values = profile if is_profile else struct.pack(f"{end}{len(named[name])}I", *named[name])
        count = len(values) if is_profile else len(named[name])
        value = values if len(values) == 4 else struct.pack(end + "I", behind + len(later))
        entries += struct.pack(end + "HHI", name, 7 if is_profile else 4, count) + value
        later += b"" if len(values) == 4 else values + bytes(len(values) % 2)
    head = (b"II*\0" if end == "<" else b"MM\0*") + struct.pack(end + "I", first)
    return head + body + struct.pack(end + "H", len(entries) // 12) + entries + bytes(4) + later


def differences(rows, step):
    told = rows.copy()
    told[:, step:] = rows[:, step:] - rows[:, :-step]
    return told


def runs(row):
    """The packing of Photoshop, with every byte alone or in a run."""
    out, at = b"", 0
    while at < len(row):
        count = 1
        while at + count < len(row) and count < 128 and row[at + count] == row[at]:
            count += 1
        out += bytes([257 - count, row[at]]) if count > 1 else bytes([0, row[at]])
        at += count
    return out


def photoshop(is_fine=False, is_packed=True, profile=b"", is_clear=False, is_large=False, has_selection=False):
    most = 65535 if is_fine else 255
    planes = [most - (FINE if is_fine else INK)[..., ink].astype(float) for ink in range(4)]
    if is_clear:
        share = SEEN / 255
        planes = [plane * share + (1 - share) * most for plane in planes] + [share * most]
    if has_selection:
        planes.append(np.where(SEEN < 255, 0, most))
    planes = [np.round(plane).astype(">u2" if is_fine else np.uint8) for plane in planes]
    long = ">Q" if is_large else ">I"
    piece = b"8BIM" + struct.pack(">HHI", 1039, 0, len(profile)) + profile + bytes(len(profile) % 2) if profile else b""
    layer = struct.pack(">h4iH", -1 if is_clear else 1, 0, 0, 0, 0, 0) + b"8BIMnorm" + bytes([255, 0, 0, 0]) + struct.pack(">I", 12) + bytes(12)
    if is_fine:
        layer += bytes(-len(layer) % 4)
        layers = struct.pack(long, 0) + bytes(4) + b"8BIMLr16" + struct.pack(long, len(layer)) + layer
        layers += b"8BIMMt16" + struct.pack(long, 0) if is_clear else b""
    else:
        layers = struct.pack(long, len(layer)) + layer + bytes(4)
    head = b"8BPS" + struct.pack(">H6xHIIHH", 1 + is_large, len(planes), HEIGHT, WIDTH, 16 if is_fine else 8, 4) + bytes(4)
    head += struct.pack(">I", len(piece)) + piece + struct.pack(long, len(layers)) + layers
    if not is_packed:
        return head + b"\0\0" + b"".join(plane.tobytes() for plane in planes)
    rows = [runs(row.tobytes()) for plane in planes for row in plane]
    lengths = struct.pack(f">{len(rows)}{'I' if is_large else 'H'}", *map(len, rows))
    return head + b"\0\1" + lengths + b"".join(rows)


def saved(kind, **options):
    file = io.BytesIO()
    Image.fromarray(INK, "CMYK").save(file, kind, **options)
    return file.getvalue()


def pictures():
    def rows(dots, count, pack):
        return [pack(dots[y : y + count]) for y in range(0, HEIGHT, count)]

    def flate(dots):
        return zlib.compress(dots.tobytes())

    def fine(end):
        return rows(FINE.reshape(HEIGHT, -1), 40, lambda part: flate(differences(part, 4).astype(end + "u2")))

    good = {"quality": 98, "subsampling": 0}
    tiled = np.zeros((256, 384, 4), np.uint8)
    tiled[:HEIGHT, :WIDTH] = INK
    tiles = [flate(tiled[y : y + 64, x : x + 128]) for y in range(0, 256, 64) for x in range(0, 384, 128)]
    planes = [part for ink in range(4) for part in rows(INK[..., ink], 64, np.ndarray.tobytes)]
    five = np.dstack([INK, SEEN]).tobytes()
    return {
        "plain.jpg": saved("JPEG", **good),
        "own.jpg": saved("JPEG", icc_profile=OTHER, **good),
        "steps.jpg": saved("JPEG", progressive=True, **good),
        "lzw.tif": saved("TIFF", compression="tiff_lzw"),
        "runs.tif": saved("TIFF", compression="packbits"),
        "jpeg.tif": saved("TIFF", compression="jpeg", quality=98),
        "own.tif": tiff(rows(INK, 50, np.ndarray.tobytes), end=">", profile=OTHER, t278=50),
        "planes.tif": tiff(planes, t278=64, t284=2),
        "differences.tif": tiff(rows(INK.reshape(HEIGHT, -1), 40, lambda part: flate(differences(part, 4))), t259=8, t278=40, t317=2),
        "fine-own.tif": tiff(fine("<"), profile=OTHER, t258=[16] * 4, t259=8, t278=40, t317=2),
        "fine-big.tif": tiff(fine(">"), end=">", t258=[16] * 4, t259=8, t278=40, t317=2),
        "tiles.tif": tiff(tiles, t259=8, t322=128, t323=64),
        "clear.tif": tiff([five], t277=5, t338=2),
        "selection.tif": tiff([five], t277=5, t338=0),
        **{f"turned-{turn}.tif": tiff([INK.tobytes()], t274=turn) for turn in range(2, 9)},
        "raw.psd": photoshop(is_packed=False),
        "own.psd": photoshop(profile=OTHER),
        "fine-own.psd": photoshop(is_fine=True, is_packed=False, profile=OTHER),
        "clear.psd": photoshop(is_clear=True),
        "fine-clear.psd": photoshop(is_fine=True, is_clear=True),
        "large-clear.psb": photoshop(is_fine=True, is_clear=True, is_large=True),
        "large-own.psb": photoshop(is_large=True, profile=OTHER),
        "selection.psd": photoshop(has_selection=True),
    }


TURNS = {
    2: lambda dots: dots[:, ::-1],
    3: lambda dots: dots[::-1, ::-1],
    4: lambda dots: dots[::-1],
    5: lambda dots: dots.transpose(1, 0, 2),
    6: lambda dots: np.rot90(dots, -1),
    7: lambda dots: dots.transpose(1, 0, 2)[::-1, ::-1],
    8: lambda dots: np.rot90(dots, 1),
}


def page(content, space="", profile=None, intent=False):
    """A page of 330 by 210 points. `space` names colour spaces, with {} for the profile."""
    file = pymupdf.open()
    sheet = file.new_page(width=WIDTH, height=HEIGHT)
    told = file.get_new_xref()
    if profile:
        file.update_object(told, "<</N 4>>")
        file.update_stream(told, profile, new=True)
    picture = file.get_new_xref()
    head = f"<</Type/XObject/Subtype/Image/Width {WIDTH}/Height {HEIGHT}/BitsPerComponent 8/ColorSpace/DeviceCMYK>>"
    file.update_object(picture, head)
    file.update_stream(picture, INK.tobytes(), new=True)
    form = file.get_new_xref()
    file.update_object(form, f"<</Type/XObject/Subtype/Form/BBox[0 0 {WIDTH} {HEIGHT}]>>")
    file.update_stream(form, FILLS.encode(), new=True)
    drawn = file.get_new_xref()
    file.update_object(drawn, "<<>>")
    file.update_stream(drawn, content.encode(), new=True)
    sheet.set_contents(drawn)
    spaces = f"/ColorSpace<<{space.format(f'[/ICCBased {told} 0 R]')}>>" if space else ""
    file.xref_set_key(sheet.xref, "Resources", f"<<{spaces}/XObject<</P {picture} 0 R/F {form} 0 R>>>>")
    if intent:
        kind = f"[<</Type/OutputIntent/S/GTS_PDFX/OutputConditionIdentifier(Other)/DestOutputProfile {told} 0 R>>]"
        file.xref_set_key(file.pdf_catalog(), "OutputIntents", kind)
    return file.tobytes()


def fills(operator="k"):
    parts = []
    for row in range(3):
        for number, ink in enumerate(INKS * (1 - row * 0.3)):
            inks = " ".join(f"{part:.4f}" for part in ink)
            parts.append(f"{inks} {operator} {number * WIDTH // 5} {(2 - row) * HEIGHT // 3} {WIDTH // 5} {HEIGHT // 3} re f")
    return "\n".join(parts)


FILLS = fills()
IMAGE = f"{WIDTH} 0 0 {HEIGHT} 0 0 cm /P Do"


def pages():
    return {
        "fills.pdf": page(FILLS),
        "picture.pdf": page(IMAGE),
        "form.pdf": page("/F Do"),
        "named.pdf": page("/DeviceCMYK cs " + fills("sc")),
        "own.pdf": page("/A cs " + fills("sc"), "/A {}", OTHER),
        "usual-own.pdf": page(FILLS, "/DefaultCMYK {}", OTHER),
        "intent-own.pdf": page(FILLS, profile=OTHER, intent=True),
        "intent-form-own.pdf": page("/F Do", profile=OTHER, intent=True),
        "intent-picture-own.pdf": page(IMAGE, profile=OTHER, intent=True),
    }


def off(view, wanted, blur=2):
    """The largest difference that can be seen, away from the edges."""
    light = wanted.astype(float).sum(2)
    steps = np.abs(np.diff(light, axis=1, prepend=light[:, :1])) + np.abs(np.diff(light, axis=0, prepend=light[:1]))
    apart = deltaE_ciede2000(rgb2lab(view / 255), rgb2lab(wanted / 255))
    return apart[~binary_dilation(steps > 6, iterations=blur)].max()


class Inks(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.exe = build()
        cls.place = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        cls.folder = Path(cls.place.name)
        cls.wanted = {is_own: on_screen(OTHER if is_own else COATED) for is_own in (False, True)}
        cls.files = pictures() | pages()
        for name, data in cls.files.items():
            (cls.folder / name).write_bytes(data)

    @classmethod
    def tearDownClass(cls):
        cls.place.cleanup()

    def converted(self, name, to):
        out = self.folder / f"{name}-{to}"
        done = subprocess.run(
            [self.exe, self.folder / name, out, "--to", to], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER
        )
        self.assertEqual(done.returncode, 0, f"{name}: {done.stdout}{done.stderr}")
        return next(out.rglob("*.*")), done.stdout

    def each(self, names, check):
        with ThreadPoolExecutor(4) as pool:
            for name, checked in [(name, pool.submit(check, name)) for name in names]:
                with self.subTest(name):
                    checked.result()

    def look(self, name):
        turn = int(name.split("-")[1][0]) if name.startswith("turned") else 1
        return TURNS.get(turn, lambda dots: dots)(self.wanted["own" in name])

    def test_the_two_profiles_look_different(self):
        self.assertGreater(off(self.wanted[True], self.wanted[False]), 20)

    def test_pictures_look_as_their_profile_says(self):
        def check(name):
            made, told = self.converted(name, "png")
            view = np.asarray(Image.open(made).convert("RGBA"))
            wanted = self.look(name)
            self.assertEqual(view.shape[:2], wanted.shape[:2], name)
            self.assertLess(off(view[..., :3], wanted, 9 if "jp" in name else 2), UNSEEN, name)
            seen = SEEN if "clear" in name else np.full(wanted.shape[:2], 255)
            self.assertLessEqual(np.abs(view[..., 3].astype(int) - seen).max(), 1, name)
            self.assertIn(SCREEN, told, name)

        self.each(list(pictures()), check)

    def test_a_pdf_keeps_the_inks_of_a_picture(self):
        def check(name):
            made, told = self.converted(name, "pdf")
            self.assertNotIn(SCREEN, told, name)
            with pymupdf.open(made) as file:
                number, cover, _, _, depth, *_ = file[0].get_images()[0]
                space = file.xref_get_key(number, "ColorSpace")[1]
                stored = pymupdf.Pixmap(file, number)
                self.assertEqual(bool(cover), "clear" in name, name)
                self.assertEqual(depth, 16 if name.startswith(("fine", "large-clear")) else 8, name)
                self.assertEqual(stored.colorspace.n, 4, name)
                if "own" in name:
                    profile = int(space.split("ICCBased ")[1].split()[0])
                    self.assertEqual(file.xref_stream(profile), OTHER, name)
                else:
                    self.assertEqual(space, "/DeviceCMYK", name)
                upright = file[0].rect.width > file[0].rect.height
                self.assertEqual(upright, self.look(name).shape[1] > self.look(name).shape[0], name)
                if name.endswith((".tif", ".psd", ".psb")) and depth == 8 and "jp" not in name:
                    inks = np.frombuffer(stored.samples, np.uint8).reshape(HEIGHT, WIDTH, -1)[..., :4].astype(int)
                    self.assertLessEqual(np.abs(inks - INK).max(), 1, name)

        self.each(list(pictures()), check)

    def test_pages_look_as_their_profile_says(self):
        def check(name):
            made, _ = self.converted(name, "png")
            view = Image.open(made).convert("RGB")
            wanted = Image.fromarray(self.look(name)).resize(view.size, Image.NEAREST)
            self.assertLess(off(np.asarray(view), np.asarray(wanted), 6), UNSEEN, name)

        self.each(list(pages()), check)

    def test_strong_colours_stay_strong_without_a_profile(self):
        y, x = np.mgrid[:240, :240]
        colours = np.array([(255, 0, 0), (0, 255, 0), (40, 200, 90), (250, 180, 20), (128, 128, 128), (0, 90, 255)], np.uint8)
        picture = Image.fromarray(colours[x // 80 + y // 120 * 3])
        source = ImageCms.ImageCmsProfile(io.BytesIO(STRONG))
        wanted = np.asarray(ImageCms.profileToProfile(picture, source, ImageCms.createProfile("sRGB"), renderingIntent=1, flags=0x140))
        self.assertGreater(off(np.asarray(picture), wanted), 2)
        picture.save(self.folder / "strong.png", icc_profile=STRONG)
        seen = Image.fromarray(np.where(x < 120, 100, 255).astype(np.uint8))
        clear = picture.copy()
        clear.putalpha(seen)
        clear.save(self.folder / "strong-clear.png", icc_profile=STRONG)
        for to in ("bmp", "gif", "ico", "avif"):
            with self.subTest(to):
                made, told = self.converted("strong.png", to)
                self.assertNotIn("strong colours", told)
                view = np.asarray(Image.open(made).convert("RGB"))
                self.assertLess(off(view, wanted, 6), UNSEEN)
        made, _ = self.converted("strong-clear.png", "ico")
        view = np.asarray(Image.open(made).convert("RGBA"))
        self.assertLess(off(view[..., :3], wanted), UNSEEN)
        self.assertLessEqual(np.abs(view[..., 3].astype(int) - np.asarray(seen)).max(), 1)
        made, _ = self.converted("strong.png", "webp")
        self.assertEqual(Image.open(made).info["icc_profile"], STRONG)

    def test_a_cut_picture_says_so_and_keeps_its_colours(self):
        for name in ("plain.jpg", "raw.psd"):
            with self.subTest(name):
                data = self.files[name]
                (self.folder / f"cut-{name}").write_bytes(data[: len(data) * 9 // 10])
                made, told = self.converted(f"cut-{name}", "png")
                self.assertIn("it ends before the picture does", told)
                view = np.asarray(Image.open(made).convert("RGB"))
                self.assertLess(off(view[:60], self.look(name)[:60], 9), UNSEEN)


if __name__ == "__main__":
    unittest.main()
