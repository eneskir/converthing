"""Archives are unpacked and become ZIP or 7z with every byte and every name, and nothing gets out of the folder."""

from __future__ import annotations

import bz2
import ctypes
import functools
import gzip
import hashlib
import hmac
import io
import lzma
import operator
import os
import random
import shutil
import struct
import subprocess
import tarfile
import tempfile
import unittest
import zipfile
import zlib
from pathlib import Path

import sys

from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402

TAR = Path(os.environ["SystemRoot"], "System32", "tar.exe")
FILES = {
    "ışık ğüşöç İ.txt": "düz yazı".encode() * 900,
    "klasör/资料/deep.bin": bytes(range(256)) * 5000,
    "klasör/empty": b"",
    "plain.txt": b"plain",
}
CAME_FROM = b"[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://example.com/\r\n"
WHEN = (2021, 3, 4, 5, 6, 8)
PASSWORD = "yağmur 雨 Regen"


def closed(data: bytes, key: bytes, before: bytes) -> bytes:
    """AES in chains, the last block filled up with zeros."""
    writer = Cipher(algorithms.AES(key), modes.CBC(before)).encryptor()
    return writer.update(data + bytes(-len(data) % 16)) + writer.finalize()


def zip_crypted(data: bytes, password: bytes, check: int) -> bytes:
    """The old cipher of ZIP."""
    table = [zlib.crc32(bytes([at]), 0xFFFFFFFF) ^ 0xFFFFFFFF for at in range(256)]
    step = lambda sum, byte: (sum >> 8) ^ table[(sum ^ byte) & 255]  # noqa: E731
    keys = [0x12345678, 0x23456789, 0x34567890]

    def turn(byte: int) -> None:
        keys[0] = step(keys[0], byte)
        keys[1] = ((keys[1] + (keys[0] & 255)) * 134775813 + 1) & 0xFFFFFFFF
        keys[2] = step(keys[2], keys[1] >> 24)

    for byte in password:
        turn(byte)
    made = bytearray()
    for byte in os.urandom(11) + bytes([check]) + data:
        mask = keys[2] & 0xFFFF | 2
        made.append(byte ^ (mask * (mask ^ 1) >> 8) & 255)
        turn(byte)
    return bytes(made)


def zip_aes(data: bytes, password: bytes, strength: int) -> bytes:
    """The cipher of WinZip, with keys of 128, 192 or 256 bits for a strength of 1, 2 or 3."""
    size = 8 + 8 * strength
    salt = os.urandom(size // 2)
    keys = hashlib.pbkdf2_hmac("sha1", password, salt, 1000, 2 * size + 2)
    blocks = b"".join(struct.pack("<QQ", at + 1, 0) for at in range(len(data) // 16 + 1))
    writer = Cipher(algorithms.AES(keys[:size]), modes.ECB()).encryptor()
    made = bytes(one ^ other for one, other in zip(data, writer.update(blocks)))
    return salt + keys[-2:] + made + hmac.digest(keys[size : 2 * size], made, "sha1")[:10]


def locked_zip(path: Path, files: dict[str, bytes], password: str, strength: int = 0, version: int = 2) -> Path:
    whole = listed = b""
    for name, data in files.items():
        told, checksum, pack = name.encode(), zlib.crc32(data), zlib.compressobj(9, zlib.DEFLATED, -15)
        packed, method, more = pack.compress(data) + pack.flush(), 8, b""
        if strength:
            packed, method = zip_aes(packed, password.encode(), strength), 99
            more = struct.pack("<HHH2sBH", 0x9901, 7, version, b"AE", strength, 8)
            checksum = 0 if version == 2 else checksum
        else:
            packed = zip_crypted(packed, password.encode(), checksum >> 24)
        head = struct.pack("<HHHHHIIIHH", 51, 0x801, method, 0, 0x5264, checksum, len(packed), len(data), len(told), len(more))
        listed += b"PK\x01\x02" + struct.pack("<H", 51) + head + struct.pack("<HHHII", 0, 0, 0, 0, len(whole)) + told + more
        whole += b"PK\x03\x04" + head + told + more + packed
    end = struct.pack("<HHHHIIH", 0, 0, len(files), len(files), len(listed), len(whole), 0)
    path.write_bytes(whole + listed + b"PK\x05\x06" + end)
    return path


def seven_number(value: int) -> bytes:
    """A number as 7z writes it: the first ones of its first byte say how many follow."""
    for more in range(8):
        if value < 1 << 7 * (more + 1):
            return bytes([0xFF00 >> more & 0xFF | value >> 8 * more]) + (value & (1 << 8 * more) - 1).to_bytes(more, "little")
    return b"\xff" + value.to_bytes(8, "little")


def locked_seven(path: Path, files: dict[str, bytes], password: str, hides_names: bool = False, power: int = 8, is_packed: bool = True) -> Path:
    number = seven_number
    lzma1 = [{"id": lzma.FILTER_LZMA1, "dict_size": 1 << 20, "lc": 3, "lp": 0, "pb": 2}]

    def streams(data: bytes, at: int, sizes: list[int] | None) -> tuple[bytes, bytes]:
        """The bytes as they are stored, and what the archive says of them."""
        packed = lzma.compress(data, lzma.FORMAT_RAW, filters=lzma1) if is_packed else data
        salt, before = os.urandom(8), os.urandom(16)
        words = salt + password.encode("utf-16-le")
        key = hashlib.sha256(b"".join(words + struct.pack("<Q", time) for time in range(1 << power))).digest()
        stored = closed(packed, key, before)
        settings = bytes([0xC0 | power, 0x7F]) + salt + before
        aes = b"\x24\x06\xf1\x07\x01" + number(len(settings)) + settings
        if is_packed:
            coders = b"\x02" + aes + b"\x23\x03\x01\x01\x05\x5d" + struct.pack("<I", 1 << 20) + b"\x01\x00"
            told = number(len(packed)) + number(len(data))
        else:
            coders, told = b"\x01" + aes, number(len(data))
        text = b"\x06" + number(at) + b"\x01\x09" + number(len(stored)) + b"\x00"
        text += b"\x07\x0b\x01\x00" + coders + b"\x0c" + told
        if sizes is None:
            return stored, text + b"\x0a\x01" + struct.pack("<I", zlib.crc32(data)) + b"\x00\x00"
        parts, rest = [], data
        for size in sizes:
            parts, rest = [*parts, rest[:size]], rest[size:]
        text += b"\x00\x08\x0d" + number(len(sizes)) + b"\x09" + b"".join(map(number, sizes[:-1]))
        sums = b"".join(struct.pack("<I", zlib.crc32(part)) for part in parts)
        return stored, text + b"\x0a\x01" + sums + b"\x00\x00"

    sizes = [len(data) for data in files.values() if data]
    stored, told = streams(b"".join(files.values()), 0, sizes)
    names = b"\x00" + b"".join(name.encode("utf-16-le") + bytes(2) for name in files)
    empty = "".join("01"[not data] for data in files.values())
    bits = int(empty.ljust(-(-len(empty) // 8) * 8, "0"), 2).to_bytes(-(-len(empty) // 8), "big")
    ones = "1" * empty.count("1")
    all_files = int(ones.ljust(8, "0"), 2).to_bytes(1, "big")
    head = b"\x01\x04" + told + b"\x05" + number(len(files))
    if ones:
        head += b"\x0e" + number(len(bits)) + bits + b"\x0f\x01" + all_files
    head += b"\x11" + number(len(names)) + names + b"\x00\x00"
    if hides_names:
        more, told = streams(head, len(stored), None)
        stored, head = stored + more, b"\x17" + told
    start = struct.pack("<QQI", len(stored), len(head), zlib.crc32(head))
    path.write_bytes(b"7z\xbc\xaf\x27\x1c\x00\x04" + struct.pack("<I", zlib.crc32(start)) + start + stored + head)
    return path


def split(path: Path, size: int) -> list[Path]:
    """Cut anywhere, as many programs do it."""
    data, made = path.read_bytes(), []
    for at in range(0, len(data), size):
        made.append(path.with_name(f"{path.name}.{len(made) + 1:03}"))
        made[-1].write_bytes(data[at : at + size])
    path.unlink()
    return made


def spanned_zip(path: Path, files: dict[str, bytes], cut: int) -> list[Path]:
    """`a.z01`, `a.z02` and at last `a.zip`, whose list says in which of them each file begins."""
    whole, begins = b"PK\x07\x08", {}
    for name, data in files.items():
        told = name.encode()
        head = struct.pack("<HHHHHIIIHH", 20, 0x800, 0, 0, 0x5264, zlib.crc32(data), len(data), len(data), len(told), 0)
        # No head is cut.
        if len(whole) % cut + 30 + len(told) > cut:
            whole += bytes(cut - len(whole) % cut)
        begins[name] = len(whole), head
        whole += b"PK\x03\x04" + head + told + data
    listed_at, listed = len(whole), b""
    for name, (at, head) in begins.items():
        listed += b"PK\x01\x02" + struct.pack("<H", 20) + head + struct.pack("<HHHII", 0, at // cut, 0, 0, at % cut) + name.encode()
    last = (listed_at + len(listed)) // cut
    if listed_at // cut != last:
        raise ValueError("take another size: the list would be cut")
    end = struct.pack("<HHHHIIH", last, last, len(files), len(files), len(listed), listed_at % cut, 0)
    whole += listed + b"PK\x05\x06" + end
    made = []
    for index in range(last + 1):
        made.append(path.with_suffix(".zip" if index == last else f".z{index + 1:02}"))
        made[-1].write_bytes(whole[index * cut : (index + 1) * cut if index < last else None])
    return made


def zipped(path: Path, files: dict[str, bytes], method: int = zipfile.ZIP_DEFLATED) -> Path:
    with zipfile.ZipFile(path, "w", method) as archive:
        for name, data in files.items():
            info = zipfile.ZipInfo("x", WHEN)
            info.filename, info.compress_type = name, method
            archive.writestr(info, data)
    return path


def tarred(path: Path, files: dict[str, bytes], packing: str = "", more: list[tarfile.TarInfo] = []) -> Path:
    with tarfile.open(path, f"w:{packing}") as archive:
        for name, data in files.items():
            info = tarfile.TarInfo(name)
            info.size, info.mtime = len(data), 1_600_000_000
            archive.addfile(info, io.BytesIO(data))
        for info in more:
            archive.addfile(info)
    return path


def rar_key(password: str, salt: bytes) -> tuple[bytes, bytes]:
    """The key of RAR 4 and what its first block hangs on."""
    words, sum, before = password.encode("utf-16-le") + salt, hashlib.sha1(), b""
    for time in range(1 << 18):
        sum.update(words + struct.pack("<I", time)[:3])
        if time % (1 << 14) == 0:
            before += sum.digest()[19:]
    return b"".join(sum.digest()[at : at + 4][::-1] for at in range(0, 16, 4)), before


def parts_of(files: dict[str, bytes], cut: int | None) -> list[list[tuple[str, bytes, int, int]]]:
    """What stands in each part: name, bytes, where they lie in the file, and how much of it is there."""
    parts, left = [[]], cut or 1 << 62
    for name, data in files.items():
        at = 0
        while True:
            taken = min(left, len(data) - at)
            parts[-1].append((name, data, at, taken))
            at, left = at + taken, left - taken
            if at == len(data):
                break
            parts, left = [*parts, []], cut or 1 << 62
    return parts


def rared(
    path: Path,
    files: dict[str, bytes],
    password: str = "",
    hides_names: bool = False,
    cut: int | None = None,
    packed: dict[str, bytes] = {},
) -> list[Path]:
    """Of version 4, in parts of `cut` bytes. Files in `packed` are packed already, all but the first as if they went on."""
    salt = b"8 bytes!"
    lock = rar_key(password, salt) if password else None

    def block(kind: int, flags: int, body: bytes = b"", is_closed: bool = hides_names) -> bytes:
        head = struct.pack("<BHH", kind, flags, 7 + len(body)) + body
        head = struct.pack("<H", zlib.crc32(head) & 0xFFFF) + head
        return salt + closed(head, *lock) if is_closed else head

    bare = {name: packed.get(name, data) for name, data in files.items()}
    stored = {name: closed(data, *lock) if lock else data for name, data in bare.items()}
    parts, made = parts_of(stored, cut), []
    for index, part in enumerate(parts):
        flags = (0x11 | 0x100 * (index == 0) if cut else 0) | 0x80 * hides_names
        whole = b"Rar!\x1a\x07\x00" + block(0x73, flags, bytes(6), False)
        for name, data, at, taken in part:
            is_last = at + taken == len(data)
            letters = name.replace("/", chr(92))
            # Once in plain letters, and behind a zero in two bytes each, four after a byte that says so.
            wide = [letters[at : at + 4].encode("utf-16-le") for at in range(0, len(letters), 4)]
            told = letters.encode("ascii", "replace").replace(b"?", b"_") + bytes(2)
            told += b"".join(bytes([0xAA]) + four for four in wide)
            piece = data[at : at + taken]
            checksum = zlib.crc32(files[name] if is_last else piece)
            flags = 0x8200 | (at > 0) | 2 * (not is_last) | (0x404 if lock else 0) | 0x10 * (name in list(packed)[1:])
            body = struct.pack("<IIBIIBBHI", taken, len(files[name]), 2, checksum, 0x52646468, 29, 0x33 if name in packed else 0x30, len(told), 0x20)
            whole += block(0x74, flags, body + told + (salt if lock else b"")) + piece
        whole += block(0x7B, 0x4000 | (index < len(parts) - 1))
        one = path.with_name(f"{path.stem}.part{index + 1}.rar") if cut else path
        one.write_bytes(whole)
        made.append(one)
    return made


def blake2sp(data: bytes) -> bytes:
    """Eight sums that take turns, and one over them."""
    tree = {"fanout": 8, "depth": 2, "inner_size": 32}
    leaves = [hashlib.blake2s(**tree, node_offset=at, last_node=at == 7) for at in range(8)]
    for at in range(0, len(data), 64):
        leaves[at // 64 % 8].update(data[at : at + 64])
    return hashlib.blake2s(b"".join(leaf.digest() for leaf in leaves), **tree, node_depth=1, last_node=True).digest()


def newly_rared(
    path: Path,
    files: dict[str, bytes],
    password: str = "",
    hides_names: bool = False,
    cut: int | None = None,
    blake: bool = False,
    packing: int = 0,
    packed: dict[str, bytes] = {},
) -> list[Path]:
    """Of version 5. Files in `packed` are packed already, in the way that `packing` tells."""
    power, salt, before = 6, bytes(range(16)), bytes(range(16, 32))
    after = lambda more: hashlib.pbkdf2_hmac("sha256", password.encode(), salt, (1 << power) + more)  # noqa: E731
    key, key_of_sums, check = after(0), after(16), bytes(8)
    for at in range(0, 32, 8):
        check = bytes(one ^ other for one, other in zip(check, after(32)[at:]))
    check += hashlib.sha256(check).digest()[:4]

    def number(value: int) -> bytes:
        return bytes([value & 127 | 128]) + number(value >> 7) if value > 127 else bytes([value])

    def line(*parts: int | bytes) -> bytes:
        return b"".join(number(part) if isinstance(part, int) else part for part in parts)

    def block(*parts: int | bytes, is_closed: bool = hides_names) -> bytes:
        body = line(*parts)
        head = number(len(body)) + body
        head = struct.pack("<I", zlib.crc32(head)) + head
        return before + closed(head, key, before) if is_closed else head

    def note(*parts: int | bytes) -> bytes:
        return line(len(line(*parts)), *parts)

    def short(data: bytes) -> bytes:
        checksum = struct.pack("<I", zlib.crc32(data))
        if not password:
            return checksum
        sum = struct.unpack("<8I", hmac.digest(key_of_sums, checksum, "sha256"))
        return struct.pack("<I", functools.reduce(operator.xor, sum))

    def long(data: bytes) -> bytes:
        return hmac.digest(key_of_sums, blake2sp(data), "sha256") if password else blake2sp(data)

    bare = {name: packed.get(name, data) for name, data in files.items()}
    stored = {name: closed(data, key, before) if password else data for name, data in bare.items()}
    parts, made = parts_of(stored, cut), []
    for index, part in enumerate(parts):
        whole = b"Rar!\x1a\x07\x01\x00"
        if hides_names:
            whole += block(4, 0, 0, 1, bytes([power]), salt, check, is_closed=False)
        whole += block(1, 0, *([3, index] if index else [1] if cut else [0]))
        for name, data, at, taken in part:
            is_last = at + taken == len(data)
            piece, told = data[at : at + taken], name.encode()
            summed = files[name] if is_last else piece
            more = note(1, 0, 3, bytes([power]), salt, before, check) if password else b""
            more += note(2, 0, long(summed)) if blake else b""
            flags = 3 | 8 * (at > 0) | 16 * (not is_last)
            whole += block(
                2, flags, len(more), taken, 0 if blake else 4, len(files[name]), 0x20, b"" if blake else short(summed),
                packing if name in packed else 0, 0, len(told), told, more,
            )
            whole += piece
        whole += block(5, 0, int(index < len(parts) - 1))
        one = path.with_name(f"{path.stem}.part{index + 1}.rar") if cut else path
        one.write_bytes(whole)
        made.append(one)
    return made


class Written:
    """Bits from the top of each byte."""

    def __init__(self):
        self.text = ""

    def put(self, value: int, count: int) -> None:
        self.text += f"{value:0{count}b}" if count else ""

    def codes(self, *lengths: tuple[int, int]) -> None:
        """Tables in which all codes of a kind are equally long: how many there are, and how long."""
        known = sorted({length for _, length in lengths})
        for length in range(20):
            self.put(2 if length in known else 0, 4)
        for count, length in lengths:
            self.text += f"{known.index(length):02b}" * count

    def bytes(self) -> bytes:
        text = self.text.ljust(-(-len(self.text) // 8) * 8, "0")
        return int(text, 2).to_bytes(len(text) // 8, "big") if text else b""


def packed_old(orders: list[int | tuple[int, int]], is_first: bool = True) -> bytes:
    """What RAR 4 would pack: bytes, and copies as how far back and how long (3 to 10)."""
    bits = Written()
    if is_first:
        bits.put(0, 2)
        bits.codes((299, 9), (60, 6), (17, 5), (28, 5))
    for order in orders:
        if isinstance(order, int):
            bits.put(order, 9)
            continue
        distance, length = order
        code = next(code for code in range(35, 3, -1) if (2 | code & 1) << code // 2 - 1 < distance)
        more = code // 2 - 1
        rest = distance - 1 - ((2 | code & 1) << more)
        bits.put(271 + length - 3 - (distance >= 0x2000), 9)
        bits.put(code, 6)
        bits.put(rest >> 4, max(more - 4, 0)) if more >= 4 else bits.put(rest, more)
        bits.put(rest & 15, 5) if more >= 4 else None
    # The end, and that the next file goes on with the same codes.
    bits.put(256, 9)
    bits.put(0, 2)
    return bits.bytes()


def packed_new(data: bytes, filters: list[tuple[int, int, int]], channels: int = 1) -> bytes:
    """What RAR 5 would pack, without copies. A filter is told as where it begins, how long it is and its kind."""
    bits = Written()
    bits.codes((306, 9), (64, 6), (16, 4), (44, 6))
    for start, length, kind in filters:
        bits.put(256, 9)
        for value in (start, length):
            bits.put(3, 2)
            bits.text += "".join(f"{byte:08b}" for byte in struct.pack("<I", value))
        bits.put(kind, 3)
        bits.put(channels - 1, 5) if kind == 0 else None
    for byte in data:
        bits.put(byte, 9)
    body = bits.bytes()
    flags = 0xC0 | 2 << 3 | (len(bits.text) - 1) % 8
    length = struct.pack("<I", len(body))[:3]
    return bytes([flags, functools.reduce(operator.xor, length, 0x5A ^ flags)]) + length + body


def filtered(data: bytes, kind: int, channels: int, starts: int) -> bytes:
    """What a packer does before it packs: differences of each channel, or places instead of distances after a call."""
    made, size = bytearray(data), 1 << 24
    if kind == 0:
        lanes = [data[at::channels] for at in range(channels)]
        return bytes((one - other) & 255 for lane in lanes for one, other in zip(b"\0" + lane, lane))
    at = 0
    while kind < 3 and at + 5 <= len(data):
        at += 1
        if data[at - 1] not in (b"\xe8", b"\xe8\xe9")[kind - 1]:
            continue
        place, (told,) = (starts + at) % size, struct.unpack_from("<i", data, at)
        if -place <= told < size - place:
            struct.pack_into("<i", made, at, told + place)
        elif size - place <= told < size:
            struct.pack_into("<i", made, at, told - size)
        at += 4
    for at in range(0, len(data) - 3, 4) if kind == 3 else ():
        if data[at + 3] == 0xEB:
            told = int.from_bytes(data[at : at + 3], "little") + (starts + at) // 4
            made[at : at + 3] = (told & 0xFFFFFF).to_bytes(3, "little")
    return bytes(made)


def inside(folder: Path) -> dict[str, bytes]:
    return {path.relative_to(folder).as_posix(): path.read_bytes() for path in folder.rglob("*") if path.is_file()}


def most_memory(child: subprocess.Popen) -> int:
    """The most bytes that a program which has ended held at once."""
    counts = (ctypes.c_size_t * 10)()
    size = ctypes.sizeof(counts) - 8
    ctypes.windll.psapi.GetProcessMemoryInfo(ctypes.c_void_p(int(child._handle)), counts, size)
    # Two short numbers fill the first place. Then comes the most that was in memory, and last the most that was asked for.
    return max(counts[1], counts[8])


class Packed(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.work = Path(folder.name)
        self.out = self.work / "out"

    def ask(self, source: Path, *wish: str, typed: str | None = None, code: int = 0) -> str:
        words = [self.program, source, self.out, *wish, *(["--password-from-input"] if typed is not None else [])]
        run = subprocess.run(words, input=f"{typed}\n", capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(run.returncode, code, run.stdout + run.stderr)
        return run.stdout + run.stderr

    def test_everything_in_it_comes_out(self):
        archives = [
            zipped(self.work / "a.zip", FILES),
            tarred(self.work / "b.tar", FILES),
            tarred(self.work / "c.tgz", FILES, "gz"),
            tarred(self.work / "d.tar.bz2", FILES, "bz2"),
            tarred(self.work / "e.tar.xz", FILES, "xz"),
        ]
        for path in archives:
            with self.subTest(path.name):
                self.assertIn("nothing lost", self.ask(path, "--unpack"))
                self.assertEqual(inside(self.out / path.name.split(".")[0]), FILES)
        self.assertEqual((self.out / "b" / "plain.txt").stat().st_mtime, 1_600_000_000)

    def test_one_archive_becomes_another(self):
        for name, make in {"a.tar": tarred, "b.zip": zipped}.items():
            source = make(self.work / name, FILES)
            self.assertIn("nothing lost", self.ask(source, "--to", "7z"))
            seven = self.out / f"{source.stem}.7z"
            self.assertTrue(seven.read_bytes().startswith(b"7z\xbc\xaf\x27\x1c"))
            self.ask(seven, "--to", "zip", "--overwrite") if name == "b.zip" else None
        seven = self.work / "again.7z"
        seven.write_bytes((self.out / "a.7z").read_bytes())
        self.ask(seven, "--to", "zip")
        with zipfile.ZipFile(self.out / "again.zip") as made:
            self.assertIsNone(made.testzip())
            self.assertEqual({name: made.read(name) for name in made.namelist()}, FILES)

    def test_windows_own_program_reads_and_writes_the_same(self):
        folder = self.work / "in"
        folder.mkdir()
        (folder / "one.txt").write_bytes(b"one" * 5000)
        subprocess.run([TAR, "-a", "-cf", self.work / "own.7z", "-C", folder, "one.txt"], check=True, timeout=HANGS_AFTER)
        self.ask(self.work / "own.7z", "--to", "zip")
        self.ask(self.out / "own.zip", "--to", "zip", code=1)
        self.ask(self.work / "own.7z", "--unpack")
        self.assertEqual(inside(self.out / "own"), {"one.txt": b"one" * 5000})
        self.ask(zipped(self.work / "mine.zip", {"two.txt": b"two" * 999}), "--to", "7z")
        subprocess.run([TAR, "-xf", self.out / "mine.7z", "-C", folder], check=True, timeout=HANGS_AFTER)
        self.assertEqual((folder / "two.txt").read_bytes(), b"two" * 999)

    def test_a_file_that_was_only_made_smaller_is_a_file_again(self):
        for ending, pack in {"gz": gzip.compress, "bz2": bz2.compress, "xz": lzma.compress}.items():
            with self.subTest(ending):
                path = self.work / f"notes {ending}.txt.{ending}"
                path.write_bytes(pack(FILES["plain.txt"] * 99))
                self.ask(path, "--unpack")
                self.assertEqual((self.out / f"notes {ending}.txt").read_bytes(), FILES["plain.txt"] * 99)
        self.ask(self.work / "notes gz.txt.gz", "--to", "zip")
        with zipfile.ZipFile(self.out / "notes gz.txt.zip") as made:
            self.assertEqual({name: made.read(name) for name in made.namelist()}, {"notes gz.txt": FILES["plain.txt"] * 99})

    def test_nothing_gets_out_of_the_folder(self):
        evil = {
            "../up.txt": b"1", "../../out2/up.txt": b"2", "/root.txt": b"3", "C:/drive.txt": b"4", r"..\back.txt": b"5",
            "a.txt:stream": b"6", "nul": b"7", "deep/../../../up2.txt": b"8", "//server/share/x.txt": b"9",
        }
        link, hard = tarfile.TarInfo("link"), tarfile.TarInfo("hard")
        link.type, link.linkname = tarfile.SYMTYPE, "../.."
        hard.type, hard.linkname = tarfile.LNKTYPE, "../../secret"
        for make in (zipped, lambda path, files: tarred(path, files, "", [link, hard])):
            path = make(self.work / f"evil{make.__name__ == 'zipped'}.bin", evil)
            before = {one.name for one in self.work.iterdir()} | {"out"}
            told = self.ask(path, "--unpack")
            self.assertEqual({one.name for one in self.work.iterdir()}, before)
            self.assertEqual({one.name for one in self.out.iterdir()} - {"evilTrue", "evilFalse"}, set())
            made = inside(self.out / path.stem)
            self.assertEqual(sorted(made.values()), sorted(evil.values()), made)
            self.assertIn("names were changed", told)
            self.assertFalse(any(one.is_symlink() for one in self.out.rglob("*")))
        self.assertIn("2 links in it are not there", told)

    def test_names_in_the_letters_of_the_computer(self):
        page = f"cp{ctypes.windll.kernel32.GetOEMCP()}"
        name = next((name for name in ("ışık ğüş.txt", "größe.txt", "файл.txt") if name.encode(page, "ignore").decode(page) == name), None)
        if name is None:
            self.skipTest(f"no sample in the letters of {page}")
        path = zipped(self.work / "old.zip", {"X" * len(name.encode(page)): b"old"}, zipfile.ZIP_STORED)
        path.write_bytes(path.read_bytes().replace(b"X" * len(name.encode(page)), name.encode(page)))
        self.ask(path, "--unpack")
        self.assertEqual(inside(self.out / "old"), {name: b"old"})

    def test_a_warning_of_windows_goes_along(self):
        path = zipped(self.work / "mail.zip", {"a/one.txt": b"1", "two.txt": b"2"})
        Path(f"{path}:Zone.Identifier").write_bytes(CAME_FROM)
        self.ask(path, "--unpack")
        self.ask(path, "--to", "7z")
        for made in ("mail/a/one.txt", "mail/two.txt", "mail.7z"):
            self.assertEqual(Path(f"{self.out / made}:Zone.Identifier").read_bytes(), CAME_FROM)

    def test_what_cannot_be_opened_says_why_and_leaves_nothing(self):
        whole = zipped(self.work / "whole.zip", {"a.bin": os.urandom(200_000), "b.bin": os.urandom(200_000)})
        data = whole.read_bytes()
        half = self.work / "half.zip"
        half.write_bytes(data[: len(data) // 2])
        self.ask(whole, "--to", "7z")
        seven = (self.out / "whole.7z").read_bytes()
        (self.out / "whole.7z").unlink()
        half7 = self.work / "half.7z"
        half7.write_bytes(seven[: len(seven) // 2])
        locked = zipped(self.work / "locked.zip", {"a.txt": b"secret" * 9}, zipfile.ZIP_STORED)
        raw = bytearray(locked.read_bytes())
        # The mark of a password stands before the file and once more in the list at the end.
        raw[6] |= 1
        raw[raw.index(b"PK\x01\x02") + 8] |= 1
        locked.write_bytes(raw)
        # The library of Windows knows nothing that begins like this.
        broken = spanned_zip(self.work / "broken.zip", {"a.bin": os.urandom(5000)}, 3000)[-1]
        broken.write_bytes(broken.read_bytes()[:400])
        for path, why in {half: "damaged", half7: "damaged", broken: "damaged", locked: "opens only with a password"}.items():
            for wish in (["--unpack"], ["--to", "7z" if path.suffix == ".zip" else "zip"]):
                with self.subTest(path.name, wish=wish):
                    self.assertIn(why, self.ask(path, *wish, code=1))
                    self.assertEqual(list(self.out.iterdir()), [])

    def test_a_rar_is_unpacked_and_a_bad_one_is_damaged(self):
        files = {"deep/one.bin": bytes(range(256)) * 99, "two.txt": b"the second"}
        [path] = rared(self.work / "a.rar", files)
        self.assertIn("nothing lost", self.ask(path, "--unpack"))
        self.assertEqual(inside(self.out / "a"), files)
        self.ask(path, "--to", "zip")
        with zipfile.ZipFile(self.out / "a.zip") as made:
            self.assertEqual({name: made.read(name) for name in made.namelist()}, files)
        self.ask(*newly_rared(self.work / "new.rar", files), "--unpack")
        self.assertEqual(inside(self.out / "new"), files)
        for good in (path, self.work / "new.rar"):
            bad = self.work / "bad.rar"
            bad.write_bytes(good.read_bytes().replace(b"the second", b"the Second"))
            self.assertIn("damaged", self.ask(bad, "--unpack", code=1))
            self.assertFalse((self.out / "bad").exists())

    def test_a_file_whose_name_cannot_be_read_comes_out(self):
        """It says that its letters are UTF-8, and they are not."""
        name = "t\u00e9.bin"
        path = zipped(self.work / "a.zip", {"one.txt": b"first", name: b"second"})
        path.write_bytes(path.read_bytes().replace(name.encode(), b"t" + bytes([0xFF, 0xAE]) + b".bin"))
        self.ask(path, "--unpack")
        self.assertEqual(sorted(inside(self.out / "a").values()), [b"first", b"second"])

    def test_files_that_are_gone_from_the_list_are_missed(self):
        """What is left would unpack without a fault."""
        files = {"one.txt": b"first " * 90, "two.bin": bytes(range(256)) * 9, "three.txt": b"last"}
        zips = [
            zipped(self.work / "whole.zip", files),
            locked_zip(self.work / "locked.zip", files, PASSWORD),
            spanned_zip(self.work / "spanned.zip", files, 1400)[-1],
        ]
        for path in zips:
            data = bytearray(path.read_bytes())
            data[data.rindex(b"PK\x01\x02")] ^= 1
            path.write_bytes(data)
        [new] = newly_rared(self.work / "new.rar", files)
        [hidden] = newly_rared(self.work / "hidden.rar", files, PASSWORD, True)
        [old] = rared(self.work / "old.rar", files)
        # The end of the first, that of the second with what its cipher begins with, and most of the last file's head.
        for path, keeps in {new: -8, hidden: -32, old: old.read_bytes().index(b"three.txt") - 32 + 5}.items():
            path.write_bytes(path.read_bytes()[:keeps])
        for path in (*zips, new, hidden, old):
            with self.subTest(path.name):
                typed = PASSWORD if path in (zips[1], hidden) else None
                self.assertIn("damaged", self.ask(path, "--unpack", typed=typed, code=1))
                self.assertFalse(self.out.exists() and any(self.out.iterdir()))

    def test_a_wrong_byte_is_noticed_in_every_kind(self):
        data = b"plain words that stay as they are " * 40
        packed = {
            "a.gz": gzip.compress(data),
            "b.bz2": bz2.compress(data),
            "c.xz": lzma.compress(data),
            "d.zip": zipped(self.work / "d", {"d": data}, zipfile.ZIP_STORED).read_bytes(),
            "e.tgz": tarred(self.work / "e", {"e": data}, "gz").read_bytes(),
        }
        for name, whole in packed.items():
            for at in {len(whole) - 6, len(whole) // 2} if name.endswith("gz") else {len(whole) // 2}:
                with self.subTest(name, at=at):
                    changed = bytearray(whole)
                    changed[at] ^= 4
                    (self.work / name).write_bytes(changed)
                    self.assertIn("damaged", self.ask(self.work / name, "--unpack", code=1))
                    self.assertEqual(list(self.out.iterdir()), [])
        (self.work / "twice.gz").write_bytes(gzip.compress(b"one") + gzip.compress(b"two") + bytes(512))
        self.ask(self.work / "twice.gz", "--unpack")
        self.assertEqual((self.out / "twice").read_bytes(), b"onetwo")

    def test_a_folder_of_its_own_name_is_not_put_into_another(self):
        path = zipped(self.work / "Trip.zip", {"trip/trip/one.txt": b"1", "trip/two.txt": b"2"})
        self.ask(path, "--unpack")
        self.assertEqual(inside(self.out / "Trip"), {"trip/one.txt": b"1", "two.txt": b"2"})
        path = zipped(self.work / "Other.zip", {"trip/one.txt": b"1"})
        self.ask(path, "--unpack")
        self.assertEqual(inside(self.out / "Other"), {"trip/one.txt": b"1"})

    def test_a_folder_that_is_there_stays_unless_asked(self):
        path = zipped(self.work / "a.zip", {"deep/one.txt": b"new"})
        (self.out / "a" / "deep").mkdir(parents=True)
        (self.out / "a" / "deep" / "one.txt").write_bytes(b"old")
        (self.out / "a" / "deep" / "mine.txt").write_bytes(b"mine")
        self.assertIn("already exists", self.ask(path, "--unpack", code=1))
        self.assertEqual(inside(self.out / "a"), {"deep/one.txt": b"old", "deep/mine.txt": b"mine"})
        self.ask(path, "--unpack", "--overwrite")
        self.assertEqual(inside(self.out / "a"), {"deep/one.txt": b"new", "deep/mine.txt": b"mine"})
        self.assertEqual([one.name for one in self.out.iterdir()], ["a"])

    def test_a_locked_archive_opens_with_its_password_alone(self):
        makers = {
            "old.zip": lambda path: locked_zip(path, FILES, PASSWORD),
            "aes 128.zip": lambda path: locked_zip(path, FILES, PASSWORD, 1, 1),
            "aes 192.zip": lambda path: locked_zip(path, FILES, PASSWORD, 2),
            "aes 256.zip": lambda path: locked_zip(path, FILES, PASSWORD, 3),
            "plain.7z": lambda path: locked_seven(path, FILES, PASSWORD, is_packed=False),
            "packed.7z": lambda path: locked_seven(path, FILES, PASSWORD, power=19),
            "hidden.7z": lambda path: locked_seven(path, FILES, PASSWORD, True),
            "four.rar": lambda path: rared(path, FILES, PASSWORD),
            "hidden four.rar": lambda path: rared(path, FILES, PASSWORD, True),
            "five.rar": lambda path: newly_rared(path, FILES, PASSWORD),
            "hidden five.rar": lambda path: newly_rared(path, FILES, PASSWORD, True, blake=True),
        }
        for name, make in makers.items():
            with self.subTest(name):
                path = self.work / name
                make(path)
                for typed in (None, ""):
                    self.assertIn("opens only with a password", self.ask(path, "--unpack", typed=typed, code=1))
                told = self.ask(path, "--unpack", typed="Regen in Rom", code=1)
                self.assertIn("the password does not open this archive", told)
                self.assertNotIn("Rom", told)
                self.assertFalse((self.out / path.stem).exists())
                told = self.ask(path, "--unpack", typed=PASSWORD)
                self.assertIn("nothing lost", told)
                self.assertNotIn(PASSWORD, told)
                self.assertEqual(inside(self.out / path.stem), FILES)
        self.ask(self.work / "hidden five.rar", "--to", "zip", typed=PASSWORD)
        with zipfile.ZipFile(self.out / "hidden five.zip") as made:
            self.assertEqual({name: made.read(name) for name in made.namelist()}, FILES)
        # Nothing is locked here, so what was typed does not matter.
        self.ask(zipped(self.work / "open.zip", FILES), "--unpack", typed="anything")

    def test_any_part_opens_the_whole(self):
        files = FILES | {"klasör/noise.bin": os.urandom(300_000)}
        sets = {
            "four": rared(self.work / "four.rar", files, cut=250_000),
            "locked four": rared(self.work / "locked four.rar", files, PASSWORD, True, cut=250_000),
            "five": newly_rared(self.work / "five.rar", files, cut=250_000, blake=True),
            "locked five": newly_rared(self.work / "locked five.rar", files, PASSWORD, cut=250_000),
            "seven": split(locked_seven(self.work / "seven.7z", files, PASSWORD, True), 90_000),
            "cut": split(zipped(self.work / "cut.zip", files), 90_000),
            "spanned": spanned_zip(self.work / "spanned.zip", files, 500_000),
        }
        for index, one in enumerate(rared(self.work / "early.rar", files, cut=600_000)):
            name = "early.rar" if index == 0 else f"early.r{index - 1:02}"
            sets.setdefault("early", []).append(one.rename(self.work / name))
        for name, parts in sets.items():
            self.assertGreater(len(parts), 2)
            for part in (parts[0], parts[1], parts[-1]):
                with self.subTest(part.name):
                    self.assertIn("nothing lost", self.ask(part, "--unpack", "--overwrite", typed=PASSWORD))
                    self.assertEqual(inside(self.out / name), files)
            for lacking in (parts[1], parts[-1]):
                with self.subTest(name, lacks=lacking.name):
                    aside = lacking.rename(self.work / "aside")
                    told = self.ask(parts[0], "--unpack", "--overwrite", typed=PASSWORD, code=1) if parts[0].exists() else ""
                    aside.rename(lacking)
                    self.assertIn(f"a part of this archive is missing: {lacking.name}", told)
        with self.subTest("the first one is not there"):
            aside = sets["four"][0].rename(self.work / "aside")
            self.assertIn("missing: four.part1.rar", self.ask(sets["four"][1], "--unpack", "--overwrite", code=1))
            aside.rename(sets["four"][0])

    def test_a_folder_of_parts_is_unpacked_once(self):
        folder = self.work / "in"
        folder.mkdir()
        rared(folder / "a.rar", FILES, cut=500_000)
        split(zipped(folder / "b.zip", FILES), 3000)
        # These two only are called as if they belonged together.
        newly_rared(folder / "c.part1.rar", {"one.txt": b"1"})
        newly_rared(folder / "c.part2.rar", {"two.txt": b"2"})
        self.ask(folder, "--unpack")
        made = {one.name: inside(one) for one in self.out.iterdir()}
        self.assertEqual({name: made.pop(name) for name in "ab"}, {"a": FILES, "b": FILES})
        self.assertEqual(sorted(map(str, made.values())), [str({"one.txt": b"1"}), str({"two.txt": b"2"})])

    def test_a_rar_with_a_longer_checksum(self):
        files = {name: data for name, data in FILES.items()}
        path = self.work / "a.rar"
        newly_rared(path, files, blake=True)
        self.assertIn("nothing lost", self.ask(path, "--unpack"))
        self.assertEqual(inside(self.out / "a"), files)
        path.write_bytes(path.read_bytes().replace(b"plain", b"Plain", 2))
        (self.work / "bad.rar").write_bytes(path.read_bytes())
        self.assertIn("damaged", self.ask(self.work / "bad.rar", "--unpack", code=1))
        self.assertFalse((self.out / "bad").exists())

    def test_what_a_rar_packs_tighter(self):
        noise = random.Random(5)
        code = bytearray(noise.randbytes(70_001))
        for at in range(0, 70_000, 40):
            code[at], code[at + 1 : at + 5] = noise.choice(b"\xe8\xe9\xeb"), struct.pack("<i", noise.randrange(-(1 << 17), 1 << 24))
        code = bytes(code)
        for kind, channels in {0: 3, 1: 1, 2: 1, 3: 1}.items():
            with self.subTest("filter", kind=kind):
                packed = b"".join(filtered(code[at : at + 40_000], kind, channels, at) for at in (0, 40_000))
                packed = packed_new(packed, [(0, 40_000, kind), (40_000, 30_001, kind)], channels)
                path = self.work / f"new {kind}.rar"
                newly_rared(path, {"code.bin": code}, packing=3 << 7 | 1 << 10, packed={"code.bin": packed})
                self.assertIn("nothing lost", self.ask(path, "--unpack"))
                self.assertEqual(inside(self.out / path.stem), {"code.bin": code})
        first, orders = list(noise.randbytes(9000)), []
        whole = bytearray(first)
        for distance in (9000, 8193, 700, 20, 5, 6):
            orders.append((distance, 7))
            whole += bytes(whole[len(whole) - distance :][:7]) if distance >= 7 else (bytes(whole[-distance:]) * 2)[:7]
        files = {"one.bin": bytes(first), "two.bin": bytes(whole[9000:])}
        packed = {"one.bin": packed_old(first), "two.bin": packed_old(orders, False)}
        rared(self.work / "old.rar", files, packed=packed)
        self.assertIn("nothing lost", self.ask(self.work / "old.rar", "--unpack"))
        self.assertEqual(inside(self.out / "old"), files)

    def test_an_archive_is_not_written_over_by_what_is_in_it(self):
        """It lies in the folder where it is unpacked, and holds a file of its own name."""
        home = self.out / "a"
        home.mkdir(parents=True)
        archive = zipped(home / "a.zip", {"a.zip": b"another", "b.txt": b"new"})
        (home / "b.txt").write_bytes(b"old")
        first = archive.read_bytes()
        self.ask(archive, "--unpack", "--overwrite", code=1)
        self.assertEqual(inside(home), {"a.zip": first, "b.txt": b"old"})

    def test_an_archive_of_two_gigabytes_needs_little_memory(self):
        """Beside the program, as the usual place for such files can be on a small disk."""
        folder = tempfile.TemporaryDirectory(dir=self.program.parent)
        self.addCleanup(folder.cleanup)
        place, block, times = Path(folder.name), os.urandom(1 << 20), 2100
        if shutil.disk_usage(place).free < 8 << 30:
            self.skipTest("the disk is too full")
        with zipfile.ZipFile(place / "large.zip", "w", zipfile.ZIP_STORED) as archive:
            with archive.open("large.bin", "w", force_zip64=True) as into:
                for _ in range(times):
                    into.write(block)
        child = subprocess.Popen([self.program, place / "large.zip", place, "--unpack"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        told = child.communicate(timeout=HANGS_AFTER)[0]
        self.assertEqual(child.returncode, 0, told)
        self.assertLess(most_memory(child), 100 << 20)
        with (place / "large" / "large.bin").open("rb") as made:
            self.assertTrue(all(made.read(1 << 20) == block for _ in range(times)))
            self.assertEqual(made.read(1), b"")


if __name__ == "__main__":
    unittest.main()
