"""Tries to break the converter: damaged files of every kind, a kill at any moment, many at once, names and places nobody
thinks of. The originals must stay as they are, nothing half done may look like a result, and it never crashes.

Usage: python -X utf8 -m unittest discover -s bench -p "test_breaking.py"   (from the repository root)
"""
import hashlib
import random
import re
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from PIL import Image

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402
from test_every import archives, designs, papers, pictures, playing, texts, titles, values  # noqa: E402
from test_playing import ffmpeg  # noqa: E402

PANIC = 101
MAKERS = (pictures, playing, papers, texts, titles, designs, values, archives)
# Office opens these itself, one after another and slowly; test_office has its own damaged files.
BY_OFFICE = {"doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp", "rtf"}
HANDS = 4
KILLS = 24


def sums(folder: Path) -> dict[str, str]:
    return {str(path.relative_to(folder)): hashlib.sha256(path.read_bytes()).hexdigest() for path in sorted(folder.rglob("*")) if path.is_file()}


def damaged(data: bytes, chance: random.Random) -> dict[str, bytes]:
    flipped = bytearray(data)
    for _ in range(max(4, len(data) // 5000)):
        flipped[chance.randrange(len(flipped))] = chance.randrange(256)
    head = bytearray(data)
    for _ in range(6):
        head[chance.randrange(min(len(head), 512))] = chance.randrange(256)
    middle = len(data) // 2
    return {
        "cut": data[:chance.randrange(1, len(data))],
        "short": data[:min(len(data) - 1, 40)],
        "flipped": bytes(flipped),
        "head": bytes(head),
        "hole": data[:middle] + bytes(min(4096, len(data) - middle)) + data[middle + 4096:],
        "twice": data + data[:middle],
    }


class Breaking(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()

    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.home = Path(folder.name)
        self.out = self.home / "out"
        self.out.mkdir()

    def ask(self, *words: object, patience: float = HANGS_AFTER) -> subprocess.CompletedProcess[str]:
        return subprocess.run([self.program, *map(str, words)], capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=patience)

    def offers(self, path: Path) -> list[str]:
        """No file can become a program, and the refusal names what it can become."""
        return re.findall(r"[.]([0-9a-z]+)", self.ask(path, self.home / "none", "--to", "exe").stderr.partition("it can become ")[2])

    def left(self) -> list[str]:
        """What lies beside the results and is none."""
        return [path.name for path in self.out.rglob("*") if path.name.endswith(".part") or path.is_file() and path.stat().st_size == 0]

    def test_damaged_files_of_every_kind(self) -> None:
        whole, broken = self.home / "whole", self.home / "broken"
        broken.mkdir()
        chance = random.Random(7)
        jobs = []
        for make in MAKERS:
            folder = whole / make.__name__
            folder.mkdir(parents=True)
            make(folder)
            for source in sorted(one for one in folder.iterdir() if one.suffix[1:] not in BY_OFFICE):
                offers = [to for to in self.offers(source) if to not in BY_OFFICE]
                for harm, data in damaged(source.read_bytes(), chance).items() if offers and source.stat().st_size > 1 else ():
                    path = broken / f"{make.__name__}-{source.stem}-{harm}{source.suffix}"
                    path.write_bytes(data)
                    jobs.append((path, chance.choice(offers)))
        before = sums(broken)
        self.assertGreater(len(jobs), 200)

        def fault(job: tuple[Path, str]) -> str | None:
            path, to = job
            for words in ([path, "--what"], [path, "--traces"], [path, self.out, "--to", to]):
                try:
                    run = self.ask(*words, patience=180)
                except subprocess.TimeoutExpired:
                    return f"{path.name} {words[1:]}: hangs"
                if run.returncode not in (0, 1) or "panicked" in run.stderr:
                    return f"{path.name} {words[-1]}: {run.returncode} {run.stderr[-300:]}"
                if run.returncode == 1 and not run.stderr.strip():
                    return f"{path.name} {words[-1]}: says nothing"
            return None

        with ThreadPoolExecutor(HANDS) as pool:
            faults = [one for one in pool.map(fault, jobs) if one]
        self.assertEqual(faults, [], f"{len(faults)} of {len(jobs)}")
        self.assertEqual(sums(broken), before, "an original was changed")
        self.assertEqual(self.left(), [])

    def test_a_kill_at_any_moment_leaves_nothing_that_looks_done(self) -> None:
        source = self.home / "in"
        source.mkdir()
        ffmpeg("-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25:duration=6", "-f", "lavfi", "-i", "sine=440:duration=6", "-c:v", "mpeg4", "-c:a", "aac", source / "film.avi")
        ffmpeg("-f", "lavfi", "-i", "anoisesrc=duration=60:seed=1", source / "song.wav")
        Image.effect_noise((3000, 2000), 80).convert("RGB").save(source / "photo.png")
        before = sums(source)
        chance = random.Random(3)
        for name, to, more in (("film.avi", "mp4", []), ("song.wav", "flac", ["--recovery"]), ("photo.png", "jpg", []), ("photo.png", "pdf", [])):
            started = time.monotonic()
            whole = self.home / f"whole-{to}"
            self.assertEqual(self.ask(source / name, whole, "--to", to, *more).returncode, 0)
            long = time.monotonic() - started
            sizes = {path.name: path.stat().st_size for path in whole.iterdir()}
            for turn in range(KILLS):
                run = subprocess.Popen([self.program, source / name, self.out, "--to", to, *more], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                time.sleep(chance.uniform(0, long * 1.1))
                run.kill()
                run.wait()
                time.sleep(0.05)
                for path in self.out.iterdir():
                    if not path.name.endswith(".part"):
                        self.assertAlmostEqual(path.stat().st_size, sizes[path.name], delta=max(64, sizes[path.name] // 50), msg=f"{path.name} after a kill in turn {turn}")
                        path.unlink()
            # The next one that is allowed to end takes away what the killed ones left behind.
            run = self.ask(source / name, self.out, "--to", to, *more)
            self.assertEqual(run.returncode, 0, run.stderr)
            self.assertEqual({path.name for path in self.out.iterdir()}, set(sizes))
            shutil.rmtree(self.out)
            self.out.mkdir()
        self.assertEqual(sums(source), before, "an original was changed")

    def test_many_at_once_never_take_each_others_place(self) -> None:
        places = []
        for number in range(12):
            folder = self.home / f"in-{number}"
            folder.mkdir()
            Image.new("RGB", (64, 48), (number * 20, 90, 30)).save(folder / "photo.png")
            places.append(folder / "photo.png")
        with ThreadPoolExecutor(12) as pool:
            runs = list(pool.map(lambda path: self.ask(path, self.out, "--to", "bmp"), places))
        # One of them gets the name; the others say that it is taken.
        winners = [number for number, run in enumerate(runs) if run.returncode == 0]
        self.assertEqual(len(winners), 1, [run.stderr for run in runs])
        self.assertTrue(all("already exists" in run.stderr for number, run in enumerate(runs) if number not in winners))
        self.assertEqual([path.name for path in self.out.iterdir()], ["photo.bmp"])
        with Image.open(self.out / "photo.bmp") as picture:
            self.assertEqual(picture.getpixel((5, 5))[0], winners[0] * 20)

    def test_names_nobody_thinks_of(self) -> None:
        source = self.home / "in"
        source.mkdir()
        names = ["-to.png", "--overwrite.png", "100% [a] {b} %d %03d.png", "a'b&c;d$e`f.png", "çığ İı ß 写真 🎞️.png", ".png.png", "two  spaces .png", "dots...png",
                 "e\u0301 and é.png", "x" * 200 + ".png", "con_.png", "name.jpg.png", "#hash@at+plus=.png", "right\u200fto\u200eleft.png"]
        for number, name in enumerate(names):
            Image.new("RGB", (32, 24), (number * 10, 0, 0)).save(source / name)
        before = sums(source)
        for name in names:
            for to in ("jpg", "pdf", "webp"):
                run = self.ask("--to", to, "--", source / name, self.out)
                self.assertEqual(run.returncode, 0, f"{name} to {to}: {run.stderr}")
        self.assertEqual(len(list(self.out.iterdir())), 3 * len(names))
        self.assertEqual(self.left(), [])
        run = self.ask(source, self.home / "all", "--to", "gif")
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(sums(source), before)

    def test_a_place_deep_below(self) -> None:
        deep = self.home
        while len(str(deep)) < 300:
            deep = deep / ("folder " + "y" * 40)
        long = Path("//?/" + str(deep).replace("/", chr(92)))
        subprocess.run([sys.executable, "-c", "import os, sys; os.makedirs(sys.argv[1])", str(long).replace("/", chr(92))], check=True)
        photo = self.home / "photo.png"
        Image.new("RGB", (32, 24), "red").save(photo)
        song = self.home / "song.wav"
        ffmpeg("-f", "lavfi", "-i", "sine=440:duration=1", song)
        for source, to in ((photo, "jpg"), (photo, "webp"), (song, "mp3"), (photo, "pdf")):
            run = self.ask(source, deep, "--to", to)
            self.assertIn(run.returncode, (0, 1), run.stderr)
            self.assertNotIn("panicked", run.stderr)
            self.assertEqual(run.returncode, 0, f"to {to}: {run.stderr}")

    def test_files_that_are_held_empty_or_gone(self) -> None:
        photo = self.home / "photo.png"
        Image.new("RGB", (32, 24), "red").save(photo)
        for name in ("empty.png", "empty.mp4", "empty.pdf", "empty.zip", "empty.txt", "empty"):
            (self.home / name).write_bytes(b"")
            run = self.ask(self.home / name, self.out, "--to", "jpg")
            self.assertEqual(run.returncode, 1, name)
            self.assertTrue(run.stderr.strip(), name)
        # The place for the results is a file, or a name no folder can have.
        for place in (photo, self.home / "a|b", self.home / "nul" / "x"):
            run = self.ask(photo, place, "--to", "jpg")
            self.assertEqual(run.returncode, 1, place)
            self.assertNotIn("panicked", run.stderr)
        self.assertEqual(self.left(), [])
        self.assertEqual(list(self.out.iterdir()), [])
        # A file that can only be read is as good as any other, and stays so.
        photo.chmod(0o444)
        run = self.ask(photo, self.out, "--to", "jpg")
        photo.chmod(0o666)
        self.assertEqual(run.returncode, 0, run.stderr)


if __name__ == "__main__":
    unittest.main()
