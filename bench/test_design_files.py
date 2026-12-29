"""Drawings go into the files of the design programs and come back: they look the same, and layers and letters stay."""

from __future__ import annotations

import io
import struct
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

import numpy as np
import pymupdf
from PIL import Image, ImageDraw, ImageFont

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from psd_make import Layer, effects, letters, stroke, write_psd  # noqa: E402
from psd_read import read_psd, walk  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

DRAWING = """<svg xmlns="http://www.w3.org/2000/svg" xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape" width="300pt"
 height="200pt" viewBox="0 0 300 200">
 <defs><linearGradient id="ramp"><stop offset="0" stop-color="#ff0000"/><stop offset="1" stop-color="#0000ff"/></linearGradient>
 <radialGradient id="ball"><stop offset="0" stop-color="#ffffff"/><stop offset="1" stop-color="#008000"/></radialGradient></defs>
 <g inkscape:groupmode="layer" inkscape:label="Ground">
  <rect x="10" y="10" width="120" height="80" fill="url(#ramp)"/>
  <circle cx="220" cy="60" r="45" fill="url(#ball)" stroke="#202020" stroke-width="3"/>
 </g>
 <g inkscape:groupmode="layer" inkscape:label="Front">
  <path d="M20 180 L80 110 L140 180 Z" fill="#ffcc00" fill-opacity="0.5" stroke="#884400" stroke-width="4" stroke-dasharray="12 8"/>
  <rect x="60" y="60" width="120" height="70" fill="#00a0c0" fill-opacity="0.4"/>
  <text x="160" y="170" font-family="Arial" font-size="24" fill="#303030">Hello İış</text>
 </g>
</svg>"""


def opened(file: Path) -> pymupdf.Document:
    return pymupdf.open(stream=file.read_bytes(), filetype="pdf")


def shown(file: Path, page: int = 0) -> np.ndarray:
    """What a PDF, or an AI file that is one, looks like."""
    pixels = pymupdf.open(stream=file.read_bytes(), filetype="pdf")[page].get_pixmap(dpi=100)
    return np.frombuffer(pixels.samples, np.uint8).reshape(pixels.height, pixels.width, 3)


def differ(one: np.ndarray, other: np.ndarray) -> float:
    """How many dots of a hundred are clearly another colour; edges may fall half a dot apart."""
    size = (one.shape[1] // 2, one.shape[0] // 2)
    small = [np.asarray(Image.fromarray(picture).convert("RGB").resize(size, Image.Resampling.BOX), int) for picture in (one, other)]
    return float((np.abs(small[0] - small[1]).max(axis=2) > 40).mean() * 100)


class DesignFiles(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.converter = build()
        room = tempfile.TemporaryDirectory()
        cls.addClassCleanup(room.cleanup)
        cls.room = Path(room.name)
        cls.source = cls.room / "drawing.svg"
        cls.source.write_text(DRAWING, encoding="utf-8")
        cls.pdf = cls.made(cls.source, "pdf")
        cls.cdr = cls.made(cls.source, "cdr")

    @classmethod
    def made(cls, file: Path, ending: str, *more: str) -> Path:
        out = cls.room / f"{file.parent.name}-{file.suffix[1:]}-{ending}"
        out.mkdir(exist_ok=True)
        done = subprocess.run(
            [cls.converter, file, out, "--to", ending, "--overwrite", *more],
            capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER,
        )
        cls.said = done.stdout
        if done.returncode == PANIC or done.returncode != 0:
            raise AssertionError(done.stderr + done.stdout)
        return out / f"{file.stem}.{ending}"

    def test_a_coreldraw_file_looks_as_what_it_was_made_of(self) -> None:
        self.assertLess(differ(shown(self.pdf), shown(self.made(self.cdr, "pdf"))), 1.0)

    def test_a_coreldraw_file_keeps_layers_and_letters(self) -> None:
        document = pymupdf.open(self.made(self.cdr, "pdf"))
        self.assertEqual({layer["text"] for layer in document.layer_ui_configs()}, {"Ground", "Front"})
        self.assertIn("Hello İış", document[0].get_text())

    def test_lines_that_belong_together_are_one_text_in_coreldraw(self) -> None:
        lines = ("First line", "Some much longer second", "Third")
        blocks = [("start", 20, 30, 15), ("middle", 150, 30, 18), ("end", 280, 30, 15), ("start", 20, 120, 40)]
        texts = "".join(
            f'<text x="{x}" y="{y + down * row}" text-anchor="{side}" font-family="Arial" font-size="12">{line}</text>'
            for side, x, y, down in blocks for row, line in enumerate(lines)
        )
        source = self.room / "blocks.svg"
        source.write_text(f'<svg xmlns="http://www.w3.org/2000/svg" width="300pt" height="220pt" viewBox="0 0 300 220">{texts}</svg>', encoding="utf-8")
        pdf = self.made(source, "pdf")
        for source in (source, pdf):
            with self.subTest(source.suffix):
                cdr = self.made(source, "cdr")
                with zipfile.ZipFile(cdr) as parts:
                    # Three texts of three lines. The lines of the fourth are too far apart to be one.
                    self.assertEqual(parts.read("content/root.dat").count(b"txsm"), 6)
                self.assertLess(differ(shown(pdf), shown(self.made(cdr, "pdf"))), 0.3)

    def test_a_coreldraw_file_that_breaks_off_says_so(self) -> None:
        whole = self.cdr.read_bytes()
        for share in (0.1, 0.5, 0.9):
            with self.subTest(share):
                broken = self.room / "broken.cdr"
                broken.write_bytes(whole[: int(len(whole) * share)])
                done = subprocess.run([self.converter, broken, self.room, "--to", "pdf", "--overwrite"], capture_output=True, timeout=HANGS_AFTER)
                self.assertNotIn(done.returncode, (0, PANIC), done.stderr)

    def test_an_illustrator_file_is_a_pdf_with_layers_and_letters(self) -> None:
        for source in (self.source, self.cdr):
            with self.subTest(source.suffix):
                file = self.made(source, "ai")
                self.assertTrue(file.read_bytes().startswith(b"%PDF-"))
                document = pymupdf.open(stream=file.read_bytes(), filetype="pdf")
                self.assertEqual({layer["text"] for layer in document.layer_ui_configs()}, {"Ground", "Front"})
                self.assertIn("Hello İış", document[0].get_text())
                self.assertLess(differ(shown(self.pdf), shown(file)), 1.0)

    def test_a_photoshop_file_has_groups_shapes_and_letters(self) -> None:
        for source in (self.source, self.cdr):
            with self.subTest(source.suffix):
                file = self.made(source, "psd")
                psd = read_psd(file)
                self.assertEqual([layer.name for layer in reversed(psd.layers)], ["Front", "Ground"])
                inside = [layer for _, layer in walk(psd.layers)]
                tags = [set(layer.tags) for layer in inside]
                self.assertEqual(sum("TySh" in names for names in tags), 1)
                self.assertGreaterEqual(sum(bool(names & {"vmsk", "vsms"}) for names in tags), 4)
                self.assertEqual((psd.width, psd.height), (1250, 833))

    def test_a_photoshop_file_looks_the_same_whole_and_by_its_layers(self) -> None:
        file = self.made(self.source, "psd")
        self.assertIn("nothing lost", self.said)
        with Image.open(file) as picture:
            whole = np.asarray(picture.convert("RGB").resize(shown(self.pdf).shape[1::-1], Image.Resampling.BOX))
        self.assertLess(differ(shown(self.pdf), whole), 2.0)
        self.assertLess(differ(shown(self.pdf), shown(self.made(file, "pdf"))), 1.5)

    def written(self, name: str, lines: list[str], told: str, *, side: int = 0, font: str = "ArialMT", **more) -> Path:
        """A Photoshop file with a text layer that shows `lines` and tells of `told` in a box."""
        size, (wide, high), finer = 40, (560, 240), 8
        # Photoshop hangs the first line of a box from the height of the d.
        # Small letters are fitted to the dots by the program that draws them here, which Photoshop does not do.
        cover = Image.new("L", (wide * finer, high * finer))
        face = ImageFont.truetype("arial.ttf", size * finer)
        for number, line in enumerate(lines):
            x = (wide * finer - face.getlength(line)) * {0: 0, 1: 1, 2: 0.5}[side]
            ImageDraw.Draw(cover).text((x, finer * size * (0.7158 + 1.2 * number)), line, 255, face, anchor="ls")
        cover = cover.reduce(finer)
        dots = np.zeros((high, wide, 3)) + [0.8, 0.1, 0.2]
        tags = letters(told, font, size, (wide, high), side, (20, 30)) | more.pop("tags", {})
        text = Layer("Words", dots, np.asarray(cover) / 255, 20, 30, tags=tags, **more)
        file = self.room / f"{name}.psd"
        write_psd(file, (600, 300), [Layer("Paper", np.ones((300, 600, 3))), text])
        return file

    def test_text_of_photoshop_stays_text_if_it_looks_the_same(self) -> None:
        face, lines = ImageFont.truetype("arial.ttf", 400), [""]
        # Pillow moves no letters together, so no pair here is one that Arial does this with.
        words = "Some text that somebody typed in a box goes on in the next line. İış ğü."
        for word in words.split():
            longer = f"{lines[-1]} {word}".strip()
            lines = [*lines[:-1], longer] if face.getlength(longer) <= 5600 else [*lines, word]
        self.assertEqual(len(lines), 3)
        for side in (0, 1, 2):
            with self.subTest(side):
                file = self.written(f"box-{side}", lines, words, side=side)
                pdf = self.made(file, "ai")
                self.assertNotIn("picture", self.said)
                self.assertEqual(opened(pdf)[0].get_text().split(), words.split())
                drawing = self.made(file, "cdr")
                with zipfile.ZipFile(drawing) as parts:
                    self.assertEqual(parts.read("content/root.dat").count(b"txsm"), 1)
                self.assertEqual(opened(self.made(drawing, "ai"))[0].get_text().split(), words.split())

    def test_a_photoshop_file_becomes_a_pdf_with_layers(self) -> None:
        white, blue = np.ones((300, 600, 3)), np.zeros((80, 120, 3)) + [0.1, 0.2, 0.8]
        layers = [
            Layer("Paper", white),
            Layer("Draft", blue, left=300, top=150, hidden=True),
            Layer("Group", layers=[Layer("Mark", blue, left=60, top=40), Layer("Half", blue, left=120, top=80, opacity=128)]),
        ]
        file = self.room / "layered.psd"
        write_psd(file, (600, 300), layers)
        pdf = self.made(file, "pdf")
        self.assertIn("its hidden layers are in it too, switched off", self.said)
        self.assertNotIn("Illustrator", self.said)
        groups, off = opened(pdf).get_ocgs(), opened(pdf).get_layer()["off"]
        told = {group["name"]: number not in off for number, group in groups.items()}
        self.assertFalse(told["Draft"])
        self.assertTrue(told["Paper"] and any("Group" in name or "Mark" in name for name in told))
        self.assertEqual(opened(pdf)[0].rect.br, (600, 300))
        expected = np.full((300, 600, 3), 255.0)
        expected[40:120, 60:180] = np.array([0.1, 0.2, 0.8]) * 255
        part = expected[80:160, 120:240]
        part[:] = part * (127 / 255) + np.array([0.1, 0.2, 0.8]) * 128
        pixels = opened(pdf)[0].get_pixmap(dpi=72)
        page = np.frombuffer(pixels.samples, np.uint8).reshape(300, 600, 3)
        self.assertLess(np.abs(page - expected).max(), 4)
        # The same drawing as the AI file has, and a small file is one picture as before.
        self.assertEqual(shown(self.made(file, "ai")).tolist(), shown(pdf).tolist())
        flat = self.made(file, "pdf", "--under", "20 KB")
        self.assertLessEqual(flat.stat().st_size, 20_000)
        self.assertFalse(opened(flat).get_ocgs())
        self.made(file, "pdf", "--without", "Draft")
        self.assertNotIn("hidden layers", self.said)

    def test_text_of_photoshop_is_a_picture_if_it_would_look_different(self) -> None:
        for name, told, font, why in (
            ("other", "These are not the letters that show", "ArialMT", "text written as a picture"),
            ("missing", "Some words", "NoSuchFont-Bold", "the layer's font is not on this computer"),
        ):
            with self.subTest(name):
                pdf = self.made(self.written(name, ["Some words"], told, font=font), "ai")
                self.assertIn(why, self.said)
                self.assertEqual(opened(pdf)[0].get_text().strip(), "")

    def test_a_line_around_text_becomes_a_line(self) -> None:
        file = self.written("lined", ["Some words"], "Some words", tags=effects(FrFX=stroke((0, 0, 255), 6)))
        pdf = self.made(file, "ai")
        page = opened(pdf)[0]
        self.assertEqual((page.get_text().strip(), len(page.get_images())), ("Some words", 1))
        self.assertIn((0, 0, 1), {tuple(map(round, drawing["color"] or ())) for drawing in page.get_drawings()})

    def test_an_eps_file_is_for_printers_and_has_a_preview(self) -> None:
        data = self.made(self.source, "eps").read_bytes()
        self.assertEqual(data[:4], bytes([0xC5, 0xD0, 0xD3, 0xC6]))
        start, length, _, _, tiff, size = struct.unpack_from("<6I", data, 4)
        self.assertLessEqual(max(start + length, tiff + size), len(data))
        words = data[start : start + length]
        self.assertTrue(words.startswith(b"%!PS-Adobe-3.0 EPSF-3.0"))
        self.assertIn(b"%%BoundingBox: 0 0 300 200", words)
        self.assertIn(b"%%LanguageLevel: 3", words)
        self.assertTrue(words.rstrip().endswith(b"%%EOF"))
        self.assertEqual(words.count(b"gsave"), words.count(b"grestore"))
        preview = Image.open(io.BytesIO(data[tiff : tiff + size])).convert("RGB").resize(shown(self.pdf).shape[1::-1], Image.Resampling.BICUBIC)
        self.assertLess(differ(shown(self.pdf), np.asarray(preview)), 2.0)


if __name__ == "__main__":
    unittest.main()
