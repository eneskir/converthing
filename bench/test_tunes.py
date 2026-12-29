"""The notes of a MIDI file are heard at their height and at their time, in every kind of sound."""

from __future__ import annotations

import os
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

BEAT, RATE = 480, 48_000
# Piano keys, one each half second: do re mi fa sol la si do.
SCALE = [60, 62, 64, 65, 67, 69, 71, 72]

Event = tuple[int, bytes]


def number(value: int) -> bytes:
    out = [value & 127]
    while value := value >> 7:
        out.insert(0, value & 127 | 128)
    return bytes(out)


def track(events: list[Event]) -> bytes:
    data, now = b"", 0
    for at, event in sorted(events, key=lambda one: one[0]):
        data += number(at - now) + event
        now = at
    data += b"\0\xff\x2f\0"
    return b"MTrk" + struct.pack(">I", len(data)) + data


def tune(*tracks: list[Event], tempo: int = 500_000) -> bytes:
    head = [(0, b"\xff\x51\x03" + tempo.to_bytes(3, "big"))]
    return b"MThd" + struct.pack(">IHHH", 6, 1, len(tracks) + 1, BEAT) + b"".join(track(one) for one in (head, *tracks))


def keys(notes: list[int], program: int = 0, channel: int = 0, loud: int = 90) -> list[Event]:
    events = [(0, bytes([0xC0 | channel, program]))]
    for at, note in enumerate(notes):
        events += [(at * BEAT, bytes([0x90 | channel, note, loud])), (at * BEAT + BEAT * 9 // 10, bytes([0x80 | channel, note, 0]))]
    return events


@unittest.skipUnless(os.environ.get("CONVERTHING_MUSIC"), "needs CONVERTHING_MUSIC")
class Tunes(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()

    def setUp(self) -> None:
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        self.room = Path(room.name)

    def convert(self, name: str, data: bytes, ending: str, *more: str, **world: str) -> tuple[subprocess.CompletedProcess[str], Path]:
        source = self.room / name
        source.write_bytes(data)
        out = self.room / "made"
        done = subprocess.run([self.program, source, out, "--to", ending, "--overwrite", *more], capture_output=True, text=True,
                              encoding="utf-8", timeout=HANGS_AFTER, env=os.environ | world)
        self.assertNotEqual(done.returncode, PANIC, done.stderr)
        return done, out / f"{source.stem}.{ending}"

    def heard(self, name: str, data: bytes, ending: str, *more: str) -> np.ndarray:
        done, made = self.convert(name, data, ending, *more)
        self.assertEqual(done.returncode, 0, done.stderr + done.stdout)
        run = subprocess.run(["ffmpeg", "-v", "error", "-i", made, "-ac", "1", "-ar", str(RATE), "-f", "f32le", "-"], capture_output=True, check=True, timeout=HANGS_AFTER)
        return np.frombuffer(run.stdout, np.float32)

    def assert_heard(self, sound: np.ndarray, second: float, note: int) -> None:
        """The ground tone of the note is the loudest within a tone around it, and it is there."""
        part = sound[int((second + 0.1) * RATE):int((second + 0.4) * RATE)]
        power = abs(np.fft.rfft(part * np.hanning(len(part)), RATE * 4))
        height = 440 * 2 ** ((note - 69) / 12)
        near = slice(int(height * 4 * 2 ** (-2.5 / 12)), int(height * 4 * 2 ** (2.5 / 12)))
        found = (near.start + int(power[near].argmax())) / 4
        self.assertLess(abs(12 * np.log2(found / height)), 0.3, f"note {note} at {second} s: {found:.1f} Hz")
        self.assertGreater(power[near].max(), power.max() * 0.05)

    def test_each_note_is_heard_in_every_kind(self) -> None:
        for ending in ("wav", "mp3", "flac", "m4a", "ogg", "aiff", "aac"):
            with self.subTest(ending):
                sound = self.heard("scale.mid", tune(keys(SCALE)), ending)
                self.assertTrue(4.0 < len(sound) / RATE < 9.0, len(sound) / RATE)
                for at, note in enumerate(SCALE):
                    self.assert_heard(sound, at * 0.5, note)

    def test_it_is_loud_but_never_cut(self) -> None:
        crowd = [keys([48 + channel * 3] * 4, 48 + channel, channel, 127) for channel in range(9)]
        for name, data in {"one": tune(keys(SCALE, loud=20)), "crowd": tune(*crowd)}.items():
            with self.subTest(name):
                done, made = self.convert(f"{name}.mid", data, "wav")
                self.assertEqual(done.returncode, 0, done.stderr)
                run = subprocess.run(["ffmpeg", "-v", "error", "-i", made, "-f", "f32le", "-"], capture_output=True, check=True, timeout=HANGS_AFTER)
                self.assertAlmostEqual(float(abs(np.frombuffer(run.stdout, np.float32)).max()), 0.891, delta=0.005)

    def test_the_speed_and_a_part(self) -> None:
        slow = self.heard("slow.mid", tune(keys(SCALE), tempo=1_000_000), "wav")
        for at in (0, 3, 7):
            self.assert_heard(slow, at * 1.0, SCALE[at])
        part = self.heard("part.mid", tune(keys(SCALE)), "wav", "--part", "1-2")
        self.assertAlmostEqual(len(part) / RATE, 1.0, delta=0.05)
        self.assert_heard(part, 0.0, SCALE[2])

    def test_other_wrappings_and_letters(self) -> None:
        notes = tune(keys(SCALE))
        wrapped = b"RIFF" + struct.pack("<I", len(notes) + 12) + b"RMIDdata" + struct.pack("<I", len(notes)) + notes
        for name, data in {"windows.rmi": wrapped, "şarkı 歌.kar": notes}.items():
            with self.subTest(name):
                self.assert_heard(self.heard(name, data, "wav"), 0.5, SCALE[1])

    def test_a_picture_and_a_video(self) -> None:
        for ending in ("png", "mp4"):
            with self.subTest(ending):
                done, made = self.convert("scale.mid", tune(keys(SCALE)), ending)
                self.assertEqual(done.returncode, 0, done.stderr)
                self.assertGreater(made.stat().st_size, 2000)

    def test_what_cannot_be_played_says_so(self) -> None:
        for name, data in {"empty": tune([]), "head": b"MThd", "broken": b"MThd\0\0\0\6\0\1\0\1\1\xe0MTrk\0\0"}.items():
            with self.subTest(name):
                done, made = self.convert(f"{name}.mid", data, "mp3")
                self.assertNotEqual(done.returncode, 0)
                self.assertFalse(made.exists())
        done, _ = self.convert("scale.mid", tune(keys(SCALE)), "mp3", CONVERTHING_MUSIC=str(self.room))
        self.assertIn("missing", done.stderr)

    def test_nothing_is_written_down(self) -> None:
        done, _ = self.convert("scale.mid", tune(keys(SCALE)), "txt")
        self.assertNotEqual(done.returncode, 0)

    def test_nothing_stays_behind(self) -> None:
        self.convert("scale.mid", tune(keys(SCALE)), "mp3")
        self.assertEqual([path.name for path in (self.room / "made").iterdir()], ["scale.mp3"])


if __name__ == "__main__":
    unittest.main()
