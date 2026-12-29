"""Writes `core/src/font/brotli.bin`: what the standard for Brotli (RFC 7932) prints in its appendices, the words that every
reader knows and the changes that are made to them. They are taken out of the Python module `brotli`, and checked by the sum
that the standard gives.

Usage: python -X utf8 bench/brotli_make.py core/src/font/brotli.bin
"""
import sys
import zlib
from pathlib import Path

import _brotli

WORDS, SUM = 122784, 0x5136CB04
CHANGES = 121


def main() -> None:
    data = Path(_brotli.__file__).read_bytes()
    begin = data.find(b"timedownlifeleftback")
    words = data[begin:begin + WORDS]
    assert zlib.crc32(words) == SUM
    # What stands before and behind the words: each with its length before it.
    at = data.find(b"\x01 \x02, \x08 of the \x04 of ")
    pieces = []
    while len(pieces) < 50:
        pieces.append(data[at + 1:at + 1 + data[at]])
        at += 1 + data[at]
    # Which piece stands before, what is done to the word, and which piece stands behind.
    at = data.find(bytes([49, 0, 49, 49, 0, 0, 0, 0, 0, 49, 12, 49]))
    changes = [data[at + i * 3:at + i * 3 + 3] for i in range(CHANGES)]
    text = b"".join(bytes([len(pieces[a])]) + pieces[a] + bytes([kind, len(pieces[b])]) + pieces[b] for a, kind, b in changes)
    packer = zlib.compressobj(9, zlib.DEFLATED, -15)
    Path(sys.argv[1]).write_bytes(packer.compress(words + text) + packer.flush())
    for number, (a, kind, b) in enumerate(changes):
        print(number, pieces[a], kind, pieces[b])


if __name__ == "__main__":
    main()
