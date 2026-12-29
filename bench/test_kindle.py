"""Books of the Kindle: older ones are made here, sign by sign. Real ones of both kinds are read as well when
CONVERTHING_BOOKS names a folder with one book as `*.mobi` files and the same book as an `*.epub`.

    python -m unittest discover -s bench -p test_kindle.py
"""

import os
import random
import re
import struct
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from test_converter import PANIC, build  # noqa: E402

BOOKS = os.environ.get("CONVERTHING_BOOKS")
PNG = bytes.fromhex(
    "89504e470d0a1a0a0000000d4948445200000001000000010802000000907753de"
    "0000000c49444154789c63f8cfc0000003010100c9fe92ef0000000049454e44ae426082"
)
BEGIN = "<html><head><guide></guide></head><body>"
FIRST = '<h1>The Harbour</h1><p>Ships and <b>bold</b> sails, Übung, <a filepos=%010d>to the end</a>.</p><p><img recindex="00001"/></p>'
BREAK = "<mbp:pagebreak/>"
LAST = "<h1>The End</h1><ul><li>one</li><li>two</li></ul><p>Good night.</p></body></html>"


def book_text(encoding="utf-8"):
    far = len((BEGIN + FIRST % 0 + BREAK).encode(encoding))
    return (BEGIN + FIRST % far + BREAK + LAST).encode(encoding)


def packed(text):
    """What the Palm packs: rooms before letters, and what stood there before."""
    out, at = bytearray(), 0
    while at < len(text):
        for length in range(10, 2, -1):
            back = text.rfind(text[at : at + length], max(0, at - 2047), at)
            if length <= len(text) - at and back >= 0:
                out += struct.pack(">H", 0x8000 | (at - back) << 3 | length - 3)
                at += length
                break
        else:
            sign = text[at]
            if sign == 0x20 and at + 1 < len(text) and 0x40 <= text[at + 1] < 0x80:
                out.append(text[at + 1] | 0x80)
                at += 2
            elif sign == 0 or 9 <= sign < 0x80:
                out.append(sign)
                at += 1
            else:
                out += bytes([1, sign])
                at += 1
    return bytes(out)


def words(text):
    """The other packing, with codes of eight bits, and one word that is made of others."""
    signs = sorted(set(text) - {ord(" "), ord("t")})
    entries = [bytes([sign]) for sign in signs]
    codes = {sign: at for at, sign in enumerate(signs)}
    # Codes count down from the largest one.
    code = lambda at: 255 - at
    entries += [b" ", b"t"]
    nested = bytes([code(len(entries) - 2), code(len(entries) - 1)])
    lists = b"".join(struct.pack(">H", 0x8000 | len(entry)) + entry for entry in entries) + struct.pack(">H", len(nested)) + nested
    places, at = [], 2 * (len(entries) + 1)
    for entry in [*entries, nested]:
        places.append(at)
        at += 2 + len(entry)
    codes[ord(" ")], codes[ord("t")] = len(entries) - 2, len(entries) - 1
    data, at = bytearray(), 0
    while at < len(text):
        if text[at : at + 2] == b" t":
            data.append(code(len(entries)))
            at += 2
        else:
            data.append(code(codes[text[at]]))
            at += 1
    huff = b"HUFF" + struct.pack(">III", 24, 24, 24 + 1024) + bytes(8)
    huff += struct.pack(">I", 255 << 8 | 0x80 | 8) * 256 + struct.pack(">II", 0, 0) * 32
    cdic = b"CDIC" + struct.pack(">III", 16, len(entries) + 1, 15) + struct.pack(f">{len(places)}H", *places) + lists
    return bytes(data), [huff, cdic]


def book(text, packing=1, encoding=65001, locked=0, told=()):
    """A book of the older kind with one picture."""
    more = []
    if packing == 0x4448:
        parts, more = words(text)
        parts = [parts]
    else:
        parts = [text[at : at + 4096] for at in range(0, len(text), 4096)]
        parts = [packed(part) for part in parts] if packing == 2 else parts
    title = "The Harbour Book".encode()
    exth = b"".join(struct.pack(">II", kind, 8 + len(value)) + value for kind, value in told)
    exth = b"EXTH" + struct.pack(">II", 12 + len(exth), len(told)) + exth
    exth += bytes(-len(exth) % 4)
    head = bytearray(16 + 232)
    struct.pack_into(">HHIHHHH", head, 0, packing, 0, len(text), len(parts), 4096, locked, 0)
    head[16:20] = b"MOBI"
    for at, value in {20: 232, 24: 2, 28: encoding, 36: 6, 84: len(head) + len(exth), 88: len(title), 128: 0x40}.items():
        struct.pack_into(">I", head, at, value)
    struct.pack_into(">I", head, 108, 1 + len(parts) + len(more))
    struct.pack_into(">II", head, 112, 1 + len(parts) if more else 0xFFFFFFFF, len(more))
    records = [bytes(head) + exth + title, *parts, *more, PNG, b"\xe9\x8e\r\n"]
    out = bytearray(b"The_Harbour_Book".ljust(32, b"\0") + bytes(28) + b"BOOKMOBI" + bytes(8) + struct.pack(">H", len(records)))
    at = 78 + 8 * len(records) + 2
    for number, record in enumerate(records):
        out += struct.pack(">II", at, number)
        at += len(record)
    return bytes(out) + bytes(2) + b"".join(records)


def plain(text):
    return " ".join(re.findall(r"\w+", text))


class Kindle(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.converter = build()

    def setUp(self):
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        self.room = Path(room.name)

    def convert(self, source, ending, code=0):
        run = subprocess.run(
            [self.converter, str(source), str(self.room / ending), "--to", ending, "--overwrite"], capture_output=True, text=True, encoding="utf-8", timeout=100
        )
        self.assertEqual(run.returncode, code, run.stderr)
        if code:
            return run.stderr
        [made] = (self.room / ending).rglob(f"{source.stem}.{ending}")
        return made

    def made(self, name, data):
        path = self.room / name
        path.write_bytes(data)
        return path

    def test_every_packing_gives_the_same_book(self):
        for packing in (1, 2, 0x4448):
            with self.subTest(packing=packing):
                source = self.made(f"b{packing}.mobi", book(book_text(), packing))
                text = self.convert(source, "md").read_text("utf-8")
                self.assertIn("# The Harbour", text)
                self.assertIn("Ships and **bold** sails, Übung, [to the end](#the-end)", text)
                self.assertIn("- one\n- two", text)
                self.assertIn("Good night.", text)
                self.assertRegex(text, r"!\[.*\]\(.+\.png\)")

    def test_older_letters_and_what_the_book_tells(self):
        told = [(100, "Ada Übel".encode("cp1252")), (503, b"Another Name"), (524, b"en"), (201, struct.pack(">I", 0))]
        source = self.made("old.prc", book(book_text("cp1252"), 2, 1252, told=told))
        with zipfile.ZipFile(self.convert(source, "epub")) as parts:
            package = parts.read("EPUB/package.opf").decode()
            pages = "".join(parts.read(name).decode() for name in parts.namelist() if name.endswith(".xhtml"))
        self.assertIn("<dc:title>Another Name</dc:title>", package)
        self.assertIn("<dc:creator>Ada Übel</dc:creator>", package)
        self.assertIn("<dc:language>en</dc:language>", package)
        self.assertIn("Übung", pages)

    def test_a_locked_book_says_so(self):
        source = self.made("locked.azw", book(book_text(), 2, locked=2))
        self.assertIn("locked by their shop", self.convert(source, "txt", 1))

    def test_broken_books_end_in_words(self):
        dice = random.Random(7)
        whole = [book(book_text(), packing) for packing in (2, 0x4448)]
        whole += [path.read_bytes() for path in sorted(Path(BOOKS).glob("*.mobi"))] if BOOKS else []
        for at in range(48):
            data = bytearray(whole[at % len(whole)])
            if at % 3 == 0:
                data = data[: dice.randrange(78, len(data))]
            else:
                # The lists and the first record are where numbers are believed.
                for _ in range(1 + at % 5):
                    data[dice.randrange(78, min(len(data), 2000))] = dice.randrange(256)
            source = self.made("broken.mobi", bytes(data))
            run = subprocess.run([self.converter, str(source), str(self.room / "out"), "--to", "txt", "--overwrite"], capture_output=True, timeout=60)
            self.assertIn(run.returncode, (0, 1), (at, run.stderr))
            self.assertNotEqual(run.returncode, PANIC, at)

    @unittest.skipUnless(BOOKS, "CONVERTHING_BOOKS names no folder with real books")
    def test_real_books_say_what_their_publisher_says(self):
        [epub] = Path(BOOKS).glob("*.epub")
        with zipfile.ZipFile(epub) as parts:
            pictures = sum(name.endswith((".jpg", ".png")) for name in parts.namelist())
        right = plain(self.convert(epub, "txt").read_text("utf-8"))
        for source in sorted(Path(BOOKS).glob("*.mobi")):
            with self.subTest(source=source.name):
                said = plain(self.convert(source, "txt").read_text("utf-8"))
                # A Kindle book has its list of chapters as its last page.
                self.assertEqual(said[: len(right)], right)
                self.assertRegex(said[len(right) :], r"^( Table of Contents .{0,600})?$")
                with zipfile.ZipFile(self.convert(source, "epub")) as parts:
                    pages = {name: parts.read(name).decode() for name in parts.namelist() if name.endswith(".xhtml")}
                    self.assertGreaterEqual(sum(name.startswith("EPUB/images/") for name in parts.namelist()), pictures)
                links = 0
                for name, page in pages.items():
                    for file, place in re.findall(r'href="([^":#]*)#([^"]+)"', page):
                        links += 1
                        self.assertIn(f'id="{place}"', pages[f"EPUB/{file}" if file else name])
                self.assertGreaterEqual(links, 12)
                contents = re.findall(r"<li><a[^>]*>(.*?)</a></li>", pages["EPUB/nav.xhtml"])
                self.assertEqual(sum(title.startswith("CHAPTER ") for title in contents), 12, contents)


if __name__ == "__main__":
    unittest.main()
