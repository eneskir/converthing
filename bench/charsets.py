"""Makes core/src/charsets.bin: what every byte, and every pair of bytes, means in the older ways to write letters.

Usage: python -X utf8 bench/charsets.py
"""
import zlib
from pathlib import Path

ONE_BYTE = ["cp1252", "cp1254", "cp1250", "cp1251", "cp1253", "cp1255", "cp1256", "cp1257", "cp1258", "cp874", "iso8859_2", "iso8859_5", "iso8859_7",
            "iso8859_15", "koi8_r", "koi8_u", "cp866", "cp857", "cp850", "cp852", "cp437", "mac_roman"]
TWO_BYTES = ["gbk", "cp950", "cp932", "cp949"]


def meant(data: bytes, name: str) -> int:
    """The number of the letter, or nothing where there is none or it is a control."""
    try:
        text = data.decode(name)
    except UnicodeDecodeError:
        return 0
    return ord(text) if len(text) == 1 and (ord(text) > 0x9F or ord(text) < 0x80) and ord(text) < 0x10000 else 0


def main() -> None:
    numbers = [meant(bytes([byte]), name) for name in ONE_BYTE for byte in range(0x80, 0x100)]
    numbers += [meant(bytes([lead, trail]), name) for name in TWO_BYTES for lead in range(0x81, 0xFF) for trail in range(0x40, 0xFF)]
    packed = zlib.compress(b"".join(number.to_bytes(2, "little") for number in numbers), 9)
    (Path(__file__).resolve().parent.parent / "core" / "src" / "charsets.bin").write_bytes(packed)
    print(len(numbers) * 2, len(packed))


if __name__ == "__main__":
    main()
