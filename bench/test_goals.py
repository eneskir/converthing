"""Asks the built converter for results by their ending, and for some it cannot give.

Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import pymupdf

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build, write_procreate  # noqa: E402
from test_pdf import sample  # noqa: E402

JPEG = b"\xff\xd8\xff\xe0" + bytes(200)
PNG = bytes.fromhex("89504e470d0a1a0a0000000d4948445200000001000000010802000000907753de"
                    "0000000c4944415478da63f8cfc0000003010100f70341430000000049454e44ae426082")


class GoalsTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder, self.output = Path(folder.name) / "in", Path(folder.name) / "out"
        self.folder.mkdir()

    def ask(self, source, *options, output=None):
        command = [self.program, source, output or self.output, *options]
        return subprocess.run(command, capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

    def results(self):
        return sorted(path.name for path in self.output.iterdir())

    def test_a_named_ending_gives_what_the_converter_would_choose(self):
        sample(self.folder / "logo.pdf")
        named, chosen = self.output / "named", self.output / "chosen"
        for output, options in ((named, ["--to", "cdr"]), (chosen, [])):
            run = self.ask(self.folder / "logo.pdf", *options, output=output)
            self.assertEqual(run.returncode, 0, run.stderr)
            self.assertIn(str(output / "logo.cdr"), run.stdout)
        for name in ("logo.cdr", "logo.report.json"):
            self.assertEqual((named / name).read_bytes(), (chosen / name).read_bytes())

    def test_a_file_that_cannot_reach_the_goal_is_refused_and_nothing_is_written(self):
        source = self.folder / "logo.ai"
        sample(source)
        before = source.read_bytes()
        run = self.ask(source, "--to", "mp3")
        self.assertEqual(run.returncode, 1)
        self.assertIn("this Illustrator file cannot become MP3 sound; it can become .cdr", run.stderr)
        self.assertFalse(self.output.exists())
        self.assertEqual(source.read_bytes(), before)

    def test_an_unknown_ending_is_refused_before_any_file_is_read(self):
        run = self.ask(self.folder / "none.pdf", "--to", "nonsense")
        self.assertEqual(run.returncode, 2)
        self.assertIn("nonsense", run.stderr)

    def test_a_folder_gives_the_files_that_can_reach_the_goal(self):
        sample(self.folder / "attachment.dat")
        write_procreate(self.folder / "art.procreate")
        (self.folder / "note.txt").write_text("nothing to draw")
        run = self.ask(self.folder, "--to", ".CDR")
        self.assertEqual((run.returncode, run.stderr), (0, ""))
        self.assertEqual(self.results(), ["art.cdr", "art.report.json", "attachment.cdr", "attachment.report.json"])
        run = self.ask(self.folder, "--to", "stl")
        self.assertEqual(run.returncode, 1)
        self.assertIn("can become", run.stderr)

    def test_a_protected_file_and_one_without_its_drawing_are_told_apart_from_damage(self):
        sample(self.folder / "locked.pdf", encryption=pymupdf.PDF_ENCRYPT_AES_256, user_pw="a", owner_pw="b")
        document = pymupdf.open()
        words = "This is an Adobe\u00ae Illustrator\u00ae File that was\nsaved without PDF Content.\nTo Place or open this file in other\napplications, it should be re-saved."
        document.new_page().insert_text((40, 60), words)
        document.save(self.folder / "hollow.ai")
        run = self.ask(self.folder)
        self.assertEqual(run.returncode, 1)
        self.assertIn("locked.pdf: not converted, the PDF is protected", run.stderr)
        self.assertIn("hollow.ai: not converted, the drawing is not in the file", run.stderr)
        self.assertFalse(self.output.exists())

    def test_what_a_file_is_counts_and_not_its_name(self):
        (self.folder / "photo.ai").write_bytes(JPEG)
        (self.folder / "empty.pdf").write_bytes(b"")
        run = self.ask(self.folder)
        self.assertEqual(run.returncode, 1)
        self.assertIn("photo.ai: not converted, say what this JPEG picture should become", run.stderr)
        self.assertIn("empty.pdf: not converted, what this file is could not be told", run.stderr)
        self.assertFalse(self.output.exists())

    def test_a_result_never_takes_the_place_of_an_original(self):
        """A PNG with the wrong name would come out under that very name."""
        source = self.folder / "photo.jpg"
        source.write_bytes(PNG)
        run = self.ask(self.folder, "--to", "jpg", "--overwrite", output=self.folder)
        self.assertEqual(run.returncode, 1)
        self.assertIn("photo.jpg already exists", run.stderr)
        self.assertEqual([(path.name, path.read_bytes()) for path in self.folder.iterdir()], [("photo.jpg", PNG)])


if __name__ == "__main__":
    unittest.main()
