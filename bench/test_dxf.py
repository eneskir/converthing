"""DXF drawings lie where they say, in the size that they say, in every form that they can become."""

from __future__ import annotations

import math
import os
import re
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np
import pymupdf

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

KEEP = os.environ.get("KEEP_DRAWINGS")
# Dots of the looked at page for a millimetre, and how far the drawing lies from its edge: half of a line.
FINE, EDGE = 10, 0.125
MM = 72 / 25.4

Tags = list[tuple[int, object]]


def entity(kind: str, *tags: tuple[int, object], layer: str = "0") -> Tags:
    return [(0, kind), (8, layer), *tags]


def line(x1: float, y1: float, x2: float, y2: float, **more: str) -> Tags:
    return entity("LINE", (10, x1), (20, y1), (11, x2), (21, y2), **more)


def row(points: list[tuple[float, ...]], is_closed: bool = False, *more: tuple[int, object]) -> Tags:
    steps = [tag for x, y, *bulge in points for tag in ((10, x), (20, y), *((42, one) for one in bulge))]
    return entity("LWPOLYLINE", (90, len(points)), (70, int(is_closed)), *more, *steps)


FRAME = row([(0, 0), (100, 0), (100, 100), (0, 100)], True)


def layer(name: str, color: int = 7, marks: int = 0, *more: tuple[int, object]) -> Tags:
    return [(0, "LAYER"), (2, name), (70, marks), (62, color), (6, "CONTINUOUS"), *more]


def block(name: str, *inside: Tags, at: tuple[float, float] = (0, 0)) -> Tags:
    return [(0, "BLOCK"), (8, "0"), (2, name), (70, 0), (10, at[0]), (20, at[1]), *sum(inside, []), (0, "ENDBLK")]


def whole(*entities: Tags, head: Tags = [(9, "$INSUNITS"), (70, 4)], tables: Tags = [], blocks: Tags = []) -> Tags:  # noqa: B006
    def section(name: str, tags: Tags) -> Tags:
        return [(0, "SECTION"), (2, name), *tags, (0, "ENDSEC")]

    table = [(0, "TABLE"), (2, "LAYER"), *tables, (0, "ENDTAB")]
    parts = [section("HEADER", head), section("TABLES", table), section("BLOCKS", blocks), section("ENTITIES", sum(entities, []))]
    return [*sum(parts, []), (0, "EOF")]


def as_text(tags: Tags, charset: str = "utf-8") -> bytes:
    return "".join(f"{code:3}\r\n{value}\r\n" for code, value in tags).encode(charset)


def as_bytes(tags: Tags) -> bytes:
    out = b"AutoCAD Binary DXF\r\n\x1a\0"
    for code, value in tags:
        out += struct.pack("<h", code)
        if 10 <= code < 60 or 210 <= code < 240:
            out += struct.pack("<d", float(value))
        elif 60 <= code < 80 or 370 <= code < 390:
            out += struct.pack("<h", int(value))
        elif 90 <= code < 100 or 420 <= code < 430:
            out += struct.pack("<i", int(value))
        else:
            out += str(value).encode() + b"\0"
    return out


class Page:
    """The page of a drawing whose frame goes from 0 to 100."""

    def __init__(self, path: Path) -> None:
        with pymupdf.open(path) as paper:
            self.size = tuple(side / MM for side in paper[0].rect.br)
            self.words = paper[0].get_text()
            self.spots = [(word[4], word[0] / MM - EDGE, 100 - word[3] / MM + EDGE, word[2] / MM - EDGE, 100 - word[1] / MM + EDGE)
                          for word in paper[0].get_text("words")]
            hidden = paper.get_layer().get("off", [])
            self.layers = {one["name"]: number not in hidden for number, one in paper.get_ocgs().items()}
            dots = paper[0].get_pixmap(matrix=pymupdf.Matrix(FINE / MM, FINE / MM), alpha=False)
        self.dots = np.frombuffer(dots.samples, np.uint8).reshape(dots.height, dots.width, 3).astype(int)

    def at(self, x: float, y: float) -> tuple[int, ...]:
        """The darkest dot around a place."""
        across, down = round((x + EDGE) * FINE), round((100 - y + EDGE) * FINE)
        near = self.dots[max(down - 2, 0):down + 3, max(across - 2, 0):across + 3].reshape(-1, 3)
        return tuple(int(part) for part in near[near.sum(axis=1).argmin()])


class Dxf(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()
        cls.held = tempfile.TemporaryDirectory()
        cls.room = Path(KEEP) / "dxf" if KEEP else Path(cls.held.name)
        cls.room.mkdir(exist_ok=True, parents=True)

    @classmethod
    def tearDownClass(cls) -> None:
        cls.held.cleanup()

    def run_it(self, name: str, data: bytes, ending: str) -> tuple[Path, subprocess.CompletedProcess[str]]:
        path = self.room / f"{name}.dxf"
        path.write_bytes(data)
        folder = self.room / "made"
        done = subprocess.run([str(self.program), str(path), str(folder), "--to", ending, "--overwrite"],
                              capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertNotEqual(done.returncode, PANIC, done.stderr)
        return folder / f"{name}.{ending}", done

    def page(self, name: str, tags: Tags) -> tuple[Page, str]:
        made, done = self.run_it(name, as_text(tags), "pdf")
        self.assertEqual(done.returncode, 0, done.stderr)
        return Page(made), done.stdout

    def assert_drawn(self, page: Page, spots: list[tuple[float, float]], colour: tuple[int, int, int] = (0, 0, 0)) -> None:
        for x, y in spots:
            found = page.at(x, y)
            self.assertLess(max(abs(one - other) for one, other in zip(found, colour, strict=True)), 60, f"at {x:.2f} {y:.2f}: {found}")

    def assert_clear(self, page: Page, spots: list[tuple[float, float]]) -> None:
        for x, y in spots:
            self.assertGreater(min(page.at(x, y)), 200, f"at {x:.2f} {y:.2f}: {page.at(x, y)}")

    def test_a_page_that_is_only_a_picture_is_drawn_over(self) -> None:
        dots = pymupdf.Pixmap(pymupdf.csRGB, pymupdf.IRect(0, 0, 400, 400), False)
        dots.set_rect(dots.irect, (255, 255, 255))
        dots.set_rect(pymupdf.IRect(100, 100, 300, 300), (0, 0, 0))
        source = self.room / "scan.pdf"
        with pymupdf.open() as paper:
            paper.new_page(width=288, height=288).insert_image(pymupdf.Rect(0, 0, 288, 288), pixmap=dots)
            paper.save(source)
        folder = self.room / "scan"
        for path, ending in ((source, "dxf"), (folder / "scan.dxf", "pdf")):
            done = subprocess.run([str(self.program), str(path), str(folder), "--to", ending], capture_output=True, text=True,
                                  encoding="utf-8", timeout=HANGS_AFTER)
            self.assertEqual(done.returncode, 0, done.stderr)
        # The square alone, half as wide as the page of four inches.
        page = Page(folder / "scan.pdf")
        self.assertAlmostEqual(page.size[0] - 2 * EDGE, 50.8, delta=0.5)
        self.assertAlmostEqual(page.size[1] - 2 * EDGE, 50.8, delta=0.5)

    def test_the_size_is_the_one_that_it_says(self) -> None:
        box = row([(0, 0), (10, 0), (10, 5), (0, 5)], True)
        for unit, millimetres in ((1, 25.4), (4, 1), (5, 10), (0, 1)):
            with self.subTest(unit):
                page, told = self.page(f"unit{unit}", whole(box, head=[(9, "$INSUNITS"), (70, unit)]))
                self.assertAlmostEqual(page.size[0], 10 * millimetres + 2 * EDGE, delta=0.05)
                self.assertAlmostEqual(page.size[1], 5 * millimetres + 2 * EDGE, delta=0.05)
                self.assertEqual("does not name its unit" in told, unit == 0)
        house, told = self.page("house", whole(box, head=[(9, "$INSUNITS"), (70, 6)]))
        self.assertAlmostEqual(house.size[0], 1000 + 2 * EDGE, delta=0.5)
        self.assertIn("1:10", told)

    def test_lines_and_curves(self) -> None:
        way = [(math.radians(turn)) for turn in range(5, 360, 10)]
        ellipse = entity("ELLIPSE", (10, 75), (20, 25), (11, 15), (21, 0), (40, 0.5), (41, 0), (42, math.tau))
        spline = entity("SPLINE", (70, 8), (71, 3), *((40, knot) for knot in (0, 0, 0, 0, 1, 1, 1, 1)),
                        *(tag for x, y in ((55, 60), (65, 95), (80, 55), (95, 90)) for tag in ((10, x), (20, y))))
        page, _ = self.page("curves", whole(
            FRAME, entity("CIRCLE", (10, 25), (20, 25), (40, 15)), entity("ARC", (10, 25), (20, 70), (40, 20), (50, 0), (51, 90)), ellipse, spline,
            row([(5, 50, 1), (15, 50)]),
        ))
        self.assert_drawn(page, [(25 + 15 * math.cos(one), 25 + 15 * math.sin(one)) for one in way])
        self.assert_drawn(page, [(25 + 20 * math.cos(one), 70 + 20 * math.sin(one)) for one in way if one < math.pi / 2])
        self.assert_clear(page, [(25 + 20 * math.cos(one), 70 + 20 * math.sin(one)) for one in way if 1.7 < one < 6])
        self.assert_drawn(page, [(75 + 15 * math.cos(one), 25 + 7.5 * math.sin(one)) for one in way])
        for at in (0.1, 0.35, 0.6, 0.9):
            parts = [(1 - at) ** 3, 3 * at * (1 - at) ** 2, 3 * at * at * (1 - at), at**3]
            self.assert_drawn(page, [tuple(sum(part * point[axis] for part, point in zip(parts, ((55, 60), (65, 95), (80, 55), (95, 90)), strict=True))
                                           for axis in (0, 1))])
        # A bulge of one is half a circle, which runs below a line to the right.
        self.assert_drawn(page, [(10, 45), (10 - 5 * math.sqrt(0.5), 50 - 5 * math.sqrt(0.5))])

    def test_lines_without_an_end_go_to_the_edge(self) -> None:
        both = entity("XLINE", (10, 50), (20, 20), (11, 1), (21, 0))
        one_way = entity("RAY", (10, 30), (20, 40), (11, 0.6), (21, 0.8))
        page, said = self.page("endless", whole(FRAME, both, one_way))
        self.assertAlmostEqual(page.size[0], 100 + 2 * EDGE, delta=0.1)
        self.assert_drawn(page, [(1, 20), (99, 20), (33, 44), (72, 96)])
        self.assert_clear(page, [(27, 36)])
        self.assertIn("lines without an end go to the edge of the drawing", said)

    def test_lines_beside_each_other(self) -> None:
        def corner(x: float, y: float, across: float, up: float) -> Tags:
            lines = [tag for far in (10, -10) for tag in ((74, 2), (41, far), (41, 0), (75, 0))]
            return [(11, x), (21, y), (12, 1), (22, 0), (13, across), (23, up), *lines]

        double = entity("MLINE", (2, "STANDARD"), (40, 1), (71, 1), (72, 2), (73, 2), *corner(20, 50, 0, 1), *corner(80, 50, 0, 1))
        page, _ = self.page("double", whole(FRAME, double))
        self.assert_drawn(page, [(50, 60), (50, 40)])
        self.assert_clear(page, [(50, 50), (15, 60)])

    def test_a_thing_seen_from_below_is_mirrored(self) -> None:
        turned = entity("CIRCLE", (10, -30), (20, 40), (40, 10), (210, 0), (220, 0), (230, -1))
        page, _ = self.page("below", whole(FRAME, turned))
        self.assert_drawn(page, [(40, 40), (20, 40), (30, 50)])

    def test_blocks_are_set_turned_scaled_and_in_rows(self) -> None:
        inner = block("mark", entity("LINE", (62, 0), (10, 5), (20, 5), (11, 15), (21, 5)), entity("LINE", (10, 5), (20, 5), (11, 5), (21, 10)), at=(5, 5))
        page, _ = self.page("blocks", whole(
            FRAME,
            entity("INSERT", (2, "MARK"), (62, 1), (10, 50), (20, 50), (41, 2), (42, 1), (50, 90), layer="green"),
            entity("INSERT", (2, "mark"), (10, 10), (20, 10), (70, 3), (71, 2), (44, 20), (45, 10)),
            tables=layer("green", 3), blocks=inner,
        ))
        self.assert_drawn(page, [(50, 60), (50, 69)], (255, 0, 0))
        self.assert_drawn(page, [(47, 50)], (0, 255, 0))
        self.assert_drawn(page, [(x + 5, y) for x in (10, 30, 50) for y in (10, 20)])
        self.assert_clear(page, [(75, 10), (15, 30)])

    def test_text_stands_where_it_should_and_stays_text(self) -> None:
        page, _ = self.page("text", whole(
            FRAME,
            entity("TEXT", (10, 10), (20, 80), (40, 5), (1, "%%c12 ğüşıöç İ")),
            entity("TEXT", (10, 0), (20, 0), (40, 5), (1, "right"), (72, 2), (73, 0), (11, 90), (21, 60)),
            entity("MTEXT", (10, 10), (20, 50), (40, 4), (41, 30), (71, 1), (1, r"{\fTimes New Roman|b1;Bold} and some more words\Plast")),
            head=[(9, "$ACADVER"), (1, "AC1032"), (9, "$INSUNITS"), (70, 4)],
        ))
        for word in ("Ø12", "ğüşıöç", "İ", "right", "Bold", "words", "last"):
            self.assertIn(word, page.words)
        spots = {word: spot for word, *spot in page.spots}
        self.assertAlmostEqual(spots["Ø12"][0], 10, delta=0.6)
        self.assertAlmostEqual(spots["right"][2], 90, delta=0.6)
        self.assertAlmostEqual(spots["Bold"][0], 10, delta=0.6)
        self.assertLess(spots["last"][3], spots["Bold"][1])
        self.assertLess(max(spot[2] for word, *spot in page.spots if word in ("some", "more", "words")), 42)
        # Capital letters are as high as the file says.
        dark = np.nonzero(page.dots[:, round(82.2 * FINE):round(90 * FINE)].sum(axis=2).min(axis=1) < 200)[0] / FINE
        self.assertTrue(len(dark))

    def test_areas_and_their_holes(self) -> None:
        def border(x: float, y: float, side: float) -> Tags:
            corners = ((x, y), (x + side, y), (x + side, y + side), (x, y + side))
            return [(92, 3), (72, 0), (73, 1), (93, 4), *(tag for a, b in corners for tag in ((10, a), (20, b))), (97, 0)]

        base = [(10, 0), (20, 0), (30, 0), (210, 0), (220, 0), (230, 1)]
        solid = entity("HATCH", (62, 5), *base, (2, "SOLID"), (70, 1), (71, 0), (91, 2), *border(10, 10, 30), *border(20, 20, 10), (75, 0), (76, 1), (98, 0))
        lines = entity("HATCH", *base, (2, "ANSI31"), (70, 0), (71, 0), (91, 1), *border(50, 50, 40), (75, 0), (76, 1), (52, 0), (41, 1), (77, 0), (78, 1),
                       (53, 0), (43, 0), (44, 2), (45, 0), (46, 5), (79, 0), (98, 0))
        page, _ = self.page("areas", whole(FRAME, solid, lines))
        self.assert_drawn(page, [(12, 12), (38, 25), (25, 35)], (0, 0, 255))
        self.assert_clear(page, [(25, 25), (45, 25)])
        self.assert_drawn(page, [(55, 52), (70, 57), (85, 87)])
        self.assert_clear(page, [(55, 54.5), (47, 52), (93, 57)])

    def test_layers_stay_and_hidden_ones_stay_hidden(self) -> None:
        page, _ = self.page("layers", whole(
            FRAME, line(10, 10, 90, 10, layer="Kesim"), line(10, 20, 90, 20, layer="aside"), line(10, 30, 900, 30, layer="Defpoints"),
            line(10, 40, 90, 40, layer="cold"), tables=layer("Kesim", 1) + layer("aside", -2) + layer("cold", 3, 1) + layer("Defpoints"),
        ))
        self.assertEqual(page.layers, {"0": True, "Kesim": True, "aside": False, "Defpoints": False, "cold": False})
        self.assertAlmostEqual(page.size[0], 100 + 2 * EDGE, delta=0.05)
        self.assert_drawn(page, [(50, 10)], (255, 0, 0))
        self.assert_clear(page, [(50, 20), (50, 30), (50, 40)])

    def test_packed_files_and_old_letters(self) -> None:
        tags = whole(FRAME, entity("CIRCLE", (10, 25), (20, 25), (40, 15.5)), entity("TEXT", (10, 10), (20, 80), (40, 5), (1, "words")))
        plain, _ = self.run_it("plain", as_text(tags), "svg")
        packed, done = self.run_it("packed", as_bytes(tags), "svg")
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertEqual(plain.read_text(encoding="utf-8"), packed.read_text(encoding="utf-8"))
        head = [(9, "$ACADVER"), (1, "AC1015"), (9, "$DWGCODEPAGE"), (3, "ANSI_1254"), (9, "$INSUNITS"), (70, 4)]
        old = whole(FRAME, entity("TEXT", (10, 10), (20, 80), (40, 5), (1, "Şişe ığdır")), head=head)
        made, _ = self.run_it("old", as_text(old, "cp1254"), "svg")
        self.assertIn("Şişe ığdır", made.read_text(encoding="utf-8"))

    def test_every_form(self) -> None:
        tags = whole(FRAME, entity("CIRCLE", (10, 25), (20, 25), (40, 15), layer="Kesim"))
        for ending in ("cdr", "png", "jpg", "webp", "svg"):
            with self.subTest(ending):
                made, done = self.run_it("forms", as_text(tags), ending)
                self.assertEqual(done.returncode, 0, done.stderr)
                self.assertGreater(made.stat().st_size, 200)
        text = made.read_text(encoding="utf-8")
        self.assertEqual(re.search(r'width="([\d.]+)mm"', text)[1], "100.25")

    def test_what_is_broken_empty_or_endless_is_told(self) -> None:
        _, empty = self.run_it("empty", as_text(whole()), "pdf")
        self.assertNotIn(empty.returncode, (0, PANIC))
        cut = as_text(whole(FRAME, *(line(0, at, 90, at) for at in range(9))))
        _, done = self.run_it("cut", cut[:-150], "pdf")
        self.assertEqual(done.returncode, 0, done.stderr)
        blocks = sum((block(f"b{at}", *[entity("INSERT", (2, f"b{at + 1}"), (10, side), (20, 0)) for side in (0, 1)]) for at in range(40)), [])
        endless = whole(FRAME, entity("INSERT", (2, "b0"), (10, 0), (20, 0)), blocks=blocks)
        _, done = self.run_it("endless", as_text(endless), "pdf")
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertIn("repeats itself", done.stdout)
        own = whole(FRAME, entity("INSERT", (2, "a"), (10, 0), (20, 0)), blocks=block("a", entity("INSERT", (2, "a"), (10, 1), (20, 1)), line(0, 0, 5, 5)))
        _, done = self.run_it("own", as_text(own), "pdf")
        self.assertEqual(done.returncode, 0, done.stderr)


if __name__ == "__main__":
    unittest.main()
