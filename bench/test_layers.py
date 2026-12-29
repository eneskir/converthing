"""Photoshop files with layers, made here, become CorelDRAW files whose layers are layers, and pictures even where the file
holds no finished one. The drawings are read with the reader of `cdr_read.py` and drawn by MuPDF; what a picture should show
is put together from the layers by `flatten.py`, which shares no code with the converter.

Needs ffmpeg and ffprobe on the PATH.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
import json
import struct
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
import pymupdf
from PIL import Image
from scipy.ndimage import uniform_filter

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from cdr_check import COORDINATES, CURVE, PICTURE, STYLE, objects, own_faults, pixels, style, subpaths  # noqa: E402
from cdr_draw import BLENDS, Drawing  # noqa: E402
from cdr_read import Package, loda  # noqa: E402
from flatten import BLEND, blended, flattened  # noqa: E402
from patience import HANGS_AFTER  # noqa: E402
from psd_make import (  # noqa: E402
    Layer, bevel, box, colour_over, effects, ellipse, gradient_fill, letters, satin, shadow, single_colour, stroke, write_psd,
)
from psd_read import read_psd  # noqa: E402
from test_converter import build  # noqa: E402

WIDTH, HEIGHT = SIZE = (240, 160)
# What CorelDRAW calls the ways of mixing that Photoshop has too.
ALIKE = {
    "Normal": "norm", "Multiply": "mul ", "Lighten": "lite", "Darken": "dark", "Color": "colr", "Hue": "hue ", "Saturation": "sat ",
    "Luminosity": "lum ", "Difference": "diff", "Screen": "scrn", "Overlay": "over", "SoftLight": "sLit", "HardLight": "hLit",
    "ColorDodge": "div ", "ColorBurn": "idiv", "Exclusion": "smud",
}
NAME = 1000
UNIT = 254000 / 72


def waves(width, height, seed, channels=3):
    """Colours that change slowly, each picture in its own way."""
    down, across = np.mgrid[:height, :width]
    turns = np.random.default_rng(seed).uniform(0, 6.3, (channels, 3))
    return np.dstack([0.5 + 0.45 * np.sin(across / 31 * (1 + a / 9) + down / 23 * (1 + b / 9) + c) for a, b, c in turns])


def soft(width, height):
    """Solid in the middle, clear at the edges."""
    down, across = np.mgrid[:height, :width]
    return np.clip(1.4 - 1.4 * np.hypot((across - width / 2) / (width / 2), (down - height / 2) / (height / 2)), 0, 1)


def ground(channels=3):
    return Layer("Ground", waves(WIDTH, HEIGHT, 1, channels))


def spot(name="Spot", seed=2, channels=3, **more):
    return Layer(name, waves(120, 90, seed, channels), soft(120, 90), 50, 30, **more)


def over_white(picture):
    solid = picture[..., 3:].astype(float) / 255
    return picture[..., :3] * solid + 255 * (1 - solid)


class OfLayers(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()
        holder = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        cls.addClassCleanup(holder.cleanup)
        cls.folder = Path(holder.name)

    def made(self, layers, to, size=SIZE, ending="psd", **more):
        """The result, what the program said was lost, and the Photoshop file."""
        folder = Path(tempfile.mkdtemp(dir=self.folder))
        source = folder / f"art.{ending}"
        write_psd(source, size, layers, big=ending == "psb", **more)
        run = subprocess.run([self.program, source, folder / "out", "--to", to], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(run.returncode, 0, run.stdout + run.stderr)
        if to == "cdr":
            losses = json.loads((folder / "out/art.report.json").read_text(encoding="utf-8"))["losses"]
            told = {(loss["layer"], loss["what"]) for loss in losses}
        else:
            told = {tuple(line.strip().split(": ", 1)) for line in run.stdout.splitlines() if line.startswith("  ")}
        return folder / f"out/art.{to}", told, source


class Drawn:
    """What a CorelDRAW file holds, the lowest layer first."""

    def __init__(self, path):
        self.package = Package(path)
        self.pages = [self.layers(page) for page in self.package.root.all("page")[1:]]
        images = {struct.unpack_from("<I", chunk.data)[0]: chunk.data for chunk in self.package.root.all("bmp ")}
        self.images = {number: self.dots(data) for number, data in images.items()}

    @staticmethod
    def dots(data):
        out = []
        for width, height, channels, row, rows in pixels(data):
            block = np.frombuffer(rows, np.uint8).reshape(height, row)[::-1, : width * channels].reshape(height, width, channels)
            out.append(block[..., ::-1] if channels == 3 else block)
        return out

    def layers(self, page):
        out = []
        # The file lists the upper one first.
        for layer in reversed(page.child("gobj").children):
            kind, arguments = loda(layer.child("lgob").child("loda").data)
            if kind == 0:
                items = [self.item(node) for node in reversed(layer.children) if node.name in ("obj ", "grp ")]
                out.append({"name": self.name(arguments), "seen": not layer.child("flgs").data[1] & 1, "locked": bool(layer.child("flgs").data[0] & 16), "items": items})
        return out

    @staticmethod
    def name(arguments):
        return arguments[NAME].decode("utf-16-le").rstrip("\0") if NAME in arguments else None

    def item(self, node):
        kind, arguments = loda(node.child("lgob").child("loda").data)
        out = {"name": self.name(arguments), "box": struct.unpack_from("<4i", node.child("bbox").data)}
        if node.name == "grp ":
            return out | {"items": [self.item(child) for child in reversed(node.children) if child.name in ("obj ", "grp ")]}
        look = style(arguments[STYLE])
        mixed = look["transparency"]
        out |= {
            "kind": kind,
            "look": look,
            "opacity": 1 - float(mixed["uniformTransparency"]) if mixed else 1.0,
            "blend": BLENDS[int(mixed["mode"])] if mixed else "Normal",
        }
        if kind == PICTURE:
            out["image"] = struct.unpack_from("<I", arguments[COORDINATES], 48)[0]
        if kind == CURVE:
            out["paths"] = subpaths(arguments[COORDINATES])
        return out

    def put_together(self, number=0, size=SIZE):
        """The page dot by dot. MuPDF is up to 13 levels off where a half clear picture is mixed any other way than Normal."""
        out = np.dstack([np.ones((size[1], size[0], 3)), np.ones((size[1], size[0]))])
        waiting = [layer for layer in self.pages[number] if layer["seen"]][::-1]
        while waiting:
            item = waiting.pop()
            if "items" in item:
                waiting += item["items"][::-1]
                continue
            colours, *cover = self.images[item["image"]]
            cover = cover[0] / 255 if cover else np.ones((*colours.shape[:2], 1))
            left, top, right, bottom = map(round, edges(item, size))
            assert (bottom - top, right - left) == colours.shape[:2], "the dots of the picture are not those of the file"
            above = np.zeros_like(out)
            above[top:bottom, left:right] = np.dstack([colours / 255, np.ones(cover.shape)]) * cover * item["opacity"]
            out = blended(out, above, ALIKE[item["blend"]], False)
        return out[..., :3] * 255

    def seen(self):
        """Each page as MuPDF draws it, a dot for each dot of a picture with 72 dots an inch."""
        out = []
        with pymupdf.open("pdf", Drawing(self.package).pdf().tobytes()) as paper:
            for page in paper:
                view = page.get_pixmap(alpha=False, colorspace=pymupdf.csRGB)
                out.append(np.frombuffer(view.samples, np.uint8).reshape(view.height, view.width, 3).astype(float))
        return out


def edges(item, size=SIZE):
    """The box of an object in dots: left, top, right, bottom."""
    left, top, right, bottom = (number / UNIT for number in item["box"])
    return [round(left + size[0] / 2, 2), round(size[1] / 2 - top, 2), round(right + size[0] / 2, 2), round(size[1] / 2 - bottom, 2)]


class LayersInCorelDraw(OfLayers):
    def drawn(self, layers, **more):
        path, told, source = self.made(layers, "cdr", **more)
        drawn = Drawn(path)
        self.assertEqual(own_faults(drawn.package), [])
        return drawn, told, source

    def looks_alike(self, drawn, source, most=2.0, mean=0.5, number=0):
        off = np.abs(drawn.put_together(number) - over_white(flattened(read_psd(source))))
        self.assertLess(off.mean(), mean)
        self.assertLess(np.percentile(off.max(axis=2), 99.5), most)

    def test_layers_keep_their_names_order_place_dots_and_settings(self):
        named = ["Ground", "Çizgi İ/ı 中 🍊", "Pale", "Unseen"]
        layers = [ground(), spot(named[1], blend="mul "), spot(named[2], 3, opacity=128, fill=204), spot(named[3], 4, hidden=True)]
        drawn, told, source = self.drawn(layers)
        [page] = drawn.pages
        self.assertEqual([layer["name"] for layer in page], named)
        self.assertEqual([layer["seen"] for layer in page], [True, True, True, False])
        items = [layer["items"][0] for layer in page]
        self.assertEqual([len(layer["items"]) for layer in page], [1] * 4)
        self.assertEqual([item["name"] for item in items], named)
        self.assertEqual([item["blend"] for item in items], ["Normal", "Multiply", "Normal", "Normal"])
        np.testing.assert_allclose([item["opacity"] for item in items], [1, 1, 128 / 255 * 0.8, 1], atol=0.001)
        for layer, item in zip(layers, items):
            image = drawn.images[item["image"]]
            cover = np.ones((HEIGHT, WIDTH)) if layer.cover is None else layer.cover
            left, top, right, bottom = (round(edge - at) for edge, at in zip(edges(item), (layer.left, layer.top) * 2))
            solid = np.round(cover * 255)
            self.assertTrue((solid[top:bottom, left:right] == (image[1][..., 0] if len(image) > 1 else 255)).all())
            self.assertEqual(solid.sum(), solid[top:bottom, left:right].sum(), "nothing outside is lost")
            there = solid[top:bottom, left:right] > 0
            self.assertTrue((image[0][there] == np.round(layer.dots * 255)[top:bottom, left:right][there]).all())
        self.assertEqual(told, set())
        self.looks_alike(drawn, source)

    def test_locked_layers_stay_locked(self):
        inner = Layer("Inner", layers=[spot("Fixed", 5, locked=True), spot("Free", 6)], blend="pass")
        drawn, told, _ = self.drawn([ground(), spot("Kilitli", locked=True), inner])
        self.assertEqual({layer["name"]: layer["locked"] for layer in drawn.pages[0]}, {"Ground": False, "Kilitli": True, "Inner": False})
        self.assertEqual(told, {("Inner/Fixed", "lock of a layer left out")})

    def test_groups_stay_groups(self):
        inner = Layer("Inner", layers=[spot("One", 5), spot("Two", 6, blend="scrn")], blend="pass")
        outer = Layer("Outer", layers=[inner, Layer("Three", waves(60, 60, 7), left=150, top=80)], blend="pass")
        drawn, told, source = self.drawn([ground(), outer])
        [page] = drawn.pages
        self.assertEqual([layer["name"] for layer in page], ["Ground", "Outer"])
        inside, three = page[1]["items"]
        self.assertEqual((inside["name"], three["name"]), ("Inner", "Three"))
        self.assertEqual([item["name"] for item in inside["items"]], ["One", "Two"])
        self.assertEqual(told, set())
        self.looks_alike(drawn, source)

    def test_half_clear_and_masked_groups_look_the_same_and_stay_apart(self):
        mask = (soft(200, 140), 20, 10, 0.0)
        parts = lambda: [spot("One", 5), Layer("Two", waves(90, 70, 8), left=90, top=50), spot("Three", 9)]
        for name, more in {"thin": {"opacity": 140}, "masked": {"mask": mask}, "both": {"opacity": 90, "mask": mask}}.items():
            for blend in ("pass", "norm"):
                with self.subTest(f"{name} {blend}"):
                    drawn, _, source = self.drawn([ground(), Layer("Group", layers=parts(), blend=blend, **more)])
                    self.assertEqual([item["name"] for item in drawn.pages[0][1]["items"]], ["One", "Two", "Three"])
                    self.looks_alike(drawn, source, most=5, mean=1)

    def test_hidden_layers_in_groups_are_still_there(self):
        group = Layer("Group", layers=[spot("Seen", 5), spot("Unseen", 6, hidden=True)], blend="pass")
        drawn, told, source = self.drawn([ground(), group])
        found = {layer["name"]: layer["seen"] for layer in drawn.pages[0]}
        self.assertEqual(found, {"Ground": True, "Group": True, "Group/Unseen": False})
        self.assertIn(("Group/Unseen", "hidden layer in a group written as a layer of its own"), told)
        self.looks_alike(drawn, source)

    def test_clipped_layers_show_only_where_the_one_below_does(self):
        layers = [ground(), spot("Base", 5), Layer("Clipped", waves(WIDTH, HEIGHT, 6), clipped=True, opacity=180)]
        drawn, _, source = self.drawn(layers)
        self.assertEqual([layer["name"] for layer in drawn.pages[0]], ["Ground", "Base", "Clipped"])
        self.looks_alike(drawn, source, most=5, mean=1)

    def test_masks_are_written_into_the_pictures(self):
        layers = [ground(), Layer("Masked", waves(WIDTH, HEIGHT, 5), mask=(soft(100, 90), 60, 40, 0.0))]
        drawn, told, source = self.drawn(layers)
        self.assertIn(("Masked", "mask written into the picture"), told)
        self.looks_alike(drawn, source)

    def test_every_way_of_mixing_looks_the_same(self):
        def check(blend):
            drawn, told, source = self.drawn([ground(), spot("Mixed", 5, blend=blend, opacity=200)])
            self.assertEqual([layer["name"] for layer in drawn.pages[0]], ["Ground", "Mixed"])
            return np.abs(drawn.put_together() - over_white(flattened(read_psd(source)))), told, drawn.pages[0][1]["items"][0]["blend"]

        with ThreadPoolExecutor(4) as pool:
            for blend, checked in [(blend, pool.submit(check, blend)) for blend in BLEND]:
                with self.subTest(blend):
                    off, told, name = checked.result()
                    self.assertLess(off.mean(), 0.6)
                    self.assertLess(np.percentile(off, 99.5), 5)
                    # What CorelDRAW does not know is told.
                    self.assertEqual(not told, name != "Normal" or blend == "norm", told)

    def test_an_adjustment_changes_the_layers_below_it(self):
        layers = [ground(), spot("Spot", 5), Layer("Turned", tags={"nvrt": b""})]
        drawn, told, _ = self.drawn(layers)
        self.assertEqual([layer["name"] for layer in drawn.pages[0]], ["Ground", "Spot"])
        self.assertIn(("Turned", "adjustment written into the colours of the layers below it"), told)
        plain, _, _ = self.drawn(layers[:2])
        self.assertLess(np.abs(drawn.seen()[0] + plain.seen()[0] - 255).max(), 3)

    def test_shapes_become_curves_with_their_colours(self):
        orange, blue = (240, 120, 20), (20, 80, 200)
        hole = [(1, ellipse(120, 80, 70, 50)), (2, ellipse(120, 80, 30, 20))]
        layers = [
            Layer("Paper", np.ones((HEIGHT, WIDTH, 3))),
            Layer("Plate", outline=[(1, box(10, 12, 90, 60))], tags=single_colour(orange)),
            Layer("Ring", outline=hole, tags=single_colour(blue), opacity=153),
            Layer("Fade", outline=[(1, box(150, 90, 230, 150))], tags=gradient_fill([(0, (255, 0, 0)), (4096, (0, 0, 255))])),
        ]
        drawn, told, _ = self.drawn(layers)
        plate, ring, fade = (layer["items"][0] for layer in drawn.pages[0][1:])
        self.assertEqual([item["kind"] for item in (plate, ring, fade)], [CURVE] * 3)
        self.assertEqual(plate["look"]["fill"]["primaryColor"].split(",")[2:5], ["240", "120", "20"])
        self.assertEqual(edges(plate), [10, 12, 90, 60])
        self.assertEqual(edges(ring), [50, 30, 190, 130])
        self.assertEqual(len(ring["paths"]), 2)
        self.assertAlmostEqual(ring["opacity"], 0.6, places=3)
        self.assertEqual(fade["look"]["fill"]["type"], "2")
        self.assertEqual(told, set())
        view = drawn.seen()[0]
        np.testing.assert_allclose(view[30, 30], orange, atol=1)
        np.testing.assert_allclose(view[80, 120], [255] * 3, atol=1)
        np.testing.assert_allclose(view[80, 60], [0.6 * part + 102 for part in blue], atol=1)
        np.testing.assert_allclose(view[120, [152, 190, 228]], [[249, 0, 6], [126, 0, 129], [6, 0, 249]], atol=6)

    def test_effects_lie_under_and_on_their_layer(self):
        solid = np.zeros((HEIGHT, WIDTH))
        solid[50:110, 60:160] = 1
        layers = [
            Layer("Paper", np.ones((HEIGHT, WIDTH, 3))),
            Layer("Plate", np.full((60, 100, 3), 0.5), left=60, top=50, tags=effects(DrSh=shadow(far=10, blur=12), SoFi=colour_over((255, 0, 0)))),
            Layer("Frame", np.full((30, 40, 3), 0.2), left=180, top=20, tags=effects(FrFX=stroke((0, 160, 0), 5))),
        ]
        drawn, told, _ = self.drawn(layers)
        self.assertEqual([layer["name"] for layer in drawn.pages[0]], ["Paper", "Plate", "Frame"])
        self.assertEqual({path for path, what in told if what == "effects written as pictures"}, {"Plate", "Frame"})
        view = drawn.seen()[0]
        np.testing.assert_allclose(view[80, 110], [255, 0, 0], atol=1)
        np.testing.assert_allclose(view[17, 200], [0, 160, 0], atol=1)
        np.testing.assert_allclose(view[35, 200], [51] * 3, atol=1)
        # The light comes from the upper left, so the shadow goes to the lower right by 10 dots.
        far = 10 / 2**0.5
        # Photoshop blurs with two boxes as wide as the size, as its own finished pictures show.
        blurred = uniform_filter(uniform_filter(solid, 12), 12, origin=-1)
        cast = np.roll(blurred, (round(far), round(far)), (0, 1)) * 0.6
        below = np.s_[112:135, 80:150]
        self.assertLess(np.abs(view[below][..., 0] - 255 * (1 - cast[below])).mean(), 2)

    def test_light_on_a_raised_layer_and_holes_look_as_in_photoshop(self):
        raised = Layer("Raised", np.full((80, 80, 3), 128 / 255), left=20, top=40, tags=effects(ebbl=bevel(20.0, side="Embs")))
        deep = Layer("Hole", np.zeros((60, 60, 3)), left=150, top=50, fill=0, tags={"knko": bytes((2, 0, 0, 0))})
        layers = [Layer("Paper", np.full((HEIGHT, WIDTH, 3), 0.8), is_background=True), spot("Between", 5), raised, deep]
        drawn, told, _ = self.drawn(layers)
        self.assertIn(("Hole", "what shows through it written into its picture"), told)
        view = drawn.seen()[0]
        np.testing.assert_allclose(view[80, 180], [204] * 3, atol=1)
        np.testing.assert_allclose(view[45, 60], [196] * 3, atol=2)
        np.testing.assert_allclose(view[115, 60], [38] * 3, atol=2)

    def test_inks_stay_the_inks_they_are(self):
        layers = [ground(4), spot("Spot", 5, 4), Layer("Plate", outline=[(1, box(10, 12, 90, 60))], tags=single_colour((0, 0, 0)))]
        drawn, _, _ = self.drawn(layers, mode="cmyk")
        for layer, found in zip(layers[:2], drawn.pages[0]):
            image = drawn.images[found["items"][0]["image"]]
            self.assertEqual(image[0].shape[2], 4)
            left, top, right, bottom = (round(edge - at) for edge, at in zip(edges(found["items"][0]), (layer.left, layer.top) * 2))
            inks = 255 - np.round(layer.dots * 255)[top:bottom, left:right]
            there = np.ones(inks.shape[:2], bool) if layer.cover is None else np.round(layer.cover * 255)[top:bottom, left:right] > 0
            self.assertTrue((image[0][there] == inks[there]).all())

    def test_grey_goes_to_press_as_black_alone(self):
        drawn, _, _ = self.drawn([ground(1)], mode="grey")
        [image] = drawn.images[drawn.pages[0][0]["items"][0]["image"]]
        self.assertEqual(image[..., :3].max() if image.shape[2] == 4 else 0, 0)
        self.assertTrue((255 - image[..., -1] == np.round(ground(1).dots[..., 0] * 255)).all())

    def test_every_packing_and_length_of_numbers_arrives(self):
        for ending in ("psd", "psb"):
            for bits in (8, 16, 32):
                for way in range(4):
                    with self.subTest(f"{ending} {bits} {way}"):
                        drawn, told, _ = self.drawn([ground(), spot("Spot", 5)], ending=ending, bits=bits, way=way)
                        self.assertEqual([layer["name"] for layer in drawn.pages[0]], ["Ground", "Spot"])
                        self.assertEqual(bool(told), bits > 8)
                        view = drawn.images[drawn.pages[0][0]["items"][0]["image"]][0] / 255
                        light = np.where(view <= 0.04045, view / 12.92, ((view + 0.055) / 1.055) ** 2.4)
                        self.assertLess(np.abs((light if bits == 32 else view) - ground().dots).max(), 0.006)

    def test_the_page_is_as_large_as_the_print(self):
        drawn, _, _ = self.drawn([ground()], dots_an_inch=300)
        size = struct.unpack_from("<2i", drawn.package.root.all("mcfg")[0].data, 12)
        np.testing.assert_allclose(size, [WIDTH / 300 * 254000, HEIGHT / 300 * 254000], atol=2)

    def test_a_flat_file_is_one_layer(self):
        drawn, _, _ = self.drawn([], finished=ground().dots)
        self.assertEqual([layer["name"] for layer in drawn.pages[0]], ["Background"])
        self.assertTrue((drawn.images[drawn.pages[0][0]["items"][0]["image"]][0] == np.round(ground().dots * 255)).all())


class PicturesPutTogether(OfLayers):
    """Files that say that their finished picture is missing."""

    def seen(self, layers, **more):
        path, told, source = self.made(layers, "png", **more)
        with Image.open(path) as picture:
            return np.asarray(picture.convert("RGBA")).astype(float), told, source

    def test_every_way_of_mixing(self):
        def check(blend):
            view, told, source = self.seen([ground(), spot("Mixed", 5, blend=blend, opacity=200)])
            return np.abs(over_white(view) - over_white(flattened(read_psd(source)))), told

        with ThreadPoolExecutor(4) as pool:
            for blend, checked in [(blend, pool.submit(check, blend)) for blend in BLEND]:
                with self.subTest(blend):
                    off, told = checked.result()
                    self.assertLess(np.percentile(off, 99.5), 2.1)
                    self.assertLess(off.mean(), 0.4)

    def test_groups_masks_clipping_and_opacity(self):
        mask = (soft(200, 140), 20, 10, 0.0)
        inner = [spot("One", 5, blend="over"), Layer("Two", waves(90, 70, 8), left=90, top=50), spot("On two", 9, clipped=True, blend="mul ")]
        stacks = {
            "through": [ground(), Layer("Group", layers=inner, blend="pass")],
            "apart": [ground(), Layer("Group", layers=inner, blend="norm", opacity=150, mask=mask)],
            "mixed": [ground(), Layer("Group", layers=inner, blend="scrn", opacity=150)],
            "clear below": [Layer("Group", layers=inner, blend="norm", opacity=200)],
            "hidden": [ground(), spot("Unseen", 4, hidden=True), Layer("Group", layers=inner, blend="pass", hidden=True)],
        }
        for name, layers in stacks.items():
            with self.subTest(name):
                view, _, source = self.seen(layers)
                off = np.abs(over_white(view) - over_white(flattened(read_psd(source))))
                self.assertLess(np.percentile(off, 99.5), 2.1)

    def test_a_gradient_lies_over_its_shape_unless_it_is_not_aligned(self):
        stops = [(0, (255, 0, 0)), (4096, (0, 0, 255))]
        for left, wide, more in ((150, 80, {}), (150, 80, {"Algn": True}), (0, WIDTH, {"Algn": False})):
            with self.subTest(str(more)):
                view, _, _ = self.seen([Layer("Fade", outline=[(1, box(150, 90, 230, 150))], tags=gradient_fill(stops, **more))])
                part = (np.arange(150, 230) + 0.5 - left) / wide
                np.testing.assert_allclose(view[120, 150:230], np.stack([255 * (1 - part), 0 * part, 255 * part, 0 * part + 255], 1), atol=1)

    def test_it_is_the_picture_that_photoshop_would_have_finished(self):
        layers = [ground(), spot("One", 5), Layer("Two", waves(90, 70, 8), left=90, top=50, opacity=128)]

        def finished(bits):
            """Put together from the numbers that the file holds, and not rounded in between."""
            most = 2**bits - 1
            picture = np.ones((HEIGHT, WIDTH, 3))
            for layer in layers:
                high, wide = layer.dots.shape[:2]
                place = np.s_[layer.top:layer.top + high, layer.left:layer.left + wide]
                cover = np.ones((high, wide)) if layer.cover is None else np.round(layer.cover * most) / most
                picture[place] += (np.round(layer.dots * most) / most - picture[place]) * cover[..., None] * (layer.opacity / 255)
            return picture

        for ending in ("psd", "psb"):
            for bits in (8, 16):
                with self.subTest(f"{ending} {bits}"):
                    held, _, _ = self.seen(layers, finished=finished(bits), ending=ending, bits=bits)
                    ours, _, _ = self.seen(layers, ending=ending, bits=bits)
                    self.assertLessEqual(np.abs(held - ours).max(), 1.01)

    def test_a_bevel_and_a_satin_are_those_of_photoshop(self):
        """The numbers were read in pictures that Photoshop finished: the upper, left, right and lower slope, and the middle."""
        plate = lambda made: Layer("Plate", np.full((120, 120, 3), 128 / 255), left=60, top=20, tags=effects(**{made[0]: made}))
        places = [(30, 120), (80, 70), (80, 170), (130, 120), (80, 120)]
        seen = {
            "hard": (bevel(20.0), [198, 163, 68, 34, 128]),
            "from the right": (bevel(20.0, angle=0.0), [115, 21, 211, 115, 128]),
            "steep": (bevel(20.0, srgR=("#Prc", 300.0)), [230, 163, 0, 0, 128]),
            "from above": (bevel(20.0, height=70.0), [206, 125, 106, 98, 128]),
            "smooth": (bevel(20.0, "SfBL"), [198, 163, 62, 25, 128]),
            "satin": (satin(20.0, 0.0), [128, 0, 0, 128, 128]),
            "satin turned": (satin(20.0, 0.0, turned=True), [0, 128, 128, 0, 0]),
        }
        for name, (made, wanted) in seen.items():
            with self.subTest(name):
                view, told, _ = self.seen([Layer("Paper", np.ones((HEIGHT, WIDTH, 3))), plate(made)])
                self.assertEqual(told, {("document", "its layers became one picture")})
                np.testing.assert_allclose([view[place][0] for place in places], wanted, atol=2)

    def test_a_layer_cuts_through_those_below_it(self):
        """Down to what lies below its group, or to the background."""
        flat = lambda name, light, wide, **more: Layer(name, np.full((100, wide, 3), light), left=20, top=30, **more)
        cutter = lambda kind, **more: Layer("Cutter", np.ones((60, 60, 3)), left=40, top=50, tags={"knko": bytes((kind, 0, 0, 0))}, **more)
        paper = Layer("Paper", np.full((HEIGHT, WIDTH, 3), 0.8), is_background=True)
        for kind, blend, fill, wanted in ((1, "pass", 0, [102] * 3), (2, "pass", 0, [204] * 3), (2, "norm", 0, [102] * 3), (1, "pass", 128, [179] * 3)):
            with self.subTest(f"{kind} {blend} {fill}"):
                group = Layer("Group", layers=[flat("Over", 0.2, 150), cutter(kind, fill=fill)], blend=blend)
                view, told, _ = self.seen([paper, flat("Under", 0.4, 200), group])
                self.assertEqual(told, {("document", "its layers became one picture")})
                np.testing.assert_allclose(view[80, 70, :3], wanted, atol=1.5)
                np.testing.assert_allclose(view[80, 150, :3], [51] * 3, atol=1)

    def test_other_colours(self):
        for mode, channels in (("grey", 1), ("cmyk", 4), ("lab", 3)):
            with self.subTest(mode):
                cover = soft(120, 90)[..., None]
                dots = ground(channels).dots.copy()
                dots[30:120, 50:170] += (spot(channels=channels).dots - dots[30:120, 50:170]) * cover
                layers = [ground(channels), spot(channels=channels)]
                ours, _, _ = self.seen(layers, mode=mode)
                held, _, _ = self.seen(layers, mode=mode, finished=dots)
                self.assertLessEqual(np.percentile(np.abs(ours - held), 99.5), 2)

    def test_what_is_not_drawn_is_told(self):
        _, told, _ = self.seen([ground(), Layer("Strange", tags={"blnc": b""})])
        self.assertTrue(any(path == "Strange" for path, _ in told), told)


if __name__ == "__main__":
    unittest.main()
