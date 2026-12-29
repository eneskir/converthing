"""Runs each folder pass in a fresh process. Pictures need ffmpeg and ffprobe."""
import json
import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

from PIL import Image, PngImagePlugin

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402


def rule(source="md", to="txt", folder="in", output="out", **options):
    return dict(folder=folder, kinds=[source], to=to, output=output, **options)


class RulesTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()

    def setUp(self):
        holder = tempfile.TemporaryDirectory()
        self.addCleanup(holder.cleanup)
        self.folder = Path(holder.name)
        self.input = self.folder / "in"
        self.input.mkdir()
        self.memory = self.folder / "memory.json"
        self.config = self.folder / "rules.json"

    def command(self, *rules):
        self.config.write_text(json.dumps(dict(memory=self.memory.name, rules=rules)), encoding="utf-8")
        return [self.program, "tend", self.config, "--json"]

    def tend(self, *rules, success=True):
        run = subprocess.run(self.command(*rules), capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(run.returncode, 0 if success else 1, run.stderr + run.stdout)
        return json.loads(run.stdout)

    def rejected(self, text, *rules):
        run = subprocess.run(self.command(*rules), capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(run.returncode, 1, run.stdout)
        self.assertIn(text, run.stderr)

    def test_collision_changes_and_disabled_rules(self):
        source = self.input / "draft.md"
        source.write_bytes(b"# First Light\n")
        taken = self.input / "First Light.txt"
        taken.write_bytes(b"old")
        plan = rule(output="in", name=True)
        self.assertEqual(self.tend(dict(plan, enabled=False)), [])
        action, = self.tend(plan)
        self.assertEqual(Path(action["output"]).name, "First Light (2).txt")
        self.assertEqual(self.tend(plan), [])
        self.assertEqual(taken.read_bytes(), b"old")
        self.assertEqual(source.read_bytes(), b"# First Light\n")
        before = source.stat().st_mtime_ns
        source.write_bytes(b"# Other Light\n")
        os.utime(source, ns=(before, before + 2_000_000_000))
        action, = self.tend(plan)
        self.assertEqual(Path(action["output"]).name, "Other Light.txt")
        self.assertFalse(list(self.input.glob("*.part")))

    def test_output_of_one_is_never_input_to_another(self):
        source = self.input / "note.md"
        source.write_bytes(b"# Heading\n")
        nested = self.input / "nested"
        nested.mkdir()
        rules = [rule(output="in/nested"), rule("txt", "md", "in/nested", "in")]
        self.assertEqual(len(self.tend(*rules)), 1)
        self.assertTrue((nested / "note.txt").is_file())
        self.assertEqual(self.tend(*reversed(rules)), [])
        (nested / "original.txt").write_bytes(b"Some words")
        self.assertEqual(len(self.tend(*rules)), 1)
        self.assertEqual(self.tend(*rules), [])

    def test_picture_cycle_and_options(self):
        tags = PngImagePlugin.PngInfo()
        tags.add_text("Title", "Blue Square")
        source = self.input / "first.png"
        Image.new("RGB", (200, 200), "blue").save(source, pnginfo=tags)
        before = source.read_bytes()
        rules = [rule("png", "jpg", output="in", name=True, under="100KB", remove=["title"]),
                 rule("jpg", "png", output="in")]
        action, = self.tend(*rules)
        output = Path(action["output"])
        self.assertEqual(output.name, "Blue Square.jpg")
        self.assertLessEqual(output.stat().st_size, 100000)
        self.assertNotIn(b"Blue Square", output.read_bytes())
        self.assertEqual(source.read_bytes(), before)
        self.assertEqual(self.tend(*rules), [])
        self.assertEqual(self.tend(*rules), [])

    def test_bad_file_waits_for_a_change(self):
        bad = self.input / "bad.pdf"
        bad.write_bytes(b"%PDF-1.4\nbroken")
        good = self.input / "good.md"
        good.write_bytes(b"# Good\n")
        rules = [rule("pdf"), rule()]
        failed, done = self.tend(*rules, success=False)
        self.assertTrue(failed["error"])
        self.assertTrue(Path(done["output"]).exists())
        self.assertEqual(self.tend(*rules), [])
        bad.write_bytes(b"%PDF-1.4\nstill broken")
        again, = self.tend(*rules, success=False)
        self.assertTrue(again["error"])

    def test_writing_waits_for_another_pass(self):
        source = self.input / "working.md"
        with source.open("wb") as file:
            with subprocess.Popen(self.command(rule()), stdout=subprocess.PIPE, stderr=subprocess.PIPE) as process:
                until = time.monotonic() + HANGS_AFTER
                while process.poll() is None and time.monotonic() < until:
                    file.write(b"more words\n")
                    file.flush()
                    time.sleep(0.02)
                out, err = process.communicate(timeout=HANGS_AFTER)
                self.assertEqual(process.returncode, 0, err)
                self.assertEqual(json.loads(out), [])
        self.assertEqual(len(self.tend(rule())), 1)

    def test_unknown_fields_and_damaged_memory_stop_the_pass(self):
        (self.input / "original.md").write_bytes(b"# Keep this\n")
        self.rejected("unknown field", rule(), rule(overwrite=True))
        self.assertFalse((self.folder / "out").exists())
        self.assertEqual(len(self.tend(rule())), 1)
        damaged = json.loads(self.memory.read_bytes())
        damaged["memory"]["done"].clear()
        self.memory.write_text(json.dumps(damaged), encoding="utf-8")
        self.rejected("damaged memory", rule())
        self.memory.write_bytes(b'{"done":')
        self.rejected("memory", rule())
        self.assertEqual(self.memory.read_bytes(), b'{"done":')
        self.assertEqual(len(list((self.folder / "out").iterdir())), 1)

    def test_two_rules_share_a_source_but_keep_their_own_history(self):
        source = self.input / "plain.md"
        source.write_bytes(b"Ordinary words without a heading.")
        first = rule(name=True)
        second = rule(to="html")
        self.assertEqual(len(self.tend(first, second, first)), 2)
        self.assertTrue((self.folder / "out/plain.txt").is_file())
        self.assertTrue((self.folder / "out/plain.html").is_file())
        self.assertEqual(self.tend(second, first), [])
