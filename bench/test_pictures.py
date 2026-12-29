"""Converts pictures made here, and reads every result with Pillow.

Needs ffmpeg and ffprobe on the PATH.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
import random
import struct
import subprocess
import sys
import tempfile
import unittest
import zlib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import cv2
import numpy as np
import pymupdf
from PIL import Image, ImageCms

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from heic_make import write_heic  # noqa: E402
from jxl_make import BRIGHT, WIDE as FAR_CORNERS, jxl  # noqa: E402
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build, shown, write_procreate  # noqa: E402

WIDTH, HEIGHT = 320, 200
PANIC = 101
WRITTEN = ("jpg", "png", "webp", "avif", "gif", "tif", "bmp", "ico")
PALER = "strong colours can look paler"
CAMERA = "what the camera wrote down"


def scene(width=WIDTH, height=HEIGHT):
    """A slow change of colours, with a red corner that tells how the picture lies."""
    y, x = np.mgrid[0:height, 0:width]
    picture = np.dstack([x * 255 // width, y * 255 // height, (x + y) * 255 // (width + height)]).astype(np.uint8)
    picture[: height // 5, : height // 5] = (255, 0, 0)
    return picture


# A profile that does not say sRGB, so it counts as another one.
WIDE = ImageCms.ImageCmsProfile(ImageCms.createProfile("sRGB")).tobytes().replace(b"sRGB", b"Wide")
WIDE = WIDE.replace("sRGB".encode("utf-16-be"), "Wide".encode("utf-16-be"))


def notes(turn):
    exif = Image.Exif()
    exif[0x010F], exif[0x0132], exif[0x0112] = "Camera", "2026:07:01 10:00:00", turn
    return exif


def write_psd(path, picture, profile=b""):
    """A flat Photoshop file: header, no palette, the profile, no layers, plain pixels."""
    height, width = picture.shape[:2]
    piece = b"8BIM" + struct.pack(">HHI", 1039, 0, len(profile)) + profile + b"\0" * (len(profile) % 2) if profile else b""
    head = struct.pack(">4sH6xHIIHH", b"8BPS", 1, 3, height, width, 8, 3)
    path.write_bytes(head + struct.pack(">II", 0, len(piece)) + piece + struct.pack(">IH", 0, 0) + picture.transpose(2, 0, 1).tobytes())


def make_samples(folder):
    picture, profile = scene(), WIDE
    base = Image.fromarray(picture)
    lying = Image.fromarray(np.rot90(picture))
    for ending, more in (("jpg", {"quality": 95}), ("png", {}), ("webp", {"quality": 95}), ("tif", {})):
        lying.save(folder / f"turned.{ending}", exif=notes(6), icc_profile=profile, **more)
    base.save(folder / "plain.bmp")
    base.save(folder / "plain.gif")
    base.save(folder / "plain.jp2", quality_mode="dB", quality_layers=[45])
    base.save(folder / "plain.avif", quality=95)
    write_psd(folder / "plain.psd", picture, profile)
    write_heic(folder / "phone.heic", np.rot90(scene(1200, 750)).copy(), quarter_turns=3, profile=profile, camera=notes(6).tobytes()[6:])
    square = base.resize((256, 256))
    square.save(folder / "sign.ico", sizes=[(16, 16), (256, 256)])

    clear = np.dstack([picture, np.where(np.mgrid[0:HEIGHT, 0:WIDTH][1] > WIDTH // 2, 0, 255).astype(np.uint8)])
    Image.fromarray(clear).save(folder / "clear.png")
    Image.fromarray(clear).save(folder / "clear.avif", quality=95)
    base.convert("RGBA").save(folder / "solid.png")
    base.convert("CMYK").save(folder / "print.jpg", quality=95)
    frames = [Image.fromarray(np.roll(picture, 30 * n, axis=1)) for n in range(5)]
    frames[0].save(folder / "moving.gif", save_all=True, append_images=frames[1:], duration=120, loop=0)
    frames[0].save(folder / "moving.webp", save_all=True, append_images=frames[1:], duration=120, loop=0)
    frames[0].save(folder / "pages.tif", save_all=True, append_images=frames[1:])
    (folder / "50%d off.jpg").write_bytes((folder / "solid.png").read_bytes())
    (folder / "cut.png").write_bytes((folder / "solid.png").read_bytes()[:3000])


class PicturesTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.samples = Path(folder.name)
        make_samples(cls.samples)

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.output = Path(folder.name) / "out"

    def ask(self, source, ending, output=None):
        words = [self.program, self.samples / source, output or self.output, "--to", ending, "--overwrite"]
        return subprocess.run(words, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

    def made(self, name, ending):
        output = self.output / Path(name).suffix[1:]
        run = self.ask(name, ending, output)
        self.assertEqual(run.returncode, 0, run.stderr)
        result = Image.open(output / f"{Path(name).stem}.{ending}")
        self.addCleanup(result.close)
        result.load()
        return run.stdout, result

    def test_every_pair_gives_the_same_picture_upright(self):
        sources = ["turned.jpg", "turned.png", "turned.webp", "turned.tif", "plain.bmp", "plain.gif", "plain.jp2", "plain.avif", "plain.psd", "phone.heic", "sign.ico"]

        def check(job):
            name, ending = job
            output = self.output / f"{name}-{ending}"
            run = self.ask(name, ending, output)
            if run.returncode:
                return job, run.stderr
            files = list(output.iterdir())
            with Image.open(files[0]) as result:
                shape = result.size
                seen = result.convert("RGBA").resize((WIDTH, HEIGHT) if ending != "ico" else (WIDTH, WIDTH))
            if ending == "ico" and name != "sign.ico":
                gap = (WIDTH - HEIGHT) // 2
                seen = seen.crop((0, gap, WIDTH, gap + HEIGHT))
            elif shape[0] / shape[1] != (1 if name == "sign.ico" else 1.6):
                return job, f"lies wrong or has another size: {shape}"
            off = np.abs(np.asarray(seen.convert("RGB")).astype(int) - scene()).mean()
            return job, None if len(files) == 1 and off < 7 else (files, off)

        with ThreadPoolExecutor(4) as pool:
            for job, fault in pool.map(check, [(name, ending) for name in sources for ending in WRITTEN if not name.endswith(ending)]):
                with self.subTest(job):
                    self.assertIsNone(fault)

    def test_a_grainy_photo_does_not_grow(self):
        dice = np.random.default_rng(5)
        grain = cv2.GaussianBlur(dice.normal(0, 30, (900, 700, 3)), (0, 0), 0.8)
        photo = np.clip(cv2.resize(scene(), (700, 900)) + grain, 0, 255).astype(np.uint8)
        Image.fromarray(photo).save(self.samples / "grainy.jpg", quality=80)
        _, result = self.made("grainy.jpg", "webp")
        self.assertLessEqual(Path(result.filename).stat().st_size, (self.samples / "grainy.jpg").stat().st_size)

    def test_a_phone_picture_keeps_its_colours_its_day_and_its_way_up(self):
        said, result = self.made("phone.heic", "jpg")
        self.assertEqual(result.size, (1200, 750))
        self.assertEqual(result.info["icc_profile"], WIDE)
        self.assertEqual((result.getexif()[0x0132], result.getexif()[0x0112]), ("2026:07:01 10:00:00", 1))
        self.assertIn("nothing lost", said)

    def test_labels_come_along_or_are_told_as_lost(self):
        for ending, keeps_colours, keeps_notes in (("png", True, True), ("webp", True, True), ("tif", True, False), ("avif", False, False),
                                                   ("bmp", False, False), ("gif", False, False)):
            with self.subTest(ending):
                said, result = self.made("turned.jpg", ending)
                self.assertEqual(result.info.get("icc_profile") == WIDE, keeps_colours)
                self.assertNotIn(PALER, said)
                self.assertEqual(result.getexif().get(0x0132) == "2026:07:01 10:00:00", keeps_notes)
                self.assertEqual(CAMERA in said, not keeps_notes)
                self.assertIn(result.getexif().get(0x0112), (None, 1))

    def test_see_through_places_stay_or_become_white(self):
        for name in ("clear.png", "clear.avif"):
            for ending in ("jpg", "bmp", "png", "webp", "avif", "gif", "tif"):
                if name.endswith(ending):
                    continue
                with self.subTest(name=name, ending=ending):
                    said, result = self.made(name, ending)
                    red, green, blue, alpha = result.convert("RGBA").getpixel((WIDTH - 5, HEIGHT - 5))
                    if ending in ("jpg", "bmp"):
                        self.assertGreater(min(red, green, blue), 250)
                        self.assertIn("see-through places became white", said)
                    else:
                        self.assertEqual(alpha, 0)
                        self.assertNotIn("white", said)
        said, _ = self.made("solid.png", "jpg")
        self.assertIn("nothing lost", said)

    def test_animations_move_on_where_they_can(self):
        for name, ending in (("moving.gif", "webp"), ("moving.webp", "gif")):
            said, result = self.made(name, ending)
            self.assertEqual(result.n_frames, 5)
            result.seek(1)
            result.load()
            self.assertEqual(result.info["duration"], 120)
            self.assertNotIn("animation", said)
        for name in ("moving.gif", "moving.webp"):
            said, result = self.made(name, "png")
            self.assertEqual(result.n_frames, 5)
            self.assertNotIn("animation", said)
            said, result = self.made(name, "jpg")
            self.assertEqual(getattr(result, "n_frames", 1), 1)
            self.assertIn("only the first picture of the animation is there", said)

    def test_a_drawing_that_moves_comes_back_dot_for_dot_as_a_gif(self):
        """With places that become clear again, and times that differ."""
        rng = np.random.default_rng(3)
        colours = np.array([[10, 20, 30, 255], [250, 0, 0, 255], [0, 250, 9, 255], [9, 9, 250, 255], [255] * 4, [0, 0, 0, 0]], np.uint8)
        ground = rng.integers(0, 6, (15, 20)).repeat(6, 0).repeat(6, 1)
        frames = []
        for number in range(6):
            places = ground.copy()
            places[number * 9:number * 9 + 20, number * 11:number * 11 + 25] = number
            frames.append(colours[places])
        times = [120, 40, 500, 30, 200, 90]
        pictures = [Image.fromarray(frame) for frame in frames]
        pictures[0].save(self.samples / "drawing.webp", save_all=True, append_images=pictures[1:], duration=times, lossless=True, exact=True)
        _, result = self.made("drawing.webp", "gif")
        self.assertEqual(result.n_frames, len(frames))
        for number, frame in enumerate(frames):
            result.seek(number)
            shown = np.asarray(result.convert("RGBA"))
            self.assertEqual(result.info["duration"], times[number])
            self.assertTrue((shown[..., 3] == frame[..., 3]).all())
            self.assertTrue((shown[frame[..., 3] > 0] == frame[frame[..., 3] > 0]).all())

    def test_pages_layers_and_inks_are_told(self):
        for name, words in (("pages.tif", "only the first page is there"), ("plain.psd", "its layers became one picture"),
                            ("print.jpg", "print colours (CMYK) became screen colours")):
            self.assertIn(words, self.made(name, "png")[0])

    def test_an_icon_has_the_sizes_windows_asks_for(self):
        _, result = self.made("solid.png", "ico")
        self.assertEqual(result.info["sizes"], {(256, 256), (48, 48), (32, 32), (16, 16)})
        self.assertEqual(result.getpixel((128, 2))[3], 0)

    def test_a_procreate_drawing_becomes_the_picture_procreate_shows(self):
        for turn in (1, 2, 3, 4):
            seen = shown(write_procreate(self.samples / "art.procreate", turn, profile=WIDE, clear=90)["composite"], turn)
            for ending in ("png", "tif", "webp", "jpg"):
                with self.subTest(turn=turn, ending=ending):
                    said, result = self.made("art.procreate", ending)
                    self.assertIn("its layers became one picture", said)
                    self.assertEqual("see-through places became white" in said, ending == "jpg")
                    self.assertEqual(result.info["icc_profile"], WIDE)
                    if ending != "webp":
                        self.assertAlmostEqual(result.info["dpi"][0], 300, 0)
                    pixels = np.asarray(result.convert("RGB" if ending == "jpg" else "RGBA")).astype(int)
                    self.assertEqual(pixels.shape[:2], seen.shape[:2])
                    if ending in ("png", "tif"):
                        filled = seen[..., 3] > 0
                        self.assertTrue((pixels[..., 3] == seen[..., 3]).all())
                        self.assertLessEqual(np.abs(pixels - seen)[filled].max(), 1)

    def test_light_brighter_than_white_looks_right_on_a_screen(self):
        """White of paper is 203 candelas a square metre in such a picture. Up to about 90 nothing has to give way."""
        def chunk(name, body):
            return struct.pack(">I", len(body)) + name + body + struct.pack(">I", zlib.crc32(name + body))

        def told(light):
            power = (light / 10_000) ** (2610 / 16384)
            return ((3424 / 4096 + 2413 / 128 * power) / (1 + 2392 / 128 * power)) ** (2523 / 32)

        def screen(share):
            return 255 * (12.92 * share if share <= 0.0031308 else 1.055 * share ** (1 / 2.4) - 0.055)

        lights = [0, 5, 20, 50, 80, 203, 400, 1000]
        row = b"".join(struct.pack(">3H", *[round(told(light) * 65535)] * 3) * 40 for light in lights)
        head = struct.pack(">IIBBBBB", 320, 64, 16, 2, 0, 0, 0)
        body = chunk(b"IDAT", zlib.compress((b"\0" + row) * 64)) + chunk(b"IEND", b"")
        bright = self.samples / "bright.png"
        bright.write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"cICP", bytes([9, 16, 0, 1])) + body)
        marks = ["-color_primaries", "bt2020", "-color_trc", "smpte2084", "-colorspace", "bt2020nc"]
        words = ["ffmpeg", "-v", "error", "-i", bright, "-vf", "scale=out_color_matrix=bt2020:out_range=pc,format=yuv444p10le"]
        subprocess.run([*words, *marks, "-color_range", "pc", "-c:v", "libaom-av1", "-still-picture", "1", "-crf", "4", self.samples / "bright.avif"], check=True)
        for name in ("bright.png", "bright.avif"):
            for ending in {"jpg", "webp", "tif", "png", "avif"} - {name[-4:].strip(".")}:
                with self.subTest(name=name, ending=ending):
                    said, result = self.made(name, ending)
                    self.assertIn("HDR colours became ordinary ones", said)
                    dots = [np.asarray(result.convert("RGB"))[32, place * 40 + 20].astype(int) for place in range(8)]
                    for light, dot in zip(lights[:5], dots):
                        self.assertLessEqual(abs(dot - screen(light / 203)).max(), 3, (light, dot))
                    greens = [int(dot[1]) for dot in dots]
                    self.assertEqual(greens, sorted(set(greens)))
                    self.assertGreater(greens[-1], 250)

    def test_jpeg_xl_comes_back_dot_for_dot(self):
        colours = scene(90, 60)
        across = np.broadcast_to(np.arange(90) * 255 // 89, (60, 90)).astype(np.uint8)
        fine = colours.astype(np.uint16) * 257 - np.minimum(colours, 7)
        for name, picture in (("colours", colours), ("clear", np.dstack([colours, across])), ("grey", colours[..., 1:2]),
                              ("clear grey", np.dstack([colours[..., 1], across])), ("fine", fine)):
            with self.subTest(name):
                (self.samples / f"{name}.jxl").write_bytes(jxl([picture]))
                said, result = self.made(f"{name}.jxl", "png")
                self.assertIn("nothing lost", said)
                result = cv2.imread(result.filename, cv2.IMREAD_UNCHANGED)[..., ::-1] if name == "fine" else np.asarray(result)
                self.assertTrue(np.array_equal(result, picture.squeeze()))

    def test_jpeg_xl_stands_upright_with_its_colours_and_its_day(self):
        colours = scene(90, 60)
        told = notes(6).tobytes()[6:]
        (self.samples / "phone.jxl").write_bytes(jxl([colours], turn=6, exif=told, corners=FAR_CORNERS))
        _, result = self.made("phone.jxl", "png")
        self.assertTrue(np.array_equal(np.asarray(result), np.rot90(colours, -1)))
        self.assertEqual((result.getexif()[0x0132], result.getexif()[0x0112]), ("2026:07:01 10:00:00", 1))
        self.assertIn(b"acsp", result.info["icc_profile"])
        (self.samples / "bright.jxl").write_bytes(jxl([colours.astype(np.uint16) * 257], corners=9, steps=BRIGHT))
        self.assertIn("HDR colours became ordinary ones", self.made("bright.jxl", "jpg")[0])

    def test_jpeg_xl_moves_on(self):
        colours = scene(90, 60)
        pictures = [colours, colours[::-1], np.roll(colours, 20, 1)]
        (self.samples / "moving.jxl").write_bytes(jxl(pictures, seconds=[0.1, 0.3, 0.25], plays=2))
        for ending in ("png", "webp"):
            with self.subTest(ending):
                _, result = self.made("moving.jxl", ending)
                self.assertEqual((result.n_frames, result.info["loop"]), (3, 2))
                for number, (picture, time) in enumerate(zip(pictures, (100, 300, 250))):
                    result.seek(number)
                    self.assertTrue(np.array_equal(np.asarray(result.convert("RGB")), picture))
                    self.assertEqual(result.info["duration"], time)
        self.assertIn("only the first picture of the animation is there", self.made("moving.jxl", "jpg")[0])

    def test_a_photo_gets_a_page_of_a_printer_and_a_poster_its_own(self):
        photo = Image.new("RGB", (4032, 3024), (90, 120, 60))
        notes = Image.Exif()
        notes[271], notes[282], notes[283], notes[296] = "Camera", 72, 72, 2
        photo.save(self.samples / "phone page.jpg", exif=notes)
        photo.resize((1417, 1984)).save(self.samples / "poster.jpg", dpi=(72, 72))
        for name, wanted in {"phone page.jpg": (793.7, 595.3), "poster.jpg": (1417, 1984)}.items():
            done = self.ask(name, "pdf", self.output)
            self.assertEqual(done.returncode, 0, done.stderr)
            with pymupdf.open(self.output / f"{Path(name).stem}.pdf") as pages:
                for side, length in zip(pages[0].rect.br, wanted):
                    self.assertAlmostEqual(side, length, delta=0.5)

    def test_wide_colours_told_by_numbers_only_do_not_look_pale(self):
        picture = np.zeros((40, 120, 3), np.uint8)
        picture[:, :40], picture[:, 40:80], picture[:, 80:] = (234, 51, 35), (128, 128, 128), (117, 251, 76)
        Image.fromarray(picture).save(self.samples / "wide.png")
        data = (self.samples / "wide.png").read_bytes()
        told = b"cICP" + bytes([12, 13, 0, 1])
        chunk = struct.pack(">I", 4) + told + struct.pack(">I", zlib.crc32(told))
        (self.samples / "wide.png").write_bytes(data[:33] + chunk + data[33:])
        result = np.asarray(self.made("wide.png", "jpg")[1].convert("RGB")).astype(int)
        for place, wanted in ((20, (255, 0, 0)), (60, (128, 128, 128)), (100, (0, 255, 0))):
            self.assertLess(abs(result[20, place] - wanted).max(), 12, result[20, place])

    def test_the_size_on_paper_stays(self):
        picture = Image.effect_noise((90, 60), 40).convert("RGB")
        for name, dots in {"print.tif": 300, "print.png": 300, "print.jpg": 240, "print.bmp": 150}.items():
            picture.save(self.samples / name, dpi=(dots, dots))
            for ending in ("jpg", "png", "tif", "bmp"):
                with self.subTest(name=name, ending=ending):
                    if not name.endswith(ending):
                        self.assertAlmostEqual(self.made(name, ending)[1].info["dpi"][0], dots, delta=0.1)
        picture.save(self.samples / "fax.tif", dpi=(204, 98))
        self.assertNotAlmostEqual(self.made("fax.tif", "jpg")[1].info.get("dpi", (1, 1))[0], 204, delta=1)

    def test_what_is_inside_counts_and_not_the_name(self):
        _, result = self.made("50%d off.jpg", "webp")
        self.assertEqual(result.size, (WIDTH, HEIGHT))

    def test_damaged_pictures_never_crash_it(self):
        broken = self.output.parent / "broken"
        broken.mkdir()
        rng = random.Random(1)
        names = ["turned.jpg", "turned.png", "turned.webp", "turned.tif", "phone.heic", "plain.avif", "plain.psd", "moving.gif"]
        for i in range(48):
            source = self.samples / names[i % len(names)]
            data = bytearray(source.read_bytes())
            for _ in range(rng.randint(1, 8)):
                data[rng.randrange(min(len(data), 2000))] = rng.randrange(256)
            (broken / f"{i}{source.suffix}").write_bytes(data[: len(data) // rng.choice((1, 1, 2))])
        run = self.ask(broken, "bmp")
        self.assertNotEqual(run.returncode, PANIC, run.stderr[-2000:])
        self.assertNotIn("panicked", run.stderr)
        self.assertEqual(run.stdout.count(": converted") + run.stderr.count(": not converted"), 48, run.stderr[-2000:])
        self.assertEqual([path.name for path in self.output.iterdir() if path.suffix != ".bmp"], [])
        self.assertIn("not converted, the file is damaged", self.ask("cut.png", "jpg").stderr + self.ask("cut.png", "jpg").stdout)


if __name__ == "__main__":
    unittest.main()
