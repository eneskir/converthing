"""SVG drawings look as in a browser once they became a picture, a PDF or a file for CorelDRAW."""

from __future__ import annotations

import base64
import gzip
import io
import os
import re
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

import cv2
import numpy as np
import pymupdf
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

BROWSER = Path("C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe")
WIDTH, HEIGHT = 300, 200
# Dots of the picture for each of the drawing when both are compared.
SCALE = 2
KEEP = os.environ.get("KEEP_DRAWINGS")


def small_picture() -> str:
    across, down = np.meshgrid(np.arange(40), np.arange(24))
    dots = np.stack([across * 6, down * 10, np.full_like(across, 90), np.where(across < 30, 255, 90)], axis=-1).astype(np.uint8)
    out = io.BytesIO()
    Image.fromarray(dots, "RGBA").save(out, "png")
    return "data:image/png;base64," + base64.b64encode(out.getvalue()).decode()


STAR = "M150 20 L180 110 L265 110 L195 160 L222 185 L150 170 L78 185 L105 160 L35 110 L120 110 Z"

# What stands between the first and the last word of a drawing of 300 by 200.
DRAWINGS = {
    "paths": '<path d="M20 20h60v40h-60zM30 30v20h40v-20z" fill="#c33"/><path d="M100 20c40 0 40 60 0 60s-40-20 0-60" fill="none" '
    'stroke="#06c" stroke-width="5"/><path d="M160 60q20-60 40 0t40 0T290 40" fill="none" stroke="#393" stroke-width="3"/>'
    '<path d="M30 150a40 25 30 1 0 60-20A20 20 0 0 1 60 100z" fill="#fc0" stroke="#333"/><path d="M120 120l50 0 0 50-50 0z m10 10l0 30 30 0 0-30z" '
    'fill-rule="evenodd" fill="#80c"/><path d="M200 110l40 60-80-20 80-20-40 60z" fill="teal"/>',
    "shapes": '<rect x="10" y="10" width="80" height="50" rx="12" fill="tomato"/><rect x="100" y="10" width="80" height="50" rx="90" ry="10" '
    'fill="none" stroke="#000" stroke-width="4"/><circle cx="230" cy="40" r="28" fill="rgb(20 120 200 / 60%)"/><ellipse cx="60" cy="120" '
    'rx="45" ry="25" fill="hsl(120,60%,40%)"/><line x1="120" y1="90" x2="190" y2="160" stroke="#a0a" stroke-width="8" stroke-linecap="round"/>'
    '<polyline points="200,100 230,150 250,100 280,150" fill="none" stroke="navy" stroke-width="6" stroke-linejoin="round"/>'
    '<polygon points="130,180 170,180 150,150" fill="orange" stroke="brown" stroke-width="3" stroke-linejoin="bevel"/>',
    "lines": '<g fill="none" stroke="#222" stroke-width="8"><path d="M20 20h100" stroke-dasharray="20 10"/><path d="M20 45h100" '
    'stroke-dasharray="1 14" stroke-linecap="round"/><path d="M20 70h100" stroke-dasharray="20 5 5" stroke-dashoffset="12"/>'
    '<path d="M160 90l30-60 30 60" stroke-miterlimit="2"/><path d="M230 90l25-60 25 60"/><path d="M30 120l60 50 60-50" stroke-linejoin="round" '
    'stroke-linecap="square" stroke-opacity=".4"/></g><rect x="180" y="120" width="80" height="50" fill="#fc0" stroke="#06c" '
    'stroke-width="12" paint-order="stroke"/>',
    "moves": '<g transform="translate(150 100)"><rect x="-20" y="-20" width="40" height="40" fill="#ccc"/><g transform="rotate(30) scale(1.5,.7)">'
    '<rect x="-30" y="-30" width="60" height="60" fill="none" stroke="red" stroke-width="3"/></g><g transform="skewX(20) translate(60,-40)">'
    '<rect width="40" height="40" fill="green" opacity=".5"/></g></g><rect x="20" y="20" width="40" height="40" fill="blue" '
    'transform="rotate(45 40 40)"/><rect x="20" y="130" width="50" height="30" style="transform:rotate(20deg);transform-origin:45px 145px" fill="#a50"/>'
    '<path transform="matrix(.5 .2 -.3 .8 220 130)" d="M0 0h80v40H0z"/>',
    "straight gradients": '<defs><linearGradient id="a"><stop offset="0" stop-color="red"/><stop offset=".5" stop-color="gold"/><stop offset="1" '
    'stop-color="blue"/></linearGradient><linearGradient id="b" href="#a" x1="0" y1="0" x2="1" y2="1"/><linearGradient id="c" gradientUnits="userSpaceOnUse" '
    'x1="150" y1="0" x2="170" y2="10" spreadMethod="reflect"><stop stop-color="#036"/><stop offset="1" stop-color="#9cf"/></linearGradient>'
    '<linearGradient id="d" x2="30%" spreadMethod="repeat"><stop stop-color="#fff"/><stop offset="1" stop-color="#c00"/></linearGradient>'
    '<linearGradient id="e" gradientTransform="rotate(60)"><stop stop-color="#0a0"/><stop offset="1" stop-color="#0a0" stop-opacity="0"/></linearGradient></defs>'
    '<rect x="10" y="10" width="120" height="50" fill="url(#a)"/><rect x="10" y="70" width="120" height="50" fill="url(#b)"/>'
    '<rect x="150" y="10" width="130" height="50" fill="url(#c)"/><rect x="150" y="70" width="130" height="50" fill="url(#d)"/>'
    '<ellipse cx="70" cy="160" rx="60" ry="30" fill="url(#e)"/><path d="M160 160h110" stroke="url(#a)" stroke-width="20" transform="translate(0 .001) rotate(4 200 160)"/>',
    "round gradients": '<defs><radialGradient id="a"><stop stop-color="#fff"/><stop offset="1" stop-color="#06c"/></radialGradient>'
    '<radialGradient id="b" fx=".25" fy=".3" href="#a"/><radialGradient id="c" gradientUnits="userSpaceOnUse" cx="70" cy="150" r="14" spreadMethod="repeat">'
    '<stop stop-color="#fd0"/><stop offset="1" stop-color="#a00"/></radialGradient><radialGradient id="d" cx="0" cy="0" r="1" gradientUnits="userSpaceOnUse" '
    'gradientTransform="translate(220 150) rotate(30) scale(60 25)"><stop stop-color="#f0f"/><stop offset="1" stop-color="#0ff" stop-opacity="0"/></radialGradient></defs>'
    '<rect x="10" y="10" width="120" height="80" fill="url(#a)"/><circle cx="210" cy="50" r="42" fill="url(#b)"/><rect x="10" y="110" width="120" '
    'height="80" fill="url(#c)"/><rect x="150" y="110" width="140" height="80" fill="url(#d)"/>',
    "patterns": '<defs><pattern id="a" width="20" height="20" patternUnits="userSpaceOnUse"><rect width="20" height="20" fill="#eee"/><circle cx="10" '
    'cy="10" r="6" fill="#c33"/></pattern><pattern id="b" width=".25" height=".25" patternTransform="rotate(20)"><path d="M0 0h8v8H0z" fill="#06c"/></pattern>'
    '<pattern id="c" width="16" height="16" patternUnits="userSpaceOnUse" viewBox="0 0 4 4" patternTransform="skewX(15)"><path d="M0 0L4 4M4 0L0 4" stroke="#080" '
    'stroke-width=".6"/></pattern></defs><rect x="10" y="10" width="120" height="80" fill="url(#a)"/><rect x="150" y="10" width="120" height="80" '
    'fill="url(#b)"/><ellipse cx="80" cy="145" rx="70" ry="40" fill="url(#c)" stroke="#000"/><path d="M170 150h100" stroke="url(#a)" stroke-width="40"/>',
    "cuts": f'<defs><clipPath id="a"><path d="{STAR}"/></clipPath><clipPath id="b" clipPathUnits="objectBoundingBox"><circle cx=".5" cy=".5" r=".5"/>'
    '</clipPath><clipPath id="c"><rect x="200" y="10" width="40" height="40"/><circle cx="250" cy="50" r="25"/></clipPath><clipPath id="d" clip-path="url(#a)">'
    '<rect x="100" y="60" width="100" height="100"/></clipPath></defs><rect width="300" height="200" fill="#cde" clip-path="url(#a)"/><rect x="10" '
    'y="10" width="80" height="50" fill="#c60" clip-path="url(#b)"/><rect x="190" width="100" height="90" fill="#393" clip-path="url(#c)"/>'
    '<g clip-path="url(#d)"><rect width="300" height="200" fill="#639"/></g>',
    "masks": '<defs><linearGradient id="g"><stop stop-color="#fff"/><stop offset="1" stop-color="#000"/></linearGradient><mask id="a"><rect x="10" y="10" '
    'width="130" height="80" fill="url(#g)"/></mask><mask id="b" maskContentUnits="objectBoundingBox"><rect width="1" height="1" fill="#fff"/><circle cx=".5" '
    'cy=".5" r=".3" fill="#000"/></mask><mask id="c" style="mask-type:alpha"><circle cx="75" cy="145" r="40" fill="#000" opacity=".7"/></mask></defs>'
    '<rect x="10" y="10" width="130" height="80" fill="#06c" mask="url(#a)"/><rect x="160" y="10" width="130" height="80" fill="#c30" mask="url(#b)"/>'
    '<g mask="url(#c)"><rect x="10" y="100" width="70" height="90" fill="#080"/><rect x="60" y="120" width="70" height="60" fill="#fa0"/></g>'
    '<g mask="url(#b)" opacity=".5"><rect x="170" y="110" width="100" height="80"/></g>',
    "mixing": '<rect width="300" height="200" fill="#fd6"/><g opacity=".5"><circle cx="60" cy="60" r="40" fill="red"/><circle cx="95" cy="60" r="40" '
    'fill="blue"/></g><circle cx="200" cy="60" r="40" fill="#08f" style="mix-blend-mode:multiply"/><circle cx="240" cy="60" r="40" fill="#f55" '
    'style="mix-blend-mode:screen"/><rect x="20" y="120" width="80" height="60" fill="#0aa" style="mix-blend-mode:difference"/><g '
    'style="isolation:isolate"><rect x="120" y="120" width="80" height="60" fill="#ccc"/><rect x="140" y="110" width="80" height="50" fill="#c0c" '
    'style="mix-blend-mode:darken"/></g><rect x="230" y="110" width="60" height="70" fill="green" stroke="#fff" stroke-width="16" opacity=".4"/>',
    "pairs": '<g font-family="Arial" font-size="40"><text x="10" y="60">AVATAR To Te</text>'
    '<text x="10" y="120" style="font-kerning:none">AVATAR To Te</text></g>',
    "text": '<text x="10" y="30" font-family="Arial" font-size="24">Plain <tspan fill="red" font-weight="bold">bold</tspan> <tspan font-style="italic" '
    'dy="6">low</tspan></text><text x="150" y="70" text-anchor="middle" font-family="Georgia, serif" font-size="20">Middle ğüşıöç İ</text><text x="290" y="100" '
    'text-anchor="end" font-family="Verdana" font-size="14" letter-spacing="3">spread out</text><text x="10 25 45 70" y="130 126 130 126" '
    'font-family="Arial" font-size="20" rotate="0 20 -20">each</text><text x="120" y="135" font-family="Times New Roman" font-size="24" fill="none" stroke="#06c">'
    'Lines</text><text x="190" y="135" font-family="Arial" font-size="18" text-decoration="underline">under</text><text x="10" y="180" font-family="Arial" '
    'font-size="20" textLength="180">stretched wide</text><text x="210" y="180" font-family="Courier New" font-size="16" xml:space="preserve">a  b</text>',
    "text on a line": '<defs><path id="p" d="M20 120C80 20 200 20 280 120"/></defs><use href="#p" fill="none" stroke="#ccc"/><text font-family="Arial" '
    'font-size="22" fill="#036"><textPath href="#p">Letters along a curve</textPath></text><text font-family="Arial" font-size="16"><textPath href="#p" '
    'startOffset="50%" text-anchor="middle"><tspan dy="22">middle below</tspan></textPath></text>'
    '<text x="150" y="180" font-family="Arial" font-size="22" text-anchor="middle">مرحبا שלום abc</text>',
    "used": '<defs><symbol id="s" viewBox="0 0 10 10"><path d="M0 0h10v10z" fill="currentColor"/></symbol><g id="g"><rect width="30" height="30"/>'
    '<circle cx="30" cy="30" r="12" fill="#fff" stroke="#000"/></g></defs><use href="#s" x="10" y="10" width="60" height="60" color="#c33"/><use '
    'xlink:href="#s" x="90" y="10" width="90" height="40" color="#06c"/><use href="#g" x="200" y="20" fill="#393"/><use href="#g" transform="translate(30 '
    '110) scale(1.6)" fill="#f90"/><svg x="150" y="100" width="120" height="80" viewBox="0 0 60 60" preserveAspectRatio="xMaxYMid meet"><rect width="60" '
    'height="60" fill="#cde"/><circle cx="30" cy="30" r="40" fill="none" stroke="#036" stroke-width="4"/></svg>',
    "signs": '<defs><marker id="a" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse"><path d="M0 0L10 '
    '5L0 10z" fill="context-stroke"/></marker><marker id="b" markerWidth="8" markerHeight="8" refX="4" refY="4"><circle cx="4" cy="4" r="3" fill="#c33"/>'
    '</marker><marker id="c" markerUnits="userSpaceOnUse" markerWidth="20" markerHeight="20" refX="10" refY="10" orient="45"><rect x="4" y="4" width="12" '
    'height="12" fill="none" stroke="#393" stroke-width="2"/></marker></defs><path d="M30 40H150" stroke="#06c" stroke-width="4" marker-end="url(#a)" '
    'marker-start="url(#a)"/><path d="M30 90L90 70L150 100L210 60" fill="none" stroke="#333" stroke-width="2" marker-start="url(#b)" marker-mid="url(#b)" '
    'marker-end="url(#a)"/><path d="M40 160C80 110 160 190 260 140" fill="none" stroke="#000" marker-start="url(#c)" marker-end="url(#c)"/>',
    "styles": '<style>.a{fill:#c60;stroke:#000}#x{fill:#06c!important}g > .b{fill:green}rect[data-k="1"]{opacity:.5}circle:first-child{fill:#f0f}'
    ':root{--c:#0aa}</style><rect class="a" x="10" y="10" width="60" height="40"/><rect id="x" class="a" x="90" y="10" width="60" height="40" fill="red"/>'
    '<g><circle cx="200" cy="30" r="20"/><circle class="b" cx="250" cy="30" r="20"/></g><rect data-k="1" x="10" y="80" width="60" height="40"/><rect x="90" '
    'y="80" width="60" height="40" style="fill:var(--c);stroke:rgba(0,0,0,.5);stroke-width:6px"/><rect x="180" y="80" width="25%" height="20%" fill="#888"/>'
    '<text x="10" y="170" style="font:italic bold 24px/1.2 Arial">short</text><g display="none"><rect width="300" height="200"/></g>',
    "pictures": f'<image x="10" y="10" width="120" height="72" href="{small_picture()}"/><image x="150" y="10" width="60" height="80" '
    f'preserveAspectRatio="xMidYMid slice" xlink:href="{small_picture()}"/><image x="230" y="10" width="60" height="80" href="{small_picture()}"/>'
    f'<image x="10" y="110" width="120" height="72" preserveAspectRatio="none" opacity=".5" href="{small_picture()}" transform="rotate(5 70 146)"/>'
    '<image x="160" y="110" width="100" height="70" href="data:image/svg+xml,%3Csvg xmlns=%22http://www.w3.org/2000/svg%22 viewBox=%220 0 10 7%22%3E'
    '%3Cellipse cx=%225%22 cy=%223.5%22 rx=%225%22 ry=%223.5%22 fill=%22%23093%22/%3E%3C/svg%3E"/>',
    "shadows": '<defs><filter id="a"><feDropShadow dx="4" dy="6" stdDeviation="4" flood-color="#036" flood-opacity=".7"/></filter><filter id="b" x="-20%" '
    'y="-20%" width="150%" height="150%"><feGaussianBlur in="SourceAlpha" stdDeviation="3"/><feOffset dx="5" dy="5" result="o"/><feMerge><feMergeNode in="o"/>'
    '<feMergeNode in="SourceGraphic"/></feMerge></filter><filter id="c"><feGaussianBlur stdDeviation="5 1"/></filter></defs><rect x="20" y="20" width="80" '
    'height="50" rx="8" fill="#fc0" filter="url(#a)"/><circle cx="180" cy="45" r="28" fill="#c33" filter="url(#b)"/><rect x="230" y="20" width="50" '
    'height="50" fill="#393" filter="url(#c)"/><text x="20" y="150" font-family="Arial" font-size="40" font-weight="bold" fill="#639" '
    'style="filter:drop-shadow(3px 3px 2px rgba(0,0,0,.5))">Shadow</text><rect x="210" y="110" width="60" height="60" fill="#06c" style="filter:blur(4px)"/>',
    "colour effects": '<defs><filter id="a"><feColorMatrix type="saturate" values=".2"/></filter><filter id="b"><feColorMatrix type="hueRotate" '
    'values="90"/></filter><filter id="c" color-interpolation-filters="sRGB"><feColorMatrix values="0 0 1 0 0 0 1 0 0 0 1 0 0 0 0 0 0 0 .6 0"/></filter>'
    '<filter id="d"><feComponentTransfer><feFuncR type="table" tableValues="1 0"/><feFuncG type="gamma" exponent="2"/><feFuncB type="discrete" '
    'tableValues="0 .5 1"/></feComponentTransfer></filter></defs><g id="k" stroke="none"><rect x="10" y="10" width="40" height="40" fill="#f40" filter="url(#a)"/>'
    '<rect x="60" y="10" width="40" height="40" fill="#f40" filter="url(#b)"/><rect x="110" y="10" width="40" height="40" fill="#f40" filter="url(#c)"/><rect '
    'x="160" y="10" width="40" height="40" fill="#4a9" filter="url(#d)"/><rect x="10" y="70" width="40" height="40" fill="#4a9" style="filter:grayscale(1)"/>'
    '<rect x="60" y="70" width="40" height="40" fill="#4a9" style="filter:sepia(80%)"/><rect x="110" y="70" width="40" height="40" fill="#4a9" '
    'style="filter:invert(1) opacity(.5)"/><rect x="160" y="70" width="40" height="40" fill="#4a9" style="filter:brightness(1.4) contrast(1.5)"/><rect x="210" '
    'y="70" width="40" height="40" fill="#4a9" style="filter:hue-rotate(120deg) saturate(2)"/></g>',
    "effects": '<defs><filter id="a"><feFlood flood-color="#fc0" result="f"/><feMorphology in="SourceAlpha" operator="dilate" radius="4" result="m"/>'
    '<feComposite in="f" in2="m" operator="in" result="o"/><feMerge><feMergeNode in="o"/><feMergeNode in="SourceGraphic"/></feMerge></filter><filter id="b" '
    'x="0" y="0" width="1" height="1"><feTurbulence baseFrequency=".05" numOctaves="3" seed="4"/></filter><filter id="c" x="0" y="0" width="1" height="1">'
    '<feTurbulence type="fractalNoise" baseFrequency=".03 .08" numOctaves="2"/><feColorMatrix values="1 0 0 0 0 0 1 0 0 0 0 0 1 0 0 0 0 0 0 1"/></filter>'
    '<filter id="d"><feOffset dx="10" dy="10" result="o"/><feBlend in="SourceGraphic" in2="o" mode="multiply"/></filter><filter id="e"><feMorphology '
    'operator="erode" radius="2"/></filter></defs><text x="10" y="50" font-family="Arial" font-size="36" font-weight="bold" fill="#036" filter="url(#a)">Edge</text>'
    '<rect x="130" y="10" width="70" height="70" filter="url(#b)"/><rect x="215" y="10" width="70" height="70" filter="url(#c)"/><rect x="20" y="100" '
    'width="60" height="60" fill="#8cf" filter="url(#d)"/><text x="120" y="160" font-family="Arial" font-size="50" font-weight="bold" filter="url(#e)">Thin</text>',
    "light": '<defs><filter id="a"><feGaussianBlur in="SourceAlpha" stdDeviation="4" result="b"/><feSpecularLighting in="b" surfaceScale="5" '
    'specularConstant=".8" specularExponent="20" lighting-color="#fff" result="s"><fePointLight x="-50" y="-100" z="200"/></feSpecularLighting><feComposite '
    'in="s" in2="SourceAlpha" operator="in" result="s"/><feComposite in="SourceGraphic" in2="s" operator="arithmetic" k1="0" k2="1" k3="1" k4="0"/></filter>'
    '<filter id="b"><feGaussianBlur in="SourceAlpha" stdDeviation="3"/><feDiffuseLighting surfaceScale="4" lighting-color="#fc8"><feDistantLight azimuth="225" '
    'elevation="50"/></feDiffuseLighting><feComposite in2="SourceAlpha" operator="in"/></filter></defs><rect x="20" y="30" width="110" height="60" rx="20" '
    'fill="#c22" filter="url(#a)"/><circle cx="210" cy="70" r="45" filter="url(#b)"/>',
    "labels": '<foreignObject x="10" y="10" width="130" height="60"><div xmlns="http://www.w3.org/1999/xhtml" style="font:16px Arial;text-align:center;color:#036">'
    'Two lines<br/><b>of a label</b></div></foreignObject><foreignObject x="150" y="10" width="120" height="80"><div xmlns="http://www.w3.org/1999/xhtml" '
    'style="font:14px/1.5 Arial">Words that have to be broken where the box ends</div></foreignObject>',
}


def whole(inside: str) -> str:
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{WIDTH}" height="{HEIGHT}" '
        f'viewBox="0 0 {WIDTH} {HEIGHT}">{inside}</svg>'
    )


def on_white(path: Path) -> np.ndarray:
    with Image.open(path) as picture:
        picture = picture.convert("RGBA")
        ground = Image.new("RGBA", picture.size, "white")
        dots = np.asarray(Image.alpha_composite(ground, picture).convert("RGB"))
    return cv2.resize(dots, (WIDTH * SCALE, HEIGHT * SCALE), interpolation=cv2.INTER_AREA)


def page(path: Path) -> np.ndarray:
    with pymupdf.open(path) as paper:
        dots = paper[0].get_pixmap(matrix=pymupdf.Matrix(8 / 0.75, 8 / 0.75), alpha=False)
    shown = np.frombuffer(dots.samples, np.uint8).reshape(dots.height, dots.width, 3)
    return cv2.resize(shown, (WIDTH * SCALE, HEIGHT * SCALE), interpolation=cv2.INTER_AREA)


def apart(one: np.ndarray, other: np.ndarray) -> tuple[float, float]:
    """The mean difference, and the largest once edges that lie a dot apart are soft."""
    soft = [cv2.GaussianBlur(dots.astype(np.float32), (0, 0), 2.5) for dots in (one, other)]
    return float(np.abs(one.astype(float) - other).mean()), float(np.abs(soft[0] - soft[1]).max())

# Each program sets letters on the dots in its own way.
LETTERS = {"text", "text on a line", "styles", "labels", "effects"}


class Drawings(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()
        cls.held = tempfile.TemporaryDirectory()
        cls.room = Path(KEEP) if KEEP else Path(cls.held.name)
        cls.room.mkdir(exist_ok=True)

    @classmethod
    def tearDownClass(cls) -> None:
        cls.held.cleanup()

    def convert(self, source: Path, ending: str, *more: str) -> tuple[Path, str]:
        folder = self.room / "made"
        command = [str(self.program), str(source), str(folder), "--to", ending, "--overwrite", *more]
        done = subprocess.run(command, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertNotEqual(done.returncode, PANIC, done.stderr)
        self.assertEqual(done.returncode, 0, done.stderr)
        return folder / f"{source.stem}.{ending}", done.stdout

    def draw(self, name: str, inside: str) -> Path:
        path = self.room / f"{name}.svg"
        path.write_text(whole(inside), encoding="utf-8")
        return path

    def seen(self, paths: list[Path]) -> list[np.ndarray]:
        """What a browser shows of each."""
        across = 5
        cells = "".join(f'<img src="{path.name.replace(" ", "%20")}" width={WIDTH} height={HEIGHT}>' for path in paths)
        look = f"body{{margin:0;width:{across * WIDTH}px;font-size:0;background:#fff}}"
        (self.room / "all.html").write_text(f"<!doctype html><meta charset=utf-8><style>{look}</style>{cells}", encoding="utf-8")
        shot = self.room / "all.png"
        rows = -(-len(paths) // across)
        subprocess.run([BROWSER, "--headless=new", "--disable-gpu", "--no-first-run", f"--user-data-dir={self.room / 'browser'}", "--hide-scrollbars",
                        f"--force-device-scale-factor={SCALE}", f"--window-size={across * WIDTH},{rows * HEIGHT + 200}", f"--screenshot={shot}",
                        (self.room / "all.html").as_uri()], capture_output=True, timeout=HANGS_AFTER)
        with Image.open(shot) as picture:
            dots = np.asarray(picture.convert("RGB"))
        wide, high = WIDTH * SCALE, HEIGHT * SCALE
        return [dots[at // across * high:][:high, at % across * wide:][:, :wide] for at in range(len(paths))]

    def test_drawings_look_as_in_a_browser(self) -> None:
        if not BROWSER.exists():
            self.skipTest("no browser is here")
        paths = [self.draw(name, inside) for name, inside in DRAWINGS.items()]
        for path, wanted in zip(paths, self.seen(paths), strict=True):
            for ending, show in (("png", on_white), ("pdf", page)):
                with self.subTest(f"{path.stem} {ending}"):
                    made, told = self.convert(path, ending)
                    found = show(made)
                    if KEEP:
                        both = np.concatenate([wanted, found, 255 - np.abs(wanted.astype(int) - found).astype(np.uint8)], axis=1)
                        Image.fromarray(both).save(self.room / f"{path.stem} {ending} both.png")
                    mean, most = apart(wanted, found)
                    # Browsers draw the edges of letters in a way of their own.
                    reach = 70 if path.stem in LETTERS else 45
                    self.assertTrue(mean < 2.5 and most < reach, f"{mean:.2f} {most:.0f}: {told}")

    def test_text_stays_text(self) -> None:
        made, _ = self.convert(self.draw("text", DRAWINGS["text"]), "pdf")
        with pymupdf.open(made) as paper:
            words = paper[0].get_text()
        # Letters that stand far apart are read as words of one letter.
        words += "".join(words.split())
        for word in ("Plain", "bold", "Middle ğüşıöç İ", "stretchedwide"):
            self.assertIn(word, words)

    def test_layers_stay_layers(self) -> None:
        path = self.room / "layers.svg"
        path.write_text(
            '<svg xmlns="http://www.w3.org/2000/svg" xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape" viewBox="0 0 100 100">'
            '<g inkscape:groupmode="layer" inkscape:label="Zemin"><rect width="100" height="100" fill="#eee"/></g>'
            '<g id="Üst_x0020_kat"><circle cx="50" cy="50" r="30"/></g><g id="off" style="display:none"><path d="M0 0h9v9z"/></g></svg>',
            encoding="utf-8",
        )
        made, _ = self.convert(path, "pdf")
        with pymupdf.open(made) as paper:
            hidden = paper.get_layer().get("off", [])
            layers = {layer["name"]: number not in hidden for number, layer in paper.get_ocgs().items()}
        self.assertEqual(layers, {"Zemin": True, "Üst kat": True, "off": False})

    def test_what_is_locked_stays_locked(self) -> None:
        path = self.room / "locked.svg"
        path.write_text(
            '<svg xmlns="http://www.w3.org/2000/svg" xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape" '
            'xmlns:sodipodi="http://sodipodi.sourceforge.net/DTD/sodipodi-0.dtd" viewBox="0 0 100 100"><g inkscape:groupmode="layer" inkscape:label="One">'
            '<rect sodipodi:insensitive="true" width="40" height="40" fill="#e00" stroke="#000"/><rect x="50" width="40" height="40" fill="#00e"/></g></svg>',
            encoding="utf-8",
        )
        made, _ = self.convert(path, "pdf")
        back, told = self.convert(made, "svg")
        self.assertNotIn("lock of", told)
        text = back.read_text(encoding="utf-8")
        locked = re.findall('<g[^>]*insensitive="true"[^>]*>(.*?)</g>', text, re.S)
        self.assertEqual(len(locked), 1, text)
        self.assertIn("#ee0000", locked[0])
        self.assertNotIn("#0000ee", locked[0])
        self.assertIn("lock of an object", self.convert(made, "dxf")[1])

    def test_each_page_of_a_drawing_is_a_page(self) -> None:
        path = self.room / "pages.svg"
        path.write_text(
            '<svg xmlns="http://www.w3.org/2000/svg" xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape" '
            'xmlns:sodipodi="http://sodipodi.sourceforge.net/DTD/sodipodi-0.dtd" width="100mm" height="50mm" viewBox="0 0 100 50"><sodipodi:namedview>'
            '<inkscape:page x="0" y="0" width="100" height="50"/><inkscape:page x="110" y="0" width="50" height="80"/></sodipodi:namedview>'
            '<rect width="100" height="50" fill="#f00"/><rect x="110" width="50" height="80" fill="#00f"/></svg>', encoding="utf-8")
        made, _ = self.convert(path, "pdf")
        with pymupdf.open(made) as paper:
            self.assertEqual([tuple(round(side / 72 * 25.4) for side in page.rect[2:]) for page in paper], [(100, 50), (50, 80)])
            middles = [page.get_pixmap(alpha=False) for page in paper]
            self.assertEqual([dots.pixel(dots.width // 2, dots.height // 2) for dots in middles], [(255, 0, 0), (0, 0, 255)])
            corners = [dots.pixel(dots.width - 3, dots.height - 3) for dots in middles]
            self.assertEqual(corners, [(255, 0, 0), (0, 0, 255)])
        _, told = self.convert(path, "gif")
        self.assertIn("only the first page is there", told)

    def test_each_page_has_only_what_lies_on_it(self) -> None:
        path = self.room / "two.svg"
        path.write_text(
            '<svg xmlns="http://www.w3.org/2000/svg" xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape" '
            'xmlns:sodipodi="http://sodipodi.sourceforge.net/DTD/sodipodi-0.dtd" width="100" height="100" viewBox="0 0 100 100"><sodipodi:namedview>'
            '<inkscape:page x="0" y="0" width="100" height="100"/><inkscape:page x="120" y="0" width="60" height="100"/></sodipodi:namedview>'
            '<g inkscape:groupmode="layer" inkscape:label="One"><rect x="10" y="10" width="50" height="50" fill="#e00"/>'
            '<rect x="130" y="10" width="40" height="40" fill="#00e"/><rect x="300" y="10" width="9" height="9" fill="#0e0"/></g></svg>',
            encoding="utf-8",
        )
        self.convert(path, "png")
        pictures = sorted(self.room.rglob("two-*.png"))
        self.assertEqual([round(cv2.imread(str(one)).shape[1] / cv2.imread(str(one)).shape[0], 2) for one in pictures], [1.0, 0.6])
        cdr, _ = self.convert(path, "cdr")
        with zipfile.ZipFile(cdr) as parts:
            sizes = [parts.getinfo(f"content/data/page{page}.dat").file_size for page in (1, 2)]
        # The first one has two objects, the other one has one.
        self.assertGreater(sizes[0], sizes[1] + 100)

    def test_narrow_letters_are_narrow(self) -> None:
        def wide(more: str) -> float:
            made, _ = self.convert(self.draw("wide", f'<text x="5" y="40" font-family="Bahnschrift" font-size="12"{more}>Hamburg</text>'), "pdf")
            with pymupdf.open(made) as paper:
                return paper[0].get_text("words")[0][2] - paper[0].get_text("words")[0][0]

        usual = wide("")
        self.assertLess(wide(' font-stretch="condensed"'), usual * 0.92)
        self.assertLess(wide(' style="font:condensed 12px Bahnschrift"'), usual * 0.92)
        self.assertAlmostEqual(wide(' font-stretch="100%"'), usual, delta=0.05)

    def test_what_a_code_in_a_drawing_says_can_be_read(self) -> None:
        words = self.room / "code.txt"
        words.write_text("https://example.com/ığü", encoding="utf-8")
        code, _ = self.convert(words, "svg", "--qr")
        moved = self.room / "read.svg"
        moved.write_bytes(code.read_bytes())
        made, _ = self.convert(moved, "txt")
        self.assertIn("https://example.com/ığü", made.read_text("utf-8-sig"))

    def test_a_small_drawing_gets_a_sharp_picture_with_a_clear_ground(self) -> None:
        path = self.room / "icon.svgz"
        path.write_bytes(gzip.compress(b'<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24"><circle cx="12" cy="12" r="10"/></svg>'))
        for ending in ("png", "webp", "avif", "tif", "ico", "jpg"):
            with self.subTest(ending):
                made, _ = self.convert(path, ending)
                with Image.open(made) as picture:
                    self.assertGreaterEqual(picture.width, 256 if ending == "ico" else 2000)
                    self.assertEqual(picture.width, picture.height)
                    if ending != "jpg":
                        clear = picture.convert("RGBA").getpixel((0, 0))[3]
                        self.assertEqual(clear, 0)

    def test_what_is_no_drawing_or_has_no_end_is_told(self) -> None:
        def run(name: str, text: str) -> subprocess.CompletedProcess[str]:
            path = self.room / f"{name}.svg"
            path.write_text(text, encoding="utf-8")
            command = [str(self.program), str(path), str(self.room / "made"), "--to", "pdf", "--overwrite"]
            return subprocess.run(command, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

        head = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9">'
        broken = run("broken", head + '<path d="M0 0')
        self.assertNotIn(broken.returncode, (0, PANIC))
        doubled = "".join(f'<g id="a{at}"><use href="#a{at + 1}"/><use href="#a{at + 1}"/></g>' for at in range(40))
        endless = run("endless", f'{head}{doubled}<rect id="a40" width="1" height="1"/></svg>')
        self.assertEqual(endless.returncode, 0, endless.stderr)
        self.assertIn("repeats itself", endless.stdout)
        own = run("own", f'{head}<g id="a"><use href="#a"/><rect width="5" height="5"/></g></svg>')
        self.assertEqual(own.returncode, 0, own.stderr)


if __name__ == "__main__":
    unittest.main()
