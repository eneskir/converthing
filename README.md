# Converthing

A free file converter for Windows 11 that works on your own computer. Drop a file in, choose a format, and read what changed.

[Türkçe](README.tr.md)

- **Offline.** No upload, no account, no tracking.
- **A size limit.** Type 25 MB and the result will not be larger. If that costs quality, Converthing says so.
- **Losses are told.** After each file you see what could not be kept. In drawings the layer is named.
- **The original stays.** A result never replaces the file it came from.

It converts pictures, camera raw files, video, audio, subtitles, PDF, Office documents, e-books, tables, archives, fonts, maps and design files. AI and PDF drawings become CorelDRAW files (CDR) with their layers. PSD, Procreate, EPS, SVG and DXF are read too.

## Privacy

See [PRIVACY.md](PRIVACY.md).

## What is where

| Folder | What it holds |
|---|---|
| `core/` | The converter, a command line program in Rust |
| `app/` | The window: page in `app/src/`, program in `app/src-tauri/` (Tauri) |
| `shell/` | Watched folders and undo |
| `menu/` | The entry in the right-click menu of File Explorer |
| `parcel/`, `clerk/`, `tether/`, `eye/` | Archives, old Office files, helper processes, background removal |
| `bench/` | Tests of whole conversions, in Python |

How the converter behaves is written down in [docs/converter.md](docs/converter.md).

## Build it

You need Windows 11, Rust, Node.js 24 and the Visual Studio Build Tools. `ffmpeg.exe` and `ffprobe.exe` have to be on the PATH.

```
cargo build --release --manifest-path core/Cargo.toml

cd app
npm ci
npm run build
npm run tauri build -- --no-bundle
```

LibreOffice, whisper.cpp, LibreDWG, FluidSynth, LibRaw and the picture models are separate programs that are not in this repository. Without them the kinds of files they handle are not offered. [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) says where they come from.

## Take part

Bug reports and ideas are welcome as [issues](https://github.com/eneskir/converthing/issues). Read [CONTRIBUTING.md](CONTRIBUTING.md) first.

## License

Copyright © 2026 Enes Kır. GNU General Public License, version 3 or later: [LICENSE](LICENSE). The name and the logo are not part of it: [TRADEMARKS.md](TRADEMARKS.md).
