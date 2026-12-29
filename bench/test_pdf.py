"""Converts PDFs made here to CDR and checks that the CDR looks the same.

Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""

import io
import json
import os
import shutil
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
from cdr_check import CURVE, objects, own_faults, pixels, style  # noqa: E402
from cdr_draw import compare  # noqa: E402
from cdr_read import Package  # noqa: E402

CORE = HERE.parent / "core"


def setUpModule():
    global CONVERTER
    if program := os.environ.get("CONVERTER"):
        CONVERTER = Path(program)
        return
    cargo = shutil.which("cargo") or str(Path.home() / ".cargo/bin/cargo")
    subprocess.run([cargo, "build", "--release", "--offline", "--quiet", "--manifest-path", str(CORE / "Cargo.toml")], check=True)
    CONVERTER = Path(os.environ.get("CARGO_TARGET_DIR", CORE / "target")) / "release/converter.exe"


def sample(path, **saving):
    """Curves in three colour models, dashes, a turned page and a page with bleed."""
    document = pymupdf.open()
    first = document.new_page(width=300, height=200)
    shape = first.new_shape()
    shape.draw_rect(pymupdf.Rect(20, 20, 120, 90))
    shape.finish(fill=(0, 0.6, 1, 0), color=None)
    shape.draw_circle((200, 80), 50)
    shape.finish(fill=(0.1, 0.4, 0.9), color=(0, 0, 0), width=4)
    shape.draw_line((20, 150), (280, 170))
    shape.finish(color=(0.5,), width=3, dashes="[12 6] 0")
    shape.draw_oval(pymupdf.Rect(40, 110, 140, 190))
    shape.draw_oval(pymupdf.Rect(60, 130, 120, 170))
    shape.finish(fill=(1, 0, 0, 0), color=None, even_odd=True)
    shape.commit()
    first.set_rotation(90)
    second = document.new_page(width=220, height=120)
    second.draw_rect(pymupdf.Rect(0, 0, 220, 60), fill=(0.8, 0.2, 0.2), color=None)
    second.set_trimbox(pymupdf.Rect(10, 10, 210, 110))
    document.save(path, **saving)


class Converting(unittest.TestCase):
    def convert(self, **saving):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        source, results = Path(folder.name) / "sample.pdf", Path(folder.name) / "out"
        sample(source, **saving)
        before = source.read_bytes()
        subprocess.run([str(CONVERTER), str(source), str(results)], check=True, capture_output=True)
        self.assertEqual(source.read_bytes(), before)
        return source, results / "sample.cdr"

    def test_the_result_looks_like_the_source_however_the_file_is_packed(self):
        for saving in ({}, {"deflate": True}, {"use_objstms": 1, "deflate": True}):
            with self.subTest(**saving):
                source, result = self.convert(**saving)
                self.assertEqual(own_faults(package := Package(result)), [])
                package.zip.close()
                shares = compare(source, result, result.parent)
                self.assertEqual(len(shares), 2)
                self.assertLess(max(shares), 0.005)
                report = json.loads((result.parent / "sample.report.json").read_text("utf-8"))
                self.assertEqual(report["losses"], [])

    def test_dashes_and_colour_models_are_kept(self):
        _, result = self.convert()
        package = Package(result)
        self.addCleanup(package.zip.close)
        looks = [style(arguments[201]) for _, kind, arguments in objects(package) if kind == CURVE]
        self.assertIn("2,4,2", {look["outline"]["dashDotSpec"] for look in looks})
        models = {look["fill"]["primaryColor"].split(",")[0] for look in looks if look["fill"]["type"] == "1"}
        self.assertEqual(models, {"CMYK", "RGB255"})

    def test_jpeg_pictures_are_read_as_other_programs_read_them(self):
        """Pillow's reader, libjpeg, is the measure."""
        across, down = np.meshgrid(np.arange(201), np.arange(135))
        waves = [np.sin(across / 9) * 90 + 128, down * 1.8, (across + down) % 97 * 2.5]
        rgb = Image.fromarray(np.stack(waves, axis=2).astype(np.uint8))
        kinds = {
            "grey": (rgb.convert("L"), {}),
            "full colour": (rgb, {"subsampling": 0}),
            "half colour across": (rgb, {"subsampling": 1}),
            "half colour": (rgb, {"subsampling": 2}),
            "progressive": (rgb, {"subsampling": 2, "progressive": True}),
            "progressive grey": (rgb.convert("L"), {"progressive": True}),
            "restarts": (rgb, {"subsampling": 2, "restart_marker_blocks": 3}),
            "ink": (rgb.convert("CMYK"), {}),
            "progressive ink": (rgb.convert("CMYK"), {"progressive": True}),
        }
        for name, (picture, saving) in kinds.items():
            with self.subTest(name), tempfile.TemporaryDirectory() as folder:
                packed = io.BytesIO()
                picture.save(packed, "JPEG", quality=85, **saving)
                document = pymupdf.open()
                page = document.new_page(width=201, height=135)
                page.insert_image(page.rect, stream=packed.getvalue())
                source = Path(folder) / "picture.pdf"
                document.save(source)
                image = document.extract_image(page.get_images()[0][0])
                self.assertEqual(image["ext"], "jpeg")
                done = subprocess.run([str(CONVERTER), str(source), folder], check=True, capture_output=True, text=True, encoding="utf-8")
                self.assertIn("nothing lost", done.stdout)
                package = Package(Path(folder) / "picture.cdr")
                [(width, height, channels, row, data)] = pixels(package.root.all("bmp ")[0].data)
                package.zip.close()
                rows = np.frombuffer(data, np.uint8).reshape(height, row)[::-1, : width * channels].reshape(height, width, channels)
                theirs = np.asarray(Image.open(packed)).astype(int)
                if picture.mode == "L":
                    self.assertEqual(rows[:, :, :3].max(), 0)
                    ours = 255 - rows[:, :, 3].astype(int)
                else:
                    ours = (rows if channels == 4 else rows[:, :, ::-1]).astype(int)
                off = np.abs(ours - theirs)
                self.assertLess(off.mean(), 0.6)
                self.assertLessEqual(off.max(), 6)

    def test_opacity_masks_look_like_those_of_other_programs(self):
        """Each mask covers a blue square of 100 by 100 on a yellow page."""
        fade = "/Shading <</S <</ShadingType 2/ColorSpace/DeviceGray/Coords [50 0 150 0]/Function <</FunctionType 2/Domain [0 1]/C0 [0]/C1 [1]/N 1>>/Extend [true true]>> >>"
        square = "0 0 1 rg 50 50 100 100 re f"
        spot = "1 g 80 80 40 40 re f"
        cases = {
            "light": ("/S/Luminosity", "/S sh", square),
            "paint": ("/S/Alpha", "0 g 40 40 60 120 re f", square),
            "ground": ("/S/Luminosity/BC [.5]", spot, square),
            "turned over": ("/S/Luminosity/TR <</FunctionType 2/Domain [0 1]/C0 [1]/C1 [0]/N 1>>", spot, square),
            "whole group": ("/S/Luminosity", "/S sh", "/X Do"),
            "outline": ("/S/Luminosity", "/S sh", "0 .5 0 RG 12 w 60 60 80 80 re S"),
            "picture": ("/S/Luminosity", "/S sh", "q 100 0 0 100 50 50 cm /I Do Q"),
            "all": ("/S/Luminosity", "1 g 0 0 200 200 re f", square),
            "nothing": ("/S/Luminosity", "0 g 0 0 200 200 re f", square),
        }
        packed = io.BytesIO()
        Image.new("RGB", (400, 400), (200, 30, 90)).save(packed, "JPEG", quality=95)
        for name, (kind, mask, content) in cases.items():
            with self.subTest(name), tempfile.TemporaryDirectory() as folder:
                page = f"1 1 0 rg 0 0 200 200 re f q /M gs {content} Q".encode()
                inside = b"0 0 1 rg 50 50 70 70 re f 1 0 0 rg 80 80 70 70 re f"
                group = f"/Type/XObject/Subtype/Form/BBox [0 0 200 200]/Group <</S/Transparency/CS/DeviceGray>>/Resources <<{fade}>>"
                form = group.replace("DeviceGray", "DeviceRGB", 1)
                state = f"/ExtGState <</M <</SMask <<{kind}/G 5 0 R>> >> >>"
                parts = [
                    b"<</Type/Catalog/Pages 2 0 R>>",
                    b"<</Type/Pages/Kids [3 0 R]/Count 1/MediaBox [0 0 200 200]>>",
                    f"<</Type/Page/Parent 2 0 R/Contents 4 0 R/Resources <</XObject <</X 6 0 R/I 7 0 R>>{state}>> >>".encode(),
                    b"<</Length %d>> stream\n%s\nendstream" % (len(page), page),
                    f"<<{group}/Length {len(mask)}>> stream\n{mask}\nendstream".encode(),
                    f"<<{form}/Length {len(inside)}>> stream\n".encode() + inside + b"\nendstream",
                    b"<</Type/XObject/Subtype/Image/Width 400/Height 400/BitsPerComponent 8/ColorSpace/DeviceRGB/Filter/DCTDecode"
                    b"/Length %d>> stream\n%s\nendstream" % (len(packed.getvalue()), packed.getvalue()),
                ]
                body = b"".join(b"%d 0 obj %s endobj\n" % (number, part) for number, part in enumerate(parts, 1))
                source = Path(folder) / "mask.pdf"
                source.write_bytes(b"%PDF-1.6\n" + body + b"trailer <</Root 1 0 R>>\n")
                done = subprocess.run([str(CONVERTER), str(source), folder], check=True, capture_output=True, text=True, encoding="utf-8")
                self.assertEqual("written as a picture" in done.stdout, name not in ("picture", "all", "nothing"), done.stdout)
                package = Package(Path(folder) / "mask.cdr")
                self.assertEqual(own_faults(package), [])
                package.zip.close()
                [share] = compare(source, Path(folder) / "mask.cdr", Path(folder))
                self.assertLess(share, 0.005)

    def test_patterns_look_like_those_of_other_programs(self):
        cell = "/Type/Pattern/PatternType 1/TilingType 1/BBox [0 0 10 10]/Resources <<>>/Matrix [1 .2 -.2 1 3 5]"
        small = cell.replace("10 10]", "4 4]")
        colored = "1 0 0 rg 1 1 5 5 re f 0 0 1 RG 7 0 m 7 10 l S"
        corner = "/C cs 0 .6 .2 /P scn 100 100 m 190 100 l 100 190 l f"
        many = "pattern fill written as a picture"
        cases = {
            "own colours": (f"{cell}/PaintType 1/XStep 12/YStep 15", colored, "/Pattern cs /P scn 20 20 150 110 re f", "nothing lost"),
            "one colour": (f"{cell}/PaintType 2/XStep 20/YStep 20", "1 1 5 5 re f 7 0 m 7 10 l S", corner, "nothing lost"),
            "very many": (f"{small}/PaintType 1/XStep 5/YStep 5", "0 .3 .7 rg 0 0 3 2 re f", "/Pattern cs /P scn 10 10 180 180 re f", many),
        }
        for name, (settings, content, page, loss) in cases.items():
            with self.subTest(name), tempfile.TemporaryDirectory() as folder:
                resources = "<</Pattern <</P 5 0 R>>/ColorSpace <</C [/Pattern/DeviceRGB]>>>>"
                parts = [
                    "<</Type/Catalog/Pages 2 0 R>>",
                    "<</Type/Pages/Kids [3 0 R]/Count 1/MediaBox [0 0 200 200]>>",
                    f"<</Type/Page/Parent 2 0 R/Contents 4 0 R/Resources {resources}>>",
                    f"<</Length {len(page)}>> stream\n{page}\nendstream",
                    f"<<{settings}/Length {len(content)}>> stream\n{content}\nendstream",
                ]
                body = "".join(f"{number} 0 obj {part} endobj\n" for number, part in enumerate(parts, 1))
                source = Path(folder) / "pattern.pdf"
                source.write_text(f"%PDF-1.6\n{body}trailer <</Root 1 0 R>>\n", newline="")
                done = subprocess.run([str(CONVERTER), str(source), folder], check=True, capture_output=True, text=True, encoding="utf-8")
                self.assertIn(loss, done.stdout)
                package = Package(Path(folder) / "pattern.cdr")
                self.assertEqual(own_faults(package), [])
                package.zip.close()
                [share] = compare(source, Path(folder) / "pattern.cdr", Path(folder))
                if loss != many:
                    self.assertLess(share, 0.01)
                    continue
                # The edges of a picture are softer than those of objects, so both are compared at a quarter of the size.
                both = Image.open(Path(folder) / "pattern-1.png").convert("RGB")
                side = both.width // 2
                halves = [both.crop((left, 0, left + side, side)).resize((side // 4, side // 4), Image.BOX) for left in (0, side)]
                theirs, ours = (np.asarray(half).astype(int) for half in halves)
                self.assertEqual((np.abs(ours - theirs).max(axis=2) > 24).sum(), 0)

    def test_a_stopped_conversion_leaves_no_result(self):
        """Stops it at different times; what has its real name is whole."""
        noise = np.random.default_rng(1).integers(0, 255, (2500, 2500, 3), dtype=np.uint8)
        packed = io.BytesIO()
        Image.fromarray(noise).save(packed, "PNG", compress_level=1)
        with tempfile.TemporaryDirectory() as folder:
            source, results = Path(folder) / "large.pdf", Path(folder) / "out"
            document = pymupdf.open()
            page = document.new_page(width=500, height=500)
            page.insert_image(page.rect, stream=packed.getvalue())
            document.save(source)
            document.close()
            stopped = 0
            for wait in (0.05, 0.1, 0.2, 0.3, 0.45, 0.6, 0.8, 1.0, 1.3):
                process = subprocess.Popen([str(CONVERTER), str(source), str(results), "--overwrite"], stdout=subprocess.DEVNULL)
                try:
                    process.wait(wait)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
                    stopped += 1
                if (results / "large.cdr").exists():
                    self.assertTrue((results / "large.report.json").exists())
                    package = Package(results / "large.cdr")
                    self.assertEqual(own_faults(package), [])
                    package.zip.close()
            self.assertGreater(stopped, 0)
            subprocess.run([str(CONVERTER), str(source), str(results), "--overwrite"], check=True, capture_output=True)
            self.assertEqual(sorted(path.name for path in results.iterdir()), ["large.cdr", "large.report.json"])

    def test_a_file_that_is_no_pdf_is_refused_without_leaving_anything(self):
        with tempfile.TemporaryDirectory() as folder:
            source = Path(folder) / "old.ai"
            # Nothing in it says who made it, so advice on how to save it would be a guess.
            source.write_bytes(b"%!PS-Adobe-3.0 old Illustrator file")
            done = subprocess.run([str(CONVERTER), str(source), folder + "/out"], capture_output=True, text=True, encoding="utf-8")
            self.assertNotEqual(done.returncode, 0)
            self.assertIn("the drawing in this PostScript file could not be read", done.stderr)
            self.assertFalse((Path(folder) / "out").exists())


if __name__ == "__main__":
    unittest.main()
