"""Writes a HEIC the way phones do: a picture cut into tiles, turned by a property, with a colour profile and camera data.

The boxes follow ISO/IEC 23008-12 (HEIF) and 14496-12. FFmpeg with libx265 packs the tiles.
"""
import struct
import subprocess

import numpy as np

from patience import HANGS_AFTER

TILE = 512


def box(name, *parts):
    body = b"".join(parts)
    return struct.pack(">I4s", len(body) + 8, name) + body


def full(name, version, flags, *parts):
    return box(name, struct.pack(">I", version << 24 | flags), *parts)


def packed(tile):
    """One tile as HEVC: its parameter sets and its slices."""
    words = ["ffmpeg", "-v", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{TILE}x{TILE}", "-i", "-", "-vf", "scale=out_range=full:out_color_matrix=bt601",
             "-pix_fmt", "yuvj420p", "-c:v", "libx265", "-crf", "8", "-preset", "fast", "-x265-params", "log-level=none:info=0:keyint=1:range=full",
             "-f", "hevc", "-"]
    data = subprocess.run(words, input=tile.tobytes(), check=True, capture_output=True, timeout=HANGS_AFTER).stdout
    units = [unit.rstrip(b"\0") if i else unit for i, unit in enumerate(data.replace(b"\0\0\0\1", b"\0\0\1").split(b"\0\0\1")[1:])]
    kind = [unit[0] >> 1 & 63 for unit in units]
    sets = {k: unit for k, unit in zip(kind, units) if k in (32, 33, 34)}
    slices = b"".join(struct.pack(">I", len(unit)) + unit for k, unit in zip(kind, units) if k < 32)
    return sets, slices


def configuration(sets):
    profile = sets[33].replace(b"\0\0\3", b"\0\0")[3:15]
    head = b"\1" + profile + struct.pack(">HBBBBHB", 0xF000, 0xFC, 0xFD, 0xF8, 0xF8, 0, 0x0F)
    arrays = b"".join(struct.pack(">BHH", 0x80 | k, 1, len(sets[k])) + sets[k] for k in (32, 33, 34))
    return box(b"hvcC", head, bytes([3]), arrays)


def write_heic(path, picture, quarter_turns=0, profile=b"", camera=b""):
    """`picture` is height x width x 3 bytes; `quarter_turns` are counterclockwise, as the property counts them."""
    height, width = picture.shape[:2]
    rows, columns = -(-height // TILE), -(-width // TILE)
    canvas = np.pad(picture, ((0, rows * TILE - height), (0, columns * TILE - width), (0, 0)), mode="edge")
    tiles = [packed(canvas[y * TILE:(y + 1) * TILE, x * TILE:(x + 1) * TILE].copy()) for y in range(rows) for x in range(columns)]
    count = len(tiles)
    grid, exif = count + 1, count + 2
    pieces = [slices for _, slices in tiles] + ([struct.pack(">I", 6) + b"Exif\0\0" + camera] if camera else [])

    def entry(item, kind, hidden):
        return full(b"infe", 2, int(hidden), struct.pack(">HH4s", item, 0, kind), b"\0")

    items = [entry(n + 1, b"hvc1", True) for n in range(count)] + [entry(grid, b"grid", False)] + ([entry(exif, b"Exif", True)] if camera else [])
    links = [box(b"dimg", struct.pack(f">HH{count}H", grid, count, *range(1, count + 1)))]
    if camera:
        links.append(box(b"cdsc", struct.pack(">HHH", exif, 1, grid)))
    properties = [configuration(tiles[0][0]), full(b"ispe", 0, 0, struct.pack(">II", TILE, TILE)), full(b"ispe", 0, 0, struct.pack(">II", width, height)),
                  box(b"irot", bytes([quarter_turns % 4]))]
    if profile:
        properties.append(box(b"colr", b"prof", profile))
    shared = [5] if profile else []
    owned = [(n + 1, [0x81, 2, *shared]) for n in range(count)] + [(grid, [3, 0x84, *shared])]
    ipma = full(b"ipma", 0, 0, struct.pack(">I", len(owned)), *(struct.pack(">HB", item, len(own)) + bytes(own) for item, own in owned))
    recipe = struct.pack(">BBBBHH", 0, 0, rows - 1, columns - 1, width, height)

    def meta(start):
        places, at = [], start
        for item, piece in zip([*range(1, count + 1), exif], pieces):
            places.append(struct.pack(">HHHHII", item, 0, 0, 1, at, len(piece)))
            at += len(piece)
        places.append(struct.pack(">HHHHII", grid, 1, 0, 1, 0, len(recipe)))
        return full(b"meta", 0, 0, full(b"hdlr", 0, 0, bytes(4), b"pict", bytes(13)), full(b"pitm", 0, 0, struct.pack(">H", grid)),
                    full(b"iloc", 1, 0, struct.pack(">HH", 0x4400, len(places)), *places), full(b"iinf", 0, 0, struct.pack(">H", len(items)), *items),
                    full(b"iref", 0, 0, *links), box(b"iprp", box(b"ipco", *properties), ipma), box(b"idat", recipe))

    kind = box(b"ftyp", b"heic", bytes(4), b"mif1heic")
    data = box(b"mdat", *pieces)
    path.write_bytes(kind + meta(len(kind) + len(meta(0)) + 8) + data)
