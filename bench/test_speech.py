"""Documents are read out by the voices of Windows: every part is heard, in its order, and chapters can be jumped to."""

from __future__ import annotations

import io
import json
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path

import docx
import numpy as np
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

FIRST = "The harbour was quiet when the ships came home in the evening."
SECOND = "Nobody had expected that seven of them would bring oranges."
TURKISH = "Gemiler akşam limana döndüğünde rıhtımda kimse yoktu ve hava çok soğuktu."


class Speech(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()

    def setUp(self) -> None:
        room = tempfile.TemporaryDirectory()
        self.addCleanup(room.cleanup)
        self.room = Path(room.name)

    def run_program(self, *said: object) -> subprocess.CompletedProcess[str]:
        run = subprocess.run([self.program, *map(str, said)], capture_output=True, encoding="utf-8", errors="replace", timeout=HANGS_AFTER)
        self.assertNotEqual(run.returncode, PANIC, run.stderr)
        return run

    def convert(self, source: Path, to: str, *said: str) -> Path:
        out = self.room / f"out{len(list(self.room.iterdir()))}"
        run = self.run_program(source, out, "--to", to, *said)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.told = run.stdout + run.stderr
        made = list(out.iterdir())
        self.assertEqual(len(made), 1, made)
        return made[0]

    def text(self, name: str, text: str) -> Path:
        path = self.room / name
        path.write_text(text, "utf-8")
        return path

    @staticmethod
    def heard(path: Path) -> np.ndarray:
        run = subprocess.run(["ffmpeg", "-v", "error", "-i", path, "-f", "s16le", "-ac", "1", "-ar", "16000", "-"], capture_output=True, check=True)
        return np.frombuffer(run.stdout, np.int16).astype(float)

    @staticmethod
    def about(path: Path) -> dict:
        said = ["ffprobe", "-v", "error", "-show_chapters", "-show_format", "-show_streams", "-of", "json", path]
        return json.loads(subprocess.run(said, capture_output=True, check=True).stdout)

    def place(self, part: np.ndarray, whole: np.ndarray) -> tuple[float, float]:
        """Where a sound stands in another one, in seconds, and how alike they are there."""
        size = len(whole) + len(part)
        fit = np.fft.irfft(np.fft.rfft(whole, size) * np.conj(np.fft.rfft(part, size)), size)[: len(whole)]
        at = int(fit.argmax())
        there = whole[at:at + len(part)]
        return at / 16000, float(there @ part[: len(there)] / (np.linalg.norm(there) * np.linalg.norm(part) + 1e-9))

    def test_every_part_is_heard_in_its_order(self) -> None:
        one, two = (self.heard(self.convert(self.text(f"{name}.txt", text), "wav")) for name, text in (("one", FIRST), ("two", SECOND)))
        self.assertGreater(len(one) / 16000, 2)
        both = self.heard(self.convert(self.text("both.txt", f"{FIRST}\n\n{SECOND}\n"), "wav"))
        first, second = self.place(one[1000:-8000], both), self.place(two[1000:-8000], both)
        self.assertGreater(first[1], 0.95)
        self.assertGreater(second[1], 0.95)
        self.assertLess(first[0], 0.2)
        # The first one is over, and it was quiet for a moment.
        self.assertAlmostEqual(second[0] - 1000 / 16000, len(one) / 16000, delta=0.15)

    def test_a_book_has_chapters(self) -> None:
        text = f"---\ntitle: Two evenings\nauthor: Nobody\n---\n\n# The harbour\n\n{FIRST}\n\n# The oranges\n\n{SECOND}\n\n```\nx = 1\n```\n"
        source = self.text("book.md", text)
        for ending in ("m4a", "mp3"):
            with self.subTest(ending):
                made = self.convert(source, ending)
                self.assertIn("program text is not read out", self.told)
                about = self.about(made)
                self.assertEqual([one["tags"]["title"] for one in about["chapters"]], ["The harbour", "The oranges"])
                begin = float(about["chapters"][1]["start_time"])
                self.assertTrue(3 < begin < float(about["format"]["duration"]) - 2, begin)
                # It is quiet right before the second one.
                sound = self.heard(made)
                at = int(begin * 16000)
                self.assertLess(np.abs(sound[at - 4000:at - 1000]).max(), 200)
                self.assertTrue(about["format"]["tags"]["title"])

    def test_a_book_keeps_its_cover(self) -> None:
        out = io.BytesIO()
        Image.new("RGB", (300, 400), (20, 120, 200)).save(out, "JPEG", quality=90)
        whole = lambda words: f'<html xmlns="http://www.w3.org/1999/xhtml"><head><title>x</title></head><body>{words}</body></html>'
        for older in (False, True):
            named = "" if older else ' properties="cover-image"'
            meta = '<meta name="cover" content="c"/>' if older else ""
            package = (
                '<package xmlns="http://www.idpf.org/2007/opf" version="3.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/">'
                f'<dc:title>Harbour</dc:title><dc:language>en</dc:language>{meta}</metadata><manifest>'
                f'<item id="c" href="c.jpg" media-type="image/jpeg"{named}/><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/>'
                '</manifest><spine><itemref idref="a"/></spine></package>'
            )
            book = self.room / f"book{older}.epub"
            with zipfile.ZipFile(book, "w") as file:
                file.writestr("mimetype", "application/epub+zip")
                file.writestr("META-INF/container.xml", '<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="b.opf"/></rootfiles></container>')
                file.writestr("b.opf", package)
                file.writestr("c.jpg", out.getvalue())
                file.writestr("a.xhtml", whole(f"<h1>One</h1><p>{FIRST}</p>"))
            for ending in ("m4a", "mp3", "flac"):
                with self.subTest(ending=ending, older=older):
                    made = self.convert(book, ending)
                    covers = [one for one in self.about(made)["streams"] if one["disposition"]["attached_pic"]]
                    self.assertEqual([(one["width"], one["height"]) for one in covers], [(300, 400)])

    def test_the_voice_is_one_for_the_language(self) -> None:
        source = self.text("tr.txt", TURKISH)
        of = lambda *said: self.heard(self.convert(source, "wav", *said))  # noqa: E731
        plain, turkish, english = of(), of("--voice", "tolga"), of("--voice", "Zira")
        self.assertTrue(np.array_equal(plain, turkish))
        self.assertFalse(len(plain) == len(english) and np.array_equal(plain, english))
        run = self.run_program(source, self.room / "no", "--to", "wav", "--voice", "Nobody")
        self.assertNotEqual(run.returncode, 0)
        self.assertIn("Tolga", run.stderr)

    def test_a_language_without_a_voice_is_told(self) -> None:
        source = self.text("el.txt", "Τα πλοία γύρισαν το βράδυ στο λιμάνι και κανείς δεν ήταν εκεί, γιατί έκανε πολύ κρύο.")
        run = self.run_program(source, self.room / "no", "--to", "mp3")
        self.assertNotEqual(run.returncode, 0)
        self.assertIn("Greek", run.stderr)

    def test_documents_are_read_out(self) -> None:
        document = docx.Document()
        document.add_heading("Ships", 1)
        document.add_paragraph(FIRST)
        for text in ("Bread", "Milk"):
            document.add_paragraph(text, style="List Number")
        path = self.room / "a.docx"
        document.save(path)
        self.assertGreater(len(self.heard(self.convert(path, "mp3"))) / 16000, 5)
        pdf = self.convert(self.text("page.md", f"# Ships\n\n{FIRST}\n"), "pdf")
        self.assertGreater(len(self.heard(self.convert(pdf, "flac"))) / 16000, 3)

    def test_nothing_to_read_is_told(self) -> None:
        run = self.run_program(self.text("none.txt", " \n\n - \n"), self.room / "no", "--to", "mp3")
        self.assertNotEqual(run.returncode, 0)
        self.assertIn("no text", run.stderr)

    def test_long_text_keeps_its_length(self) -> None:
        source = self.text("long.txt", "\n\n".join([FIRST, SECOND] * 60))
        made = self.about(self.convert(source, "mp3"))
        self.assertTrue(350 < float(made["format"]["duration"]) < 700, made["format"]["duration"])


if __name__ == "__main__":
    unittest.main()
