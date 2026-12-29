"""Draws the mark for every size in which Windows shows it, writes the icon files and the drawing for other uses (needs Pillow).
    python app/tools/icon.py

The mark is a cut stone, half round and half square, with one round eye and one square eye. Each size has whole-pixel lengths of its own.
"""
import math
from pathlib import Path

from PIL import Image, ImageDraw

APP = Path(__file__).parents[1]
ICONS = APP / "src-tauri" / "icons"
FINE = 16
# Side of the icon: breadth of the cut edge, from it to an eye, breadth of an eye, top of the eyes.
SIZES = {
    16: (3, 1, 3, 6),
    20: (4, 1, 4, 8),
    24: (5, 2, 4, 10),
    32: (7, 2, 6, 13),
    36: (8, 3, 6, 15),
    40: (9, 3, 6, 17),
    48: (11, 3, 8, 20),
    64: (14, 5, 10, 27),
    256: (56, 26, 36, 110),
}
FEW = 24  # Up to this size the round half has two faces, not four.
TOP, RIGHT, BOTTOM = "#ffd21f", "#f4642a", "#c23f0d"
ROUND = ["#ffe684", "#ffd93b", "#ffab24", "#ea6a20"]
FACE, EYES = "#161616", "#ffffff"


def draw(side: int, like: int | None = None) -> Image.Image:
    edge, before, eye, top = (length * FINE * side // (like or side) for length in SIZES[like or side])
    whole, middle = side * FINE, side * FINE // 2
    image = Image.new("RGBA", (whole, whole), (0, 0, 0, 0))
    brush = ImageDraw.Draw(image)

    colours = [ROUND[0], ROUND[2]] if side <= FEW else ROUND
    turn = 180 / len(colours)
    for at, colour in enumerate(colours):
        brush.pieslice((0, 0, whole - 1, whole - 1), 270 - (at + 1) * turn, 270 - at * turn, colour)
    brush.polygon([(middle, 0), (whole, 0), (middle, middle)], TOP)
    brush.polygon([(middle, whole), (whole, whole), (middle, middle)], BOTTOM)
    brush.polygon([(whole, 0), (whole, whole), (middle, middle)], RIGHT)

    brush.pieslice((edge, edge, whole - edge - 1, whole - edge - 1), 90, 270, FACE)
    brush.rectangle((middle, edge, whole - edge - 1, whole - edge - 1), FACE)
    left, right = edge + before, whole - edge - before - eye
    brush.ellipse((left, top, left + eye - 1, top + eye - 1), EYES)
    brush.rectangle((right, top, right + eye - 1, top + eye - 1), EYES)
    # Reduced with the colours weighed by their cover: otherwise the round edge gets a dark rim.
    return image.convert("RGBa").resize((side, side), Image.Resampling.BOX).convert("RGBA")


def drawing() -> str:
    side = 256
    edge, before, eye, top = SIZES[side]
    middle, far = side // 2, side - edge

    def outline(inset: int) -> str:
        reach, end = middle - inset, side - inset
        return f"M{middle} {inset}H{end}V{end}H{middle}A{reach} {reach} 0 0 1 {middle} {inset}Z"

    def on(turn: float, reach: float) -> str:
        return f"{middle - reach * math.sin(turn):.3f} {middle - reach * math.cos(turn):.3f}"

    # Each face runs on under the one drawn after it, so that no line of light shows between them.
    faces = [(BOTTOM, f"M{middle - 2} {side}H{side}V{side - 4}L{far - 2} {far - 6}H{middle - 2}Z")]
    for at, colour in reversed(list(enumerate(ROUND))):
        begin, end = at * math.pi / 4 - 0.01, (at + 1) * math.pi / 4
        inner = middle - edge - 2
        faces.append((colour, f"M{on(begin, middle)}A{middle} {middle} 0 0 0 {on(end, middle)}L{on(end, inner)}A{inner} {inner} 0 0 1 {on(begin, inner)}Z"))
    faces += [(TOP, f"M{middle} 0H{side}V2L{far - 2} {edge + 2}H{middle}Z"), (RIGHT, f"M{side} 0V{side}L{far - 2} {far - 2}V{edge + 2}Z")]
    shapes = "\n".join(f'  <path fill="{colour}" d="{line}"/>' for colour, line in [*faces, (FACE, outline(edge))])
    return f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {side} {side}">
  <title>Converthing</title>
{shapes}
  <circle fill="{EYES}" cx="{edge + before + eye // 2}" cy="{middle}" r="{eye // 2}"/>
  <path fill="{EYES}" d="M{far - before - eye} {top}h{eye}v{eye}h-{eye}Z"/>
</svg>
"""


def main() -> None:
    images = {side: draw(side) for side in SIZES}
    images[256].save(ICONS / "icon.ico", sizes=[(side, side) for side in SIZES], append_images=[images[side] for side in SIZES if side != 256])
    for side in SIZES:
        if side <= 48:
            images[side].save(ICONS / f"{side}.png")
    draw(1024, like=256).save(APP / "brand" / "mark.png")
    (APP / "brand" / "mark.svg").write_text(drawing(), encoding="utf-8", newline="\n")


if __name__ == "__main__":
    main()
