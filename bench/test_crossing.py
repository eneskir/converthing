"""A sound becomes a picture and that sound again, byte for byte, and the other way round."""

from __future__ import annotations

import struct
import subprocess
import sys
import tempfile
import unittest
import zlib
from pathlib import Path

import numpy as np
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER, given  # noqa: E402
from test_converter import build  # noqa: E402
from test_pictures import scene  # noqa: E402

RATE = 44_100
SOUNDS = ("wav", "mp3", "flac", "ogg", "m4a", "aac", "aiff")
SEEN = {"png": "PNG", "jpg": "JPEG", "webp": "WEBP"}
CAME_FROM = b"[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://example.com/\r\n"


def ffmpeg(*words: object, data: bytes | None = None) -> bytes:
    command = ["ffmpeg", "-v", "error", "-y", *map(str, words)]
    run = subprocess.run(command, capture_output=True, timeout=HANGS_AFTER) if data is None else given(command, data)
    run.check_returncode()
    return run.stdout


def tune(seconds: float) -> np.ndarray:
    """Notes that begin, fade and overlap."""
    at = np.arange(int(seconds * RATE)) / RATE
    sound = np.zeros(len(at))
    for number in range(int(seconds * 4)):
        begin, tone = number / 4, 220 * 2 ** ((number * 7 % 24) / 12)
        here = at >= begin
        since = at[here] - begin
        for part in range(1, 5):
            sound[here] += np.sin(2 * np.pi * tone * part * since) * np.exp(-since * 4 * part) / part
    return sound / np.abs(sound).max() * 0.8


def write_sound(path: Path, sound: np.ndarray, *words: str) -> Path:
    ffmpeg("-f", "f32le", "-ar", RATE, "-ac", 1, "-i", "pipe:0", *words, path, data=sound.astype("<f4").tobytes())
    return path


def read_sound(path: Path) -> np.ndarray:
    return np.frombuffer(ffmpeg("-i", path, "-ac", 1, "-ar", RATE, "-f", "f32le", "pipe:1"), "<f4").astype(float)


def without_grain(picture: Image.Image) -> Image.Image:
    """As a program leaves it that changes every dot a little."""
    return Image.fromarray(np.asarray(picture.convert("RGB")) & 0xFC)


def distance(one: np.ndarray, other: np.ndarray) -> float:
    """How far what is heard of them lies apart: 0 is the same, 1 is no sound at all."""
    length = min(len(one), len(other))
    spectra = []
    for sound in (one[:length], other[:length]):
        sound = sound / np.sqrt((sound**2).mean())
        moments = np.lib.stride_tricks.sliding_window_view(sound, 2048)[::512]
        spectra.append(np.abs(np.fft.rfft(moments * np.hanning(2048), axis=1)))
    return float(np.linalg.norm(spectra[0] - spectra[1]) / np.linalg.norm(spectra[0]))


class Crossing(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.converter = build()

    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def convert(self, file: Path, to: str, *words: str, fails: bool = False) -> tuple[Path, str]:
        output = Path(tempfile.mkdtemp(dir=self.folder))
        command = [self.converter, file, output, "--to", to, *words]
        run = subprocess.run(command, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(run.returncode != 0, fails, run.stdout + run.stderr)
        self.assertEqual([path.name for path in output.iterdir()], [] if fails else [f"{file.stem}.{to}"])
        return output / f"{file.stem}.{to}", run.stdout + run.stderr

    def test_a_sound_comes_back_from_its_picture_byte_for_byte(self) -> None:
        sound = tune(3)
        for ending in SOUNDS:
            first = write_sound(self.folder / f"a sound.{ending}", sound)
            for to, *words in (("png",), ("png", "--wave"), ("jpg",), ("webp",)):
                with self.subTest(ending, to=to, words=words):
                    picture, told = self.convert(first, to, *words)
                    self.assertIn("nothing lost", told)
                    with Image.open(picture) as seen:
                        self.assertEqual((seen.format, seen.size), (SEEN[to], (1920, 1080)))
                        seen.load()
                    again, told = self.convert(picture, ending)
                    self.assertEqual(again.read_bytes(), first.read_bytes())
                    self.assertNotIn("similar", told)

    def test_a_picture_comes_back_from_its_sound_byte_for_byte(self) -> None:
        dots = np.random.default_rng(3).integers(0, 255, (90, 160, 3), dtype=np.uint8)
        for ending, kind in SEEN.items():
            for to in SOUNDS:
                with self.subTest(ending, to=to):
                    first = self.folder / f"a picture.{ending}"
                    Image.fromarray(dots).save(first, kind)
                    sound, told = self.convert(first, to)
                    self.assertIn("nothing lost", told)
                    self.assertGreater(len(read_sound(sound)), 10 * RATE)
                    again, _ = self.convert(sound, ending)
                    self.assertEqual(again.read_bytes(), first.read_bytes())

    def test_a_large_original_travels_too(self) -> None:
        """Larger than one piece of a FLAC, and many pages of an Ogg."""
        first = self.folder / "large.png"
        Image.fromarray(np.random.default_rng(3).integers(0, 255, (2400, 2700, 3), dtype=np.uint8)).save(first)
        self.assertGreater(first.stat().st_size, 1 << 24)
        for to in SOUNDS:
            with self.subTest(to):
                sound, told = self.convert(first, to)
                self.assertIn("nothing lost", told)
                self.assertGreater(len(read_sound(sound)), 5 * RATE)
                self.assertEqual(self.convert(sound, "png")[0].read_bytes(), first.read_bytes())

    def test_the_original_is_what_becomes_another_kind(self) -> None:
        first = write_sound(self.folder / "song.flac", tune(3))
        picture, _ = self.convert(first, "png")
        again, told = self.convert(picture, "wav")
        self.assertLess(distance(read_sound(first), read_sound(again)), 0.001)
        self.assertNotIn("similar", told)

    def test_a_carried_file_goes_on_to_the_next(self) -> None:
        first = write_sound(self.folder / "song.flac", tune(3))
        picture, _ = self.convert(first, "png")
        for to in ("jpg", "webp"):
            with self.subTest(to):
                other, told = self.convert(picture, to)
                self.assertNotIn("too large", told)
                self.assertEqual(self.convert(other, "flac")[0].read_bytes(), first.read_bytes())
        dots = self.folder / "dots.png"
        Image.fromarray(np.random.default_rng(3).integers(0, 255, (90, 160, 3), dtype=np.uint8)).save(dots)
        sound, _ = self.convert(self.convert(dots, "wav")[0], "flac")
        self.assertEqual(self.convert(sound, "png")[0].read_bytes(), dots.read_bytes())

    def test_a_long_sound_is_drawn_in_lines_and_read_from_them(self) -> None:
        for minutes, high in ((1, 1080), (2.5, 1080), (6, 1616)):
            with self.subTest(minutes):
                sound = np.concatenate([tune(10) * (0.5 + 0.5 * (part % 2)) for part in range(int(minutes * 6))])
                picture, _ = self.convert(write_sound(self.folder / f"long {minutes}.wav", sound), "png")
                other = self.folder / f"saved again {minutes}.png"
                with Image.open(picture) as seen:
                    self.assertEqual(seen.size, (1920, high))
                    without_grain(seen).save(other)
                again, told = self.convert(other, "wav")
                self.assertIn("only similar", told)
                heard = read_sound(again)
                self.assertEqual(len(heard), len(sound))
                # In the first line, over the end of a line, and in the last.
                for at in (0, len(sound) // 2 - 5 * RATE, len(sound) - 10 * RATE):
                    self.assertLess(distance(sound[at : at + 10 * RATE], heard[at : at + 10 * RATE]), 0.2)

    def test_a_sound_stays_in_the_grain_of_a_picture_that_was_saved_again(self) -> None:
        for seconds, ending, words in ((12, "mp3", []), (90, "wav", []), (90, "wav", ["--wave"])):
            sound = np.resize(tune(10), seconds * RATE)
            first = write_sound(self.folder / f"song {seconds}.{ending}", sound)
            picture, _ = self.convert(first, "png", *words)
            for name, mode, more in (("a.png", "RGB", {}), ("b.png", "RGBA", {}), ("c.tif", "RGB", {}), ("d.webp", "RGB", {"lossless": True})):
                with self.subTest(name, seconds=seconds, words=words):
                    other = self.folder / name
                    with Image.open(picture) as seen:
                        seen.convert(mode).save(other, **more)
                    self.assertNotIn(b"converthing1", other.read_bytes())
                    again, told = self.convert(other, ending)
                    if ending == "mp3":
                        # It is so small that it is there itself.
                        self.assertEqual(again.read_bytes(), first.read_bytes())
                        self.assertIn("nothing lost", told)
                    else:
                        self.assertIn("small copy", told)
                        heard = read_sound(again)
                        self.assertAlmostEqual(len(heard), len(sound), delta=2)
                        self.assertLess(distance(sound, heard), 0.1)

    def test_an_original_that_was_taken_out_does_not_come_back(self) -> None:
        """Neither from what is beside the dots nor from the dots, whatever program saved the picture meanwhile."""
        sound = write_sound(self.folder / "speech.wav", tune(5))
        photo = self.folder / "photo.png"
        Image.fromarray(np.random.default_rng(3).integers(0, 255, (90, 160, 3), dtype=np.uint8)).save(photo)
        carriers = [(sound, self.convert(sound, "png")[0], "wav"), *((photo, self.convert(photo, to)[0], "png") for to in ("wav", "flac"))]
        saved = (("a.png", "RGB", {}), ("b.png", "RGBA", {}), ("c.tif", "RGB", {}), ("d.webp", "RGB", {"lossless": True}), ("e.bmp", "RGB", {}))
        for name, mode, more in saved:
            with Image.open(carriers[0][1]) as seen:
                seen.convert(mode).save(self.folder / name, **more)
            carriers.append((sound, self.folder / name, "wav"))
        traces = lambda path: subprocess.run([self.converter, path, "--traces"], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER).stdout  # noqa: E731
        for first, carrier, back in carriers:
            with self.subTest(carrier.name):
                self.assertIn(": original", traces(carrier))
                clean, _ = self.convert(carrier, carrier.suffix[1:], "--remove", "original")
                self.assertNotIn(": original", traces(clean))
                again, told = self.convert(clean, back)
                self.assertNotEqual(again.read_bytes(), first.read_bytes())
                if back == "wav":
                    self.assertIn("only similar", told)
                    with Image.open(carrier) as one, Image.open(clean) as other:
                        apart = np.abs(np.asarray(one.convert("RGB"), int) - np.asarray(other.convert("RGB"), int))
                    self.assertLessEqual(apart.max(), 3)

    def test_a_picture_that_was_saved_again_still_sounds_similar(self) -> None:
        sound = tune(12)
        first = write_sound(self.folder / "song.wav", sound)
        picture, _ = self.convert(first, "png")
        for name, kind, size, most in (("a.png", "PNG", (1920, 1080), 0.15), ("b.jpg", "JPEG", (1600, 900), 0.4)):
            with self.subTest(name):
                other = self.folder / name
                with Image.open(picture) as seen:
                    without_grain(seen).resize(size, Image.LANCZOS).save(other, kind)
                again, told = self.convert(other, "wav")
                self.assertIn("only similar", told)
                heard = read_sound(again)
                self.assertAlmostEqual(len(heard) / RATE, 12, delta=0.02)
                self.assertLess(distance(sound, heard), most)

    def test_a_changed_picture_does_not_give_the_old_sound(self) -> None:
        first = write_sound(self.folder / "song.wav", tune(3))
        picture, _ = self.convert(first, "png")
        with Image.open(picture) as seen:
            seen.convert("L").save(self.folder / "grey.png")
        bytes_of = lambda path: (self.folder / path).read_bytes() if isinstance(path, str) else path.read_bytes()  # noqa: E731
        piece = lambda data, name: data[(at := data.index(name) - 4) : at + 12 + struct.unpack(">I", data[at : at + 4])[0]]  # noqa: E731
        grey, carried = bytes_of("grey.png"), piece(bytes_of(picture), b"cnVt")
        mixed = self.folder / "mixed.png"
        mixed.write_bytes(grey[:-12] + carried + grey[-12:])
        again, told = self.convert(mixed, "wav")
        self.assertNotEqual(again.read_bytes(), first.read_bytes())
        self.assertIn("only similar", told)

    def test_no_program_comes_out_of_a_picture(self) -> None:
        first = write_sound(self.folder / "song.wav", tune(3))
        picture, _ = self.convert(first, "png")
        data = picture.read_bytes()
        at = data.index(b"cnVt")
        head, program = data[at : at + 32], b"MZ" + bytes(range(256)) * 9
        inside = head + struct.pack("<I", zlib.crc32(program)) + struct.pack("<Q", len(program)) + program
        made_up = self.folder / "made up.png"
        made_up.write_bytes(data[: at - 4] + struct.pack(">I", len(inside) - 4) + inside + struct.pack(">I", zlib.crc32(inside)) + data[-12:])
        again, told = self.convert(made_up, "wav")
        # The first sound is still in the grain of the picture, and nothing else comes out.
        self.assertEqual(again.read_bytes(), first.read_bytes())
        self.assertIn("nothing lost", told)

    def test_no_program_comes_out_of_the_grain(self) -> None:
        program = b"MZ" + bytes(range(256)) * 9
        head = b"cnVt" + bytes([1]) + b"wav     " + struct.pack("<II", len(program), zlib.crc32(program))
        bits = np.unpackbits(np.frombuffer(head + program, np.uint8), bitorder="little")
        dots = np.full((1080, 1920, 3), 90, np.uint8)
        dots.reshape(-1)[: len(bits)] |= bits
        picture = self.folder / "made up.png"
        Image.fromarray(dots).save(picture)
        again, told = self.convert(picture, "wav")
        self.assertEqual(again.read_bytes()[:4], b"RIFF")
        self.assertIn("nothing lost", told)
        self.assertEqual(self.convert(again, "png")[0].read_bytes(), picture.read_bytes())

    def test_a_picture_stays_in_the_grain_of_a_sound_that_was_saved_again(self) -> None:
        small, large = self.folder / "small.png", self.folder / "large.png"
        Image.fromarray(scene(320, 200)).save(small)
        noise = np.random.default_rng(3).integers(-9, 9, (1000, 1600, 3))
        Image.fromarray((scene(1600, 1000) + noise).clip(0, 255).astype(np.uint8)).save(large)
        for picture, is_whole in ((small, True), (large, False)):
            sound, _ = self.convert(picture, "wav")
            for name, words in (("a.wav", ["-af", "pan=stereo|c0=c0|c1=c0"]), ("b.flac", []), ("c.aiff", [])):
                with self.subTest(name, picture=picture.name):
                    other = self.folder / name
                    ffmpeg("-i", sound, *words, other)
                    self.assertNotIn(b"converthing1", other.read_bytes())
                    again, told = self.convert(other, "png")
                    if is_whole:
                        self.assertEqual(again.read_bytes(), picture.read_bytes())
                        self.assertIn("nothing lost", told)
                        continue
                    self.assertIn("small copy", told)
                    with Image.open(again) as seen, Image.open(picture) as first:
                        pair = [np.asarray(one.convert("RGB").resize((160, 100), Image.BOX), float) for one in (seen, first)]
                        self.assertEqual(seen.width * 10 // seen.height, 16)
                    self.assertLess(np.abs(pair[0] - pair[1]).mean() / 255, 0.02)

    def test_where_it_came_from_stays_known(self) -> None:
        first = write_sound(self.folder / "song.wav", tune(3))
        picture, _ = self.convert(first, "png")
        Path(f"{picture}:Zone.Identifier").write_bytes(CAME_FROM)
        again, _ = self.convert(picture, "wav")
        self.assertIn(b"ZoneId=3", Path(f"{again}:Zone.Identifier").read_bytes())

    def test_a_folder_of_songs_leaves_its_cover_alone(self) -> None:
        songs = self.folder / "songs"
        songs.mkdir()
        write_sound(songs / "one.wav", tune(1))
        Image.new("RGB", (64, 64), (200, 90, 30)).save(songs / "cover.jpg")
        output = self.folder / "out"
        run = subprocess.run([self.converter, songs, output, "--to", "mp3"], capture_output=True, timeout=HANGS_AFTER)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual([path.name for path in output.iterdir()], ["one.mp3"])

    def test_the_shortest_silent_and_damaged_sounds(self) -> None:
        for name, sound in (("short", tune(1)[:200]), ("one", np.array([0.5])), ("silent", np.zeros(RATE))):
            for words in ([], ["--wave"]):
                with self.subTest(name, words=words):
                    first = write_sound(self.folder / f"{name}.wav", sound)
                    picture, _ = self.convert(first, "png", *words)
                    self.assertEqual(self.convert(picture, "wav")[0].read_bytes(), first.read_bytes())
                    with Image.open(picture) as seen:
                        seen.convert("RGB").save(self.folder / f"{name} again.png")
                    self.convert(self.folder / f"{name} again.png", "wav")
        broken = self.folder / "broken.wav"
        broken.write_bytes(b"RIFF\x24\0\0\0WAVEfmt \x10\0\0\0")
        self.convert(broken, "png", fails=True)

    def test_a_clear_picture_is_silent_where_nothing_is(self) -> None:
        dots = np.zeros((200, 200, 4), np.uint8)
        dots[...] = (255, 255, 255, 0)
        dots[90:110, 100:] = (255, 255, 255, 255)
        first = self.folder / "clear.png"
        Image.fromarray(dots).save(first)
        heard = read_sound(self.convert(first, "wav")[0])
        left, right = np.abs(heard[: len(heard) // 2 - RATE // 4]).max(), np.abs(heard[len(heard) // 2 + RATE // 4 :]).max()
        self.assertLess(left, right / 50)


if __name__ == "__main__":
    unittest.main()
