"""Checks that the CDR writer's drawings hold no fault, and that the checker finds each kind of fault put into them.

Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""

import io
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from cdr_check import CURVE, NONZERO, PICTURE, TEXT, FILL, CdrError  # noqa: E402
from cdr_check import fountain, objects, own_faults, pixels, style, subpaths, text_record  # noqa: E402
from cdr_read import Package, loda  # noqa: E402

UNIT = 254000 / 72


def write_drawings(folder):
    cargo = shutil.which("cargo") or str(Path.home() / ".cargo/bin/cargo")
    manifest = str(HERE.parent / "core/Cargo.toml")
    command = [cargo, "run", "--offline", "--quiet", "--example", "test_drawings", "--manifest-path", manifest, "--", str(folder)]
    subprocess.run(command, check=True)


def setUpModule():
    global FOLDER, HOLDER
    HOLDER = tempfile.TemporaryDirectory()
    FOLDER = Path(HOLDER.name)
    write_drawings(FOLDER)


def tearDownModule():
    HOLDER.cleanup()


def drawing(name):
    return Package(io.BytesIO((FOLDER / f"{name}.cdr").read_bytes()))


def of_kind(package, wanted):
    return [(node, arguments) for node, kind, arguments in objects(package) if kind == wanted and node.name == "obj "]


def poke(chunk, at, layout, value):
    data = bytearray(chunk.data)
    struct.pack_into(layout, data, at, value)
    chunk.data = bytes(data)


def replace(chunk, old, new):
    """Changes the bytes of one argument in place."""
    if chunk.data.count(old) != 1 or len(old) != len(new):
        raise AssertionError("the change does not fit in one place")
    chunk.data = chunk.data.replace(old, new)


class Drawings(unittest.TestCase):
    def test_no_drawing_holds_a_fault(self):
        files = sorted(FOLDER.glob("*.cdr"))
        self.assertEqual([f.stem for f in files], ["clips", "empty", "every-kind", "faces", "gradients", "pictures", "rings", "smallest", "spacing", "transparency"])
        for file in files:
            with self.subTest(file.stem):
                self.assertEqual(own_faults(drawing(file.stem)), [])

    def test_the_smallest_drawing_holds_the_square_and_the_line_of_text(self):
        package = drawing("smallest")
        [(square, arguments)] = of_kind(package, CURVE)
        width, height = 595.276, 841.89
        box = [(200 - width / 2) * UNIT, (650 - height / 2) * UNIT, (400 - width / 2) * UNIT, (450 - height / 2) * UNIT]
        self.assertEqual(list(struct.unpack("<4i", square.child("bbox").data)), [round(side) for side in box])
        self.assertEqual([kind for _, kind in subpaths(arguments[30])[0]], [0x0C, 0x44, 0x44, 0x44, 0x48])
        self.assertTrue(style(arguments[201])["fill"]["primaryColor"].startswith("CMYK,USER,0,60,100,0,100,"))

        [(text, _)] = of_kind(package, TEXT)
        record = text_record(text.child("txsm").data)
        self.assertEqual([p["text"] for p in record["paragraphs"]], ["Hello CorelDRAW"])
        latin = record["paragraphs"][0]["style"]["character"]["latin"]
        self.assertEqual((latin["font"], latin["size"]), ("Arial", str(36 * 254000 // 72)))

    def test_letters_outside_latin_survive(self):
        texts = [text_record(node.child("txsm").data)["paragraphs"][0]["text"] for node, _ in of_kind(drawing("every-kind"), TEXT)]
        self.assertIn("\u0130stanbul \u015f\u0131k \u2013 \u20ac5 & <b>", texts)

    def test_italics_name_the_weight_of_the_upright_face(self):
        texts = [text_record(node.child("txsm").data)["paragraphs"][0] for node, _ in of_kind(drawing("faces"), TEXT)]
        latins = [text["style"]["character"]["latin"] for text in sorted(texts, key=lambda text: text["text"]) if text["text"].startswith("Arial")]
        self.assertEqual([(int(l["weight"]), l["italic"]) for l in latins], [(64, "1"), (64, "0"), (4096, "1"), (4096, "0")])

    def test_an_open_path_with_fill_and_outline_becomes_two_objects(self):
        styles = [style(arguments[201]) for _, arguments in of_kind(drawing("every-kind"), CURVE)]
        rounds = [look for look in styles if look["outline"]["joinType"] == "1"]
        self.assertEqual([look["fill"]["type"] for look in rounds], ["0"])

    def test_the_second_page_keeps_its_own_size(self):
        _, first, second = drawing("every-kind").root.all("page")
        self.assertIsNone(first.child("lgob"))
        _, arguments = loda(second.child("lgob").child("loda").data)
        self.assertEqual(struct.unpack("<4i", arguments[19130]), (round(841.89 * UNIT), round(595.276 * UNIT), 0, 0))

    def test_a_hard_edge_in_a_gradient_takes_one_percent(self):
        stops = [fountain(chunk.data)["stops"] for chunk in drawing("gradients").root.all("fild") if chunk.data[12] == 2]
        self.assertIn([0, 50, 51, 100], [[at for at, _ in record] for record in stops])

    def test_rings_are_counted_from_the_outside(self):
        # The file starts with the object on top, the last one drawn.
        records = [fountain(chunk.data) for chunk in drawing("rings").root.all("fild") if chunk.data[12] == 2][::-1]
        self.assertEqual({record["kind"] for record in records}, {2})
        self.assertEqual([[at for at, _ in record["stops"]] for record in records], [[0, 100], [0, 70, 100], [0, 100], [0, 100], [0, 30, 31, 60, 100]])
        self.assertEqual(records[0]["stops"][0][1], "CMYK,USER,100,60,0,10")
        for value, wanted in zip(records[0]["place"], (0, 0, 1, 0, 0, 0, 1, 0)):
            self.assertAlmostEqual(value, wanted, 5)

    def test_a_picture_used_twice_is_stored_once(self):
        package = drawing("pictures")
        self.assertEqual(len(of_kind(package, PICTURE)), 5)
        sizes = [[block[:3] for block in pixels(chunk.data)] for chunk in package.root.all("bmp ")]
        self.assertEqual(sorted(sizes), sorted([[(90, 60, 3)], [(90, 60, 4)], [(90, 60, 3), (90, 60, 1)]]))

    def test_clips_in_clips_pair_up(self):
        package = drawing("clips")
        self.assertEqual(len(package.root.all("clpt")[0].children), 4)

    def test_equal_input_gives_equal_files(self):
        with tempfile.TemporaryDirectory() as again:
            write_drawings(again)
            for file in FOLDER.glob("*.cdr"):
                self.assertEqual(file.read_bytes(), (Path(again) / file.name).read_bytes(), file.name)


class Faults(unittest.TestCase):
    def assertFault(self, package, words):
        faults = own_faults(package)
        self.assertTrue(any(words in fault for fault in faults), f"{words!r} is not in {faults}")

    def test_a_text_with_another_frame_number(self):
        package = drawing("smallest")
        [(text, _)] = of_kind(package, TEXT)
        poke(text.child("txsm"), 45, "<I", 7)
        self.assertFault(package, "frame number")

    def test_a_text_run_that_counts_too_few_letters(self):
        package = drawing("smallest")
        [(text, _)] = of_kind(package, TEXT)
        chunk = text.child("txsm")
        style_length = struct.unpack_from("<I", chunk.data, 97 + 12 + 4 + 6)[0]
        run = 97 + 12 + 4 + 6 + 4 + style_length + 4
        self.assertEqual(struct.unpack_from("<H", chunk.data, run)[0], len("Hello CorelDRAW") + 1)
        poke(chunk, run, "<H", 3)
        self.assertFault(package, "do not count its letters")

    def test_a_text_look_that_is_not_in_the_table(self):
        package = drawing("smallest")
        [(text, _)] = of_kind(package, TEXT)
        poke(text.child("txsm"), 97 + 12 + 4, "<I", 9)
        self.assertFault(package, "look that is not in the table")

    def test_a_fill_that_is_not_in_the_table(self):
        package = drawing("smallest")
        [(square, _)] = of_kind(package, CURVE)
        chunk = square.child("lgob").child("loda")
        count, offsets_at, types_at = struct.unpack_from("<3I", chunk.data, 4)
        types = struct.unpack_from(f"<{count}I", chunk.data, types_at)[::-1]
        offset = struct.unpack_from("<I", chunk.data, offsets_at + 4 * types.index(FILL))[0]
        poke(chunk, offset, "<I", 99)
        self.assertFault(package, "fill or outline that is not in the table")

    def test_fill_rules_that_differ(self):
        package = drawing("smallest")
        [(square, arguments)] = of_kind(package, CURVE)
        self.assertIn(NONZERO, arguments)
        replace(square.child("lgob").child("loda"), b'"winding":"1"', b'"winding":"0"')
        self.assertFault(package, "fill rules")

    def test_a_closed_subpath_that_ends_elsewhere(self):
        package = drawing("smallest")
        [(square, arguments)] = of_kind(package, CURVE)
        nodes = arguments[30]
        count = struct.unpack_from("<I", nodes)[0]
        moved = bytearray(nodes)
        struct.pack_into("<i", moved, 4 + 8 * (count - 1), struct.unpack_from("<i", nodes, 4)[0] + 5000)
        replace(square.child("lgob").child("loda"), nodes, bytes(moved))
        self.assertFault(package, "does not end on its first node")

    def test_a_node_outside_the_box(self):
        package = drawing("smallest")
        [(square, _)] = of_kind(package, CURVE)
        poke(square.child("bbox"), 0, "<i", struct.unpack_from("<i", square.child("bbox").data)[0] + 5000)
        self.assertFault(package, "outside its object's box")

    def test_object_numbers_used_twice(self):
        package = drawing("smallest")
        first, second = package.root.all("usdn")
        second.data = first.data
        self.assertFault(package, "usdn numbers used twice")

    def test_a_clip_whose_contents_are_gone(self):
        package = drawing("clips")
        package.root.all("clpt")[0].children.pop()
        self.assertFault(package, "do not pair up")

    def test_gradient_colours_that_differ(self):
        package = drawing("gradients")
        chunk = next(chunk for chunk in package.root.all("fild") if chunk.data[12] == 2)
        poke(chunk, 22 + 42 + 5 + 8, "<B", 99)
        self.assertFault(package, "two lists of colours differ")

    def test_a_gradient_whose_kind_differs(self):
        package = drawing("rings")
        poke(next(chunk for chunk in package.root.all("fild") if chunk.data[12] == 2), 22, "<B", 1)
        self.assertFault(package, "a gradient's kind differ")

    def test_an_amount_of_transparency_that_differs(self):
        package = drawing("transparency")
        node = next(node for node, arguments in of_kind(package, CURVE) if 8000 in arguments)
        half = struct.pack("<d", 50.0)
        replace(next(n for n, a in of_kind(package, CURVE) if half in a.get(8000, b"")).child("lgob").child("loda"), half, struct.pack("<d", 40.0))
        self.assertIsNotNone(node.child("lgob").child("ttil"))
        self.assertFault(package, "transparency record and the style text differ")

    def test_a_picture_of_another_size(self):
        package = drawing("pictures")
        poke(package.root.all("bmp ")[0], 62, "<I", 91)
        with self.assertRaises(CdrError):
            own_faults(package)

    def test_records_cut_short(self):
        package = drawing("smallest")
        [chunk] = package.root.all("stlt")
        chunk.data += bytes(4)
        with self.assertRaises(CdrError):
            own_faults(package)


if __name__ == "__main__":
    unittest.main()
