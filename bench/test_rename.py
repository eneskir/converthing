"""Renames files in watched folders: what converts, what is left alone, and what a stop in the middle leaves behind.

Needs ffmpeg and ffprobe on the PATH.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
import hashlib
import os
import random
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from queue import Queue
from threading import Thread

import pymupdf
from PIL import Image

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_playing import complaints, ffmpeg  # noqa: E402

JOBS = [
    ("pic.png", "jpg"), ("pic.jpg", "png"), ("pic.webp", "jpg"), ("pic.png", "webp"), ("pic.bmp", "png"), ("pic.jpg", "avif"),
    ("tone.wav", "mp3"), ("tone.flac", "mp3"), ("tone.mp3", "flac"), ("tone.wav", "ogg"),
    ("film.mov", "mp4"), ("film.mkv", "mp4"), ("film.mp4", "mp3"), ("film.mp4", "webm"), ("film.mp4", "gif"), ("film.mp4", "mkv"),
]
SAVES = [
    ("tmp", "jpg"), ("crdownload", "jpg"), ("part", "mp4"), ("png", "bak"), ("bak", "png"), ("jpg", "jpeg"),
    ("download", "pdf"), ("jpg", "jpg~"), ("opdownload", "mp3"), ("psd", "tmp"),
]
STEPS = range(1, 8)
CROWD = 10_000


def build():
    shell = HERE.parent / "shell"
    subprocess.run(["cargo", "build", "--release", "--offline", "--quiet", "--example", "rename", "--manifest-path", shell / "Cargo.toml"], check=True)
    return Path(os.environ.get("CARGO_TARGET_DIR", shell / "target")) / "release" / "examples" / "rename.exe"


def make_samples(folder):
    picture = ["-f", "lavfi", "-i", "testsrc2=size=1200x900:rate=1", "-frames:v", "1"]
    tone = ["-f", "lavfi", "-i", "sine=440:duration=20"]
    film = ["-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25:duration=3", "-f", "lavfi", "-i", "sine=300:duration=3", "-pix_fmt", "yuv420p"]
    makes = [[*picture, folder / f"pic.{ending}"] for ending in ("png", "jpg", "webp", "bmp")]
    makes += [[*tone, folder / f"tone.{ending}"] for ending in ("wav", "mp3", "flac")]
    makes += [[*film, folder / f"film.{ending}"] for ending in ("mp4", "mov", "mkv")]
    with ThreadPoolExecutor(4) as pool:
        list(pool.map(lambda words: ffmpeg(*words), makes))


def print_of(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


class Watch:
    """The watcher at work in one folder. Its lines arrive through a thread, so that waiting for one can end."""

    def __init__(self, program, store, folders, any_hand=True, **settings):
        flags = ["--any-hand"] if any_hand else []
        self.process = subprocess.Popen(
            [program, store, "watch", *flags, *folders], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
            text=True, encoding="utf-8", env={**os.environ, **settings})
        self.lines = Queue()
        self.told = []
        Thread(target=self.read, daemon=True).start()
        self.wait("ready")

    def read(self):
        for line in self.process.stdout:
            self.lines.put(line.rstrip())
        self.lines.put(None)

    def wait(self, *starts, seconds=HANGS_AFTER):
        """The next line that begins with one of `starts`."""
        end = time.monotonic() + seconds
        while True:
            line = self.lines.get(timeout=max(end - time.monotonic(), 0.01))
            if line is None:
                raise AssertionError(f"the watcher ended before {starts}: {self.told[-5:]}")
            self.told.append(line)
            if line.startswith(starts):
                return line

    def end(self):
        self.process.stdin.close()
        self.process.wait(HANGS_AFTER)
        while (line := self.lines.get(timeout=HANGS_AFTER)) is not None:
            self.told.append(line)
        return self.told

    def count(self, start):
        return sum(line.startswith(start) for line in self.told)


class RenameTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.samples = Path(folder.name)
        make_samples(cls.samples)

    def setUp(self):
        folder = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(folder.cleanup)
        self.work, self.store = self.room(folder.name)

    def room(self, folder):
        work = Path(folder) / "work"
        work.mkdir(parents=True)
        return work, Path(folder) / "store"

    def watch(self, *folders, **settings):
        watch = Watch(self.program, self.store, folders or [self.work], **settings)

        def stop():
            if watch.process.poll() is None:
                watch.process.kill()
            watch.process.wait()
            watch.process.stdin.close()
            watch.process.stdout.close()

        self.addCleanup(stop)
        return watch

    def ask(self, *words, store=None):
        run = subprocess.run([self.program, store or self.store, *words], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        return run.returncode, run.stdout

    def put(self, sample, name, work=None):
        path = (work or self.work) / name
        shutil.copyfile(self.samples / sample, path)
        return path

    def names(self):
        return sorted(path.name for path in self.work.iterdir())

    def test_every_kind_converts_and_comes_back_byte_for_byte(self):
        watch, was = self.watch(), {}
        for number, (name, to) in enumerate(JOBS):
            old = self.put(name, f"{number:02}{Path(name).suffix}")
            was[old] = print_of(old)
            old.rename(old.with_suffix(f".{to}"))
            with self.subTest(name=name, to=to):
                self.assertIn(f"{number:02}.{to} ", watch.wait("converted", "given back", "LeftAlone"))
                self.assertEqual(complaints(old.with_suffix(f".{to}")), b"")
        watch.end()
        self.assertEqual(self.names(), sorted(f"{number:02}.{to}" for number, (_, to) in enumerate(JOBS)))
        ids = [line.split()[0] for line in self.ask("list")[1].splitlines()]
        self.assertEqual(len(ids), len(JOBS))
        self.ask("undo", *ids)
        self.assertEqual({path: print_of(path) for path in self.work.iterdir()}, was)
        self.assertEqual(list(self.store.iterdir()), [])

    def test_documents_and_pictures_become_each_other(self):
        with pymupdf.open() as file:
            for number in range(2):
                file.new_page(width=200, height=100).insert_text((20, 50), f"Page {number}")
            file.save(self.work / "two.pdf")
        two, picture = self.work / "two.pdf", self.put("pic.png", "pic.png")
        was = {path: print_of(path) for path in (two, picture)}
        watch = self.watch()
        two.rename(two.with_suffix(".jpg"))
        self.assertIn("two.jpg", watch.wait("converted", "given back", "LeftAlone"))
        picture.rename(picture.with_suffix(".pdf"))
        self.assertIn("pic.pdf", watch.wait("converted", "given back", "LeftAlone"))
        watch.end()
        self.assertEqual(self.names(), ["pic.pdf", "two.jpg"])
        self.assertTrue((self.work / "two.jpg").read_bytes().startswith(b"\xff\xd8"))
        self.assertTrue((self.work / "pic.pdf").read_bytes().startswith(b"%PDF-"))
        self.assertIn("only the first page is there", "".join(path.read_text("utf8") for path in self.store.glob("*.json")))
        self.ask("undo", *[line.split()[0] for line in self.ask("list")[1].splitlines()])
        self.assertEqual({path: print_of(path) for path in self.work.iterdir()}, was)

    def test_a_result_that_someone_changed_stays_beside_the_original(self):
        watch = self.watch()
        old = self.put("pic.png", "a.png")
        old.rename(self.work / "a.jpg")
        entry = watch.wait("converted").split()[1]
        with open(self.work / "a.jpg", "ab") as file:
            file.write(b"more")
        self.ask("undo", entry)
        self.assertEqual(self.names(), ["a.jpg", "a.png"])
        self.assertEqual(print_of(old), print_of(self.samples / "pic.png"))

    def test_undo_never_takes_the_place_of_another_file(self):
        watch = self.watch()
        self.put("pic.png", "a.png").rename(self.work / "a.jpg")
        entry = watch.wait("converted").split()[1]
        (self.work / "a.png").write_bytes(b"another one")
        self.assertIn("not back", self.ask("undo", entry)[1])
        self.assertEqual((self.work / "a.png").read_bytes(), b"another one")
        self.assertEqual(self.names(), ["a.jpg", "a.png"])
        self.assertIn(entry, self.ask("list")[1])

    def test_the_old_name_by_hand_brings_the_original_back(self):
        watch = self.watch()
        old = self.put("pic.png", "a.png")
        old.rename(self.work / "a.jpg")
        watch.wait("converted")
        (self.work / "a.jpg").rename(old)
        watch.wait("taken back")
        self.assertEqual(self.names(), ["a.png"])
        self.assertEqual(print_of(old), print_of(self.samples / "pic.png"))
        self.assertEqual(self.ask("list")[1], "")

    def test_a_file_that_a_program_holds_gets_its_name_back(self):
        watch = self.watch()
        old = self.put("pic.png", "a.png")
        # Python opens a file so that it can be read by others, but neither renamed nor deleted.
        old.rename(self.work / "a.jpg")
        with open(self.work / "a.jpg", "rb"):
            self.assertIn("another program is using the file", watch.wait("given back", "converted"))
        self.assertEqual(self.ask("recover")[0], 0)
        self.assertEqual(self.names(), ["a.png"])
        self.assertEqual(print_of(old), print_of(self.samples / "pic.png"))

    def test_a_broken_file_gets_its_name_back(self):
        watch = self.watch()
        old = self.work / "a.png"
        old.write_bytes((self.samples / "pic.png").read_bytes()[:60])
        first = print_of(old)
        old.rename(self.work / "a.jpg")
        watch.wait("given back")
        self.assertEqual(self.names(), ["a.png"])
        self.assertEqual(print_of(old), first)

    def test_programs_that_rename_are_left_alone(self):
        watch = self.watch(any_hand=False)
        for number in range(60):
            self.put("tone.wav", f"{number}.wav").rename(self.work / f"{number}.mp3")
            os.replace(self.put("pic.png", f"s{number}.tmp"), self.work / "saved.jpg")
            self.put("pic.webp", f"d{number}.jpg.crdownload").rename(self.work / f"d{number}.jpg")
        time.sleep(1)
        watch.end()
        self.assertEqual((watch.count("Begun"), watch.count("converted")), (0, 0))
        self.assertGreater(watch.count("LeftAlone"), 0)

    def test_saving_and_downloading_is_no_wish_to_convert(self):
        """With every sign of a hand there: only the endings and what is inside may stop it."""
        watch = self.watch()
        for number in range(3):
            for old, new in SAVES:
                self.put("pic.webp", f"{number}{old}{new}.{old}").rename(self.work / f"{number}{old}{new}.{new}")
                time.sleep(0.35)
        time.sleep(1)
        watch.end()
        self.assertEqual(watch.count("LeftAlone"), 3 * len(SAVES))
        self.assertEqual((watch.count("Begun"), watch.count("converted")), (0, 0))

    def test_what_is_not_to_be_told_goes_and_kept_originals_too(self):
        """The result tells no place any more, the original still does, and it goes under its own name when it was kept long enough."""
        tags = Image.Exif()
        tags[0x013B] = "Somebody"
        tags.get_ifd(0x8825).update({1: "N", 2: (46.0, 12.0, 8.0), 3: "E", 4: (6.0, 8.0, 44.0)})
        old, new = self.work / "İğdır ışık.jpg", self.work / "İğdır ışık.png"
        Image.open(self.samples / "pic.jpg").save(old, exif=tags)
        before = print_of(old)
        watch = self.watch(WITHOUT="place")
        old.rename(new)
        self.assertIn("losses []", watch.wait("converted", "given back"))
        with Image.open(new) as made:
            self.assertEqual((made.getexif().get(0x013B), made.getexif().get_ifd(0x8825)), ("Somebody", {}))
        # A file that tells nothing is no reason for a warning.
        shutil.copy(self.samples / "pic.png", self.work / "plain.png")
        (self.work / "plain.png").rename(self.work / "plain.jpg")
        self.assertIn("losses []", watch.wait("converted", "given back"))
        watch.end()
        away = self.work / "away"
        away.mkdir()
        said = subprocess.run([self.program, self.store, "clear", away], check=True, capture_output=True, text=True, timeout=HANGS_AFTER).stdout
        self.assertEqual(said.strip(), "left 0")
        self.assertEqual((sorted(path.name for path in away.iterdir()), print_of(away / old.name)), (["plain.png", old.name], before))
        self.assertEqual(list(self.store.iterdir()), [])
        self.assertTrue(new.exists())

    def test_a_slip_changes_nothing_until_it_is_mended(self):
        watch = self.watch()
        old = self.put("pic.png", "a.png")
        first = print_of(old)
        slip = old.rename(self.work / "a.kpg")
        watch.wait("Slipped")
        self.assertEqual({path.name: print_of(path) for path in self.work.iterdir()}, {"a.kpg": first})
        again = slip.rename(self.work / "a.jpgg")
        watch.wait("Slipped")
        again.rename(self.work / "a.jpg")
        entry = watch.wait("converted", "LeftAlone", "given back").split()[1]
        self.assertEqual(complaints(self.work / "a.jpg"), b"")
        self.ask("undo", entry)
        self.assertEqual({path.name: print_of(path) for path in self.work.iterdir()}, {"a.png": first})
        old.rename(slip)
        watch.wait("Slipped")
        slip.rename(old)
        self.assertIn("SameKind", watch.wait("converted", "LeftAlone"))
        self.assertEqual(print_of(old), first)

    def test_a_crowd_is_left_alone_and_the_next_file_converts(self):
        small = (self.samples / "tone.wav").read_bytes()[:2000]
        files, ends = 400, ("wav", "mp3")
        for number in range(files):
            (self.work / f"{number}.wav").write_bytes(small)
        watch = self.watch()
        for _ in range(CROWD // files):
            for number in range(files):
                os.rename(self.work / f"{number}.{ends[0]}", self.work / f"{number}.{ends[1]}")
            ends = ends[::-1]
        time.sleep(11)
        self.put("pic.png", "one.png").rename(self.work / "one.jpg")
        self.assertIn("one.jpg", watch.wait("converted", "given back"))
        watch.end()
        self.assertEqual((watch.count("Begun"), watch.count("converted")), (1, 1))

    def test_many_files_by_hand_all_convert(self):
        """The converter renames its own results in the same folder, which must not count as a crowd."""
        watch, files = self.watch(), 15
        for number in range(files):
            self.put("pic.jpg", f"{number:02}.jpg").rename(self.work / f"{number:02}.png")
            time.sleep(0.4)
        for _ in range(files):
            watch.wait("converted")
        watch.end()
        self.assertEqual((watch.count("LeftAlone"), watch.count("given back")), (0, 0))

    def test_a_folder_that_goes_away_is_told_and_the_others_go_on(self):
        gone = self.work.parent / "gone"
        gone.mkdir()
        watch = self.watch(self.work, gone)
        gone.rmdir()
        self.assertIn("gone", watch.wait("FolderGone"))
        self.put("pic.png", "a.png").rename(self.work / "a.jpg")
        watch.wait("converted")

    def test_a_folder_kept_in_step_with_a_cloud_is_refused(self):
        cloud = self.work / "Cloud"
        (cloud / "Pictures").mkdir(parents=True)
        run = subprocess.run([self.program, self.store, "watch", cloud / "Pictures"], capture_output=True, text=True, encoding="utf-8",
                             env={**os.environ, "OneDrive": str(cloud)}, stdin=subprocess.DEVNULL, timeout=HANGS_AFTER)
        self.assertNotEqual(run.returncode, 0)
        self.assertNotIn("ready", run.stdout)
        self.assertIn("is not only on this computer", run.stderr)

    def test_an_end_in_the_middle_gives_the_file_its_name_back(self):
        long = self.work.parent / "long.wav"
        ffmpeg("-f", "lavfi", "-i", "anoisesrc=duration=3000", long)
        first = print_of(long)
        watch = self.watch()
        os.replace(long, self.work / "a.wav")
        (self.work / "a.wav").rename(self.work / "a.mp3")
        watch.wait("Begun")
        watch.end()
        self.assertEqual(watch.count("given back"), 1)
        self.assertEqual({path.name: print_of(path) for path in self.work.iterdir()}, {"a.wav": first})
        self.assertEqual(list(self.store.iterdir()), [])

    def assert_whole(self, work, store, first):
        """The original is in one place, under its old name or among the kept ones, and nothing half made is left."""
        files = [path for folder in (work, store) for path in folder.rglob("*") if path.is_file()]
        self.assertEqual([path.name for path in files if path.suffix == ".part" or "~" in str(path.relative_to(work.parent))], [])
        prints = {path.name: print_of(path) for path in files}
        self.assertEqual(list(prints.values()).count(first), 1, prints)
        shown = [path for path in work.iterdir()]
        self.assertEqual(len(shown), 1, shown)
        if prints[shown[0].name] == first:
            self.assertEqual(shown[0].name[:2], "a.")
            self.assertEqual(shown[0].suffix, self.old_ending)
            self.assertEqual(list(store.glob("*")), [])
        else:
            self.assertEqual(complaints(shown[0]), b"")
            self.assertEqual(len(list(store.iterdir())), 2)

    def test_a_power_cut_at_every_step_is_put_right(self):
        self.old_ending = ".png"
        for step in STEPS:
            with self.subTest(step=step):
                work, self.store = self.room(self.work.parent / str(step))
                old = self.put("pic.png", "a.png", work)
                first = print_of(old)
                watch = self.watch(work, STOP_AT=str(step))
                old.rename(work / "a.jpg")
                self.assertNotEqual(watch.process.wait(HANGS_AFTER), 0)
                for _ in range(2):
                    self.assertEqual(self.ask("recover")[0], 0)
                if step == 1:  # nothing was written down or done yet
                    self.assertEqual({path.name: print_of(path) for path in work.iterdir()}, {"a.jpg": first})
                    self.assertEqual(list(self.store.glob("*")), [])
                    continue
                self.assert_whole(work, self.store, first)
                self.assertEqual((work / "a.jpg").exists(), step > 5)

    def test_a_kill_at_any_moment_loses_nothing(self):
        chance = random.Random(2026)
        for turn in range(25):
            name, to = chance.choice([("pic.png", "jpg"), ("tone.wav", "mp3"), ("film.mov", "mp4")])
            with self.subTest(turn=turn, name=name):
                self.old_ending = Path(name).suffix
                work, self.store = self.room(self.work.parent / f"kill{turn}")
                old = self.put(name, f"a{self.old_ending}", work)
                first = print_of(old)
                watch = self.watch(work)
                old.rename(work / f"a.{to}")
                time.sleep(0.3 + chance.random() * 1.2)
                watch.process.kill()
                watch.process.wait()
                left = time.monotonic() + 30
                while self.ask("recover")[0] and time.monotonic() < left:
                    time.sleep(0.25)
                before = work / f"a.{to}"
                if before.exists() and print_of(before) == first:
                    continue  # killed before the watcher heard of the rename
                self.assert_whole(work, self.store, first)


if __name__ == "__main__":
    unittest.main()
