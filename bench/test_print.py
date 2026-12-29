"""Markdown, web pages, books and plain texts become PDF, set by our own code: other readers find every word once and in its
order, nothing leaves the page or covers something else, links and bookmarks lead to the right places.

Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
from __future__ import annotations

import base64
import io
import random
import re
import subprocess
import sys
import tempfile
import time
import unittest
import zipfile
from pathlib import Path

import numpy as np
import pymupdf
import pypdf
import pypdfium2
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from run import run_limited  # noqa: E402
from test_converter import build  # noqa: E402

A4 = (595.28, 841.89)
# Below this only the numbers of the pages stand.
FOOT = 760

LANGUAGES = {
    "tr": "Işık ve iğne: şoför, güzel, çağrı, İstanbul değil.",
    "de": "Größe, Übermut und „Anführung“ in Österreich.",
    "fr": "Où est l’œuvre ? « Ici », dit-elle à Noël.",
    "pl": "Zażółć gęślą jaźń, proszę.",
    "vi": "Tiếng Việt có nhiều dấu.",
    "ru": "Съешь ещё этих мягких булок.",
    "el": "Καλημέρα κόσμε, τι κάνεις;",
    "he": "שלום עולם וברוכים הבאים",
    "ar": "مرحبا بالعالم الجميل",
    "zh": "中文排版很好看。",
    "ja": "日本語のテキストです。",
    "ko": "한국어 문장입니다.",
}

DOCUMENT = """# Paper and ink

The first words with **bold** and *slanted* and ~~struck~~ and `code` in them, a [web page](https://example.com/a?b=1&c=ö)
and [another chapter](#second-chapter) of this text.

## Lists

- alpha
- beta
  - gamma
    1. delta
    2. epsilon

7. seven
8. eight

- [x] done
- [ ] open

> A quotation
>
> > inside another one

| Name | Price | Note |
|------|------:|------|
| Apple | 1,50 | **good** |
| Pear | 12,00 | `fair` |

```python
if a < b:
    print("x")
```

---

![Red field](red.jpg)

A claim[^1] and one more[^2], and the first again[^1].

# Second chapter

The end.

[^1]: The *first* note.
[^2]: The second note.
"""


def words_of(text: str) -> list[str]:
    return re.findall(r"\w+", text)


class PrintTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()

    def setUp(self) -> None:
        holder = tempfile.TemporaryDirectory()
        self.addCleanup(holder.cleanup)
        self.folder = Path(holder.name)

    def written(self, name: str, content: str | bytes) -> Path:
        path = self.folder / name
        path.write_bytes(content if isinstance(content, bytes) else content.encode("utf-8"))
        return path

    def made(self, source: Path) -> tuple[bytes, str]:
        run = subprocess.run([self.program, str(source), str(self.folder / "out"), "--to", "pdf", "--overwrite"],
                             capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertNotIn("panicked", run.stderr)
        return (self.folder / "out" / f"{source.stem}.pdf").read_bytes(), run.stdout + run.stderr

    def opened(self, data: bytes) -> pymupdf.Document:
        """Checks what holds for every page of every document."""
        pymupdf.TOOLS.mupdf_warnings()
        paper = pymupdf.open(stream=data, filetype="pdf")
        self.addCleanup(paper.close)
        for page in paper:
            self.assertEqual(tuple(round(side, 2) for side in page.rect), (0, 0, *A4))
            letters = [
                (*letter["origin"], letter["bbox"][0], letter["bbox"][2], span["size"])
                for block in page.get_text("rawdict", flags=0)["blocks"]
                for line in block["lines"]
                for span in line["spans"]
                for letter in span["chars"]
                if not letter["c"].isspace()
            ]
            page.get_pixmap(dpi=36)
            if not letters:
                continue
            x, y, left, right, size = np.array(letters).T
            self.assertTrue((left > 30).all() and (right < A4[0] - 30).all(), (page.number, left.min(), right.max()))
            self.assertTrue((y > 60).all() and (y < 800).all())
            # From the line that letters stand on to half of their height.
            top = y - size * 0.45
            across = np.minimum.outer(right, right) - np.maximum.outer(left, left)
            down = np.minimum.outer(y, y) - np.maximum.outer(top, top)
            covered = np.triu((across > size.min() * 0.25) & (down > size.min() * 0.2), 1)
            self.assertFalse(covered.any(), [(letters[a], letters[b]) for a, b in np.argwhere(covered)[:3]])
        self.assertEqual(pymupdf.TOOLS.mupdf_warnings(), "")
        for _, kind, _, name, *_ in {font for page in paper for font in page.get_fonts()}:
            self.assertRegex(name, r"^[A-Z]{6}\+")
        return paper

    def text(self, paper: pymupdf.Document) -> str:
        clip = pymupdf.Rect(0, 0, A4[0], FOOT)
        return "\n".join(page.get_text(clip=clip) for page in paper)

    def pdfium(self, data: bytes) -> str:
        paper = pypdfium2.PdfDocument(data)
        text = "\n".join(page.get_textpage().get_text_bounded(top=A4[1], bottom=A4[1] - FOOT) for page in paper)
        paper.close()
        return text.replace("\r\n", "\n")

    def sample(self) -> Path:
        Image.new("RGB", (400, 200), "red").save(self.folder / "red.jpg")
        return self.written("a.md", DOCUMENT)

    def test_every_word_is_there_once_and_in_its_order(self) -> None:
        data, told = self.made(self.sample())
        self.assertNotIn("missing", told)
        body, notes = DOCUMENT.split("[^1]: ")
        body = re.sub(r"\]\([^)]*\)|```python|\[\^\d\]|\[[x ]\]|!\[[^]]*|[-|:]{3,}|^ *\d\.", " ", body, flags=re.M)
        wanted = words_of(body.replace("_", ""))
        notes = words_of("1 " + notes.replace("[^2]: ", "2 ").replace("*", ""))
        paper = self.opened(data)
        for text in (self.text(paper), self.pdfium(data)):
            # The numbers of items and of notes are not in the source where they stand on paper.
            text = re.sub(r"^\d\.\s*", "", text, flags=re.M)
            found = [re.sub("(?<=[a-z])[12]$", "", word) for word in words_of(text) if word not in "12"]
            self.assertEqual(sorted(found), sorted(word for word in wanted + notes if word not in "12"))
            order = iter(found)
            missing = [word for word in wanted if word not in "12" and word not in order]
            # Notes stand at the foot of the page, before what the next page says.
            self.assertEqual(missing, [])

    def test_links_and_bookmarks_lead_to_their_places(self) -> None:
        paper = self.opened(self.made(self.sample())[0])
        links = [(page.number, link) for page in paper for link in page.get_links()]
        outside = [link for _, link in links if link["kind"] == pymupdf.LINK_URI]
        self.assertEqual([link["uri"] for link in outside], ["https://example.com/a?b=1&c=%C3%B6"])
        self.assertIn("web page", paper[0].get_textbox(outside[0]["from"]))

        def reached(place: int, y: float) -> str:
            return paper[place].get_text(clip=pymupdf.Rect(0, y, A4[0], y + 60))

        inside = [(paper[at].get_textbox(link["from"]).strip(), reached(link["page"], link["to"].y))
                  for at, link in links if link["kind"] in (pymupdf.LINK_GOTO, pymupdf.LINK_NAMED)]
        self.assertTrue(any(name == "another chapter" and "Second chapter" in text for name, text in inside), inside)
        # The marks in the text lead to the note, and its own back to the first of them.
        ones = [text for name, text in inside if name.endswith("1")]
        self.assertEqual([("The first note" in text, "A claim" in text) for text in ones], [(True, False)] * 2 + [(False, True)], inside)
        marks = paper.get_toc(simple=False)
        self.assertEqual([mark[:3] for mark in marks], [[1, "Paper and ink", 1], [2, "Lists", 1], [1, "Second chapter", marks[-1][2]]])
        for _, title, page, about in marks:
            self.assertIn(title, reached(page - 1, about["to"].y))

    def test_programs_that_read_aloud_know_what_is_what(self) -> None:
        reader = pypdf.PdfReader(io.BytesIO(self.made(self.sample())[0]))
        root = reader.trailer["/Root"]
        self.assertTrue(root["/MarkInfo"]["/Marked"])
        self.assertEqual(reader.metadata.title, "Paper and ink")
        kinds: list[str] = []
        alts = []

        def walk(element, depth: int) -> None:
            element = element.get_object()
            if "/S" not in element:
                return
            kinds.append(f"{element['/S'][1:]}")
            if "/Alt" in element:
                alts.append(element["/Alt"])
            kids = element.get("/K", [])
            for kid in kids if isinstance(kids, list) else [kids]:
                if not isinstance(kid, int):
                    walk(kid, depth + 1)

        walk(root["/StructTreeRoot"]["/K"], 0)
        self.assertEqual(kinds[0], "Document")
        count = {kind: kinds.count(kind) for kind in set(kinds)}
        for kind, wanted in {"H1": 2, "H2": 1, "L": 5, "LI": 9, "Lbl": 11, "BlockQuote": 2, "Table": 1, "TR": 3, "TH": 3, "TD": 6,
                             "Figure": 1, "Note": 2, "Reference": 3, "Code": 1}.items():
            self.assertEqual(count.get(kind), wanted, kind)
        self.assertEqual(alts, ["Red field"])
        # Every mark on a page belongs to an element, and every element knows its marks.
        for page in reader.pages:
            marks = re.findall(rb"/MCID (\d+)", page.get_contents().get_data())
            parents = root["/StructTreeRoot"]["/ParentTree"]["/Nums"]
            of_page = parents[parents.index(page["/StructParents"]) + 1].get_object()
            self.assertEqual([int(mark) for mark in marks], list(range(len(of_page))))

    def test_letters_of_many_languages_are_found_again(self) -> None:
        for name, line in LANGUAGES.items():
            with self.subTest(name):
                text = "\n\n".join([line] * 3)
                data, told = self.made(self.written(f"{name}.md", text))
                self.assertNotIn("empty boxes", told)
                paper = self.opened(data)
                ways = [self.text(paper), self.pdfium(data)]
                if name in ("he", "ar"):
                    ways.insert(1, pypdf.PdfReader(io.BytesIO(data)).pages[0].extract_text())
                for found in ways:
                    lines = [" ".join(line.split()) for line in found.splitlines() if line.strip() not in ("", "1")]
                    if name in ("he", "ar") and lines != [line] * 3:
                        # PDFium turns the words around in the PDF files of Word too.
                        lines = [" ".join(reversed(line.split())) for line in lines]
                        self.assertEqual(found, self.pdfium(data))
                    self.assertEqual(lines, [line] * 3)

    def test_long_tables_have_their_head_on_every_page(self) -> None:
        rows = [f"| row{at} | {at} | {'word ' * (at % 40)}|" for at in range(300)]
        source = self.written("t.md", "\n".join(["| Name | Number | Words |", "|---|---|---|", *rows]))
        data, _ = self.made(source)
        paper = self.opened(data)
        self.assertGreater(len(paper), 5)
        for page in paper:
            self.assertEqual(page.get_text().split()[:3], ["Name", "Number", "Words"])
        found = words_of(self.text(paper))
        self.assertEqual([word for word in found if word.startswith("row")], [f"row{at}" for at in range(300)])
        self.assertEqual(found.count("word"), sum(at % 40 for at in range(300)))

    def test_a_cell_longer_than_a_page_goes_on(self) -> None:
        words = [f"w{at}" for at in range(3000)]
        page = f"<table><tr><th>A<th>B<tr><td>{' '.join(words)}<td rowspan=2>{' '.join(words[:900])}<tr><td>end</table><p>after"
        paper = self.opened(self.made(self.written("t.html", page))[0])
        found = words_of(self.text(paper))
        self.assertEqual({word: found.count(word) for word in words if found.count(word) != 1 + (int(word[1:]) < 900)}, {})
        self.assertEqual((found.count("end"), found[-1]), (1, "after"))

    def test_a_photo_goes_in_as_it_is(self) -> None:
        noise = np.random.default_rng(1).integers(0, 255, (300, 400, 3)).astype(np.uint8)
        photo = io.BytesIO()
        Image.fromarray(noise).save(photo, "JPEG", quality=80)
        self.written("n.jpg", photo.getvalue())
        clear = Image.new("RGBA", (40, 40), (0, 0, 0, 0))
        clear.paste((0, 128, 0, 255), (10, 10, 30, 30))
        clear.save(self.folder / "c.png")
        data, _ = self.made(self.written("p.md", "![a](n.jpg)\n\n![b](c.png) beside\n\n![a](n.jpg)\n"))
        self.assertEqual(data.count(photo.getvalue()[-4000:]), 1)
        paper = self.opened(data)
        dots = np.asarray(Image.open(io.BytesIO(paper[0].get_pixmap(dpi=96).tobytes("png"))).convert("RGB"))
        self.assertTrue((dots == [0, 128, 0]).all(axis=2).sum() > 300)

    def test_wide_things_stay_on_the_paper(self) -> None:
        Image.new("RGB", (4000, 300), "blue").save(self.folder / "wide.png")
        Image.new("RGB", (300, 4000), "blue").save(self.folder / "tall.png")
        head = "|" + "|".join(f"Column{at}" for at in range(14)) + "|"
        row = "|" + "|".join(f"some{at} words{at}" for at in range(14)) + "|"
        many = "|" + "|".join(f"c{at}" for at in range(60)) + "|"
        source = "\n".join(["![w](wide.png)", "", "![t](tall.png)", "", head, "|---" * 14 + "|", row, "", many, "|---" * 60 + "|", many,
                            "", "```", "x = " + "abc " * 100, "y" * 500, "```", "", "https://example.com/" + "a" * 600, ""])
        paper = self.opened(self.made(self.written("w.md", source))[0])
        for page in paper:
            for image in page.get_image_info():
                self.assertTrue(pymupdf.Rect(30, 60, A4[0] - 30, FOOT).contains(pymupdf.Rect(image["bbox"])), image["bbox"])
        found = words_of(self.text(paper))
        self.assertEqual([found.count(f"c{at}") for at in range(60)], [2] * 60)

    def test_pages_and_books_are_set(self) -> None:
        page = """<!DOCTYPE html><html lang="de"><head><title>Der Titel</title></head><body><h1>Haus</h1><p>Ein <b>fettes</b> Wort
        <p>Zwei<ul><li>eins<li>zwei</ul><img src="data:image/png;base64,%s" alt="Punkt"><video src="a.mp4"></video></body></html>"""
        dot = io.BytesIO()
        Image.new("RGB", (30, 30), "green").save(dot, "PNG")
        data, told = self.made(self.written("h.html", page % base64.b64encode(dot.getvalue()).decode()))
        self.assertIn("films", told)
        paper = self.opened(data)
        self.assertEqual(paper.metadata["title"], "Der Titel")
        self.assertEqual(paper.xref_get_key(paper.pdf_catalog(), "Lang"), ("string", "de"))
        self.assertEqual(words_of(self.text(paper)), ["Haus", "Ein", "fettes", "Wort", "Zwei", "eins", "zwei"])

        book = self.folder / "b.epub"
        with zipfile.ZipFile(book, "w") as file:
            file.writestr("mimetype", "application/epub+zip")
            file.writestr("META-INF/container.xml", '<container><rootfiles><rootfile full-path="c.opf"/></rootfiles></container>')
            file.writestr("c.opf", '<package><metadata><dc:title xmlns:dc="d">Buch</dc:title><dc:language xmlns:dc="d">en</dc:language>'
                          '</metadata><manifest><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/>'
                          '<item id="b" href="b.xhtml" media-type="application/xhtml+xml"/></manifest>'
                          '<spine><itemref idref="a"/><itemref idref="b"/></spine></package>')
            for name in "ab":
                file.writestr(f"{name}.xhtml", f"<html><body><h1>Chapter {name}</h1><p>Words of {name}.</p></body></html>")
        paper = self.opened(self.made(book)[0])
        self.assertEqual([mark[1:] for mark in paper.get_toc()], [["Chapter a", 1], ["Chapter b", 2]])
        self.assertEqual(paper.metadata["title"], "Buch")

    def test_pages_become_pictures(self) -> None:
        source = self.written("notes.md", "# One\n\n" + "\n\n".join(f"Paragraph {at} of many." for at in range(60)))
        run = subprocess.run([self.program, str(source), str(self.folder / "out"), "--to", "png"],
                             capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(run.returncode, 0, run.stderr)
        made = sorted((self.folder / "out").rglob("*"))
        pages = [path for path in made if path.suffix == ".png"]
        self.assertGreater(len(pages), 1)
        self.assertEqual([path for path in made if path.suffix == ".pdf"], [])
        with Image.open(pages[0]) as page:
            self.assertAlmostEqual(page.height / page.width, 297 / 210, delta=0.01)
            self.assertLess(page.convert("L").getextrema()[0], 60)

    def test_plain_text_is_set(self) -> None:
        source = self.written("n.txt", "First line\nsecond line\n\nThird, with ğ.\n")
        paper = self.opened(self.made(source)[0])
        self.assertEqual(self.text(paper).split("\n")[:3], ["First line", "second line", "Third, with ğ."])

    def test_two_hundred_pages_take_seconds(self) -> None:
        dice = random.Random(5)
        words = "the page holds a grey field of text and every line of it ends where the eye expects an end of some kind".split()
        chapters = []
        for number in range(80):
            chapters.append(f"## Part {number}")
            chapters += [" ".join(dice.choices(words, k=dice.randint(20, 160))) + f" p{number}x{at}." for at in range(18)]
        source = self.written("l.md", "\n\n".join(chapters))
        begin = time.perf_counter()
        data, _ = self.made(source)
        took = time.perf_counter() - begin
        paper = self.opened(data)
        self.assertGreater(len(paper), 200)
        self.assertLess(took, 30)
        self.assertLess(len(data) / len(paper), 12_000)
        found = words_of(self.text(paper))
        self.assertEqual([word for word in found if re.fullmatch(r"p\d+x\d+", word)], [f"p{a}x{b}" for a in range(80) for b in range(18)])
        for page in paper:
            lines = [line for block in page.get_text("dict")["blocks"] for line in block["lines"] if line["bbox"][3] < FOOT]
            sizes = {round(lines[-1]["spans"][0]["size"])}
            self.assertNotIn(16, sizes, "a heading stands alone at the foot of a page")

    def test_hostile_files_neither_hang_nor_eat_memory(self) -> None:
        deep = "<table><tr><td>a" * 50 + "</table>" * 50
        samples = {
            "word.md": "a" * 1_000_000,
            "wide.html": "<table><tr>" + "<td>x" * 5000 + "</table>",
            "deep.html": deep + "<p>end",
            "lists.html": "<ul><li>x" * 200 + "</ul>" * 200,
            "quotes.md": ">" * 300 + " deep",
            "code.md": "```\n" + "z" * 1_000_000 + "\n```",
            "rows.html": "<table><tr><td rowspan=900>x</td><td>y</td></tr>" + "<tr><td>z</td></tr>" * 900 + "</table>",
            "cell.html": "<table><tr><td>" + "w " * 200_000 + "<td>b</table>",
            "marks.txt": "e" + "\u0301" * 100_000,
            "turns.txt": "(א[1" * 50_000,
            "notes.md": " ".join(f"x[^{at}]" for at in range(2000)) + "\n\n" + "\n".join(f"[^{at}]: n{at}" for at in range(2000)),
            "links.html": "".join(f"<a href='#p{at % 7}'>l</a><a id=p{at}>x</a>" for at in range(20_000)),
        }
        for name, text in samples.items():
            with self.subTest(name):
                source = self.written(name, text)
                told = run_limited([self.program, str(source), str(self.folder / "out"), "--to", "pdf"], 1500, 240)
                self.assertEqual(told["exit code"], 0, told)
                self.assertLess(told["seconds"], 90)
                with pymupdf.open(self.folder / "out" / f"{source.stem}.pdf") as paper:
                    self.assertGreater(len(paper), 0)


if __name__ == "__main__":
    unittest.main()
