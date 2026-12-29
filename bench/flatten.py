"""Flattens the layers of a PSD and compares the result with the flattened picture stored in it.

A converter copies that picture from the source program, so a difference means a layer, a mask,
a blend mode or an opacity did not arrive the way the source program shows it. Needs no
reference export.

Procreate draws Hue and Saturation (when they should raise the saturation) and Darken (over empty
places) unlike Adobe's published formulas, which this file follows. Places under such layers are
left out of the verdict and counted as "not checked".

Usage: python -I -X utf8 flatten.py <psd file or folder> [picture folder]
"""
import sys
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
from psd_read import read_psd, walk  # noqa: E402
from judge import PICTURE_TOLERANCE, PIXEL_TOLERANCE, layer_picture, mask_picture, over_white  # noqa: E402

# Rounding noise below this must not count as a hue.
HALF_LEVEL = 0.5 / 255

DRAWN_UNLIKE_ADOBE = ("hue ", "sat ", "dark")


def divided(a, b, when_zero):
    return np.where(b > 0, a / np.maximum(b, 1e-6), when_zero)


def color_dodge(b, s):
    return np.where(b <= 0, 0, np.minimum(1, divided(b, 1 - s, 1)))


def color_burn(b, s):
    return np.where(b >= 1, 1, 1 - np.minimum(1, divided(1 - b, s, 1)))


def hard_light(b, s):
    return np.where(s <= 0.5, 2 * b * s, 1 - 2 * (1 - b) * (1 - s))


def soft_light(b, s):
    curve = np.where(b <= 0.25, ((16 * b - 12) * b + 4) * b, np.sqrt(np.maximum(b, 0)))
    return np.where(s <= 0.5, b - (1 - 2 * s) * b * (1 - b), b + (2 * s - 1) * (curve - b))


def vivid_light(b, s):
    return np.where(s <= 0.5, color_burn(b, np.clip(2 * s, 0, 1)), color_dodge(b, np.clip(2 * s - 1, 0, 1)))


def lum(c):
    return (c @ np.array([0.3, 0.59, 0.11], np.float32))[..., None]


def set_lum(c, target):
    c = c + target - lum(c)
    middle, low, high = lum(c), c.min(-1, keepdims=True), c.max(-1, keepdims=True)
    c = np.where(low < 0, middle + (c - middle) * middle / np.maximum(middle - low, 1e-6), c)
    return np.where(high > 1, middle + (c - middle) * (1 - middle) / np.maximum(high - middle, 1e-6), c)


def sat(c):
    return c.max(-1, keepdims=True) - c.min(-1, keepdims=True)


def set_sat(c, target):
    spread = sat(c)
    grey = spread < HALF_LEVEL
    return np.where(grey, 0, (c - c.min(-1, keepdims=True)) * target / np.where(grey, 1, spread))


BLEND = {
    "norm": lambda b, s: s,
    "mul ": lambda b, s: b * s,
    "scrn": lambda b, s: b + s - b * s,
    "lddg": lambda b, s: np.minimum(1, b + s),
    "lite": np.maximum,
    "dark": np.minimum,
    "smud": lambda b, s: b + s - 2 * b * s,
    "diff": lambda b, s: np.abs(b - s),
    "fsub": lambda b, s: np.maximum(0, b - s),
    "fdiv": lambda b, s: np.minimum(1, divided(b, s, 1)),
    "lbrn": lambda b, s: np.maximum(0, b + s - 1),
    "div ": color_dodge,
    "idiv": color_burn,
    "over": lambda b, s: hard_light(s, b),
    "hLit": hard_light,
    "sLit": soft_light,
    "vLit": vivid_light,
    "lLit": lambda b, s: np.clip(b + 2 * s - 1, 0, 1),
    "pLit": lambda b, s: np.where(s <= 0.5, np.minimum(b, 2 * s), np.maximum(b, 2 * s - 1)),
    "hMix": lambda b, s: (b + s >= 1).astype(np.float32),
    "colr": lambda b, s: set_lum(s, lum(b)),
    "lum ": lambda b, s: set_lum(b, lum(s)),
    "hue ": lambda b, s: set_lum(set_sat(s, sat(b)), lum(b)),
    "sat ": lambda b, s: set_lum(set_sat(b, sat(s)), lum(b)),
    "lgCl": lambda b, s: np.where(lum(s) > lum(b), s, b),
    "dkCl": lambda b, s: np.where(lum(s) < lum(b), s, b),
}


def split(premultiplied):
    alpha = premultiplied[..., 3:4]
    return divided(premultiplied[..., :3], alpha, 0), alpha


def paint(backdrop, source, blend, keep_alpha=False):
    """Paints where the source is not empty; the rest of the backdrop stays as it is."""
    rows, columns = (np.flatnonzero(source[..., 3].any(axis)) for axis in (1, 0))
    if not len(rows):
        return backdrop
    place = np.s_[rows[0]:rows[-1] + 1, columns[0]:columns[-1] + 1]
    result = backdrop.copy()
    result[place] = blended(backdrop[place], source[place], blend, keep_alpha)
    return result


def blended(backdrop, source, blend, keep_alpha):
    """Both pictures and the result are premultiplied. `keep_alpha` paints only where the backdrop is."""
    (cb, ab), (cs, as_) = split(backdrop), split(source)
    mixed = BLEND[blend](cb, cs).astype(np.float32)
    if keep_alpha:
        return np.concatenate([ab * ((1 - as_) * cb + as_ * mixed), ab], -1)
    color = as_ * (1 - ab) * cs + ab * (1 - as_) * cb + as_ * ab * mixed
    return np.concatenate([color, as_ + ab - as_ * ab], -1)


def own_picture(psd, layer):
    if layer.kind == "group":
        picture = flatten(psd, layer.children, np.zeros((psd.height, psd.width, 4), np.float32))
    else:
        picture = layer_picture(psd, layer) / 255
    return picture * (mask_picture(psd, layer)[..., None].astype(np.float32) / 255) * (layer.opacity / 255 * fill(layer))


def fill(layer):
    """The second opacity of a layer, as it counts for layers without effects in the modes that do not treat it apart."""
    return layer.tags.get("iOpa", bytes((255,)))[0] / 255


def flatten(psd, layers, canvas):
    """`layers` runs from the bottom up; clipped layers follow the layer they are clipped to."""
    at = 0
    while at < len(layers):
        base, at = layers[at], at + 1
        clipped = []
        while at < len(layers) and layers[at].clipped:
            clipped.append(layers[at])
            at += 1
        if not base.visible:
            continue
        clipped = [layer for layer in clipped if layer.visible]
        is_whole = base.opacity == 255 and fill(base) == 1 and (base.mask_rect is None or base.mask_disabled)
        if base.kind == "group" and base.blend == "pass" and is_whole and not clipped:
            canvas = flatten(psd, base.children, canvas)
            continue
        picture = own_picture(psd, base)
        for layer in clipped:
            picture = paint(picture, own_picture(psd, layer), "norm" if layer.blend == "pass" else layer.blend, True)
        canvas = paint(canvas, picture, "norm" if base.blend == "pass" else base.blend)
    return canvas


def flattened(psd):
    color, alpha = split(flatten(psd, psd.layers, np.zeros((psd.height, psd.width, 4), np.float32)))
    return (np.concatenate([color, alpha], -1) * 255).round().clip(0, 255).astype(np.uint8)


def compare(psd):
    """Share of differing pixels, and share of the picture that was not checked."""
    skipped = np.zeros((psd.height, psd.width), bool)
    for _, layer in walk(psd.layers):
        if layer.visible and layer.blend in DRAWN_UNLIKE_ADOBE:
            skipped |= layer_picture(psd, layer)[..., 3] > 0
    ours = flattened(psd)
    off = np.abs(over_white(ours) - over_white(psd.composite)).max(axis=-1) > PIXEL_TOLERANCE
    return ours, float((off & ~skipped).mean()), float(skipped.mean())


def main():
    if len(sys.argv) not in (2, 3):
        sys.exit(__doc__)
    target = Path(sys.argv[1])
    files = sorted(target.glob("*.psd")) if target.is_dir() else [target]
    if not files:
        sys.exit(f"no .psd files in {target}")
    differ = 0
    for file in files:
        psd = read_psd(file)
        ours, share, skipped = compare(psd)
        same = share <= PICTURE_TOLERANCE
        differ += not same
        print(f"{file.name}: {'same' if same else 'DIFFERENT'}, {share:.2%} of the picture differs, "
              f"{skipped:.2%} not checked")
        if len(sys.argv) == 3:
            from PIL import Image
            folder = Path(sys.argv[2])
            folder.mkdir(parents=True, exist_ok=True)
            pictures = [over_white(ours), over_white(psd.composite)]
            pictures.append(np.clip(np.abs(pictures[0] - pictures[1]) * 8, 0, 255))
            Image.fromarray(np.hstack(pictures).astype(np.uint8)).save(folder / f"{file.stem}.png")
    sys.exit(1 if differ else 0)


if __name__ == "__main__":
    main()
