"""Puts the built program into a package for the Microsoft Store: the program, its menu for the file explorer, FFmpeg, the
other programs beside it, the licences and the mark in the sizes Windows asks for. The Store signs it; nothing is installed here.

Usage: python -X utf8 package.py <folder of the built parts> <folder of FFmpeg> <folder of the others> <converthing.msix>
           (--trial | --name <identity> --publisher <CN=...> --publisher-name <name>)

The folder of the others holds speech, drawings, music, cameras, sight and office. The three names stand in the Partner Center under «Product identity».
"""
import argparse
import json
import re
import shutil
import struct
import subprocess
import sys
import tempfile
from pathlib import Path
from xml.sax.saxutils import escape, quoteattr

from PIL import Image

sys.path.insert(0, str(Path(__file__).parent))
import icon
import notices

ROOT = Path(__file__).parents[2]
KITS = Path("C:/Program Files (x86)/Windows Kits/10/bin")
LANGUAGES = ["en-US", "tr-TR", "de-DE", "es-ES", "fr-FR", "pt-BR", "zh-CN"]
PARTS = ["converthing.exe", "converthing_menu.dll"]
PROGRAMS = {".exe", ".dll", ".bin", ".com"}
REDISTRIBUTED = Path("C:/Program Files (x86)/Microsoft Visual Studio")
# It alone would double what people download. The window offers only the models that are there.
LEFT_OUT = "ggml-large-v3-q5_0.bin"
RUNTIME = re.compile(r"(msvcp|vcruntime|vcomp|concrt)\d+.*\.dll")
MANIFEST = """<?xml version="1.0" encoding="utf-8"?>
<Package
  xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
  xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10"
  xmlns:com="http://schemas.microsoft.com/appx/manifest/com/windows10"
  xmlns:desktop="http://schemas.microsoft.com/appx/manifest/desktop/windows10"
  xmlns:desktop4="http://schemas.microsoft.com/appx/manifest/desktop/windows10/4"
  xmlns:desktop5="http://schemas.microsoft.com/appx/manifest/desktop/windows10/5"
  xmlns:rescap="http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities"
  IgnorableNamespaces="uap com desktop desktop4 desktop5 rescap">
  <Identity Name={name} Publisher={publisher} Version="{version}.0" ProcessorArchitecture="x64" />
  <Properties>
    <DisplayName>Converthing</DisplayName>
    <PublisherDisplayName>{publisher_name}</PublisherDisplayName>
    <Logo>Assets/StoreLogo.png</Logo>
  </Properties>
  <Dependencies>
    <TargetDeviceFamily Name="Windows.Desktop" MinVersion="10.0.22000.0" MaxVersionTested="10.0.26100.0" />
  </Dependencies>
  <Resources>
{languages}
  </Resources>
  <Applications>
    <Application Id="Converthing" Executable="converthing.exe" EntryPoint="Windows.FullTrustApplication">
      <uap:VisualElements DisplayName="Converthing" Description="Converts files on this computer" BackgroundColor="transparent"
        Square150x150Logo="Assets/Square150x150Logo.png" Square44x44Logo="Assets/Square44x44Logo.png" />
      <Extensions>
        <desktop:Extension Category="windows.startupTask" Executable="converthing.exe" EntryPoint="Windows.FullTrustApplication">
          <desktop:StartupTask TaskId="ConverthingWatch" Enabled="false" DisplayName="Converthing" />
        </desktop:Extension>
        <com:Extension Category="windows.comServer">
          <com:ComServer>
            <com:SurrogateServer DisplayName="Converthing">
              <com:Class Id="{menu}" Path="converthing_menu.dll" ThreadingModel="STA" />
              <com:Class Id="{paste}" Path="converthing_menu.dll" ThreadingModel="STA" />
            </com:SurrogateServer>
          </com:ComServer>
        </com:Extension>
        <desktop4:Extension Category="windows.fileExplorerContextMenus">
          <desktop4:FileExplorerContextMenus>
            <desktop4:ItemType Type="*">
              <desktop4:Verb Id="Converthing" Clsid="{menu}" />
            </desktop4:ItemType>
            <desktop5:ItemType Type="Directory\\Background">
              <desktop5:Verb Id="ConverthingPaste" Clsid="{paste}" />
            </desktop5:ItemType>
          </desktop4:FileExplorerContextMenus>
        </desktop4:Extension>
      </Extensions>
    </Application>
  </Applications>
  <Capabilities>
    <rescap:Capability Name="runFullTrust" />
  </Capabilities>
</Package>
"""


def needs(program: Path) -> set[str]:
    """The libraries that Windows looks for when it starts this one."""
    with program.open("rb") as file:
        def read(at: int, form: str) -> tuple:
            file.seek(at)
            return struct.unpack(form, file.read(struct.calcsize(form)))

        # A model of speech ends in .bin too.
        if file.read(2) != b"MZ":
            return set()
        head = read(0x3C, "<I")[0]
        count, optional = read(head + 6, "<H")[0], read(head + 20, "<H")[0]
        is_wide = read(head + 24, "<H")[0] == 0x20B
        sections = [read(head + 24 + optional + 40 * one + 8, "<IIII") for one in range(count)]

        def place(address: int) -> int:
            return next(raw + address - start for size, start, held, raw in sections if start <= address < start + max(size, held))

        address = read(head + 24 + (112 if is_wide else 96) + 8, "<I")[0]
        found = set()
        while address and (name := read(place(address) + 12, "<I")[0]):
            file.seek(place(name))
            found.add(file.read(200).split(bytes(1))[0].decode("ascii").lower())
            address += 20
        return found


def with_runtime(folder: Path) -> None:
    """Puts Microsoft's own libraries beside the programs that need them: a new computer does not have them."""
    for place in {path.parent for path in folder.rglob("*") if path.suffix.lower() in PROGRAMS}:
        while True:
            here = {path.name.lower() for path in place.iterdir()}
            asked = set().union(*(needs(path) for path in place.iterdir() if path.suffix.lower() in PROGRAMS))
            missing = {name for name in asked - here if RUNTIME.match(name)}
            if not missing:
                break
            for name in missing:
                found = sorted(REDISTRIBUTED.glob(f"*/*/VC/Redist/MSVC/*/x64/*/{name}"))
                assert found, f"{name} belongs to the Build Tools of Visual Studio"
                shutil.copy2(found[-1], place)


def tool(name: str) -> Path:
    found = sorted(KITS.glob(f"10.*/x64/{name}.exe"), key=lambda path: [int(part) for part in path.parts[-3].split(".")])
    assert found, f"{name} belongs to the Windows SDK"
    return found[-1]


def run(*words) -> None:
    done = subprocess.run([str(word) for word in words], capture_output=True, encoding="utf-8", errors="replace")
    if done.returncode:
        raise SystemExit(done.stdout + done.stderr)


def class_of(name: str) -> str:
    """The number of a menu, as its own source has it."""
    text = (ROOT / "menu/src/lib.rs").read_text(encoding="utf-8")
    digits = re.search(rf"const {name}: GUID = GUID::from_u128\(0x([0-9a-f_]+)\)", text)[1].replace("_", "")
    assert len(digits) == 32, name
    return "-".join((digits[:8], digits[8:12], digits[12:16], digits[16:20], digits[20:]))


def pictures(folder: Path) -> None:
    folder.mkdir()
    marks = {side: icon.draw(side) for side in (16, 20, 24, 32, 40, 48, 256)}

    def on(side: int, share: float) -> Image.Image:
        """The mark in the middle of a clear square."""
        size = round(side * share)
        mark = marks[size] if size in marks else marks[256].resize((size, size), Image.Resampling.LANCZOS)
        whole = Image.new("RGBA", (side, side), (0, 0, 0, 0))
        whole.paste(mark, ((side - size) // 2, (side - size) // 2))
        return whole

    for side, mark in marks.items():
        # The same for the taskbar, where Windows would else put a plate behind it.
        for form in ("", "_altform-unplated", "_altform-lightunplated"):
            mark.save(folder / f"Square44x44Logo.targetsize-{side}{form}.png")
    for scale in (100, 125, 150, 200, 400):
        on(44 * scale // 100, 1).save(folder / f"Square44x44Logo.scale-{scale}.png")
        on(150 * scale // 100, 0.5).save(folder / f"Square150x150Logo.scale-{scale}.png")
        on(50 * scale // 100, 1).save(folder / f"StoreLogo.scale-{scale}.png")


def main() -> None:
    words = argparse.ArgumentParser()
    words.add_argument("built", type=Path)
    words.add_argument("ffmpeg", type=Path)
    words.add_argument("others", type=Path)
    words.add_argument("output", type=Path)
    words.add_argument("--trial", action="store_true")
    for name in ("--name", "--publisher", "--publisher-name"):
        words.add_argument(name)
    asked = words.parse_args()
    names = [asked.name, asked.publisher, asked.publisher_name]
    if any(names) if asked.trial else not all(names):
        words.error("either --trial or all three names")
    if asked.trial:
        asked.name, asked.publisher, asked.publisher_name = "Converthing.Trial", "CN=Converthing Trial", "Converthing Trial"
    # A build that is parted into libraries would not start without them.
    if list((asked.ffmpeg / "bin").glob("*.dll")):
        raise SystemExit("this FFmpeg needs libraries beside it: take one that is whole")
    version = json.loads((ROOT / "app/package.json").read_text(encoding="utf-8"))["version"]
    with tempfile.TemporaryDirectory() as room:
        inside = Path(room) / "inside"
        inside.mkdir()
        for part in [*(asked.built / name for name in PARTS), *(asked.ffmpeg / "bin" / name for name in ("ffmpeg.exe", "ffprobe.exe"))]:
            shutil.copy2(part, inside)
        for name in notices.BESIDE:
            shutil.copytree(asked.others / name, inside / name, ignore=shutil.ignore_patterns(LEFT_OUT))
        with_runtime(inside)
        subprocess.run([sys.executable, "-X", "utf8", notices.__file__, asked.ffmpeg, inside / "notices.txt"], check=True)
        pictures(inside / "Assets")
        (inside / "AppxManifest.xml").write_text(MANIFEST.format(
            name=quoteattr(asked.name), publisher=quoteattr(asked.publisher), publisher_name=escape(asked.publisher_name), version=version,
            menu=class_of("MENU"), paste=class_of("PASTE_MENU"), languages="\n".join(f'    <Resource Language="{one}" />' for one in LANGUAGES),
        ), encoding="utf-8")
        settings = Path(room) / "pri.xml"
        run(tool("makepri"), "createconfig", "/cf", settings, "/dq", "en-US", "/pv", "10.0.0", "/o")
        # Whatever scale a screen has, it is in the one package: nothing is parted into packages of its own.
        settings.write_text(re.sub(r"<packaging>.*?</packaging>", "", settings.read_text(encoding="utf-8"), flags=re.S), encoding="utf-8")
        run(tool("makepri"), "new", "/pr", inside, "/cf", settings, "/mn", inside / "AppxManifest.xml", "/of", inside / "resources.pri", "/o")
        asked.output.parent.mkdir(parents=True, exist_ok=True)
        # This reads the manifest as the Store does and refuses what Windows would not take.
        run(tool("makeappx"), "pack", "/d", inside, "/p", asked.output, "/o")
    print(f"{asked.output}: {asked.output.stat().st_size / 1e6:.0f} MB, version {version}.0, for {asked.name}")


if __name__ == "__main__":
    main()
