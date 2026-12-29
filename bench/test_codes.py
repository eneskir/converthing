"""Texts and links become QR codes that hold them, in every size and level, and codes are read out of pictures. A reader made here
from the standard, which shares nothing with the converter, checks each code dot by dot; OpenCV checks them too, and is what
the reading of photos is held against.

Needs ffmpeg on the PATH.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
With SUBTITLES_TABLE=<file> how many photos each program reads is written there.
"""
import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import cv2
import numpy as np
import pymupdf

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

EDGE = 4
LEVELS = "LMQH"
SIGNS = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:"
MASKS = [lambda y, x: (y + x) % 2, lambda y, x: y % 2, lambda y, x: x % 3, lambda y, x: (y + x) % 3, lambda y, x: (y // 2 + x // 3) % 2,
         lambda y, x: y * x % 2 + y * x % 3, lambda y, x: (y * x % 2 + y * x % 3) % 2, lambda y, x: ((y + x) % 2 + y * x % 3) % 2]
# Table 9 of the standard, for the sizes that are checked block by block: blocks and data bytes of each, then of the longer ones.
BLOCKS = {(1, "L"): [(1, 19)], (1, "M"): [(1, 16)], (1, "Q"): [(1, 13)], (1, "H"): [(1, 9)], (2, "M"): [(1, 28)], (3, "Q"): [(2, 17)], (4, "H"): [(4, 9)],
          (5, "Q"): [(2, 15), (2, 16)], (5, "H"): [(2, 11), (2, 12)], (7, "M"): [(4, 31)], (7, "H"): [(4, 13), (1, 14)], (10, "L"): [(2, 68), (2, 69)],
          (10, "Q"): [(6, 19), (2, 20)], (14, "M"): [(4, 40), (5, 41)], (20, "H"): [(15, 15), (10, 16)], (27, "L"): [(8, 122), (4, 123)],
          (32, "M"): [(10, 46), (23, 47)], (40, "L"): [(19, 118), (6, 119)], (40, "M"): [(18, 47), (31, 48)], (40, "Q"): [(34, 24), (34, 25)], (40, "H"): [(20, 15), (61, 16)]}
CENTRES = {7: [6, 22, 38], 14: [6, 26, 46, 66], 20: [6, 34, 62, 90], 27: [6, 34, 62, 90, 118], 32: [6, 34, 60, 86, 112, 138], 40: [6, 30, 58, 86, 114, 142, 170]}

POWERS = [1]
while len(POWERS) < 255:
    POWERS.append(POWERS[-1] * 2 ^ (0x11D if POWERS[-1] > 127 else 0))


def times(one: int, other: int) -> int:
    return POWERS[(POWERS.index(one) + POWERS.index(other)) % 255] if one and other else 0


def is_whole(block: list[int], count: int) -> bool:
    """Whether the block is a multiple of what the standard divides by: it is zero at each of its roots."""
    for root in range(count):
        value = 0
        for byte in block:
            value = times(value, POWERS[root]) ^ byte
        if value:
            return False
    return True


def read(code: np.ndarray) -> tuple[str, int, str]:
    """The text, the version and the level of a code whose dark dots are true. Every part of it has to be as the standard says."""
    side = len(code)
    version = (side - 17) // 4
    assert side == version * 4 + 17
    taken = np.zeros((side, side), bool)
    square = np.ones((7, 7), bool)
    square[1:6, 1:6] = False
    square[2:5, 2:5] = True
    for top, left in ((0, 0), (0, side - 7), (side - 7, 0)):
        assert (code[top:top + 7, left:left + 7] == square).all()
    assert not code[7, :8].any() and not code[:8, 7].any() and not code[side - 8, :8].any() and not code[side - 8:, 7].any()
    assert not code[7, side - 8:].any() and not code[:8, side - 8].any()
    taken[:9, :9] = taken[:9, side - 8:] = taken[side - 8:, :9] = True
    assert (code[6, 8:side - 8] == (np.arange(8, side - 8) % 2 == 0)).all() and (code[8:side - 8, 6] == (np.arange(8, side - 8) % 2 == 0)).all()
    taken[6] = taken[:, 6] = True
    centres = CENTRES.get(version, [6, side - 7] if 1 < version < 7 else None) if version > 1 else []
    if centres is None:
        # What the table here leaves out is found by looking for the squares themselves along the line of dots.
        centres = [at for at in range(6, side - 6) if at == 6 or at == side - 7 or (code[4:9, at - 2:at + 3] == small()).all() and at > 10]
    for y in centres:
        for x in centres:
            if (y, x) not in ((6, 6), (6, side - 7), (side - 7, 6)):
                assert (code[y - 2:y + 3, x - 2:x + 3] == small()).all(), (version, y, x)
                taken[y - 2:y + 3, x - 2:x + 3] = True
    if version > 6:
        told = [sum(int(code[bit // 3, side - 11 + bit % 3]) << bit for bit in range(18)), sum(int(code[side - 11 + bit % 3, bit // 3]) << bit for bit in range(18))]
        rest = version << 12
        for bit in range(17, 11, -1):
            rest ^= 0x1F25 << bit - 12 if rest >> bit & 1 else 0
        assert told == [version << 12 | rest] * 2
        taken[:6, side - 11:side - 8] = taken[side - 11:side - 8, :6] = True
    assert code[side - 8, 8]
    first = [code[8, x] for x in (0, 1, 2, 3, 4, 5, 7, 8)] + [code[y, 8] for y in (7, 5, 4, 3, 2, 1, 0)]
    second = [code[y, 8] for y in range(side - 1, side - 8, -1)] + [code[8, x] for x in range(side - 8, side)]
    assert first == second
    form = int("".join(str(int(bit)) for bit in first), 2) ^ 0b101010000010010
    rest = form
    for bit in range(14, 9, -1):
        rest ^= 0b10100110111 << bit - 10 if rest >> bit & 1 else 0
    assert rest == 0
    level, mask = "MLHQ"[form >> 13], MASKS[form >> 10 & 7]
    bits, x, is_up = [], side - 1, True
    while x > 0:
        if x == 6:
            x -= 1
        for y in range(side - 1, -1, -1) if is_up else range(side):
            for column in (x, x - 1):
                if not taken[y, column]:
                    bits.append(int(code[y, column]) ^ int(mask(y, column) == 0))
        x, is_up = x - 2, not is_up
    words = [int("".join(map(str, bits[at:at + 8])), 2) for at in range(0, len(bits) // 8 * 8, 8)]
    groups = BLOCKS.get((version, level))
    if groups is None:
        return "", version, level
    lengths = [length for count, length in groups for _ in range(count)]
    mending = (len(words) - sum(lengths)) // len(lengths)
    assert mending * len(lengths) + sum(lengths) == len(words)
    blocks, rest = [[] for _ in lengths], iter(words)
    for at in range(max(lengths)):
        for block, length in zip(blocks, lengths):
            if at < length:
                block.append(next(rest))
    for _ in range(mending):
        for block in blocks:
            block.append(next(rest))
    assert all(is_whole(block, mending) for block in blocks)
    data = "".join(f"{byte:08b}" for block, length in zip(blocks, lengths) for byte in block[:length])
    return said(data, version), version, level


def small() -> np.ndarray:
    square = np.ones((5, 5), bool)
    square[1:4, 1:4] = False
    square[2, 2] = True
    return square


def said(data: str, version: int) -> str:
    size, at, text = (version > 9) + (version > 26), 0, b""

    def take(count: int) -> int:
        nonlocal at
        at += count
        return int(data[at - count:at], 2)

    while len(data) - at >= 4 and (mode := take(4)):
        count = take({1: (10, 12, 14), 2: (9, 11, 13), 4: (8, 16, 16), 8: (8, 10, 12)}[mode][size])
        if mode == 1:
            for left in range(count, 0, -3):
                text += f"{take(min(left, 3) * 3 + 1):0{min(left, 3)}}".encode()
        elif mode == 2:
            for left in range(count, 0, -2):
                number = take(11 if left > 1 else 6)
                text += (SIGNS[number // 45] + SIGNS[number % 45] if left > 1 else SIGNS[number]).encode()
        elif mode == 4:
            text += bytes(take(8) for _ in range(count))
        else:
            for _ in range(count):
                number = take(13)
                number = number // 0xC0 << 8 | number % 0xC0
                text += (number + (0x8140 if number < 0x1F00 else 0xC140)).to_bytes(2, "big").decode("shift_jis").encode()
    # What is left is filled as the standard says.
    at += -at % 8
    fill = [int(data[place:place + 8], 2) for place in range(at, len(data), 8)]
    assert fill == [(0xEC, 0x11)[number % 2] for number in range(len(fill))]
    return text.decode()


def of_picture(picture: np.ndarray) -> np.ndarray:
    dark = picture < 128
    rows, columns = np.flatnonzero(dark.any(1)), np.flatnonzero(dark.any(0))
    dark = dark[rows[0]:rows[-1] + 1, columns[0]:columns[-1] + 1]
    # The first large square is seven dots wide.
    dot = np.flatnonzero(~dark[0])[0] / 7
    side = round(len(dark) / dot)
    places = ((np.arange(side) + 0.5) * len(dark) / side).astype(int)
    return dark[np.ix_(places, places)]


def of_drawing(text: str) -> np.ndarray:
    """The dots that the outlines of an SVG enclose."""
    side = int(re.search(r'viewBox="0 0 (\d+) \1"', text)[1])
    turned = np.zeros((side, side + 1), int)
    for outline in re.findall(r"M([^Z]*)Z", re.search(r' d="([^"]*)"', text)[1]):
        place = re.match(r"(\d+) (\d+)", outline)
        start = x, y = int(place[1]), int(place[2])
        ways = re.findall(r"([HV])(\d+)", outline)
        assert ways[-1][0] == "H" and int(ways[-1][1]) == start[0], "it ends aslant"
        for way, to in [*ways, ("V", str(start[1]))]:
            if way == "H":
                x = int(to)
            else:
                turned[min(y, int(to)):max(y, int(to)), x] += 1 if int(to) > y else -1
                y = int(to)
    dark = np.cumsum(turned, 1)[:, :side] != 0
    assert not dark[:EDGE].any() and not dark[:, :EDGE].any() and not dark[-EDGE:].any() and not dark[:, -EDGE:].any()
    return dark[EDGE:-EDGE, EDGE:-EDGE]


def photo(code: np.ndarray, random: np.random.Generator, hard: float) -> np.ndarray:
    """The code on paper, seen aslant, in uneven light, out of focus and with grain. From 0 to 1 it becomes harder to read."""
    dot = 12
    side = len(code) + 2 * EDGE
    paper = np.kron(np.pad(~code, EDGE, constant_values=True), np.ones((dot, dot))).astype(np.float32) * 205 + 35
    length = side * dot
    # The paper is bent.
    y, x = np.mgrid[:length, :length].astype(np.float32)
    bend = hard * length * 0.03
    paper = cv2.remap(paper, x + bend * np.sin(y / length * np.pi).astype(np.float32), y + bend * np.sin(x / length * np.pi).astype(np.float32), cv2.INTER_LINEAR, borderValue=240)
    size = 1000
    turn = random.uniform(0, 2 * np.pi)
    reach = size * random.uniform(0.3, 0.42)
    ends = np.array([[-1, -1], [1, -1], [1, 1], [-1, 1]]) * reach
    ends = ends @ np.array([[np.cos(turn), np.sin(turn)], [-np.sin(turn), np.cos(turn)]]) / 1.2
    ends += random.uniform(-1, 1, (4, 2)) * reach * 0.42 * hard + size / 2
    view = cv2.getPerspectiveTransform(np.array([[0, 0], [length, 0], [length, length], [0, length]], np.float32), ends.astype(np.float32))
    ground = np.full((size, size), 130, np.float32) + cv2.resize(random.normal(0, 30, (40, 40)).astype(np.float32), (size, size))
    seen = cv2.warpPerspective(paper, view, (size, size), dst=ground, flags=cv2.INTER_AREA, borderMode=cv2.BORDER_TRANSPARENT)
    small_dot = 2 * reach / 1.2 / side
    seen = cv2.GaussianBlur(seen, (0, 0), 0.4 + hard * small_dot * 0.55)
    y, x = np.mgrid[:size, :size] / size
    way = random.uniform(0, 2 * np.pi)
    seen *= 1 - hard * 0.7 * np.clip((x - 0.5) * np.cos(way) + (y - 0.5) * np.sin(way) + 0.5, 0, 1)
    # The edge of a shadow.
    seen[:, int(size * random.uniform(0.35, 0.65)):] *= 1 - 0.45 * hard
    seen += random.normal(0, 2 + 14 * hard, seen.shape)
    return np.clip(seen, 0, 255).astype(np.uint8)


def by_others(picture: np.ndarray) -> list[str]:
    """What both readers of OpenCV find. The first one misses some clean codes in large pictures that it reads at half their
    size, and Japanese letters come out of both as the bytes that the standard gives them."""
    found = [reader().detectAndDecodeBytes(picture)[0] for reader in (cv2.QRCodeDetector, cv2.QRCodeDetectorAruco)]
    texts = []
    for data in found:
        try:
            texts.append(data.decode("utf-8"))
        except UnicodeDecodeError:
            texts.append(data.decode("shift_jis"))
    return texts


class Codes(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()

    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def ask(self, *words: object) -> subprocess.CompletedProcess[str]:
        return subprocess.run([self.program, *map(str, words)], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

    def code(self, text: str, to: str = "png", level: str = "M", name: str = "a.txt") -> Path:
        (self.folder / name).write_text(text, encoding="utf-8", newline="")
        run = self.ask(self.folder / name, self.folder / "out", "--to", to, f"--qr={level}", "--overwrite")
        self.assertEqual(run.returncode, 0, run.stderr)
        return self.folder / "out" / f"{Path(name).stem}.{to}"

    def told(self, picture: np.ndarray, name: str = "photo.png") -> list[str]:
        path = self.folder / name
        cv2.imencode(path.suffix, picture)[1].tofile(path)
        run = self.ask(path, self.folder / "read", "--qr", "--overwrite")
        self.assertNotEqual(run.returncode, PANIC, run.stderr)
        if run.returncode:
            return []
        return (self.folder / "read" / f"{path.stem}.txt").read_bytes().decode("utf-8").split("\r\n")[:-1]

    def tell(self, *words: str) -> None:
        if table := os.environ.get("SUBTITLES_TABLE"):
            with open(table, "a", encoding="utf-8") as file:
                file.write("\t".join(words) + "\n")

    def small(self, text: str, to: str = "png", name: str = "a.txt") -> Path:
        (self.folder / name).write_text(text, encoding="utf-8", newline="")
        run = self.ask(self.folder / name, self.folder / "small", "--to", to, "--matrix", "--overwrite")
        self.assertEqual(run.returncode, 0, run.stderr)
        return self.folder / "small" / f"{Path(name).stem}.{to}"

    def test_a_data_matrix_is_read_back(self) -> None:
        for text in ("7", "ABC-1234", "https://example.com/a?b=1", "Kırmızı ışık 点", "x9" * 300, "0" * 3116):
            for to in ("png", "svg", "pdf") if len(text) < 30 else ("png",):
                with self.subTest(text=text[:20], to=to):
                    made = self.small(text, to)
                    run = self.ask(made, self.folder / "read", *(["--qr"] if to == "png" else ["--to", "txt"]), "--overwrite")
                    self.assertEqual(run.returncode, 0, run.stderr)
                    self.assertIn(text, (self.folder / "read" / "a.txt").read_text("utf-8-sig"))
        (self.folder / "long.txt").write_text("0" * 3117, encoding="utf-8")
        run = self.ask(self.folder / "long.txt", self.folder / "small", "--to", "png", "--matrix")
        self.assertNotIn(run.returncode, (0, PANIC))
        self.assertIn("more letters than a Data Matrix code holds", run.stderr)

    def test_a_data_matrix_of_another_program_is_read(self) -> None:
        from reportlab.graphics.barcode.ecc200datamatrix import ECC200DataMatrix

        # It writes the signs from : to @ in a way of its own, so there are none here.
        for text in ("ABC123", "EXAMPLE.COM/LONGER/THAN/THAT", "Mixed Case 42."):
            with self.subTest(text):
                code = ECC200DataMatrix(text)
                code.validate()
                code.encode()
                dots = np.array(code.encoded)[::-1]
                picture = np.where(np.pad(dots.astype(bool), 4), 0, 255).astype(np.uint8).repeat(6, 0).repeat(6, 1)
                self.assertIn(text, [line.strip() for line in self.told(picture)])

    def test_a_data_matrix_in_a_photo_is_read(self) -> None:
        """Aslant, small, in shadow, out of focus and with grain, as a phone sees it on a box."""
        dice = np.random.default_rng(4)
        texts = ["010869912345678921ABC", "https://example.com/box/42", "SN 0004711", "kutu-ığü-7"]
        pictures = [cv2.imdecode(np.fromfile(self.small(text), np.uint8), cv2.IMREAD_GRAYSCALE) for text in texts]
        read, all_ = 0, 0
        for turn in range(32):
            text, picture = texts[turn % 4], pictures[turn % 4]
            side = float(len(picture))
            size = dice.uniform(170, 420)
            corners = np.array([[-1, -1], [1, -1], [1, 1], [-1, 1]]) * size / 2
            angle = dice.uniform(0, 2 * np.pi)
            corners = corners @ np.array([[np.cos(angle), np.sin(angle)], [-np.sin(angle), np.cos(angle)]])
            corners = corners * (1 + dice.uniform(-0.13, 0.13, (4, 1))) + (dice.uniform(330, 670), dice.uniform(320, 430))
            view = cv2.getPerspectiveTransform(np.float32([[0, 0], [side, 0], [side, side], [0, side]]), np.float32(corners))
            small = cv2.resize(picture, None, fx=0.4, fy=0.4, interpolation=cv2.INTER_AREA)
            view = view @ np.diag([2.5, 2.5, 1])
            seen = cv2.warpPerspective(small, view, (1000, 750), flags=cv2.INTER_LINEAR, borderMode=cv2.BORDER_CONSTANT, borderValue=255).astype(float)
            light = np.linspace(dice.uniform(0.45, 1), 1, 1000)[None] * np.linspace(1, dice.uniform(0.6, 1), 750)[:, None]
            seen = cv2.GaussianBlur((seen * 0.75 + 35) * light, (0, 0), dice.uniform(0.6, 1.6)) + dice.normal(0, 5, seen.shape)
            seen = seen.clip(0, 255).astype(np.uint8)
            for row in range(4):
                cv2.putText(seen, "Lot 4711 EXP 2028", (20, 30 + row * 26), cv2.FONT_HERSHEY_SIMPLEX, 0.7, 40, 2)
            all_ += 1
            found = self.told(seen, f"photo{turn}.png")
            read += text in found
            self.assertTrue(set(found) <= {text}, found)
        self.tell("Data Matrix in photos", f"{read} of {all_}")
        self.assertGreaterEqual(read, 30)

    def test_the_example_of_the_standard(self) -> None:
        """The standard shows it with level M; here the strongest level is taken that needs no larger code, and that is H."""
        code = of_drawing(self.code("01234567", "svg", "M").read_text(encoding="utf-8"))
        self.assertEqual(read(code), ("01234567", 1, "H"))

    def test_every_kind_holds_what_the_text_says(self) -> None:
        texts = {"https://ornek.com/yol?a=1&b=2": "L", "Işığı kapat, çünkü üşüyorum! Привет 你好 مرحبا": "Q", "0123456789" * 4: "H", "HELLO WORLD $%*+-./:": "M",
                 "WIFI:T:WPA;S:Ev;P:gizli-degil;;": "M", "日本語の漢字": "Q", "BEGIN:VCARD\nVERSION:3.0\nN:Soyad;Ad\nEND:VCARD": "M"}
        for text, level in texts.items():
            with self.subTest(text):
                drawn = of_drawing(self.code(text, "svg", level).read_text(encoding="utf-8"))
                picture = cv2.imdecode(np.fromfile(self.code(text, "png", level), np.uint8), cv2.IMREAD_GRAYSCALE)
                self.assertEqual(set(np.unique(picture)), {0, 255})
                self.assertTrue((of_picture(picture) == drawn).all())
                page = pymupdf.open(stream=self.code(text, "pdf", level).read_bytes())[0]
                self.assertGreaterEqual(page.rect.width, 170)
                dots = page.get_pixmap(dpi=300, colorspace="gray")
                self.assertTrue((of_picture(np.frombuffer(dots.samples, np.uint8).reshape(dots.height, dots.stride)[:, :dots.width]) == drawn).all())
                found, version, own = read(drawn)
                self.assertGreaterEqual(LEVELS.index(own), LEVELS.index(level))
                if (version, own) in BLOCKS:
                    self.assertEqual(found, text)
                self.assertIn(text, by_others(picture))

    def test_every_size_and_level_is_right(self) -> None:
        checked = by_first = 0
        for level in LEVELS:
            for version in range(1, 41):
                blocks = BLOCKS.get((version, level))
                capacity = sum(count * length for count, length in blocks) if blocks else None
                # As much as fills the size, so that no smaller one is taken.
                area = ((16 * version + 128) * version + 64 - (0 if version < 2 else (25 * (version // 7 + 2) - 10) * (version // 7 + 2) - 55) - (36 if version > 6 else 0)) // 8
                share = {"L": 0.79, "M": 0.61, "Q": 0.43, "H": 0.33}[level]
                length = capacity - (2 if version < 10 else 3) if capacity else int(area * share)
                text = ("abcdefghijklmnopqrstuvwxyz,;-_" * 100)[:length]
                code = of_drawing(self.code(text, "svg", level).read_text(encoding="utf-8"))
                found, own, stronger = read(code)
                if capacity:
                    self.assertEqual((found, own, stronger), (text, version, level))
                    checked += 1
                picture = np.kron(np.pad(~code, EDGE, constant_values=True), np.ones((6, 6), np.uint8)).astype(np.uint8) * 255
                self.assertEqual(self.told(picture), [text], f"{version} {level}")
                # The other reader of OpenCV misses many large codes, also at other sizes of the picture.
                self.assertEqual(cv2.QRCodeDetectorAruco().detectAndDecode(picture)[0], text, f"{version} {level}")
                by_first += cv2.QRCodeDetector().detectAndDecode(picture)[0] == text
        self.assertEqual(checked, len(BLOCKS))
        self.tell("codes that OpenCV reads", "by marks 160", f"without {by_first}", "of 160")

    def test_a_text_that_is_too_long_is_refused(self) -> None:
        self.assertEqual(len(of_drawing(self.code("a" * 2953, "svg", "H").read_text(encoding="utf-8"))), 177)
        (self.folder / "a.txt").write_text("a" * 2954, encoding="utf-8")
        run = self.ask(self.folder / "a.txt", self.folder / "no", "--qr")
        self.assertIn("more than 2,953 letters in a QR code", run.stderr)

    def test_links_of_windows(self) -> None:
        path = self.folder / "Site.url"
        path.write_bytes(b"[InternetShortcut]\r\nURL=https://ornek.com/a%20b\r\nIconIndex=0\r\n")
        for to in ("svg", "png", "pdf"):
            run = self.ask(path, self.folder / "out", "--to", to)
            self.assertEqual(run.returncode, 0, run.stderr)
        picture = cv2.imdecode(np.fromfile(self.folder / "out" / "Site.png", np.uint8), cv2.IMREAD_COLOR)
        self.assertEqual(self.told(picture), ["https://ornek.com/a%20b"])
        run = self.ask(self.folder / "out" / "Site.png", self.folder / "back", "--qr", "--to", "url")
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual((self.folder / "back" / "Site.url").read_bytes(), b"[InternetShortcut]\r\nURL=https://ornek.com/a%20b\r\n")
        # Without being asked for: there are no letters in it.
        run = self.ask(self.folder / "out" / "Site.png", self.folder / "text", "--to", "txt")
        self.assertIn("no text was found in the picture, so this is what its code says", run.stdout, run.stderr)

    def test_several_codes_light_codes_and_mirrored_ones(self) -> None:
        texts = ["https://ornek.com/1", "İkinci kod", "3" * 40]
        codes = [np.kron(np.pad(~of_drawing(self.code(text, "svg").read_text(encoding="utf-8")), EDGE, constant_values=True), np.ones((5, 5))) for text in texts]
        sheet = np.full((900, 500), 255, np.uint8)
        for at, code in enumerate(codes):
            sheet[20 + at * 290:20 + at * 290 + len(code), 40 + at * 60:40 + at * 60 + len(code)] = code * 255
        self.assertEqual(self.told(sheet), texts)
        one = (codes[0] * 200 + 20).astype(np.uint8)
        self.assertEqual(self.told(255 - one), texts[:1])
        self.assertEqual(self.told(one[:, ::-1]), texts[:1])
        self.assertEqual(self.told(np.full((400, 600), 200, np.uint8)), [])

    def test_codes_of_photos(self) -> None:
        random = np.random.default_rng(11)
        texts = ["https://ornek.com/a", "https://ornek.com/kampanya/2026?kaynak=afis&dil=tr", "Uzun bir metin, içinde çok harf var. " * 5]
        codes = [of_drawing(self.code(text, "svg", level).read_text(encoding="utf-8")) for text, level in zip(texts, "MMM")]
        count = {}
        for hard in (0.0, 0.3, 0.5, 0.7, 0.85, 1.0):
            ours = theirs = marked = 0
            for turn in range(18):
                picture = photo(codes[turn % 3], random, hard)
                said = self.told(picture, "photo.jpg")
                self.assertIn(said, ([], [texts[turn % 3].strip()]), "nothing wrong is read")
                ours += said != []
                for detector in (cv2.QRCodeDetector(), cv2.QRCodeDetectorAruco()):
                    try:
                        is_read = detector.detectAndDecode(picture)[0] == texts[turn % 3].strip()
                    except cv2.error:
                        is_read = False
                    if isinstance(detector, cv2.QRCodeDetectorAruco):
                        marked += is_read
                    else:
                        theirs += is_read
            count[hard] = ours, theirs, marked
            self.tell("photos", str(hard), f"ours {ours}", f"OpenCV {theirs}", f"OpenCV by marks {marked}", "of 18")
            self.assertGreaterEqual(ours, max(theirs, marked), count)
        self.assertGreaterEqual(count[0.5][0], 17, count)
        self.assertGreaterEqual(count[0.85][0], 12, count)

    def test_other_files_say_that_they_have_no_code(self) -> None:
        random = np.random.default_rng(2)
        noise = random.integers(0, 256, (500, 700), np.uint8)
        self.assertEqual(self.told(noise), [])
        lines = np.zeros((500, 700), np.uint8)
        lines[:, ::7] = lines[::11] = 255
        self.assertEqual(self.told(lines), [])


if __name__ == "__main__":
    unittest.main()
