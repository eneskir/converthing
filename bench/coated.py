"""Makes core/src/coated.icc: how inks look on coated paper when a file does not say. The colours are measured from what PDFium draws,
smoothed into a small grid with a curve for each ink. Usage: coated.py <file> [side of the grid]"""

import itertools
import struct
import sys

import numpy as np
import pymupdf
import pypdfium2
import scipy.sparse as sparse
import scipy.sparse.linalg as solve
from scipy.optimize import least_squares

WHITE = np.array([0.9642, 1.0, 0.8249])
# So often the fit is made again.
TIMES = 30
# From the light of a screen to the space that profiles meet in.
LIGHTS = np.array([[0.4360747, 0.3850649, 0.1430804], [0.2225045, 0.7168786, 0.0606169], [0.0139322, 0.0971045, 0.7141733]])


def drawn(dots):
    """What PDFium shows for these inks, each a byte."""
    side = int(np.ceil(len(dots) ** 0.5))
    raw = np.zeros((side * side, 4), np.uint8)
    raw[: len(dots)] = dots
    file = pymupdf.open()
    page = file.new_page(width=side, height=side)
    picture, content = file.get_new_xref(), file.get_new_xref()
    file.update_object(picture, f"<</Type/XObject/Subtype/Image/Width {side}/Height {side}/BitsPerComponent 8/ColorSpace/DeviceCMYK>>")
    file.update_stream(picture, raw.tobytes(), new=True)
    file.update_object(content, "<<>>")
    file.update_stream(content, f"{side} 0 0 {side} 0 0 cm /P Do".encode(), new=True)
    page.set_contents(content)
    file.xref_set_key(page.xref, "Resources", f"<</XObject<</P {picture} 0 R>>>>")
    view = pypdfium2.PdfDocument(file.tobytes())[0].render(scale=1).to_pil().convert("RGB")
    return np.asarray(view).reshape(-1, 3)[: len(dots)] / 255


def lights(colours):
    return np.where(colours <= 0.04045, colours / 12.92, ((colours + 0.055) / 1.055) ** 2.4)


def lab(light):
    part = light @ LIGHTS.T / WHITE
    part = np.where(part > (6 / 29) ** 3, np.cbrt(part), part * 841 / 108 + 4 / 29)
    return np.stack([116 * part[:, 1] - 16, 500 * (part[:, 0] - part[:, 1]), 200 * (part[:, 1] - part[:, 2])], 1)


def unlab(colours):
    lightness = (colours[:, 0] + 16) / 116
    part = np.stack([lightness + colours[:, 1] / 500, lightness, lightness - colours[:, 2] / 200], 1)
    return np.where(part > 6 / 29, part**3, (part - 4 / 29) * 108 / 841) * WHITE @ np.linalg.inv(LIGHTS).T


def curved(inks, bends):
    return np.clip(inks + inks * (1 - inks) * (bends[0] + bends[1] * inks), 0, 1)


def fitted(inks, shown, side):
    wanted = lab(shown)
    powers = side ** np.array([3, 2, 1, 0])

    def grid(bends):
        place = curved(inks, bends.reshape(2, 4)) * (side - 1)
        first = np.minimum(place.astype(int), side - 2)
        rest = place - first
        rows, columns, shares = [], [], []
        for corner in itertools.product((0, 1), repeat=4):
            rows.append(np.arange(len(inks)))
            columns.append(((first + corner) * powers).sum(1))
            shares.append(np.where(corner, rest, 1 - rest).prod(1))
        mix = sparse.csr_matrix((np.concatenate(shares), (np.concatenate(rows), np.concatenate(columns))), (len(inks), side**4))
        return mix, solve.spsolve((mix.T @ mix + 1e-6 * sparse.eye(side**4)).tocsc(), mix.T @ wanted)

    def off(bends):
        mix, colours = grid(bends)
        return (mix @ colours - wanted).ravel()

    bends = least_squares(off, np.zeros(8), diff_step=0.02, max_nfev=12).x
    mix, colours = grid(bends)
    for _ in range(TIMES):
        # Where a light of the screen is out, the ink may be stronger than it can show.
        found = unlab(mix @ colours)
        beyond = (shown <= 0) & (found < 0) | (shown >= 1) & (found > 1)
        colours = solve.spsolve((mix.T @ mix + 1e-6 * sparse.eye(side**4)).tocsc(), mix.T @ lab(np.where(beyond, found, shown)))
    return bends.reshape(2, 4), colours


def file(bends, colours, side):
    steps = np.linspace(0, 1, 256)
    before = np.concatenate([curved(steps, bends[:, ink]) for ink in range(4)])
    # White is white, and no colour is outside of what can be written.
    colours = np.clip(colours, [0, -128, -128], [100, 127, 127])
    colours[0] = [100, 0, 0]
    grid = np.round((colours + [0, 128, 128]) * [652.8, 256, 256]).clip(0, 65535)
    table = b"mft2" + bytes(4) + bytes([4, 3, side, 0]) + struct.pack(">9i", *(65536 * np.eye(3)).ravel().astype(int)) + struct.pack(">2H", 256, 2)
    table += np.round(before * 65535).astype(">u2").tobytes() + grid.astype(">u2").tobytes() + np.array([0, 65535] * 3, ">u2").tobytes()
    name = b"Coated paper"
    parts = {
        b"desc": b"desc" + bytes(4) + struct.pack(">I", len(name) + 1) + name + bytes(1 + 4 + 4 + 2 + 1 + 67),
        b"cprt": b"text" + bytes(4) + b"No copyright, use freely" + bytes(1),
        b"wtpt": b"XYZ " + bytes(4) + struct.pack(">3i", *(int(round(part * 65536)) for part in WHITE)),
        b"A2B0": table,
    }
    at, places, bodies = 128 + 4 + 12 * len(parts), b"", b""
    for tag, body in parts.items():
        places += tag + struct.pack(">2I", at, len(body))
        body += bytes(-len(body) % 4)
        bodies += body
        at += len(body)
    # As from a scanner: Windows wants far more of the profile of a printer.
    head = struct.pack(">I4sI4s4s4s6H4s4sI4s4sQI3i4s", at, bytes(4), 0x02400000, b"scnr", b"CMYK", b"Lab ", 2026, 1, 1, 0, 0, 0, b"acsp", b"MSFT", 0, bytes(4), bytes(4), 0, 1, *(int(round(part * 65536)) for part in WHITE), bytes(4))
    return head.ljust(128, b"\0") + struct.pack(">I", len(parts)) + places + bodies


if __name__ == "__main__":
    side = int(sys.argv[2]) if len(sys.argv) > 2 else 7
    steps = np.array([0, 16, 32, 48, 64, 96, 128, 160, 192, 224, 255], np.uint8)
    inks = np.array(list(itertools.product(steps, repeat=4)), np.uint8)
    made = file(*fitted(inks / 255, lights(drawn(inks)), side), side)
    open(sys.argv[1], "wb").write(made)
    print(len(made), "bytes")
