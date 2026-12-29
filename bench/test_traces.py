"""What a picture tells about whoever made it is found, and goes one by one: the word of each trace leaves the bytes of the file, every other
stays, and the picture is the same dot for dot.

Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
from __future__ import annotations

import io
import json
import re
import struct
import subprocess
import sys
import tempfile
import unittest
import zlib
from pathlib import Path

import numpy as np
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
from heic_make import write_heic  # noqa: E402
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402
from test_pictures import WIDE, scene, write_psd  # noqa: E402

TEXT, SHORT, LONG, SHARE, BYTES = 2, 3, 4, 5, 7
SIZES = {1: 1, TEXT: 1, SHORT: 2, LONG: 4, SHARE: 8, BYTES: 1}
# 46 degrees, 12 minutes and 7.92 seconds, in numbers that stand nowhere else.
DOWN, ACROSS = (46, 1, 12, 1, 79201, 10007), (6, 1, 8, 1, 74519, 10009)
PREVIEW = b"\xff\xd8\xff\xdb-the-small-picture-" + b"p" * 200 + b"\xff\xd9"

# What each trace is known by, wherever it stands.
WORDS = {
    "place": ["Qcity", "Qlake", struct.pack("<2I", *DOWN[4:]), struct.pack("<2I", *ACROSS[4:]), "46,12.1319N"],
    "date": ["2019:03:04 05:06:07", "2019-03-04T05:06:08", "2019-03-04T05:06:09"],
    "author": ["Qauthor", "Qowner", "Qmaker"],
    "faces": ["Qface"],
    "serial": ["Qserial", "Qlens-number"],
    "camera": ["Qcamera", "Qmodel"],
    "program": ["Qprogram", "Qtool", "Qagent"],
    "ai-label": ["trainedAlgorithmicMedia"],
    "history": ["Qdocument", "Qaction"],
    "preview": [PREVIEW],
    "copyright": ["Qcopyright", "Qrights"],
    "title": ["Qtitle"],
    "caption": ["Qcaption", "Qremark"],
    "keywords": ["Qkeyword", "Qsecond"],
    "rating": ['xmp:Rating="4"'],
    "other": ["Qsomething"],
}
# A history is told with the time and the program of each step.
WITHIN = {"history": ["2019-03-04T05:06:09", "Qagent"]}
PACKET = """<?xpacket begin="\ufeff" id="W5M0MpCehiHzreSzNTczkc9d"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:xmpMM="http://ns.adobe.com/xap/1.0/mm/"
 xmlns:stEvt="http://ns.adobe.com/xap/1.0/sType/ResourceEvent#" xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/" xmlns:exif="http://ns.adobe.com/exif/1.0/"
 xmlns:Ext="http://iptc.org/std/Iptc4xmpExt/2008-02-29/" xmlns:mwg="http://www.metadataworkinggroup.com/schemas/regions/" xmlns:own="urn:own"
 xmp:CreatorTool="Qtool" xmp:CreateDate="2019-03-04T05:06:08" xmp:Rating="4" photoshop:City="Qcity" exif:GPSLatitude="46,12.1319N"
 exif:GPSLongitude='6,8.1241E' xmpMM:DocumentID="Qdocument" photoshop:ColorMode="3" own:thing="Qsomething">
<dc:creator><rdf:Seq><rdf:li>Qmaker</rdf:li></rdf:Seq></dc:creator>
<dc:title><rdf:Alt><rdf:li xml:lang="x-default">Qtitle</rdf:li></rdf:Alt></dc:title>
<dc:rights><rdf:Alt><rdf:li xml:lang="x-default">Qrights</rdf:li></rdf:Alt></dc:rights>
<dc:subject><rdf:Bag><rdf:li>Qkeyword</rdf:li><rdf:li>Qsecond</rdf:li></rdf:Bag></dc:subject>
<xmpMM:History><rdf:Seq><rdf:li stEvt:action="Qaction" stEvt:when="2019-03-04T05:06:09" stEvt:softwareAgent="Qagent"/></rdf:Seq></xmpMM:History>
<mwg:Regions rdf:parseType="Resource"><mwg:RegionList><rdf:Bag><rdf:li mwg:Name="Qface" mwg:Type="Face"/></rdf:Bag></mwg:RegionList></mwg:Regions>
<Ext:DigitalSourceType>http://cv.iptc.org/newscodes/digitalsourcetype/trainedAlgorithmicMedia</Ext:DigitalSourceType>
</rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end="w"?>""".encode()


def tiff(lists, last=b""):
    """A TIFF structure of the lists by their names; a line that names a list points to it. What is `last` stands behind all of them."""
    lines = {name: sorted(entries) for name, entries in lists.items()}
    at, begins = 8, {}
    for name, entries in lines.items():
        begins[name] = at
        at += 2 + len(entries) * 12 + 4
    begins["last"] = at
    out, more = bytearray(b"II*\0" + struct.pack("<I", 8)), bytearray(last + b"\0" * (len(last) % 2))
    for name, entries in lines.items():
        out += struct.pack("<H", len(entries))
        for tag, kind, value in entries:
            if isinstance(value, str) and value in begins:
                value = struct.pack("<I", begins[value])
            elif isinstance(value, str):
                value = value.encode() + b"\0"
            elif isinstance(value, tuple):
                value = struct.pack(f"<{len(value)}{'H' if kind == SHORT else 'I'}", *value)
            count = len(value) // SIZES[kind]
            if len(value) > 4:
                place = at + len(more)
                more += value + b"\0" * (len(value) % 2)
                value = struct.pack("<I", place)
            out += struct.pack("<HHI", tag, kind, count) + value.ljust(4, b"\0")
        out += struct.pack("<I", begins["preview"] if name == "main" and "preview" in begins else 0)
    return bytes(out + more)


def camera(turn=1, preview=True):
    lists = {
        "main": [(271, TEXT, "Qcamera"), (272, TEXT, "Qmodel"), (274, SHORT, (turn,)), (305, TEXT, "Qprogram"), (306, TEXT, "2019:03:04 05:06:07"),
                 (315, TEXT, "Qauthor"), (33432, TEXT, "Qcopyright"), (270, TEXT, "Qcaption"), (34665, LONG, "more"), (34853, LONG, "place")],
        "more": [(36867, TEXT, "2019:03:04 05:06:07"), (42032, TEXT, "Qowner"), (42033, TEXT, "Qserial"), (42037, TEXT, "Qlens-number"),
                 (37510, BYTES, b"ASCII\0\0\0Qremark"), (33434, SHARE, (1, 250)), (40961, SHORT, (1,))],
        "place": [(0, 1, b"\2\3\0\0"), (1, TEXT, "N"), (2, SHARE, DOWN), (3, TEXT, "E"), (4, SHARE, ACROSS), (27, BYTES, b"ASCII\0\0\0Qlake")],
    }
    if preview:
        lists["preview"] = [(259, SHORT, (6,)), (513, LONG, "last"), (514, LONG, (len(PREVIEW),))]
    return tiff(lists, PREVIEW if preview else b"")


def line(number, word):
    return struct.pack(">BBBH", 0x1C, 2, number, len(word)) + word.encode()


LINES = line(0, "\0\2") + line(5, "Qtitle") + line(25, "Qkeyword") + line(80, "Qauthor") + line(90, "Qcity") + line(116, "Qcopyright") + line(120, "Qcaption")


def piece(number, body):
    return b"8BIM" + struct.pack(">HHI", number, 0, len(body)) + body + b"\0" * (len(body) % 2)


PIECES = piece(1005, struct.pack(">IHHIHH", 300 << 16, 1, 2, 300 << 16, 1, 2)) + piece(1028, LINES) + piece(1036, PREVIEW)
SIGNED = b"JP\0\1\0\0\0\1" + struct.pack(">I", 90) + b"jumb....jumdc2pa..http://cv.iptc.org/newscodes/digitalsourcetype/trainedAlgorithmicMedia"


def segment(marker, body):
    return bytes([0xFF, marker]) + struct.pack(">H", len(body) + 2) + body


def chunk(name, body):
    return struct.pack(">I", len(body)) + name + body + struct.pack(">I", zlib.crc32(name + body))


def box(name, body):
    return struct.pack(">I4s", len(body) + 8, name) + body


def jpeg(picture, *segments):
    out = io.BytesIO()
    Image.fromarray(picture).save(out, "JPEG", quality=92, icc_profile=WIDE)
    data = out.getvalue()
    return data[:2] + b"".join(segments) + data[2:]


def full_jpeg(picture):
    return jpeg(picture, segment(0xE1, b"Exif\0\0" + camera(6)), segment(0xE1, b"http://ns.adobe.com/xap/1.0/\0" + PACKET),
                segment(0xED, b"Photoshop 3.0\0" + PIECES), segment(0xEB, SIGNED), segment(0xFE, b"Qremark"))


def make(folder):
    """One file of each kind that holds what its kind can."""
    picture = scene(320, 200)
    base = Image.fromarray(picture)
    (folder / "photo.jpg").write_bytes(full_jpeg(picture))
    # Phones put a second picture with notes of its own behind the first.
    (folder / "phone.jpg").write_bytes(full_jpeg(picture) + full_jpeg(picture[:64, :64]))
    out = io.BytesIO()
    base.save(out, "PNG", icc_profile=WIDE)
    data = out.getvalue()
    texts = [chunk(b"eXIf", camera()), chunk(b"iTXt", b"XML:com.adobe.xmp\0\0\0\0\0" + PACKET), chunk(b"tEXt", b"Title\0Qtitle"),
             chunk(b"zTXt", b"Copyright\0\0" + zlib.compress(b"Qcopyright")), chunk(b"caBX", SIGNED), chunk(b"tEXt", b"Myown\0Qsomething")]
    (folder / "drawing.png").write_bytes(data[:33] + b"".join(texts) + data[33:])
    base.save(folder / "web.webp", quality=90, exif=b"Exif\0\0" + camera(), xmp=PACKET, icc_profile=WIDE)
    base.save(folder / "small.avif", quality=90, exif=camera(preview=False), xmp=PACKET)
    write_heic(folder / "phone.heic", scene(640, 400), quarter_turns=0, profile=WIDE, camera=camera())
    pixels = picture.tobytes()
    strips = [(256, SHORT, (320,)), (257, SHORT, (200,)), (258, SHORT, (8, 8, 8)), (262, SHORT, (2,)), (273, LONG, "last"), (277, SHORT, (3,)),
              (278, SHORT, (200,)), (279, LONG, (len(pixels),)), (700, 1, PACKET), (33723, BYTES, LINES), (34377, BYTES, PIECES), (34675, BYTES, WIDE)]
    main = [entry for entry in [(271, TEXT, "Qcamera"), (305, TEXT, "Qprogram"), (315, TEXT, "Qauthor"), (33432, TEXT, "Qcopyright"), (270, TEXT, "Qcaption")]]
    (folder / "scan.tif").write_bytes(tiff({"main": strips + main}, pixels))
    write_psd(folder / "layers.psd", picture, WIDE)
    data = (folder / "layers.psd").read_bytes()
    length = struct.unpack(">I", data[30:34])[0]
    notes = data[34:34 + length] + PIECES + piece(1058, camera()) + piece(1060, PACKET)
    (folder / "layers.psd").write_bytes(data[:30] + struct.pack(">I", len(notes)) + notes + data[34 + length:])
    base.save(folder / "moving.gif", comment=b"Qremark", save_all=True, append_images=[Image.fromarray(picture[::-1])], duration=80)
    base.save(folder / "old.jp2", quality_mode="dB", quality_layers=[45])
    with (folder / "old.jp2").open("ab") as file:
        file.write(box(b"uuid", bytes.fromhex("BE7ACFCB97A942E89C71999491E3AFAC") + PACKET))


def bytes_of(path):
    """Everything in a file, with what is packed in it."""
    data = path.read_bytes()
    for found in re.finditer(rb"zTXt[^\0]+\0\0", data):
        data += zlib.decompressobj().decompress(data[found.end():])
    return data


def held(path):
    data = bytes_of(path)
    return {trace: [word for word in words if (word if isinstance(word, bytes) else word.encode()) in data] for trace, words in WORDS.items()}


def looks(path):
    with Image.open(path) as picture:
        frames = []
        for number in range(max(1, getattr(picture, "n_frames", 1))):
            if number:
                picture.seek(number)
            frames.append(np.asarray(picture.convert("RGB")).copy())
        return np.stack(frames), picture.info.get("icc_profile"), picture.getexif().get(274)


PLAN = {"3": {"class_type": "KSampler", "inputs": {"seed": 77123, "steps": 30, "positive": ["6", 0]}},
        "6": {"class_type": "CLIPTextEncode", "inputs": {"text": "Qasked for a lamp", "clip": ["4", 1]}},
        "9": {"class_type": "SaveImage", "inputs": {"filename_prefix": "Qprefix"}}}


def photographed(size, box=None):
    """A photo with its small picture inside, cut to `box` afterwards as programs do that forget the small one."""
    across, down = np.meshgrid(np.linspace(0, 1, size[0]), np.linspace(0, 1, size[1]))
    dots = np.stack([60 + 120 * across, 200 - 150 * down, 90 + 100 * (np.hypot(across - 0.7, down - 0.3) < 0.2)], axis=2).astype(np.uint8)
    photo, small = Image.fromarray(dots), io.BytesIO()
    # As cameras do, with bars above and below.
    framed = Image.new("RGB", (160, 120))
    framed.paste(photo.resize((160, 106)), (0, 7))
    framed.save(small, "JPEG", quality=80)
    lists = {"main": [(271, TEXT, "Qcamera")], "preview": [(259, SHORT, (6,)), (513, LONG, "last"), (514, LONG, (len(small.getvalue()),))]}
    out = io.BytesIO()
    (photo.crop(box) if box else photo).save(out, "JPEG", quality=92, exif=b"Exif\0\0" + tiff(lists, small.getvalue()))
    return out.getvalue()


class TracesTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()

    def setUp(self) -> None:
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        self.home = Path(home.name)

    def ask(self, *words, fails=False):
        done = subprocess.run([self.program, *map(str, words)], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertNotEqual(done.returncode, PANIC)
        self.assertEqual(done.returncode != 0, fails, done.stdout + done.stderr)
        return done.stdout + done.stderr

    def told(self, path):
        lines = [line.removeprefix(f"{path}: ") for line in self.ask(path, "--traces").splitlines()]
        return dict(line.split(": ", 1) for line in lines)

    def without(self, path, *traces, to=None):
        folder = self.home / ("-".join(traces) or "all") / path.suffix[1:]
        said = self.ask(path, folder, *(word for trace in traces for word in ("--remove", trace)), *(("--to", to) if to else ()))
        return next(folder.iterdir()), said

    def test_each_goes_alone(self) -> None:
        make(self.home)
        for path in sorted(self.home.iterdir()):
            if not path.is_file():
                continue
            before, first = held(path), path.read_bytes()
            told = self.told(path)
            with self.subTest(path.name, told=told):
                self.assertLessEqual({trace for trace, words in before.items() if words}, set(told))
            for trace in told:
                with self.subTest(path.name, trace=trace):
                    result, _ = self.without(path, trace)
                    self.assertEqual(result.suffix, path.suffix)
                    expected = {name: [word for word in words if name != trace and word not in WITHIN.get(trace, ())] for name, words in before.items()}
                    self.assertEqual(held(result), expected)
                    left = self.told(result)
                    self.assertNotIn(trace, left)
                    self.assertEqual(left, {name: value for name, value in told.items() if name != trace})
                    self.same(path, result)
            self.assertEqual(path.read_bytes(), first)

    def same(self, path, result) -> None:
        if path.suffix == ".heic":
            data, other, length = path.read_bytes(), result.read_bytes(), len(camera())
            at = data.index(camera())
            self.assertEqual((data[:at], data[at + length:]), (other[:at], other[at + length:]))
            return
        for one, other in zip(looks(path), looks(result), strict=True):
            self.assertTrue(np.array_equal(one, other) if isinstance(one, np.ndarray) else one == other)

    def test_all_together(self) -> None:
        make(self.home)
        for path in sorted(self.home.iterdir()):
            if path.is_file():
                with self.subTest(path.name):
                    result, _ = self.without(path, *self.told(path))
                    self.assertEqual([word for words in held(result).values() for word in words], [])
                    self.assertEqual(self.told(result), {})
                    self.same(path, result)

    def test_place_is_told_as_numbers(self) -> None:
        make(self.home)
        self.assertTrue(self.told(self.home / "photo.jpg")["place"].startswith("46.2022, 6.1354"))

    def test_another_kind_goes_without_them_too(self) -> None:
        make(self.home)
        for to in ("png", "webp", "jpg", "tif", "avif"):
            for name in ("photo.jpg", "drawing.png", "phone.heic"):
                if not name.endswith(to):
                    with self.subTest(name, to=to):
                        result, _ = self.without(self.home / name, "place", "serial", "preview", to=to)
                        left = held(result)
                        self.assertEqual([left["place"], left["serial"], left["preview"]], [[], [], []])
                        self.assertFalse({"place", "serial", "preview"} & set(self.told(result)))

    def test_the_small_picture_never_goes_along_unseen(self) -> None:
        make(self.home)
        folder = self.home / "out"
        for to in ("png", "webp"):
            self.ask(self.home / "photo.jpg", folder, "--to", to)
            self.assertEqual(held(folder / f"photo.{to}")["preview"], [])
            self.assertTrue(held(folder / f"photo.{to}")["place"])

    def test_a_small_picture_of_before_is_told(self) -> None:
        for name, box, is_older in (("whole.jpg", None, False), ("cut.jpg", (0, 0, 300, 400), True), ("nearer.jpg", (150, 100, 450, 300), True)):
            with self.subTest(name):
                (self.home / name).write_bytes(photographed((600, 400), box))
                self.assertEqual("older version" in self.told(self.home / name)["preview"], is_older)
                result, _ = self.without(self.home / name, "preview")
                self.assertNotIn("preview", self.told(result))

    def test_what_an_ai_was_asked(self) -> None:
        settings = "Steps: 30, Sampler: Euler a, Seed: 77123, Size: 512x512"
        plain = f"Qasked for a lamp\nNegative prompt: Qnot this\n{settings}"
        picture = io.BytesIO()
        Image.fromarray(scene(64, 64)).save(picture, "PNG")
        data = picture.getvalue()
        remark = b"UNICODE\0" + plain.encode("utf-16-be")
        files = {
            "one.png": data[:33] + chunk(b"tEXt", b"parameters\0" + plain.encode()) + data[33:],
            "two.png": data[:33] + chunk(b"tEXt", b"prompt\0" + json.dumps(PLAN).encode()) + data[33:],
            "three.jpg": jpeg(scene(64, 64), segment(0xE1, b"Exif\0\0" + tiff({"main": [(34665, LONG, "more")], "more": [(37510, BYTES, remark)]}))),
            "four.png": data[:33] + chunk(b"tEXt", b"Comment\0" + json.dumps({"prompt": "Qasked for a lamp", "steps": 30, "seed": 77123}).encode()) + data[33:],
        }

        def has(path, word):
            data = path.read_bytes()
            return any(word.encode(code) in data for code in ("utf-8", "utf-16-be"))

        for name, data in files.items():
            path = self.home / name
            path.write_bytes(data)
            with self.subTest(name):
                self.assertEqual(set(self.told(path)), {"prompt", "generation"})
                self.assertIn("Qasked for a lamp", self.told(path)["prompt"])
                asked, _ = self.without(path, "prompt")
                self.assertEqual((has(asked, "Qasked"), has(asked, "Qnot"), has(asked, "77123")), (False, False, True))
                self.assertEqual(set(self.told(asked)), {"generation"})
                made, _ = self.without(path, "generation")
                self.assertEqual((has(made, "Qasked"), has(made, "77123")), (True, False))
                self.assertEqual(set(self.told(made)), {"prompt"})
                both, _ = self.without(path, "prompt", "generation")
                self.assertEqual(self.told(both), {})

    def test_what_is_told_between_the_scans_goes_too(self) -> None:
        out = io.BytesIO()
        Image.fromarray(scene(320, 200)).save(out, "JPEG", quality=88, progressive=True)
        data = out.getvalue()
        remark = lambda text: b"\xff\xfe" + struct.pack(">H", len(text) + 2) + text  # noqa: E731
        # Behind the dots of the first scan comes the next part.
        scan = data.index(b"\xff\xda") + 2
        after = next(at for at in range(scan, len(data)) if data[at] == 0xFF and data[at + 1] not in (0, *range(0xD0, 0xD8)))
        path = self.home / "between.jpg"
        path.write_bytes(data[:after] + remark(b"Qbetween the scans") + data[after:-2] + remark(b"Qbefore the end") + data[-2:])
        self.assertIn("Qbetween", self.told(path)["caption"])
        result, _ = self.without(path, "caption")
        self.same(path, result)
        self.assertEqual(result.read_bytes(), data)

    def test_a_signature_that_breaks_is_told(self) -> None:
        make(self.home)
        _, said = self.without(self.home / "photo.jpg", "place")
        self.assertIn("signature", said)
        _, said = self.without(self.home / "photo.jpg", "place", "ai-label")
        self.assertNotIn("signature", said)

    def test_what_cannot_be_cleaned_is_refused(self) -> None:
        (self.home / "words.txt").write_text("a,b\n1,2\n", "utf-8")
        said = self.ask(self.home / "words.txt", self.home / "out", "--to", "html", "--remove", "date", fails=True)
        self.assertIn("cannot be taken out", said)
        self.assertFalse((self.home / "out").exists() and list((self.home / "out").iterdir()))

    def test_damaged_files_do_not_break_it(self) -> None:
        make(self.home)
        chance = np.random.default_rng(5)
        for path in [path for path in sorted(self.home.iterdir()) if path.is_file()]:
            data = bytearray(path.read_bytes())
            head = min(len(data), 9000)
            for number in range(12):
                hurt = bytearray(data)
                for place in chance.integers(0, head, 6):
                    hurt[place] = int(chance.integers(0, 256))
                if number % 3 == 0:
                    hurt = hurt[: int(chance.integers(20, head))]
                broken = self.home / f"broken{path.suffix}"
                broken.write_bytes(hurt)
                for words in ((broken, "--traces"), (broken, self.home / "out", "--overwrite", "--remove", "place", "--to", path.suffix[1:])):
                    done = subprocess.run([self.program, *map(str, words)], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
                    self.assertNotEqual(done.returncode, PANIC)
                    self.assertNotIn("broke off", done.stderr)
                broken.unlink()


if __name__ == "__main__":
    unittest.main()
