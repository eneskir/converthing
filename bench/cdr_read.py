"""Read the chunk tree of a CDR file of version 16 or later. Used to check the CDR writer, so it shares no code with it.

Usage: python -I -X utf8 cdr_read.py <file.cdr> [--bytes N] [--find NAME]
Every payload is bounds-checked: a record that points outside its data file raises CdrError.
"""

import argparse
import struct
import sys
import zipfile
from dataclasses import dataclass, field
from pathlib import Path

INLINE = 0xFFFFFFFF


class CdrError(ValueError):
    pass


@dataclass
class Chunk:
    name: str
    data: bytes = b""
    children: list["Chunk"] = field(default_factory=list)
    is_list: bool = False
    stream: int | None = None
    offset: int | None = None

    def walk(self):
        yield self
        for child in self.children:
            yield from child.walk()

    def all(self, name):
        return [c for c in self.walk() if c.name == name]

    def child(self, name):
        found = [c for c in self.children if c.name == name]
        return found[0] if found else None


class Package:
    def __init__(self, path):
        self.zip = zipfile.ZipFile(path)
        names = self.zip.namelist()
        if "content/root.dat" not in names:
            raise CdrError("no content/root.dat: not version 16 or later")
        listing = self.zip.read("content/dataFileList.dat").decode("utf-8")
        self.stream_names = [line for line in listing.replace("\r", "\n").split("\n") if line]
        self.streams = [self.zip.read(f"content/data/{name}") for name in self.stream_names]
        root = self.zip.read("content/root.dat")
        if root[:4] != b"RIFF" or root[8:11] != b"CDR":
            raise CdrError("root.dat is not a CDR stream")
        size = struct.unpack_from("<I", root, 4)[0]
        if size + 8 != len(root):
            raise CdrError(f"RIFF size {size} does not match {len(root)} bytes")
        self.form = root[8:12].decode("latin-1")
        self.root = Chunk(self.form, children=self._chunks(root, 12, len(root)), is_list=True)

    def _payload(self, record, what):
        stream, length, offset, _ = struct.unpack("<4I", record)
        if stream == INLINE:
            if length > 8:
                raise CdrError(f"{what}: {length} bytes cannot be inline")
            return record[8 : 8 + length], None, None
        if stream >= len(self.streams):
            raise CdrError(f"{what}: data file {stream} is not listed")
        data = self.streams[stream]
        if offset + length > len(data):
            raise CdrError(f"{what}: {offset}+{length} is outside {self.stream_names[stream]} ({len(data)} bytes)")
        return data[offset : offset + length], stream, offset

    def _chunks(self, data, at, end):
        out = []
        while at < end:
            if at + 8 > end:
                raise CdrError(f"{end - at} stray bytes at the end of a list")
            name = data[at : at + 4].decode("latin-1")
            size = struct.unpack_from("<I", data, at + 4)[0]
            body = at + 8
            if body + size > end:
                raise CdrError(f"{name!r} at {at} runs past its list")
            if name == "LIST":
                if size == 16 and not data[body : body + 4].isalpha():
                    moved, stream, offset = self._payload(data[body : body + 16], "LIST")
                    form = moved[:4].decode("latin-1")
                    out.append(Chunk(form, children=self._chunks(moved, 4, len(moved)), is_list=True, stream=stream, offset=offset))
                else:
                    form = data[body : body + 4].decode("latin-1")
                    out.append(Chunk(form, children=self._chunks(data, body + 4, body + size), is_list=True))
            elif size == 16:
                payload, stream, offset = self._payload(data[body : body + 16], name)
                out.append(Chunk(name, payload, stream=stream, offset=offset))
            else:
                out.append(Chunk(name, data[body : body + size]))
            at = body + size + (size & 1)
        return out


def loda(data):
    """The arguments of an object record: (object kind, {type: bytes})."""
    length, count, offsets_at, types_at, kind = struct.unpack_from("<5I", data)
    if length > len(data):
        raise CdrError(f"loda says {length} bytes, holds {len(data)}")
    offsets = struct.unpack_from(f"<{count + 1}I", data, offsets_at)
    types = struct.unpack_from(f"<{count}I", data, types_at)[::-1]
    out = {}
    for i, kind_of in enumerate(types):
        if not offsets[i] <= offsets[i + 1] <= length:
            raise CdrError(f"loda argument {kind_of} has bad bounds")
        out[kind_of] = data[offsets[i] : offsets[i + 1]]
    return kind, out


def show(chunk, limit, depth=0, out=sys.stdout):
    pad = "  " * depth
    if chunk.is_list:
        print(f"{pad}LIST {chunk.name}", file=out)
        for child in chunk.children:
            show(child, limit, depth + 1, out)
        return
    print(f"{pad}{chunk.name!r} {len(chunk.data)} @{chunk.stream}:{chunk.offset} {chunk.data[:limit].hex(' ', 4)}", file=out)
    if chunk.name == "loda":
        kind, args = loda(chunk.data)
        print(f"{pad}  kind {kind}", file=out)
        for name, value in args.items():
            text = value[8:].decode("utf-8", "replace") if name == 201 else value[:limit].hex(" ", 4)
            print(f"{pad}  arg {name} ({len(value)}) {text}", file=out)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("file", type=Path)
    parser.add_argument("--bytes", type=int, default=48)
    parser.add_argument("--find", help="show only the lists and chunks of this name")
    options = parser.parse_args()
    package = Package(options.file)
    print(package.form, package.stream_names)
    for chunk in package.root.all(options.find) if options.find else [package.root]:
        show(chunk, options.bytes)


if __name__ == "__main__":
    main()
