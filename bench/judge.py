"""Judges the PSDs an engine wrote against Procreate's own PSD exports.

Pass rule (decided 20.12): every PSD opens, at least 95 % look the same as Procreate's
export (19 of 20), no silent loss, no crash under the 8 GB memory limit.

A file that could not be compared counts as "not checked", never as a pass. With fewer
than 20 real files the verdict stays "not decided", whatever the numbers say.

Usage: python -I -X utf8 judge.py <engine output folder> <reference PSD folder> <verdict.json>
"""
import json
import sys
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
from psd_read import read_psd, walk  # noqa: E402

FILES_NEEDED = 20
SAME_SHARE = 0.95
# A pixel differs when any channel is off by more than this; anti-aliasing and rounding stay below it.
PIXEL_TOLERANCE = 8
# A picture looks the same when at most this share of its pixels differ.
PICTURE_TOLERANCE = 0.005


def over_white(composite):
    pixels = composite[..., :3].astype(np.float32)
    if composite.shape[-1] > 3:
        alpha = composite[..., 3:4].astype(np.float32) / 255
        pixels = pixels * alpha + 255 * (1 - alpha)
    return pixels


def differing_share(ours, theirs):
    if ours.shape[:2] != theirs.shape[:2]:
        return 1.0
    off = np.abs(over_white(ours) - over_white(theirs)).max(axis=-1) > PIXEL_TOLERANCE
    return float(off.mean())


def layer_picture(psd, layer):
    """The layer alone on the full canvas, premultiplied, so its bounds do not matter."""
    canvas = np.zeros((psd.height, psd.width, 4), np.float32)
    top, left, bottom, right = layer.rect
    if bottom <= top or right <= left or 0 not in layer.channels:
        return canvas
    shape = layer.channels[0].shape
    planes = [layer.channels.get(i, np.zeros(shape, np.uint8)) for i in range(3)]
    alpha = layer.channels.get(-1, np.full(shape, 255, np.uint8)).astype(np.float32)
    piece = np.dstack([p * (alpha / 255) for p in planes] + [alpha])
    y0, x0, y1, x1 = max(top, 0), max(left, 0), min(bottom, psd.height), min(right, psd.width)
    if y1 > y0 and x1 > x0:
        canvas[y0:y1, x0:x1] = piece[y0 - top:y1 - top, x0 - left:x1 - left]
    return canvas


def mask_picture(psd, layer):
    if layer.mask_rect is None or layer.mask_disabled:
        return np.full((psd.height, psd.width), 255, np.uint8)
    canvas = np.full((psd.height, psd.width), layer.mask_default, np.uint8)
    top, left, bottom, right = layer.mask_rect
    y0, x0, y1, x1 = max(top, 0), max(left, 0), min(bottom, psd.height), min(right, psd.width)
    if -2 in layer.channels and y1 > y0 and x1 > x0:
        canvas[y0:y1, x0:x1] = layer.channels[-2][y0 - top:y1 - top, x0 - left:x1 - left]
    return canvas


def layer_losses(ours, theirs):
    """Every difference in the layer tree. An empty list means nothing was lost."""
    mine, reference = list(walk(ours.layers)), list(walk(theirs.layers))
    losses = []

    def lost(where, what):
        losses.append({"layer": where, "what": what})

    if len(mine) != len(reference):
        lost("", f"layer count {len(mine)} instead of {len(reference)}")
    for (path, a), (reference_path, b) in zip(mine, reference):
        where = "/".join(reference_path)
        if path != reference_path:
            lost(where, f"name or place is {'/'.join(path)}")
            continue
        for field in ("kind", "blend", "clipped", "visible"):
            if getattr(a, field) != getattr(b, field):
                lost(where, f"{field} {getattr(a, field)} instead of {getattr(b, field)}")
        if abs(a.opacity - b.opacity) > 1:
            lost(where, f"opacity {a.opacity} instead of {b.opacity}")
        if a.kind == b.kind == "layer":
            off = np.abs(layer_picture(ours, a) - layer_picture(theirs, b)).max(axis=-1) > PIXEL_TOLERANCE
            if off.mean() > PICTURE_TOLERANCE:
                lost(where, f"pixels differ on {off.mean():.1%} of the canvas")
            masks = np.abs(mask_picture(ours, a).astype(int) - mask_picture(theirs, b)) > PIXEL_TOLERANCE
            if masks.mean() > PICTURE_TOLERANCE:
                lost(where, f"mask differs on {masks.mean():.1%} of the canvas")
    return losses


def judge_file(name, output, reference):
    result = {"file": name, "opens": None, "same look": None, "losses": [], "silent losses": None, "not checked": []}
    run = json.loads((output / f"{name}.run.json").read_text("utf-8"))
    result.update({"crashed": run["exit code"] != 0, "seconds": run["seconds"], "peak MB": run["peak MB"]})
    if result["crashed"]:
        result["opens"] = False
        return result
    try:
        ours = read_psd(output / f"{name}.psd")
        result["opens"] = True
    except Exception as error:
        result["opens"], result["error"] = False, str(error)
        return result
    if not reference.exists():
        result["not checked"].append("no Procreate PSD export to compare with")
        return result
    theirs = read_psd(reference)
    if ours.composite is None or theirs.composite is None:
        result["not checked"].append("a flattened picture is missing")
    else:
        result["differing pixels"] = differing_share(ours.composite, theirs.composite)
        result["same look"] = result["differing pixels"] <= PICTURE_TOLERANCE
    result["losses"] = layer_losses(ours, theirs)
    report = output / f"{name}.report.json"
    reported = {loss["layer"] for loss in json.loads(report.read_text("utf-8"))["losses"]} if report.exists() else set()
    result["silent losses"] = [loss for loss in result["losses"] if loss["layer"] not in reported]
    return result


def verdict(results):
    compared = [r for r in results if r["opens"] is False or (r["same look"] is not None and not r["not checked"])]
    rules = {
        "all files open": all(r["opens"] for r in results),
        "19 of 20 look the same": bool(compared) and
        sum(bool(r["same look"]) for r in compared) >= SAME_SHARE * len(compared),
        "no silent loss": all(not r["silent losses"] for r in compared),
        "no crash": not any(r["crashed"] for r in results),
    }
    if len(compared) < FILES_NEEDED:
        outcome = f"not decided: {len(compared)} of {FILES_NEEDED} files could be compared"
        if not rules["all files open"] or not rules["no crash"]:
            outcome = "fail"
    else:
        outcome = "pass" if all(rules.values()) else "fail"
    return {"outcome": outcome, "rules": rules, "files": len(results), "compared": len(compared)}


def main():
    output, references, target = Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3])
    names = sorted(path.name[:-len(".run.json")] for path in output.glob("*.run.json"))
    if not names:
        sys.exit(f"no engine runs in {output}")
    results = [judge_file(name, output, references / f"{name}.psd") for name in names]
    summary = verdict(results)
    target.write_text(json.dumps({"summary": summary, "files": results}, indent=1, ensure_ascii=False),
                      "utf-8", newline="")
    print(json.dumps(summary, indent=1, ensure_ascii=False))


if __name__ == "__main__":
    main()
