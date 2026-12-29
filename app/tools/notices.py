"""Writes down whose work goes into the program, and under which licences: all crates of the window and the menu, the parts of the
page, the font, FFmpeg and the other programs that stand beside it. It reads only what lies on this computer. A part without a licence text gets the usual text of the
licence it names; a part that names none stops it.

Usage: python -X utf8 notices.py <folder of FFmpeg> <notices.txt>
"""
import json
import re
import subprocess
import sys
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).parents[2]
TEXTS = re.compile(r"^(licen[cs]e|copying|copyright|notice|unlicense|ofl)", re.I)
# Words that stand in the text of each licence.
SIGNS = {
    "MIT": "Permission is hereby granted, free of charge", "Apache-2.0": "Apache License", "BSD-3-Clause": "Neither the name of",
    "BSD-2-Clause": "Redistribution and use in source and binary forms", "Zlib": "This software is provided 'as-is'",
    "ISC": "Permission to use, copy, modify, and/or distribute", "MPL-2.0": "Mozilla Public License", "Unlicense": "released into the public domain",
}
OWN = {"converter", "shell", "tether", "parcel", "clerk", "converthing", "converthing-menu", "eye"}
# Parts of npm that go into the page; the others only build it.
PAGE = ["@fontsource-variable/inter", "@tauri-apps/api", "react", "react-dom", "scheduler"]


# The folders beside the program, and whose work is in them: name, licence, source, and its texts in LICENSES.
BESIDE = {
    "speech": [
        ("whisper.cpp b5907", "MIT", "https://github.com/ggml-org/whisper.cpp", ["whisper.cpp"]),
        ("The models of Whisper", "MIT", "https://github.com/openai/whisper", ["whisper"]),
        ("Silero VAD 6.2.0", "MIT", "https://github.com/snakers4/silero-vad", ["silero-vad"]),
    ],
    "drawings": [
        ("LibreDWG 0.15", "GPL-3.0-or-later", "https://www.gnu.org/software/libredwg", ["jsmn"]),
        ("libiconv 1.18", "LGPL-2.1-or-later", "https://www.gnu.org/software/libiconv", ["lgpl-2.1"]),
    ],
    "music": [
        ("FluidSynth 2.6.4", "LGPL-2.1-or-later", "https://github.com/FluidSynth/fluidsynth", ["lgpl-2.1"]),
        ("libsndfile 1.2.2", "LGPL-2.1-or-later", "https://github.com/libsndfile/libsndfile", ["lgpl-2.1"]),
        ("LAME 3.100", "LGPL-2.0-or-later", "https://lame.sourceforge.io", ["lgpl-2.1"]),
        ("mpg123", "LGPL-2.1", "https://www.mpg123.de", ["lgpl-2.1"]),
        ("FLAC 1.4.2", "BSD-3-Clause", "https://github.com/xiph/flac", ["flac"]),
        ("Ogg and Vorbis 1.3.7", "BSD-3-Clause", "https://github.com/xiph/vorbis", ["ogg-vorbis"]),
        ("Opus 1.4", "BSD-3-Clause", "https://github.com/xiph/opus", ["opus"]),
        ("MuseScore_General", "MIT", "https://musescore.org", ["musescore-general"]),
    ],
    "cameras": [("LibRaw 0.22.3", "LGPL-2.1 OR CDDL-1.0", "https://www.libraw.org", ["libraw", "lgpl-2.1", "cddl"])],
    "sight": [
        ("ONNX Runtime 1.32.0", "MIT, with others whose texts stand in the folder sight", "https://github.com/microsoft/onnxruntime", ["onnxruntime"]),
        ("BiRefNet, small model", "MIT", "https://github.com/ZhengPeng7/BiRefNet", ["birefnet"]),
        ("The model of Real-ESRGAN", "BSD-3-Clause", "https://github.com/xinntao/Real-ESRGAN", ["realesrgan"]),
        ("Real-ESRGAN for graphics cards", "MIT", "https://github.com/xinntao/Real-ESRGAN-ncnn-vulkan", ["realesrgan-ncnn-vulkan"]),
        ("ncnn", "BSD-3-Clause", "https://github.com/Tencent/ncnn", ["ncnn"]),
        ("libwebp", "BSD-3-Clause", "https://chromium.googlesource.com/webm/libwebp", ["libwebp"]),
    ],
    "office": [("LibreOffice 26.8.4", "MPL-2.0 and others, whose texts stand in the folder office", "https://www.libreoffice.org", [])],
}


def texts(folder: Path) -> list[str]:
    found = sorted(path for path in folder.iterdir() if path.is_file() and TEXTS.match(path.name))
    found += sorted(path for sub in ("LICENSES", "license", "licenses") if (folder / sub).is_dir() for path in (folder / sub).iterdir() if path.is_file())
    return [path.read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip() for path in found]


def crates(manifest: Path) -> dict[tuple[str, str], tuple[str, str, Path]]:
    """What is compiled into the program for Windows; not what only builds or tests it."""
    told = json.loads(subprocess.run(
        ["cargo", "metadata", "--offline", "--format-version", "1", "--filter-platform", "x86_64-pc-windows-msvc", "--manifest-path", manifest],
        check=True, capture_output=True, encoding="utf-8").stdout)
    packages = {package["id"]: package for package in told["packages"]}
    needs = {node["id"]: node["deps"] for node in told["resolve"]["nodes"]}
    seen, left = set(), [told["resolve"]["root"]]
    while left:
        now = left.pop()
        if now in seen:
            continue
        seen.add(now)
        left += [dep["pkg"] for dep in needs[now] if any(kind["kind"] is None for kind in dep["dep_kinds"])]
    parts = {}
    for package in (packages[one] for one in seen):
        if package["name"] in OWN:
            continue
        licence = package["license"] or (f"see {package['license_file']}" if package["license_file"] else None)
        assert licence, f"{package['name']} names no licence"
        parts[package["name"], package["version"]] = licence, package["repository"] or package["homepage"] or "", Path(package["manifest_path"]).parent
    return parts


def main() -> None:
    ffmpeg, output = Path(sys.argv[1]), Path(sys.argv[2])
    parts = crates(ROOT / "app/src-tauri/Cargo.toml") | crates(ROOT / "menu/Cargo.toml") | crates(ROOT / "eye/Cargo.toml")
    plain = lambda source: source.removeprefix("git+").removesuffix(".git")
    for name in PAGE:
        folder = ROOT / "app/node_modules" / name
        about = json.loads((folder / "package.json").read_text(encoding="utf-8"))
        source = about.get("repository") or ""
        parts[name, about["version"]] = about["license"], plain(source if isinstance(source, str) else source["url"]), folder
    by_text: dict[str, list[str]] = defaultdict(list)
    without = []
    for (name, version), (licence, _, folder) in sorted(parts.items()):
        found = texts(folder)
        for text in found:
            by_text[text].append(f"{name} {version}")
        if not found:
            without.append((name, version, licence))
    missing = [f"{name}: {licence}" for name, _, licence in without
               if not any(sign in text for one, sign in SIGNS.items() if re.search(rf"(^|[ (/]){re.escape(one)}($|[ )/])", licence) for text in by_text)]
    assert not missing, f"no text of these licences: {missing}"
    built = (ffmpeg / "README.txt").read_text(encoding="utf-8", errors="replace").replace("\r\n", "\n").strip()
    version = re.search(r"Version: (\d+\.\d+(\.\d+)?)", built)
    assert version and "License: GPL v3" in built and "Source Code: " in built, "another FFmpeg than this was written for"
    lines = [
        "Converthing", "",
        "This program is free software under the GNU General Public License, version 3 or later. You may use, study, share and change it.",
        "It comes without any warranty.", "",
        "It holds the work of others:", "",
        f"  FFmpeg {version[1]} (GPL-3.0-or-later), https://ffmpeg.org, as separate programs beside this one",
        *(f"  {name} {number} ({licence}){', ' + source if source else ''}" for (name, number), (licence, source, _) in sorted(parts.items())),
        "", "Separate programs in the folders beside this one, unchanged, but for LibreOffice, of which only a part is here, and the models in the folder sight, which were written anew for ONNX Runtime:", "",
        *(f"  {name} ({licence}), {source}" for programs in BESIDE.values() for name, licence, source, _ in programs), "",
        "  The arithmetic for the size of a video comes from videotosize (MIT)", "",
    ]
    if without:
        lines += ["These name their licence and bring no text of it; the texts of the same licences stand below:", "",
                  *(f"  {name} {number}: {licence}" for name, number, licence in without), ""]
    line = "=" * 80
    own = (ROOT / "LICENSE").read_text(encoding="utf-8").replace("\r\n", "\n").strip()
    lines += [line, "Converthing, FFmpeg and LibreDWG", line, "", own, ""]
    lines += [line, "What FFmpeg was built of, and where its source is", line, "", built, ""]
    lines += [line, "videotosize", line, "", (ROOT / "LICENSES/videotosize.txt").read_text(encoding="utf-8").replace("\r\n", "\n").strip(), ""]
    held: dict[str, list[str]] = defaultdict(list)
    for name, _, _, files in (program for programs in BESIDE.values() for program in programs):
        for file in files:
            held[file].append(name)
    for file, names in held.items():
        lines += [line, ", ".join(names), line, "", (ROOT / f"LICENSES/{file}.txt").read_text(encoding="utf-8").strip(), ""]
    for text, names in sorted(by_text.items(), key=lambda one: one[1]):
        lines += [line, ", ".join(names), line, "", text, ""]
    output.write_text("\n".join(lines), encoding="utf-8", newline="\n")
    print(f"{len(parts)} parts, {len(by_text)} texts, {len(without)} without one: {', '.join(name for name, *_ in without)}")


if __name__ == "__main__":
    main()
