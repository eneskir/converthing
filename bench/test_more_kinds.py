"""Kinds that are only read: pictures of games and film programs, sounds of players and discs, videos of studios.

FFmpeg writes most of the samples. DDS, DSF and XBM are written here. There is no program here that writes APE.
"""

from __future__ import annotations

import struct
import subprocess
import sys
import tempfile
import unittest
import wave
from pathlib import Path

import numpy as np
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

WIDTH, HEIGHT = 64, 48
RATE = 44100


def ffmpeg(*said: object) -> None:
    subprocess.run(["ffmpeg", "-v", "error", "-y", *map(str, said)], check=True, timeout=HANGS_AFTER)


def colours(has_cover: bool = False) -> np.ndarray:
    down, across = np.mgrid[0:HEIGHT, 0:WIDTH]
    parts = [across * 4 % 256, down * 5 % 256, (across + down) * 2 % 256]
    if has_cover:
        parts.append(np.clip(across * 5, 0, 255))
    return np.stack(parts, axis=-1).astype(np.uint8)


def on_a_screen(light: np.ndarray) -> np.ndarray:
    return np.where(light <= 0.0031308, light * 12.92, 1.055 * np.maximum(light, 1e-9) ** (1 / 2.4) - 0.055) * 255


def tone() -> np.ndarray:
    at = np.arange(RATE * 2) / RATE
    return (np.sin(2 * np.pi * 440 * at) * 9000 + np.sin(2 * np.pi * 1330 * at) * 4000).astype(np.int16)


def write_wave(path: Path, sound: np.ndarray) -> None:
    with wave.open(str(path), "wb") as file:
        file.setnchannels(1)
        file.setsampwidth(2)
        file.setframerate(RATE)
        file.writeframes(sound.tobytes())


def read_wave(path: Path) -> tuple[np.ndarray, int]:
    """The first channel, from -1 to 1, and how many numbers it has in a second."""
    room = path.with_suffix(".f32")
    ffmpeg("-i", path, "-f", "f32le", "-ac", 1, room)
    with wave.open(str(path)) as file:
        return np.fromfile(room, np.float32), file.getframerate()


def likeness(made: np.ndarray, sound: np.ndarray) -> float:
    """How alike two sounds are where they fit best. Packed sounds begin with a little silence."""
    span = slice(RATE // 2, RATE)
    known = sound[span] / 32768
    best = 0.0
    for shift in range(-3000, 3000):
        part = made[span.start + shift:span.stop + shift]
        if len(part) == len(known) and abs(part[:200] @ known[:200]) > 0.9 * np.linalg.norm(part[:200]) * np.linalg.norm(known[:200]):
            best = max(best, float(part @ known / (np.linalg.norm(part) * np.linalg.norm(known) + 1e-9)))
    return best


def dds(dots: np.ndarray) -> bytes:
    """Without packing, blue first."""
    masks = struct.pack("<5I", 32, 0xFF0000, 0xFF00, 0xFF, 0xFF000000)
    form = struct.pack("<II4s", 32, 0x41, b"") + masks
    head = struct.pack("<7I44x", 124, 0x100F, HEIGHT, WIDTH, WIDTH * 4, 0, 1) + form + struct.pack("<5I", 0x1000, 0, 0, 0, 0)
    return b"DDS " + head + dots[..., [2, 1, 0, 3]].tobytes()


def dds_packed(colour: int) -> bytes:
    """DXT1: every block of 4 x 4 dots holds two colours, here the same."""
    form = struct.pack("<II4s5I", 32, 4, b"DXT1", 0, 0, 0, 0, 0)
    head = struct.pack("<7I44x", 124, 0x81007, HEIGHT, WIDTH, WIDTH * HEIGHT // 2, 0, 1) + form + struct.pack("<5I", 0x1000, 0, 0, 0, 0)
    return b"DDS " + head + struct.pack("<HHI", colour, colour, 0) * (WIDTH * HEIGHT // 16)


def dsf(sound: np.ndarray) -> bytes:
    """Single bits, 64 for every number of the sound: each tells whether the sound is above what the bits before it add up to."""
    block = 4096
    wanted = np.repeat(sound / 32768, 64)
    bits = np.empty(len(wanted), np.uint8)
    first = second = 0.0
    for at, height in enumerate(wanted.tolist()):
        bit = second >= 0
        back = 1.0 if bit else -1.0
        first += height - back
        second += first - back
        bits[at] = bit
    data = np.packbits(bits, bitorder="little").tobytes()
    data += bytes(-len(data) % block)
    form = struct.pack("<4sQ6IQII", b"fmt ", 52, 1, 0, 1, 1, RATE * 64, 1, len(bits), block, 0)
    body = struct.pack("<4sQ", b"data", 12 + len(data)) + data
    return struct.pack("<4sQQQ", b"DSD ", 28, 28 + len(form) + len(body), 0) + form + body


class MoreKinds(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.converter = build()

    def setUp(self) -> None:
        room = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(room.cleanup)
        self.room = Path(room.name)

    def convert(self, source: Path, ending: str) -> tuple[Path, str]:
        out = self.room / "out"
        done = subprocess.run([self.converter, source, out, "--to", ending, "--overwrite"], capture_output=True, encoding="utf-8",
                              timeout=HANGS_AFTER)
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        return out / f"{source.stem}.{ending}", done.stdout + done.stderr

    def sample(self, name: str, dots: np.ndarray, *said: str) -> Path:
        first, made = self.room / "first.png", self.room / name
        Image.fromarray(dots).save(first)
        ffmpeg("-i", first, *said, made)
        return made

    def assert_dots(self, source: Path, wanted: np.ndarray, off: int = 0) -> None:
        with Image.open(self.convert(source, "png")[0]) as made:
            found = np.asarray(made.convert("RGBA" if wanted.shape[-1] == 4 else "RGB")).astype(int)
        self.assertEqual(found.shape, wanted.shape)
        if wanted.shape[-1] == 4:
            seen = wanted[..., 3] > 0
            found, wanted = found[seen], wanted[seen]
        self.assertLessEqual(int(np.abs(found - wanted.astype(int)).max()), off)

    def test_pictures_keep_every_dot(self) -> None:
        plain, clear = colours(), colours(has_cover=True)
        grey = np.repeat(plain[..., :1], 3, axis=-1)
        lines = np.where(plain[..., :1] > 127, 255, 0).astype(np.uint8)
        xbm = self.room / "a.xbm"
        # The lowest bit of a byte is its first dot, and what is set is ink.
        ink = np.packbits(lines[..., 0] == 0, axis=1, bitorder="little")
        numbers = ", ".join(f"0x{byte:02x}" for byte in ink.ravel())
        written = [f"#define a_width {WIDTH}", f"#define a_height {HEIGHT}", "static unsigned char a_bits[] = {", numbers, "};"]
        xbm.write_text(chr(10).join(written))
        (self.room / "a.dds").write_bytes(dds(clear))
        (self.room / "packed.dds").write_bytes(dds_packed(0xF800))
        red = np.zeros_like(plain)
        red[..., 0] = 255
        for source, wanted in {
            self.sample("a.tga", plain): plain,
            self.sample("clear.tga", clear): clear,
            self.sample("flat.tga", plain, "-rle", "0"): plain,
            self.sample("a.qoi", clear): clear,
            self.sample("a.pcx", plain): plain,
            self.sample("a.ppm", plain): plain,
            self.sample("a.pgm", grey, "-pix_fmt", "gray"): grey,
            self.sample("a.pbm", np.repeat(lines, 3, axis=-1), "-pix_fmt", "monob"): np.repeat(lines, 3, axis=-1),
            self.sample("a.pam", clear): clear,
            self.room / "a.dds": clear,
            self.room / "packed.dds": red,
        }.items():
            with self.subTest(source.name):
                self.assert_dots(source, wanted)
        with self.subTest("a.xbm"):
            self.assert_dots(xbm, np.repeat(lines, 3, axis=-1))

    def test_a_picture_is_known_by_what_is_in_it(self) -> None:
        for name in ("a.qoi", "a.pcx", "a.ppm", "a.exr", "a.hdr"):
            with self.subTest(name):
                said = ["-pix_fmt", "gbrpf32le"] if name in ("a.exr", "a.hdr") else []
                source = self.sample(name, colours(), *said)
                self.convert(source.replace(source.with_suffix(".dat")), "png")

    def test_light_looks_as_on_a_screen(self) -> None:
        down, across = np.mgrid[0:HEIGHT, 0:WIDTH]
        many = np.stack([across / (WIDTH - 1), down / (HEIGHT - 1), np.full((HEIGHT, WIDTH), 0.5)], axis=-1).astype(np.float32)
        grey = np.repeat(across[..., None] / (WIDTH - 1), 3, axis=-1).astype(np.float32)
        for ending in ("exr", "pfm", "hdr"):
            for strength, light in ((1.0, many), (8.0, grey)):
                with self.subTest(f"{ending} {strength}"):
                    shown = on_a_screen(light)
                    raw, source = self.room / "light.raw", self.room / f"light.{ending}"
                    raw.write_bytes(np.moveaxis(light[..., [1, 2, 0]] * strength, -1, 0).tobytes())
                    ffmpeg("-f", "rawvideo", "-pix_fmt", "gbrpf32le", "-s", f"{WIDTH}x{HEIGHT}", "-i", raw, source)
                    if ending == "hdr":
                        # Its numbers are coarse, so it holds other light than was written.
                        ffmpeg("-i", source, "-pix_fmt", "gbrpf32le", "-f", "rawvideo", raw)
                        held = np.moveaxis(np.fromfile(raw, np.float32).reshape(3, HEIGHT, WIDTH), 0, -1)[..., [2, 0, 1]] / strength
                        shown = on_a_screen(held)
                    made, told = self.convert(source, "png")
                    self.assertEqual("HDR colours became ordinary ones" in told, strength > 1, told)
                    with Image.open(made) as picture:
                        # Pillow cuts grey of two bytes off instead of making it smaller.
                        is_deep = picture.mode.startswith("I")
                        found = np.asarray(picture if is_deep else picture.convert("RGB")).astype(float)
                    if is_deep:
                        found = np.repeat(found[..., None] / 257, 3, axis=-1)
                    if strength == 1:
                        self.assertLessEqual(np.abs(found - shown).max(), 1)
                    else:
                        # What was brighter than white can still be told apart.
                        reds = found[0, :, 0]
                        self.assertTrue((np.diff(reds) >= 0).all(), reds)
                        self.assertGreater(reds[-1] - reds[WIDTH // 4], 5)

    def test_sounds_that_lose_nothing_are_the_same(self) -> None:
        first, sound = self.room / "first.wav", tone()
        write_wave(first, sound)
        for name in ("a.caf", "a.wv", "a.tta", "a.au"):
            with self.subTest(name):
                ffmpeg("-i", first, *(["-c:a", "pcm_s16be"] if name in ("a.caf", "a.au") else []), self.room / name)
                for ending in ("wav", "flac"):
                    made, _ = self.convert(self.room / name, ending)
                    if ending == "flac":
                        ffmpeg("-i", made, made.with_suffix(".wav"))
                    with wave.open(str(made.with_suffix(".wav"))) as file:
                        self.assertEqual(file.readframes(file.getnframes()), sound.tobytes())

    def test_packed_sounds_and_single_bits_are_the_same_tone(self) -> None:
        first, sound = self.room / "first.wav", tone()
        write_wave(first, sound)
        (self.room / "a.dsf").write_bytes(dsf(sound))
        for name, said in {"a.mka": ["-c:a", "libopus"], "a.ac3": [], "a.eac3": [], "a.dts": ["-strict", "-2"], "a.dsf": None}.items():
            with self.subTest(name):
                if said is not None:
                    ffmpeg("-i", first, *said, self.room / name)
                made, _ = self.convert(self.room / name, "wav")
                found, rate = read_wave(made)
                self.assertAlmostEqual(len(found) / rate, 2, delta=0.1)
                if rate != RATE:
                    same = made.with_name("same.wav")
                    ffmpeg("-i", made, "-ar", RATE, same)
                    found, _ = read_wave(same)
                self.assertGreater(likeness(found, sound), 0.99)

    def test_videos_keep_size_length_and_picture(self) -> None:
        for name, said in {
            "a.ogv": ["-c:v", "libtheora", "-q:v", 9, "-c:a", "libvorbis"],
            "a.mxf": ["-c:v", "mpeg2video", "-b:v", "8M", "-c:a", "pcm_s16le", "-ar", 48000],
            "a.dv": ["-target", "pal-dv"],
            "a.rm": ["-c:v", "rv20", "-b:v", "3M", "-an"],
        }.items():
            with self.subTest(name):
                source = self.room / name
                ffmpeg("-f", "lavfi", "-i", "testsrc2=s=352x288:r=25:d=2", "-f", "lavfi", "-i", "sine=d=2", *said, source)
                made, _ = self.convert(source, "mp4")
                stills = []
                for at, file in enumerate((source, made)):
                    still = self.room / f"{at}.png"
                    ffmpeg("-ss", 1, "-i", file, "-frames:v", 1, "-vf", "scale=352:288", still)
                    stills.append(np.asarray(Image.open(still).convert("L")).astype(float))
                self.assertLess(np.abs(stills[0] - stills[1]).mean(), 6)
                probe = subprocess.run(["ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", made],
                                       capture_output=True, text=True, check=True, timeout=HANGS_AFTER)
                self.assertAlmostEqual(float(probe.stdout), 2, delta=0.15)

    def test_what_is_cut_or_noise_is_told(self) -> None:
        whole = {name: self.sample(name, colours(), *said).read_bytes() for name, said in {
            "a.tga": [], "a.exr": ["-pix_fmt", "gbrpf32le"], "a.hdr": ["-pix_fmt", "gbrpf32le"], "a.qoi": [], "a.pcx": [], "a.ppm": []}.items()}
        whole["a.dds"] = dds(colours(has_cover=True))
        noise = np.random.default_rng(3).integers(0, 256, 4000, np.uint8).tobytes()
        for name, data in whole.items():
            for part, content in {"cut": data[: len(data) // 3], "noise": data[:32] + noise, "head": data[:20]}.items():
                with self.subTest(f"{name} {part}"):
                    source = self.room / f"{part}-{name}"
                    source.write_bytes(content)
                    done = subprocess.run([self.converter, source, self.room / "out", "--to", "png", "--overwrite"], capture_output=True,
                                          encoding="utf-8", timeout=HANGS_AFTER)
                    self.assertNotEqual(done.returncode, PANIC, done.stderr)
                    self.assertNotIn("panicked", done.stdout + done.stderr)
                    if part != "noise" and done.returncode == 0:
                        self.assertIn("could not be read", done.stdout + done.stderr)


if __name__ == "__main__":
    unittest.main()
