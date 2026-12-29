"""Runs the built converter on Procreate files made here and reads its PSDs with the judge's own reader.

Usage: python -X utf8 -m unittest discover -s bench
"""
import json
import os
import plistlib
import random
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

import numpy as np

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from flatten import compare  # noqa: E402
from patience import HANGS_AFTER  # noqa: E402
from psd_read import read_psd, walk  # noqa: E402

CORE = HERE.parent / "core"
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", CORE / "target"))
TILE = 256
WIDTH, HEIGHT = 300, 520
PANIC = 101


def build():
    """With CONVERTER=<program> in the environment that one is tested, whatever happens to the source meanwhile."""
    if program := os.environ.get("CONVERTER"):
        return Path(program)
    cargo = shutil.which("cargo") or str(Path.home() / ".cargo/bin/cargo")
    subprocess.run([cargo, "build", "--release", "--offline", "--quiet", "--manifest-path", str(CORE / "Cargo.toml")], check=True)
    return TARGET / "release" / ("converter.exe" if os.name == "nt" else "converter")


class Keyed:
    """Writes the few NSKeyedArchiver shapes Procreate uses."""

    def __init__(self):
        self.objects = ["$null"]

    def add(self, value):
        self.objects.append(value)
        return plistlib.UID(len(self.objects) - 1)

    def list(self, items):
        return self.add({"$class": self.add({"$classname": "NSArray"}), "NS.objects": items})

    def dump(self, root):
        return plistlib.dumps({"$archiver": "NSKeyedArchiver", "$version": 100000, "$top": {"root": root},
                               "$objects": self.objects}, fmt=plistlib.FMT_BINARY)


def paint(seed, box):
    """A straight-alpha picture on the stored canvas; `box` is left, top, right, bottom."""
    left, top, right, bottom = box
    picture = np.zeros((HEIGHT, WIDTH, 4), np.uint8)
    noise = np.random.default_rng(seed).integers(0, 256, (bottom - top, right - left, 4), np.uint8)
    noise[..., :3] = noise[..., :3] // 64 * 64
    noise[..., 3] = np.where(noise[..., 3] > 60, 255, 128)
    picture[top:bottom, left:right] = noise
    return picture


def premultiplied(picture):
    out = picture.astype(np.uint32)
    out[..., :3] = (out[..., :3] * out[..., 3:4] + 127) // 255
    return out.astype(np.uint8)


def lz4_raw(data):
    half = len(data) // 2
    return b"".join(b"bv4-" + struct.pack("<I", len(part)) + part for part in (data[:half], data[half:])) + b"bv4$"


def lzo_literals(data):
    """One long literal run: valid LZO without any compression."""
    more, last = divmod(len(data) - 3 - 15 - 1, 255)
    return b"\0" + b"\0" * more + bytes([last + 1]) + data + b"\x11\0\0"


def tiles(archive, name, picture, extension, blank=0):
    """Procreate leaves out empty tiles; a missing tile of a mask shows the layer."""
    for top in range(0, HEIGHT, TILE):
        for left in range(0, WIDTH, TILE):
            piece = picture[top:top + TILE, left:left + TILE]
            if (piece != blank).any():
                pack = lz4_raw if extension == "lz4" else lzo_literals
                archive.writestr(f"{name}/{left // TILE}~{top // TILE}.{extension}", pack(piece.tobytes()))


def shown(picture, orientation):
    """The stored rows run upwards; the orientation then turns the canvas."""
    return np.rot90(picture[::-1], {1: 0, 2: 2, 3: 1, 4: 3}[orientation])


def write_procreate(path, orientation=4, extra=None, profile=b"profile", clear=0):
    """Bottom to top: a base, a group with a multiplied and a clipped layer, and a masked layer."""
    keyed = Keyed()
    base, shade, clip, top = (paint(i, box) for i, box in enumerate(
        [(0, 0, 300, 520), (40, 30, 200, 280), (100, 100, 299, 400), (250, 250, 270, 519)]))
    mask = np.zeros((HEIGHT, WIDTH, 1), np.uint8)
    mask[200:400] = 200
    mask[:, TILE:] = 255
    base[..., 3] = 255
    composite = base.copy()
    composite[:, :clear] = 0

    def layer(name, **fields):
        fields = {"name": keyed.add(name), "UUID": keyed.add(name.upper()), "opacity": 1.0, "blend": 0, "extendedBlend": 0,
                  "hidden": False, "clipped": False, "preserve": False, "text": plistlib.UID(0), "mask": plistlib.UID(0), **fields}
        return keyed.add(fields)

    masked = layer("top", opacity=0.5, mask=layer("mask"), preserve=True, **(extra or {}))
    group = keyed.add({"name": keyed.add("Gölge ışık 影"), "opacity": 1.0, "isHidden": False, "isClipped": False,
                       "isCollapsed": True, "children": keyed.list([layer("clip", clipped=True), layer("shade", extendedBlend=1, blend=1)])})
    hidden = layer("hidden", hidden=True)
    root = {"size": keyed.add(f"{{{WIDTH}, {HEIGHT}}}"), "tileSize": TILE, "orientation": orientation,
            "flippedHorizontally": False, "flippedVertically": False, "backgroundHidden": False,
            "backgroundColor": keyed.add(struct.pack("<4f", 1, 0.5, 0, 1)), "SilicaDocumentArchiveDPIKey": 300.0,
            "colorProfile": keyed.add({"SiColorProfileArchiveICCDataKey": keyed.add(profile)}),
            "composite": layer("composite"), "unwrappedLayers": keyed.list([hidden, masked, group, layer("base")])}
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("Document.archive", keyed.dump(keyed.add(root)))
        for name, picture, extension in [("BASE", base, "lz4"), ("SHADE", shade, "chunk"), ("CLIP", clip, "lz4"),
                                         ("TOP", top, "chunk"), ("HIDDEN", base, "lz4"), ("COMPOSITE", composite, "lz4")]:
            tiles(archive, name, premultiplied(picture), extension)
        tiles(archive, "MASK", mask, "lz4", blank=255)
    return {"base": base, "shade": shade, "clip": clip, "top": top, "mask": mask, "composite": composite}


def full_picture(psd, layer, channels):
    top, left, bottom, right = layer.mask_rect if channels == [-2] else layer.rect
    out = np.full((psd.height, psd.width, len(channels)), 255 if channels == [-2] else 0, np.uint8)
    if bottom > top:
        out[top:bottom, left:right] = np.dstack([layer.channels[c] for c in channels])
    return out


class ConverterTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        self.output = self.folder / "out"

    def run_program(self, target, *options):
        return subprocess.run([self.program, target, self.output, *options], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

    def convert(self, **options):
        source = self.folder / "art.procreate"
        pictures = write_procreate(source, **options)
        run = self.run_program(source)
        self.assertEqual(run.returncode, 0, run.stderr)
        return pictures, read_psd(self.output / "art.psd"), json.loads((self.output / "art.report.json").read_text("utf-8"))

    def test_pixels_land_where_the_picture_shows_them(self):
        for orientation in (1, 2, 3, 4):
            with self.subTest(orientation=orientation):
                shutil.rmtree(self.output, ignore_errors=True)
                pictures, psd, _ = self.convert(orientation=orientation)
                layers = {layer.name: layer for _, layer in walk(psd.layers)}
                for name in ("base", "shade", "clip", "top"):
                    expected = shown(pictures[name], orientation).astype(int)
                    got = full_picture(psd, layers[name], [0, 1, 2, -1]).astype(int)
                    self.assertTrue((got[..., 3] == expected[..., 3]).all(), name)
                    visible = expected[..., 3] > 0
                    self.assertLessEqual(np.abs(got - expected)[visible].max(), 1, name)
                self.assertTrue((full_picture(psd, layers["top"], [-2]) == shown(pictures["mask"], orientation)).all())

    def test_layer_settings_arrive(self):
        _, psd, report = self.convert()
        found = [("/".join(path), l.kind, l.blend, l.opacity, l.visible, l.clipped) for path, l in walk(psd.layers)]
        group = "Gölge ışık 影"
        self.assertEqual(found, [
            ("hidden", "layer", "norm", 255, False, False),
            ("top", "layer", "norm", 128, True, False),
            (group, "group", "pass", 255, True, False),
            (f"{group}/clip", "layer", "norm", 255, True, True),
            (f"{group}/shade", "layer", "mul ", 255, True, False),
            ("base", "layer", "norm", 255, True, False),
            ("Background", "layer", "norm", 255, True, False),
        ])
        background = full_picture(psd, psd.layers[0], [0, 1, 2, -1])
        self.assertTrue((background == [255, 128, 0, 255]).all())
        self.assertEqual(psd.resources[1039], b"profile")
        self.assertEqual(struct.unpack(">I", psd.resources[1005][:4])[0], 300 << 16)
        self.assertEqual(report, {"losses": []})

    def test_a_layer_can_be_left_out(self):
        """With what is clipped to it, and without a trace in the flattened picture."""
        group = "Gölge ışık 影"
        self.convert()
        run = self.run_program(self.folder / "art.procreate", "--overwrite", "--without", f"{group}/shade", "--without", "top")
        self.assertEqual(run.returncode, 0, run.stderr)
        psd = read_psd(self.output / "art.psd")
        self.assertEqual(["/".join(path) for path, _ in walk(psd.layers)], ["hidden", group, "base", "Background"])
        losses = json.loads((self.output / "art.report.json").read_text("utf-8"))["losses"]
        whats = {loss["layer"]: loss["what"] for loss in losses}
        self.assertEqual(whats["top"], "left out as asked")
        self.assertEqual(whats[f"{group}/clip"], "left out with the layer it is clipped to")
        self.assertIn("the preview is white", whats[""])
        run = self.run_program(self.folder / "art.procreate", "--overwrite", "--without", "nothing of the kind")
        self.assertEqual(run.returncode, 1)
        self.assertIn("no layer named nothing of the kind", run.stderr)

    def test_what_a_psd_cannot_carry_is_reported(self):
        _, _, report = self.convert(extra={"text": {"any": 1}, "extendedBlend": 99})
        self.assertEqual([loss["layer"] for loss in report["losses"]], ["top", "top"])
        self.assertIn("99", report["losses"][0]["what"])
        self.assertIn("text", report["losses"][1]["what"])

    def test_results_are_not_replaced_and_the_source_stays(self):
        self.convert()
        source, result = self.folder / "art.procreate", self.output / "art.psd"
        before = source.read_bytes()
        result.write_bytes(b"mine")
        self.assertEqual(self.run_program(source).returncode, 1)
        self.assertEqual(result.read_bytes(), b"mine")
        self.assertEqual(self.run_program(source, "--overwrite").returncode, 0)
        self.assertNotEqual(result.read_bytes(), b"mine")
        self.assertEqual(source.read_bytes(), before)
        self.assertEqual(sorted(p.name for p in self.output.iterdir()), ["art.psd", "art.report.json"])

    def test_a_broken_file_does_not_stop_the_folder(self):
        write_procreate(self.folder / "b.procreate")
        (self.folder / "a.procreate").write_bytes((self.folder / "b.procreate").read_bytes()[:5000])
        run = self.run_program(self.folder)
        self.assertEqual(run.returncode, 1)
        self.assertIn("a.procreate: not converted", run.stderr)
        self.assertEqual(sorted(p.name for p in self.output.iterdir()), ["b.psd", "b.report.json"])

    def test_damaged_files_never_crash_it(self):
        write_procreate(self.folder / "whole.procreate")
        whole = (self.folder / "whole.procreate").read_bytes()
        with zipfile.ZipFile(self.folder / "whole.procreate") as archive:
            entries = {name: archive.read(name) for name in archive.namelist()}
        broken = self.folder / "broken"
        broken.mkdir()
        rng = random.Random(1)
        for i in range(150):
            if i % 3 == 0:
                data = bytearray(whole)
                for _ in range(rng.randint(1, 8)):
                    data[rng.randrange(len(data))] = rng.randrange(256)
                (broken / f"{i}.procreate").write_bytes(data)
                continue
            victim = "Document.archive" if i % 3 == 1 else rng.choice(sorted(entries))
            data = bytearray(entries[victim])
            for _ in range(rng.randint(1, 8)):
                data[rng.randrange(min(len(data), 4000))] = rng.randrange(256)
            with zipfile.ZipFile(broken / f"{i}.procreate", "w", zipfile.ZIP_STORED) as archive:
                for name, content in entries.items():
                    archive.writestr(name, bytes(data) if name == victim else content)
        run = self.run_program(broken)
        self.assertNotEqual(run.returncode, PANIC, run.stderr[-2000:])
        self.assertIn(run.returncode, (0, 1), run.stderr[-2000:])
        self.assertNotIn("panicked", run.stderr)
        answered = run.stdout.count(": converted") + run.stderr.count(": not converted")
        self.assertEqual(answered, 150)
        self.assertGreater(run.stderr.count(": not converted"), 20)


class FlattenTest(unittest.TestCase):
    def test_a_wrong_layer_is_noticed(self):
        with tempfile.TemporaryDirectory() as folder:
            source = Path(folder) / "art.procreate"
            write_procreate(source)
            subprocess.run([build(), source, folder], check=True, capture_output=True)
            psd = read_psd(Path(folder) / "art.psd")
        # The composite made here shows only the base layer, so the layers above it must stand out.
        self.assertGreater(compare(psd)[1], 0.1)
        for layer in psd.layers:
            layer.visible = layer.name == "base"
        self.assertEqual(compare(psd)[1], 0)


if __name__ == "__main__":
    unittest.main()
