"""Pictures packed as JBIG2 in every way the standard knows: each has to come out dot for dot.

The samples were read alike by MuPDF and PDFium, except where one of the two does not follow the standard.
Run: python -m unittest discover -s bench
"""
import io
import struct
import subprocess
import sys
import tempfile
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFont

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import test_pdf  # noqa: E402
from cdr_check import pixels  # noqa: E402
from cdr_read import Package  # noqa: E402
from jbig2_samples import (  # noqa: E402
    AND, BOTTOM_LEFT, BOTTOM_RIGHT, FREE, OR, REPLACE, SAME, TABLES, TOP_LEFT, TOP_RIGHT, XOR, Table, correction_part, dots_part, halftone_body,
    letters_body, letters_by_tables, made_body, page, part, patterns_body, text_body,
)
from patience import HANGS_AFTER  # noqa: E402
from test_looks import BREAKS_OFF, pdf, stream  # noqa: E402

SIZE = HEIGHT, WIDTH = 90, 150
FONT = ImageFont.load_default(18)
CORNERS = {"bottom left": BOTTOM_LEFT, "top left": TOP_LEFT, "bottom right": BOTTOM_RIGHT, "top right": TOP_RIGHT}


def setUpModule():
    test_pdf.setUpModule()


def glyph(letter):
    drawn = Image.new("1", (40, 40))
    ImageDraw.Draw(drawn).text((5, 5), letter, 1, font=FONT)
    return np.asarray(drawn.crop(drawn.getbbox()))


def words():
    drawn = Image.new("1", (WIDTH, HEIGHT))
    for height, line in ((3, "Letters and"), (50, "a few dots")):
        ImageDraw.Draw(drawn).text((4, height), line, 1, font=FONT)
    return np.array(drawn)


def as_fax(picture):
    packed = io.BytesIO()
    Image.fromarray(picture.astype(bool)).save(packed, "TIFF", compression="group4", strip_size=1 << 30)
    tiff = Image.open(packed)
    [place], [length] = tiff.tag_v2[273], tiff.tag_v2[279]
    return packed.getvalue()[place:place + length]


def lay(below, other, x, y, how=OR):
    left, top = max(x, 0), max(y, 0)
    seen = other[top - y:max(below.shape[0] - y, 0), left - x:max(below.shape[1] - x, 0)]
    place = below[top:top + seen.shape[0], left:left + seen.shape[1]]
    place[:] = {OR: place | seen, AND: place & seen, XOR: place ^ seen, SAME: place == seen, REPLACE: seen}[how]


def set_in_rows(letters, lines, size=SIZE, *, corner=TOP_LEFT, turned=False, black=False, own_how=OR, **_):
    drawn = np.full(size, black)
    for row, line in lines:
        for along, below, number, *change in line:
            letter = change[0][0] if change else letters[number]
            x, y = (row + below, along) if turned else (along, row + below)
            if turned and corner in (BOTTOM_RIGHT, TOP_RIGHT):
                x -= letter.shape[1] - 1
            if not turned and corner in (BOTTOM_LEFT, BOTTOM_RIGHT):
                y -= letter.shape[0] - 1
            lay(drawn, letter, x, y, own_how)
    return drawn


def in_a_grid(numbers, patterns, *, own_how=OR, left=0, top=0, right=0, below=0, black=False, **_):
    drawn = np.full(SIZE, black)
    for (y, x), number in np.ndenumerate(numbers):
        lay(drawn, patterns[number], (left + y * below + x * right) >> 8, (top + y * right - x * below) >> 8, own_how)
    return drawn


def numbers_of(table):
    """The first and the last number of each line of a table."""
    low, ranges, below, above, _ = TABLES[table]
    numbers = [low - 5] if below else []
    for _, count in ranges:
        numbers += [low, low + (1 << count) - 1]
        low += 1 << count
    return numbers + ([low + 9] if above else [])


def samples():
    """The name, the parts, how it has to look, and the parts that stand apart from the picture."""
    rng = np.random.default_rng(3)
    text, sheet = words(), page(WIDTH, HEIGHT)
    odd = [(-5, 0), (7, -3), (-20, -9), (0, -4)]
    for template in range(4):
        for repeats in (False, True):
            yield f"template {template}, repeats {repeats}", sheet + dots_part(1, text, template=template, repeats=repeats), text
        far = odd[:len(FREE[template])]
        yield f"template {template}, far dots", sheet + dots_part(1, text, template=template, free=far, repeats=True), text
    yield "an unknown length", sheet + dots_part(1, text, open_end=True), text
    yield "as a fax", sheet + part(1, 39, struct.pack(">IIIIBB", WIDTH, HEIGHT, 0, 0, OR, 1) + as_fax(text)), text
    stripes = dots_part(1, text[:45]) + part(2, 50, struct.pack(">I", 44)) + dots_part(3, text[45:], y=45) + part(4, 50, struct.pack(">I", 89))
    yield "stripes on a page of unknown height", page(WIDTH, 0, stripes=45) + stripes, text

    noise = rng.random((40, 60)) < .4
    for how in range(5):
        for black in (False, True):
            drawn = np.full(SIZE, black)
            lay(drawn, text, 0, 0, XOR)
            parts = page(WIDTH, HEIGHT, black) + dots_part(1, text, how=XOR)
            for number, (x, y) in enumerate(((33, 21), (7, 9), (121, 70)), 2):
                parts += dots_part(number, noise, x=x, y=y, how=how)
                lay(drawn, noise, x, y, how)
            yield f"laid over each other by way {how}, black below {black}", parts, drawn

    spoiled = text ^ (rng.random(SIZE) < .01)
    for short in (False, True):
        for repeats in (False, True):
            how, name = {"short": short, "repeats": repeats}, f"short {short}, repeats {repeats}"
            yield f"a corrected page, {name}", sheet + dots_part(1, spoiled) + correction_part(2, text, spoiled, **how), text
            kept = dots_part(1, spoiled, kind=36) + correction_part(2, text, spoiled, (1,), free=((-3, -2), (4, 5)), **how)
            yield f"a corrected picture, {name}", sheet + kept, text
    piece = spoiled.copy()
    piece[20:60, 30:101] = text[20:60, 30:101]
    yield "a corrected piece", sheet + dots_part(1, spoiled) + correction_part(2, text[20:60, 30:101], spoiled[20:60, 30:101], x=30, y=20), piece

    letters = sorted((glyph(letter) for letter in "abcdefgHTk"), key=lambda letter: letter.shape)
    lines = [(5, [(4, 0, 0), (20, 0, 3), (40, 0, 9)]), (40, [(10, 0, 5), (33, 0, 1), (60, 0, 7), (90, 0, 2)])]
    drawn = set_in_rows(letters, lines)
    for template in range(4):
        given = letters_body(letters, template=template)
        yield f"letters, template {template}", sheet + part(1, 0, given) + part(2, 7, text_body(SIZE, letters, lines), (1,)), drawn
    apart = part(1, 0, letters_body(letters), page=0)
    yield "letters apart from the picture", sheet + part(2, 7, text_body(SIZE, letters, lines), (1,)), drawn, apart

    known = sheet + part(1, 0, letters_body(letters))

    def text_part(lines, own=letters, needs=(1,), number=9, **how):
        return part(number, 6, text_body(SIZE, own, lines, **how), needs)

    deep = [(24, [(20, 1, 0), (40, 3, 3), (60, 0, 9)]), (56, [(10, 2, 5), (33, 0, 1), (55, 1, 7), (70, 3, 2)])]
    for name, corner in CORNERS.items():
        for turned in (False, True):
            how = {"corner": corner, "turned": turned, "own_how": XOR}
            yield f"held at the {name}, turned {turned}", known + text_part(deep, row=2, apart=-3, **how), set_in_rows(letters, deep, **how)
    how = {"black": True, "own_how": SAME}
    line = [(4, [(3, 0, 1), (9, 0, 2)])]
    yield "letters on black", known + text_part(line, apart=7, **how), set_in_rows(letters, line, **how)

    larger = np.pad(letters[3], ((1, 2), (2, 1)))
    larger[0, 0] = True
    spoiled = letters[1] ^ (rng.random(letters[1].shape) < .1)
    changed = [(24, [(20, 0, 0), (40, 0, 3, (larger, (1, -1))), (60, 0, 9)]), (56, [(10, 0, 5), (33, 0, 1, (spoiled, (0, 0)))])]
    wide = dict.fromkeys(("wider", "higher", "right", "lower"), 15)
    for short in (False, True):
        for tables in (None, wide):
            made = text_part(changed, corrections=True, short=short, tables=tables)
            yield f"corrected letters, short {short}, tables {bool(tables)}", known + made, set_in_rows(letters, changed)

    given = [0, 2, 3, 5]
    some = [letters[number] for number in given]
    more = part(1, 0, letters_body(letters[:6], given=given, keeps=True)) + part(2, 0, letters_body(letters[6:], earlier=some), (1,))
    line = [(4, [(3, 0, 0), (25, 0, 5), (50, 0, 7)])]
    yield "letters in two parts", sheet + more + text_part(line, some + letters[6:], (2,)), set_in_rows(some + letters[6:], line)

    pair = [(3, [(1, 0, 0), (15, 0, 4)]), (5, [(24, 0, 1)])]
    new = [(np.pad(letters[2], 1), [(2, (0, 0))]), (np.zeros((20, 34), bool), pair)]
    all_letters = letters + [new[0][0], set_in_rows(letters, pair, (20, 34))]
    line = [(4, [(3, 0, 10), (40, 0, 11), (90, 0, 7)])]
    for tables in (False, True):
        for short in (False, True):
            made = part(2, 0, made_body(letters, new, short=short, tables=tables), (1,)) + text_part(line, all_letters, (2,))
            yield f"letters made of others, short {short}, tables {tables}", known + made, set_in_rows(all_letters, line)

    lengths = {"letters": [3, 3, 3, 3, 0, 3, 0, 3, 0, 2]}
    for fax in (None, as_fax):
        for height, width in ((4, 2), (5, 3)):
            made = part(1, 0, letters_by_tables(letters, height=height, width=width, as_fax=fax)) + text_part(lines, tables=lengths)
            yield f"letters by the tables {height} and {width}, fax {bool(fax)}", sheet + made, drawn

    for table in (8, 9, 10):
        end = 75 + letters[2].shape[1] - 1
        line = [(75, 0, 2)]
        for step in numbers_of(table):
            line += [(end + step, 0, 1), (75, 0, 2)]
        made = text_part([(20, line)], tables={"step": table}, own_how=XOR)
        yield f"steps by table {table}", known + made, set_in_rows(letters, [(20, line)], own_how=XOR)
    for table in (6, 7):
        rows = []
        for start in numbers_of(table):
            rows += [(len(rows), [(start, 0, 0)]), (len(rows) + 1, [(0, 0, 1)])]
        yield f"starts by table {table}", known + text_part(rows, tables={"start": table}, own_how=XOR), set_in_rows(letters, rows, own_how=XOR)
    for table in (11, 12, 13):
        rows, row = [], -1
        for down in numbers_of(table):
            row += down
            rows.append((row, [(row % 100, 0, row % 10)]))
        size = row + 20, WIDTH
        made = page(WIDTH, size[0]) + part(1, 0, letters_body(letters)) + part(2, 6, text_body(size, letters, rows, tables={"down": table}), (1,))
        yield f"rows by table {table}", made, set_in_rows(letters, rows, size)
    for table in (14, 15):
        line = []
        for number in numbers_of(table):
            if -5 < number < 60:
                high, across = letters[8].shape
                line.append((5 + 4 * len(line), 0, 8, (rng.random((high + max(number, 0), across + abs(number))) < .3, (number, -number))))
        tables = dict.fromkeys(("wider", "higher", "right", "lower"), table)
        made = text_part([(5, line)], corrections=True, own_how=XOR, tables=tables)
        yield f"corrections by table {table}", known + made, set_in_rows(letters, [(5, line)], own_how=XOR)
    steps, plain = Table(-40, [(3, 4), (2, 6), (3, 3), (3, 9)], 4, 4, 3), Table(0, [(1, 3), (2, 7)], 3, 3, 0)
    rows = [(20, [(5, 0, 0), (60, 0, 4), (30, 0, 6), (130, 0, 1)]), (50, [(9, 0, 2)])]
    made = text_part(rows, needs=(1, 4, 3, 4), tables={"step": steps, "down": plain, "start": plain})
    yield "tables of its own", known + part(3, 53, steps.body()) + part(4, 53, plain.body(3, 4)) + made, set_in_rows(letters, rows)

    numbers = np.add.outer(np.linspace(0, 8, 24), np.linspace(0, 8, 38)).astype(int)
    patterns = [rng.random((4, 4)) < shade / 16 for shade in range(17)]
    for fax in (None, as_fax):
        for template in range(1 if fax else 4):
            given = sheet + part(1, 16, patterns_body(patterns, template=template, as_fax=fax))
            turned = {"left": -3000, "top": 9000, "right": 900, "below": 500, "own_how": XOR, "black": template == 1, "skips": not fax}
            for name, how in (("straight", {"right": 1024}), ("turned", turned)):
                made = part(2, 23, halftone_body(SIZE, numbers, patterns, template=template, as_fax=fax, **how), (1,))
                yield f"a {name} grid of patterns, template {template}, fax {bool(fax)}", given + made, in_a_grid(numbers, patterns, **how)

    many = sorted(letters * 4, key=lambda letter: letter.shape[0])
    line = [(4, [(4 * place, 0, place) for place in range(33)])]
    yield "a part with a high number", sheet + part(1, 0, letters_body(many)) + text_part(line, many, number=70000), set_in_rows(many, line)


def as_pdf(data, size, apart=b""):
    entries = f"/Type/XObject/Subtype/Image/BitsPerComponent 1/ColorSpace/DeviceGray/Width {size[1]}/Height {size[0]}/Filter/JBIG2Decode"
    more = []
    if apart:
        entries += "/DecodeParms <</JBIG2Globals 6 0 R>>"
        more = [stream("", apart)]
    return pdf("q 200 0 0 100 0 0 cm /X Do Q", "/XObject <</X 5 0 R>>", [stream(entries, data), *more])


class Jbig2Test(unittest.TestCase):
    def read(self, data, size, apart=b""):
        """What the report says, and the picture."""
        with tempfile.TemporaryDirectory() as folder:
            source = Path(folder) / "sheet.pdf"
            source.write_bytes(as_pdf(data, size, apart))
            words = [str(test_pdf.CONVERTER), str(source), folder]
            done = subprocess.run(words, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
            if done.returncode:
                return done.stdout + done.stderr, None
            package = Package(Path(folder) / "sheet.cdr")
            found = package.root.all("bmp ")
            package.zip.close()
            if not found:
                return done.stdout, None
            [(width, height, channels, row, dots)] = pixels(found[0].data)
            dots = np.frombuffer(dots, np.uint8).reshape(height, row)[::-1, :width * channels].reshape(height, width, channels)
            return done.stdout, dots[:, :, 3] >= 128

    def test_every_way_comes_out_dot_for_dot(self):
        all_samples = list(samples())
        self.assertGreater(len(all_samples), 80)
        with ThreadPoolExecutor(4) as pool:
            found = pool.map(lambda sample: self.read(sample[1], sample[2].shape, *sample[3:]), all_samples)
            for (name, _, wanted, *_), (told, seen) in zip(all_samples, found):
                with self.subTest(name):
                    self.assertIn("nothing lost", told)
                    self.assertTrue(np.array_equal(seen, wanted))

    def test_what_breaks_off_is_named_and_the_rest_is_there(self):
        text = words()
        told, seen = self.read((page(WIDTH, HEIGHT) + dots_part(1, text))[:-60], SIZE)
        self.assertIn(BREAKS_OFF, told)
        self.assertTrue(np.array_equal(seen[:20], text[:20]))

    def test_spoiled_files_do_not_stop_the_program(self):
        rng = np.random.default_rng(8)
        spoiled = []
        for _, data, wanted, *apart in list(samples())[::3]:
            data = bytearray(data)
            for place in rng.integers(11, len(data), 4):
                data[place] = rng.integers(256)
            spoiled.append((bytes(data), wanted.shape, *apart))
        with ThreadPoolExecutor(4) as pool:
            for told, _ in pool.map(lambda sample: self.read(*sample), spoiled):
                self.assertNotIn("panicked", told)
                self.assertIn("converted", told)


if __name__ == "__main__":
    unittest.main()
