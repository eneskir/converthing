"""Drawings that Windows itself records, as EMF and as WMF, and the way it shows them. Nothing appears on the screen."""

from __future__ import annotations

import ctypes
import struct
from collections.abc import Callable
from ctypes import wintypes

import numpy as np
from PIL import Image

WIDE, HIGH = 3000, 2000
MM = (90.0, 60.0)
PLAIN, FREE = 1, 8
COPY, AND, OR, INVERT = 0xCC0020, 0x8800C6, 0xEE0086, 0x660046

gdi = ctypes.WinDLL("gdi32", use_last_error=True)
user = ctypes.WinDLL("user32")
image = ctypes.WinDLL("msimg32")

for library, name, result, given in [
    (gdi, "CreateEnhMetaFileW", "P", "PPPP"), (gdi, "CloseEnhMetaFile", "P", "P"), (gdi, "GetEnhMetaFileBits", "I", "PIP"),
    (gdi, "PlayEnhMetaFile", "I", "PPP"), (gdi, "SetEnhMetaFileBits", "P", "IP"), (gdi, "DeleteEnhMetaFile", "I", "P"),
    (gdi, "CreateMetaFileW", "P", "P"), (gdi, "CloseMetaFile", "P", "P"), (gdi, "GetMetaFileBitsEx", "I", "PIP"),
    (gdi, "PlayMetaFile", "I", "PP"), (gdi, "SetMetaFileBitsEx", "P", "IP"), (gdi, "DeleteMetaFile", "I", "P"),
    (gdi, "CreateCompatibleDC", "P", "P"), (gdi, "DeleteDC", "I", "P"), (gdi, "SelectObject", "P", "PP"),
    (gdi, "DeleteObject", "I", "P"), (gdi, "GetStockObject", "P", "I"), (gdi, "GetDeviceCaps", "I", "PI"),
    (gdi, "CreateDIBSection", "P", "PPIPPI"), (gdi, "CreatePen", "P", "III"), (gdi, "ExtCreatePen", "P", "IIPIP"),
    (gdi, "CreateSolidBrush", "P", "I"), (gdi, "CreateHatchBrush", "P", "II"), (gdi, "CreateFontW", "P", "IIIIIIIIIIIIIP"),
    (gdi, "SetMapMode", "I", "PI"), (gdi, "SetWindowExtEx", "I", "PIIP"), (gdi, "SetWindowOrgEx", "I", "PIIP"),
    (gdi, "SetViewportExtEx", "I", "PIIP"), (gdi, "SetWorldTransform", "I", "PP"), (gdi, "SetGraphicsMode", "I", "PI"),
    (gdi, "MoveToEx", "I", "PIIP"), (gdi, "LineTo", "I", "PII"), (gdi, "Rectangle", "I", "PIIII"),
    (gdi, "Ellipse", "I", "PIIII"), (gdi, "RoundRect", "I", "PIIIIII"), (gdi, "Arc", "I", "PIIIIIIII"),
    (gdi, "Pie", "I", "PIIIIIIII"), (gdi, "Chord", "I", "PIIIIIIII"), (gdi, "ArcTo", "I", "PIIIIIIII"),
    (gdi, "AngleArc", "I", "PIIIFF"), (gdi, "SetArcDirection", "I", "PI"), (gdi, "Polygon", "I", "PPI"),
    (gdi, "Polyline", "I", "PPI"), (gdi, "PolyBezier", "I", "PPI"), (gdi, "PolyBezierTo", "I", "PPI"),
    (gdi, "PolyPolygon", "I", "PPPI"), (gdi, "SetPolyFillMode", "I", "PI"), (gdi, "SaveDC", "I", "P"),
    (gdi, "RestoreDC", "I", "PI"), (gdi, "IntersectClipRect", "I", "PIIII"), (gdi, "ExcludeClipRect", "I", "PIIII"),
    (gdi, "SelectClipPath", "I", "PI"), (gdi, "BeginPath", "I", "P"), (gdi, "EndPath", "I", "P"),
    (gdi, "CloseFigure", "I", "P"), (gdi, "StrokeAndFillPath", "I", "P"), (gdi, "FillPath", "I", "P"),
    (gdi, "SetBkMode", "I", "PI"), (gdi, "SetBkColor", "I", "PI"), (gdi, "SetTextColor", "I", "PI"),
    (gdi, "SetTextAlign", "I", "PI"), (gdi, "ExtTextOutW", "I", "PIIIPPIP"), (gdi, "TextOutW", "I", "PIIPI"),
    (gdi, "SetROP2", "I", "PI"), (gdi, "PatBlt", "I", "PIIIII"), (gdi, "SetStretchBltMode", "I", "PI"),
    (gdi, "StretchDIBits", "I", "PIIIIIIIIPPII"), (gdi, "GdiFlush", "I", ""),
    (image, "GradientFill", "I", "PPIPII"), (image, "AlphaBlend", "I", "PIIIIPIIIII"), (user, "FillRect", "I", "PPP"),
]:
    call = getattr(library, name)
    kinds = {"P": ctypes.c_void_p, "I": ctypes.c_int64 if ctypes.sizeof(ctypes.c_int) == 8 else ctypes.c_int, "F": ctypes.c_float}
    call.restype = kinds[result]
    call.argtypes = [kinds[one] for one in given]


def tone(red: int, green: int, blue: int) -> int:
    return red | green << 8 | blue << 16


def whole(*numbers: int):
    return (ctypes.c_int32 * len(numbers))(*numbers)


def dib(dots: np.ndarray, depth: int = 24) -> tuple[bytes, bytes]:
    """The head and the dots of a picture, from below as Windows has it."""
    high, wide = dots.shape[:2]
    if depth == 32:
        body = dots[::-1, :, [2, 1, 0, 3]].tobytes()
    else:
        row = np.zeros((high, -(-wide * 3 // 4) * 4), np.uint8)
        row[:, : wide * 3] = dots[::-1, :, [2, 1, 0]].reshape(high, -1)
        body = row.tobytes()
    return struct.pack("<IiiHHIIiiII", 40, wide, high, 1, depth, 0, 0, 0, 0, 0, 0), body


class Pen:
    """Draws into anything that Windows draws into."""

    def __init__(self, dc: int):
        self.dc = dc
        self.made: list[int] = []

    def __getattr__(self, name: str):
        library = image if name in ("GradientFill", "AlphaBlend") else user if name == "FillRect" else gdi
        return lambda *given: getattr(library, name)(self.dc, *given)

    def hold(self, thing: int) -> int:
        assert thing, "Windows made nothing"
        self.made.append(thing)
        gdi.SelectObject(self.dc, thing)
        return thing

    def line(self, width: int, color: int, style: int = 0) -> None:
        self.hold(gdi.CreatePen(style, width, color))

    def wide_line(self, width: int, color: int, style: int) -> None:
        self.hold(gdi.ExtCreatePen(0x10000 | style, width, struct.pack("<IIQ", 0, color, 0), 0, None))

    def no_line(self) -> None:
        gdi.SelectObject(self.dc, gdi.GetStockObject(8))

    def area(self, color: int) -> None:
        self.hold(gdi.CreateSolidBrush(color))

    def no_area(self) -> None:
        gdi.SelectObject(self.dc, gdi.GetStockObject(5))

    def letters(self, name: str, size: int, turn: int = 0, weight: int = 400, italic: int = 0, underline: int = 0, charset: int = 162) -> None:
        self.hold(gdi.CreateFontW(-size, 0, turn, turn, weight, italic, underline, 0, charset, 0, 0, 0, 0, ctypes.c_wchar_p(name)))

    def text(self, x: int, y: int, words: str) -> None:
        self.TextOutW(x, y, ctypes.c_wchar_p(words), len(words))

    def points(self, name: str, *numbers: int) -> None:
        getattr(self, name)(whole(*numbers), len(numbers) // 2)

    def picture(self, dots: np.ndarray, x: int, y: int, wide: int, high: int, how: int = COPY) -> None:
        head, body = dib(dots)
        self.StretchDIBits(x, y, wide, high, 0, 0, dots.shape[1], dots.shape[0], body, head, 0, how)

    def done(self) -> None:
        for stock in (7, 5, 13):
            gdi.SelectObject(self.dc, gdi.GetStockObject(stock))
        for thing in self.made:
            gdi.DeleteObject(thing)


Scene = Callable[[Pen], None]


def fitted(pen: Pen, wide: int, high: int) -> None:
    pen.SetMapMode(FREE)
    pen.SetWindowExtEx(WIDE, HIGH, None)
    pen.SetViewportExtEx(wide, high, None)


def emf(scene: Scene) -> bytes:
    dc = gdi.CreateEnhMetaFileW(None, None, whole(0, 0, int(MM[0] * 100), int(MM[1] * 100)), None)
    assert dc
    caps = {name: gdi.GetDeviceCaps(dc, number) for name, number in (("wide_mm", 4), ("high_mm", 6), ("wide", 8), ("high", 10))}
    pen = Pen(dc)
    fitted(pen, round(MM[0] / caps["wide_mm"] * caps["wide"]), round(MM[1] / caps["high_mm"] * caps["high"]))
    scene(pen)
    file = gdi.CloseEnhMetaFile(dc)
    pen.done()
    size = gdi.GetEnhMetaFileBits(file, 0, None)
    out = ctypes.create_string_buffer(size)
    gdi.GetEnhMetaFileBits(file, size, out)
    gdi.DeleteEnhMetaFile(file)
    return out.raw


def wmf(scene: Scene, is_placed: bool = True) -> bytes:
    dc = gdi.CreateMetaFileW(None)
    assert dc
    pen = Pen(dc)
    pen.SetMapMode(FREE)
    pen.SetWindowOrgEx(0, 0, None)
    pen.SetWindowExtEx(WIDE, HIGH, None)
    scene(pen)
    file = gdi.CloseMetaFile(dc)
    pen.done()
    size = gdi.GetMetaFileBitsEx(file, 0, None)
    out = ctypes.create_string_buffer(size)
    gdi.GetMetaFileBitsEx(file, size, out)
    gdi.DeleteMetaFile(file)
    if not is_placed:
        return out.raw
    head = struct.pack("<IHhhhhHI", 0x9AC6CDD7, 0, 0, 0, WIDE, HIGH, round(WIDE / MM[0] * 25.4), 0)
    total = 0
    for word in struct.unpack("<10H", head):
        total ^= word
    return head + struct.pack("<H", total) + out.raw


def shown(data: bytes, wide: int, finer: int = 4) -> np.ndarray:
    """The drawing as Windows shows it, `wide` dots across. It knows no half dots, so it is drawn larger first."""
    high = round(wide * HIGH / WIDE)
    size = (wide * finer, high * finer)
    dc = gdi.CreateCompatibleDC(None)
    head = struct.pack("<IiiHHIIiiII", 40, size[0], -size[1], 1, 32, 0, 0, 0, 0, 0, 0)
    bits = ctypes.c_void_p()
    dots = gdi.CreateDIBSection(dc, head, 0, ctypes.byref(bits), None, 0)
    assert dots
    before = gdi.SelectObject(dc, dots)
    user.FillRect(dc, whole(0, 0, *size), gdi.GetStockObject(0))
    if data[:4] == b"\x01\0\0\0":
        file = gdi.SetEnhMetaFileBits(len(data), data)
        assert file
        # The right and the lower edge belong to what is shown.
        gdi.PlayEnhMetaFile(dc, file, whole(0, 0, size[0] - 1, size[1] - 1))
        gdi.DeleteEnhMetaFile(file)
    else:
        plain = data[22:] if data[:4] == b"\xD7\xCD\xC6\x9A" else data
        file = gdi.SetMetaFileBitsEx(len(plain), plain)
        assert file
        fitted(Pen(dc), *size)
        gdi.PlayMetaFile(dc, file)
        gdi.DeleteMetaFile(file)
    gdi.GdiFlush()
    out = np.frombuffer(ctypes.string_at(bits, size[0] * size[1] * 4), np.uint8).reshape(size[1], size[0], 4)[:, :, [2, 1, 0]].copy()
    gdi.SelectObject(dc, before)
    gdi.DeleteObject(dots)
    gdi.DeleteDC(dc)
    return np.asarray(Image.fromarray(out).resize((wide, high), Image.Resampling.BOX))


RED, GREEN, BLUE, GOLD, NIGHT = tone(210, 40, 30), tone(20, 140, 70), tone(30, 80, 200), tone(255, 200, 40), tone(20, 20, 40)


def shapes(pen: Pen) -> None:
    pen.line(20, NIGHT)
    pen.area(RED)
    pen.Rectangle(100, 100, 700, 500)
    pen.area(GOLD)
    pen.Ellipse(800, 100, 1500, 500)
    pen.area(GREEN)
    pen.RoundRect(1600, 100, 2300, 500, 200, 160)
    pen.no_line()
    pen.points("Polygon", 2400, 500, 2650, 100, 2900, 500)
    pen.line(30, BLUE)
    pen.no_area()
    pen.points("Polyline", 100, 700, 400, 900, 700, 650, 1000, 900)
    pen.area(tone(180, 220, 255))
    pen.Pie(1100, 650, 1700, 1250, 1700, 950, 1400, 650)
    pen.Chord(1800, 650, 2400, 1250, 2400, 1100, 1900, 700)
    pen.Arc(2450, 650, 2900, 1250, 2500, 700, 2700, 1250)
    pen.area(RED)
    star = (400, 1100, 560, 1650, 130, 1310, 670, 1310, 240, 1650)
    pen.points("Polygon", *star)
    pen.SetPolyFillMode(2)
    pen.points("Polygon", *(number + (700 if at % 2 == 0 else 200) for at, number in enumerate(star)))
    pen.PolyPolygon(whole(1900, 1400, 2800, 1400, 2800, 1900, 1900, 1900, 2100, 1500, 2100, 1800, 2600, 1800, 2600, 1500), whole(4, 4), 2)


def lines(pen: Pen) -> None:
    for at, (style, color) in enumerate([(0x000, RED), (0x100, GREEN), (0x200, BLUE)]):
        pen.wide_line(70, color, style | 0x2000 if at == 2 else style | at << 12)
        pen.points("Polyline", 200, 300 + at * 400, 900, 150 + at * 400, 900, 400 + at * 400)
    for at, style in enumerate((1, 2, 3, 4)):
        pen.wide_line(36, NIGHT, style | 0x200)
        pen.MoveToEx(1200, 200 + at * 150, None)
        pen.LineTo(2800, 200 + at * 150)
    pen.line(40, RED)
    pen.MoveToEx(1200, 1000, None)
    for x, y in ((1500, 1400), (1800, 1000), (2100, 1400), (2400, 1000)):
        pen.LineTo(x, y)
    pen.points("PolyBezier", 1200, 1700, 1600, 1300, 2000, 2100, 2800, 1600)


def paths(pen: Pen) -> None:
    pen.line(24, NIGHT)
    pen.area(GOLD)
    pen.BeginPath()
    pen.MoveToEx(200, 800, None)
    pen.points("PolyBezierTo", 200, 200, 1000, 200, 1000, 800)
    pen.LineTo(600, 1200)
    pen.CloseFigure()
    pen.MoveToEx(500, 600, None)
    pen.LineTo(700, 600)
    pen.LineTo(600, 800)
    pen.CloseFigure()
    pen.EndPath()
    pen.StrokeAndFillPath()
    pen.SaveDC()
    pen.BeginPath()
    pen.Ellipse(1200, 200, 2000, 1000)
    pen.EndPath()
    pen.SelectClipPath(5)
    pen.no_line()
    for at in range(8):
        pen.area((RED, BLUE)[at % 2])
        pen.Rectangle(1200 + at * 100, 100, 1300 + at * 100, 1100)
    pen.RestoreDC(-1)
    pen.SaveDC()
    pen.IntersectClipRect(2200, 200, 2800, 900)
    pen.ExcludeClipRect(2400, 400, 2600, 700)
    pen.area(GREEN)
    pen.Ellipse(2100, 100, 2900, 1000)
    pen.RestoreDC(-1)
    pen.line(30, BLUE)
    pen.MoveToEx(200, 1600, None)
    pen.AngleArc(700, 1600, 300, 180.0, -270.0)
    pen.SetArcDirection(2)
    pen.ArcTo(1200, 1300, 1900, 1900, 1200, 1600, 1900, 1600)
    pen.LineTo(2200, 1900)
    pen.SetGraphicsMode(2)
    pen.SetWorldTransform(struct.pack("<6f", 0.866, 0.5, -0.5, 0.866, 2450, 1250))
    pen.area(RED)
    pen.Rectangle(0, 0, 400, 250)


def words(pen: Pen) -> None:
    pen.SetBkMode(1)
    pen.SetTextColor(NIGHT)
    pen.letters("Arial", 200)
    pen.text(100, 80, "Çığ düştü, 12.30")
    pen.SetTextColor(RED)
    pen.letters("Times New Roman", 180, weight=700, italic=1)
    pen.text(100, 380, "Bold and slanted")
    pen.SetTextAlign(24 | 6)
    pen.letters("Georgia", 160, underline=1)
    pen.text(1500, 860, "In the middle")
    pen.SetTextAlign(24 | 2)
    pen.SetTextColor(BLUE)
    pen.letters("Verdana", 120)
    pen.text(2900, 1050, "To the right")
    pen.SetTextAlign(24)
    pen.letters("Arial", 140, turn=300)
    pen.text(200, 1850, "Going up")
    pen.letters("Arial", 140)
    wide = "Wide letters"
    pen.ExtTextOutW(1200, 1300, 0, None, ctypes.c_wchar_p(wide), len(wide), whole(*[125] * len(wide)))
    pen.SetBkMode(2)
    pen.SetBkColor(GOLD)
    pen.text(1200, 1550, "On a ground")
    pen.SetBkMode(1)
    pen.ExtTextOutW(1200, 1800, 4, whole(1200, 1650, 1700, 1900), ctypes.c_wchar_p("Cut off here"), 12, None)


def dots() -> np.ndarray:
    across, down = np.meshgrid(np.arange(60), np.arange(40))
    return np.stack([across * 4, down * 6, np.full_like(across, 120)], axis=-1).astype(np.uint8)


def pictures(pen: Pen) -> None:
    pen.SetStretchBltMode(3)
    pen.picture(dots(), 100, 100, 1200, 800)
    pen.no_line()
    pen.area(GOLD)
    pen.Rectangle(1400, 100, 2900, 900)
    # The one cuts out what the other shows.
    across, down = np.meshgrid(np.arange(60), np.arange(40))
    is_in = ((across - 30) / 28) ** 2 + ((down - 20) / 18) ** 2 < 1
    mask = np.where(is_in[..., None], 0, 255).astype(np.uint8).repeat(3, axis=2)
    pen.picture(mask, 1500, 150, 1200, 700, AND)
    pen.picture(np.where(is_in[..., None], dots(), 0).astype(np.uint8), 1500, 150, 1200, 700, OR)
    pen.picture(dots(), 1300, 1000, -1200, 800)
    pen.area(BLUE)
    pen.PatBlt(1400, 1000, 700, 800, 0xF00021)
    pen.PatBlt(1600, 1200, 300, 400, 0xFF0062)
    # The other order: white first where the picture will stand.
    pen.PatBlt(2200, 1000, 700, 800, 0xF00021)
    pen.picture(255 - mask, 2250, 1100, 600, 500, OR)
    pen.picture(np.where(is_in[..., None], dots(), 255).astype(np.uint8), 2250, 1100, 600, 500, AND)


def fills(pen: Pen) -> None:
    corner = "<iiHHHH"
    for at, (mode, first, last) in enumerate([(0, (255, 0, 0), (0, 0, 255)), (1, (255, 220, 0), (0, 120, 60))]):
        left = 100 + at * 1000
        both = struct.pack(corner, left, 100, *(part << 8 for part in first), 0)
        both += struct.pack(corner, left + 900, 900, *(part << 8 for part in last), 0)
        pen.GradientFill(both, 2, whole(0, 1), 1, mode)
    pen.no_line()
    pen.area(GOLD)
    pen.Rectangle(100, 1000, 1000, 1800)
    pen.SetROP2(9)
    pen.area(tone(120, 200, 255))
    pen.Rectangle(500, 1200, 1500, 1600)


SCENES = {"shapes": shapes, "lines": lines, "paths": paths, "words": words, "pictures": pictures, "fills": fills}
# What the older form has no records for.
ONLY_NEW = {"paths", "fills", "lines"}
