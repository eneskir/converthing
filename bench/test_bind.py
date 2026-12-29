"""Binds pages of many files into one PDF and splits a PDF into many, and looks at the results with two readers.

Needs ffmpeg and ffprobe on the PATH.
Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import numpy as np
import pymupdf
import pypdf
import pypdfium2
from PIL import Image, ImageCms

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import build  # noqa: E402

LETTERS = "ığüş 照片"


def write_book(path, name, pages=3):
    """Pages of text with two layers, one of them hidden, links, a table of contents and a field to type into."""
    with pymupdf.open() as file:
        for number in range(1, pages + 1):
            page = file.new_page(width=300, height=200 + 10 * number)
            page.insert_text((40, 60), f"{name} page {number}", fontsize=20)
        shown, hidden = file.add_ocg(f"{name} art"), file.add_ocg(f"{name} notes", on=False)
        for page in file:
            page.draw_rect((40, 80, 90, 130), fill=(1, 0, 0), oc=shown)
            page.draw_rect((100, 80, 150, 130), fill=(0, 0, 1), oc=hidden)
        first = file[0]
        first.insert_link({"kind": pymupdf.LINK_GOTO, "from": pymupdf.Rect(40, 40, 200, 65), "page": pages - 1, "to": pymupdf.Point(0, 50)})
        first.insert_link({"kind": pymupdf.LINK_URI, "from": pymupdf.Rect(40, 140, 200, 150), "uri": "https://example.com/"})
        field = pymupdf.Widget()
        field.field_type, field.field_name = pymupdf.PDF_WIDGET_TYPE_TEXT, "name"
        field.rect, field.field_value = pymupdf.Rect(160, 80, 280, 100), f"typed in {name}"
        file[1].add_widget(field)
        file.set_toc([[1, f"{name} begins", 1], [2, "Middle", 2], [1, "End", pages]])
        file.set_metadata({"title": f"The {name}"})
        file.save(path)


def write_raw(path, objects):
    """A PDF of these objects as they are; the first one is the catalogue."""
    out, places = bytearray(b"%PDF-1.7\n"), {}
    for number, body in objects.items():
        places[number] = len(out)
        out += b"%d 0 obj " % number + (body if isinstance(body, bytes) else body.encode("latin-1")) + b" endobj\n"
    begin, size = len(out), max(objects) + 1
    out += b"xref\n0 %d\n0000000000 65535 f \n" % size
    for number in range(1, size):
        out += b"%010d 00000 %s \n" % (places.get(number, 0), b"n" if number in places else b"f")
    path.write_bytes(out + b"trailer <</Size %d/Root 1 0 R>>\nstartxref\n%d\n%%%%EOF\n" % (size, begin))


def stream(content, entries=""):
    content = content if isinstance(content, bytes) else content.encode()
    return b"<<" + entries.encode() + b"/Length %d>> stream\n" % len(content) + content + b"\nendstream"


def objects_of(file):
    return [file.xref_object(number, compressed=True) for number in range(1, file.xref_length())]


def names_in(file):
    return [field.field_name for page in file for field in page.widgets()]


def drawn(file, number, turn=0):
    page = file[number]
    page.set_rotation((page.rotation + turn) % 360)
    return page.get_pixmap(dpi=96)


class BindTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.program = build()
        folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(folder.cleanup)
        cls.samples = Path(folder.name)
        write_book(cls.samples / f"{LETTERS}.pdf", "first")
        write_book(cls.samples / "second.pdf", "second")
        with pymupdf.open() as file:
            file.new_page(width=200, height=100).insert_text((20, 50), "locked")
            file.save(cls.samples / "locked.pdf", encryption=pymupdf.PDF_ENCRYPT_AES_256, user_pw="a", owner_pw="b")
        (cls.samples / "cut.pdf").write_bytes((cls.samples / "second.pdf").read_bytes()[:200])
        shades = np.linspace(0, 255, 400, dtype=np.uint8)
        Image.fromarray(np.dstack([np.tile(shades, (300, 1))] * 3)).save(cls.samples / "photo.jpg", dpi=(100, 100))
        Image.new("RGB", (100, 50), "red").save(cls.samples / "scan.tif", save_all=True, append_images=[Image.new("RGB", (100, 50), "blue")])
        (cls.samples / "text.txt").write_text("text")

    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.output = Path(folder.name)

    def ask(self, *words):
        return subprocess.run([self.program, *words], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)

    def bound(self, *pages, name="book.pdf"):
        run = self.ask("bind", self.output / name, *(f"{self.samples / page}" for page in pages))
        self.assertEqual(run.returncode, 0, run.stderr)
        file = pymupdf.open(self.output / name)
        self.addCleanup(file.close)
        self.assertFalse(file.is_repaired)
        return file, run.stdout

    def source(self, name):
        file = pymupdf.open(self.samples / name)
        self.addCleanup(file.close)
        return file

    def assert_same(self, file, number, source, page, turn=0):
        ours, theirs = drawn(file, number), drawn(source, page, turn)
        self.assertEqual((ours.width, ours.height, ours.samples), (theirs.width, theirs.height, theirs.samples), f"page {number}")
        self.assertEqual(file[number].get_text(), source[page].get_text())

    def test_two_books_become_one(self):
        file, said = self.bound(f"{LETTERS}.pdf", "second.pdf")
        self.assertIn("nothing lost", said)
        self.assertEqual(len(file), 6)
        for number in range(6):
            self.assert_same(file, number, self.source(f"{LETTERS}.pdf" if number < 3 else "second.pdf"), number % 3)
        layers = {layer["name"]: layer["on"] for layer in file.get_ocgs().values()}
        self.assertEqual(layers, {"first art": True, "first notes": False, "second art": True, "second notes": False})
        self.assertEqual([(link["kind"], link.get("page")) for link in file[3].get_links()], [(pymupdf.LINK_GOTO, 5), (pymupdf.LINK_URI, None)])
        self.assertEqual(file.get_toc(), [[1, "first begins", 1], [2, "Middle", 2], [1, "End", 3], [1, "second begins", 4], [2, "Middle", 5], [1, "End", 6]])
        fields = [(field.field_name, field.field_value) for page in file for field in page.widgets()]
        self.assertEqual(fields, [("name", "typed in first"), ("name 2", "typed in second")])

    def test_windows_draws_the_same(self):
        file, _ = self.bound("second.pdf", "photo.jpg")
        self.assertEqual(len(file), 4)
        for path in (self.output / "book.pdf", self.samples / "second.pdf"):
            self.assertEqual(self.ask(path, self.output / path.stem, "--to", "png").returncode, 0)
        for number in (1, 2, 3):
            ours, theirs = (Image.open(self.output / name / name / f"{name}-{number}.png") for name in ("book", "second"))
            self.assertEqual(ours.tobytes(), theirs.tobytes(), number)

    def test_pages_come_in_any_order_and_turned(self):
        file, said = self.bound("second.pdf:3,1", "second.pdf:1@90", "scan.tif:2,1", "photo.jpg@270")
        self.assertNotIn("reading order", said)
        second = self.source("second.pdf")
        self.assert_same(file, 0, second, 2)
        self.assert_same(file, 1, second, 0)
        self.assert_same(file, 2, second, 0, turn=90)
        self.assertEqual([file[number].get_pixmap().pixel(5, 5) for number in (3, 4)], [(0, 0, 255), (255, 0, 0)])
        self.assertEqual((file[5].rect.width, file[5].rect.height), (216, 288))
        # The first of the two takes the links.
        self.assertEqual(file[1].get_links()[0]["page"], 0)

    def test_what_belongs_to_other_pages_stays_behind(self):
        file, said = self.bound("second.pdf:1")
        self.assertIn("links to pages that are not there were left out", said)
        self.assertEqual([link["kind"] for link in file[0].get_links()], [pymupdf.LINK_URI])
        self.assertEqual(file.get_toc(), [[1, "second begins", 1]])
        self.assertEqual(file.metadata["title"], "The second")
        self.assertEqual(list(file[0].widgets()), [])
        self.assertNotIn("page 2", "".join(str(file.xref_stream(number)) for number in range(1, file.xref_length()) if file.xref_is_stream(number)))

    def test_a_book_is_split(self):
        run = self.ask("split", self.samples / f"{LETTERS}.pdf", self.output)
        self.assertEqual(run.returncode, 0, run.stderr)
        folder, first = self.output / LETTERS, self.source(f"{LETTERS}.pdf")
        self.assertEqual({path.name for path in folder.iterdir()}, {f"{LETTERS}-{number}.pdf" for number in (1, 2, 3)})
        for number in range(3):
            with pymupdf.open(folder / f"{LETTERS}-{number + 1}.pdf") as part:
                self.assertEqual(len(part), 1)
                self.assert_same(part, 0, first, number)
        self.assertIn("already exists", self.ask("split", self.samples / f"{LETTERS}.pdf", self.output).stderr)
        run = self.ask("split", self.samples / "second.pdf", self.output, "--part", "1-2", "--part", "3")
        self.assertEqual(run.returncode, 0, run.stderr)
        for number, pages in ((1, 2), (2, 1)):
            with pymupdf.open(self.output / "second" / f"second-{number}.pdf") as part:
                self.assertEqual(len(part), pages)

    def test_no_original_is_lost(self):
        own = self.output / "own.pdf"
        own.write_bytes((self.samples / "second.pdf").read_bytes())
        for more in ([], ["--overwrite"]):
            run = self.ask("bind", own, own, self.samples / "photo.jpg", *more)
            self.assertIn("already exists", run.stderr)
        self.assertEqual(own.read_bytes(), (self.samples / "second.pdf").read_bytes())
        self.assertEqual([path.name for path in self.output.iterdir()], ["own.pdf"])

    def test_files_named_like_unfinished_ones_stay(self):
        part, second = self.output / "book.pdf.part", (self.samples / "second.pdf").read_bytes()
        part.write_bytes(second)
        run = self.ask("bind", self.output / "book.pdf", part)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(part.read_bytes(), second)
        self.assertEqual({path.name for path in self.output.iterdir()}, {"book.pdf", "book.pdf.part"})

    def test_strange_trees_keep_their_pages(self):
        catalog, page = "<</Type/Catalog/Pages 2 0 R>>", "<</Type/Page/Parent 2 0 R>>"
        tree = "<</Type/Pages/MediaBox[0 0 100 100]/Count %d/Kids[%s]>>"
        deep = {number: f"<</Type/Pages/Kids[{number + 1} 0 R]/Count 1>>" for number in range(2, 300_000)}
        order = "<</Type/Catalog/Pages 2 0 R/OCProperties<</OCGs[5 0 R]/D<</Order 7 0 R>>>>>>"
        marked = "<</Type/Page/Parent 2 0 R/Resources<</Properties<</A 5 0 R>>>>>>"
        for name, pages, objects in (
            ("twice", 3, {1: catalog, 2: tree % (3, "3 0 R 4 0 R 3 0 R"), 3: page, 4: page}),
            ("without a number", 2, {1: catalog, 2: tree % (2, f"3 0 R{page}"), 3: page}),
            ("deep", 1, {1: catalog, **deep, 300_000: "<</Type/Page/MediaBox[0 0 9 9]>>"}),
            ("order in itself", 1, {1: order, 2: tree % (1, "3 0 R"), 3: marked, 5: "<</Type/OCG/Name(a)>>", 7: "[7 0 R 7 0 R]"}),
        ):
            with self.subTest(name):
                write_raw(self.samples / f"{name}.pdf", objects)
                file, _ = self.bound(f"{name}.pdf", name=f"{name}.pdf")
                self.assertEqual(len(file), pages)

    def test_names_of_places_and_pages_come_along(self):
        write_raw(self.samples / "named.pdf", {
            1: "<</Type/Catalog/Pages 2 0 R/PageLabels<</Nums[0<</S/r>>2<</S/D>>]>>/OpenAction[4 0 R/Fit]"
               "/Names<</Dests<</Names[(chap)[4 0 R/Fit]]>>>>/Outlines 10 0 R>>",
            2: "<</Type/Pages/Kids[3 0 R 4 0 R 5 0 R]/Count 3/MediaBox[0 0 100 100]>>",
            **{number: "<</Type/Page/Parent 2 0 R/Resources<</XObject<</Dest 6 0 R>>>>/Contents 7 0 R>>" for number in (3, 4, 5)},
            6: stream("0 0 99 99 re f", "/Subtype/Form/BBox[0 0 100 100]"), 7: stream("/Dest Do"),
            10: "<</First 11 0 R/Last 12 0 R/Count 2>>", 11: "<</Title(Heading)/Parent 10 0 R/Next 12 0 R>>",
            12: "<</Title(Two)/Parent 10 0 R/Prev 11 0 R/Dest[4 0 R/Fit]>>",
        })
        file, said = self.bound("named.pdf:3-1")
        self.assertIn("nothing lost", said)
        self.assertEqual([page.get_label() for page in file], ["1", "ii", "i"])
        self.assertEqual(file.resolve_names()["chap"]["page"], 1)
        self.assertEqual([line[1] for line in file.get_toc()], ["Heading", "Two"])
        self.assertEqual(drawn(file, 0).pixel(50, 50), (0, 0, 0))
        both, _ = self.bound("second.pdf", "named.pdf", name="both.pdf")
        self.assertEqual([page.get_label() for page in both], ["1", "2", "3", "i", "ii", "1"])

    def test_forms_keep_their_names_and_their_secrets(self):
        with pymupdf.open() as file:
            for _ in range(2):
                field = pymupdf.Widget()
                field.field_type, field.field_name, field.field_value = pymupdf.PDF_WIDGET_TYPE_TEXT, "client", "Ann"
                field.rect = pymupdf.Rect(50, 50, 200, 80)
                file.new_page().add_widget(field)
            file.save(self.samples / "client.pdf")
        (self.samples / "client again.pdf").write_bytes((self.samples / "client.pdf").read_bytes())
        self.assertEqual(names_in(self.bound("client.pdf")[0]), ["client", "client"])
        two, _ = self.bound("client.pdf", "client again.pdf", name="two.pdf")
        self.assertEqual(names_in(two), ["client"] * 2 + ["client 2"] * 2)
        write_raw(self.samples / "salary.pdf", {
            1: "<</Type/Catalog/Pages 2 0 R/AcroForm<</Fields[5 0 R]>>>>",
            2: "<</Type/Pages/Kids[3 0 R 4 0 R]/Count 2/MediaBox[0 0 100 100]>>",
            3: "<</Type/Page/Parent 2 0 R/Annots[7 0 R]>>", 4: "<</Type/Page/Parent 2 0 R/Annots[9 0 R]>>",
            5: "<</T(form)/Kids[6 0 R 8 0 R]>>", 6: "<</T(name)/FT/Tx/V(Ann)/Parent 5 0 R/Kids[7 0 R]>>",
            7: "<</Subtype/Widget/Parent 6 0 R/Rect[0 0 50 20]>>", 8: "<</T(pay)/FT/Tx/V(SECRET)/Parent 5 0 R/Kids[9 0 R]>>",
            9: "<</Subtype/Widget/Parent 8 0 R/Rect[0 0 50 20]>>",
        })
        kept = "".join(objects_of(self.bound("salary.pdf:1", name="pay.pdf")[0]))
        self.assertIn("(Ann)", kept)
        self.assertNotIn("SECRET", kept)

    def test_print_profiles_come_along_or_are_told(self):
        profile = ImageCms.ImageCmsProfile(ImageCms.createProfile("sRGB")).tobytes()
        for name, extra in (("press", b""), ("press again", b""), ("other press", b" ")):
            write_raw(self.samples / f"{name}.pdf", {
                1: "<</Type/Catalog/Pages 2 0 R/OutputIntents[<</Type/OutputIntent/S/GTS_PDFX/OutputConditionIdentifier(x)"
                   "/DestOutputProfile 4 0 R>>]>>",
                2: "<</Type/Pages/Kids[3 0 R]/Count 1/MediaBox[0 0 100 100]>>", 3: "<</Type/Page/Parent 2 0 R>>",
                4: stream(profile + extra, "/N 3"),
            })
        file, said = self.bound("press.pdf", "press again.pdf")
        self.assertIn("nothing lost", said)
        self.assertEqual(sum("/DestOutputProfile" in told for told in objects_of(file)), 1)
        _, said = self.bound("press.pdf", "other press.pdf", name="mixed.pdf")
        self.assertIn("different print profiles", said)

    def test_parts_do_not_carry_what_belongs_to_the_others(self):
        pages, each = 60, 20
        first, words = 10 + pages, 10 + 2 * pages
        kids = range(words, words + pages * each)
        ways = (f"{page}[" + " ".join(f"{words + page * each + kid} 0 R" for kid in range(each)) + "]" for page in range(pages))
        objects = {
            1: "<</Type/Catalog/Pages 2 0 R/MarkInfo<</Marked true>>/StructTreeRoot 3 0 R/Names<</EmbeddedFiles<</Names[(a)5 0 R]>>>>>>",
            2: "<</Type/Pages/MediaBox[0 0 100 100]/Kids[" + " ".join(f"{10 + page} 0 R" for page in range(pages)) + f"]/Count {pages}>>",
            3: "<</Type/StructTreeRoot/K[" + " ".join(f"{kid} 0 R" for kid in kids) + "]/ParentTree<</Nums[" + " ".join(ways) + "]>>>>",
            5: "<</Type/Filespec/F(a)/EF<</F 6 0 R>>>>", 6: stream(b"attached" * 1000, "/Type/EmbeddedFile"),
        }
        for page in range(pages):
            objects[10 + page] = f"<</Type/Page/Parent 2 0 R/StructParents {page}/Contents {first + page} 0 R>>"
            objects[first + page] = stream("BT ET")
        for kid in kids:
            page, place = divmod(kid - words, each)
            objects[kid] = f"<</S/P/P 3 0 R/Pg {10 + page} 0 R/K {place}/ActualText(words of page {page + 1}.)>>"
        write_raw(self.samples / "tagged.pdf", objects)
        run = self.ask("split", self.samples / "tagged.pdf", self.output)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertIn("files attached to it are not there", run.stdout)
        self.assertNotIn("reading order", run.stdout)
        parts = sorted((self.output / "tagged").iterdir())
        self.assertEqual(len(parts), pages)
        self.assertLess(sum(part.stat().st_size for part in parts), 2 * (self.samples / "tagged.pdf").stat().st_size)
        for part in parts:
            with pymupdf.open(part) as file:
                told = "".join(objects_of(file))
                self.assertEqual(told.count("words of page"), each)
                self.assertEqual(told.count(f"(words of page {int(part.stem.split('-')[1])}.)"), each)

    def test_what_cannot_be_bound_is_told_with_its_name(self):
        for name, why in (
            ("locked.pdf", "the PDF is protected"), ("cut.pdf", "the file is damaged"), ("text.txt", "cannot become PDF"),
            ("second.pdf:4", "it has 3"), ("none.pdf", ""),
        ):
            with self.subTest(name):
                run = self.ask("bind", self.output / "book.pdf", self.samples / "photo.jpg", self.samples / name)
                self.assertEqual(run.returncode, 1)
                self.assertIn(name, run.stderr)
                self.assertIn(why, run.stderr)
        self.assertEqual(list(self.output.iterdir()), [])

    def test_a_wrong_turn_or_list_of_pages_is_told(self):
        for behind, why in ((":1-3@45", 'not by "45"'), ("@left", 'not by "left"'), (":1-b", 'not as "1-b"'), (":", 'not as ""')):
            with self.subTest(behind):
                run = self.ask("bind", self.output / "book.pdf", f"{self.samples / 'second.pdf'}{behind}")
                self.assertEqual(run.returncode, 1)
                self.assertIn(f"second.pdf{behind}: not done, pages", run.stderr)
                self.assertIn(why, run.stderr)
        self.assertEqual(list(self.output.iterdir()), [])

    def guarded(self, name, way, rights, title="Kept"):
        """A file that everybody can read and only its owner may change."""
        path = self.samples / name
        with pymupdf.open() as file:
            for number in range(3):
                page = file.new_page(width=200, height=100)
                page.insert_text((20, 50), f"{title} {number + 1}")
                page.insert_link({"kind": pymupdf.LINK_URI, "from": pymupdf.Rect(20, 30, 90, 60), "uri": f"https://example.com/{number + 1}"})
            file.set_toc([[1, f"{title} {number + 1}", number + 1] for number in range(3)])
            file.set_metadata({"title": title})
            file.set_xml_metadata(f"<x>{title}</x>")
            file.save(path, encryption=way, owner_pw="owner", permissions=rights)
        return path

    def test_a_file_locked_against_changes_stays_locked_when_its_pages_are_taken(self):
        ways = {
            "rc4-40": pymupdf.PDF_ENCRYPT_RC4_40, "rc4-128": pymupdf.PDF_ENCRYPT_RC4_128, "aes-128": pymupdf.PDF_ENCRYPT_AES_128,
            "aes-256": pymupdf.PDF_ENCRYPT_AES_256,
        }
        rights = pymupdf.PDF_PERM_PRINT | pymupdf.PDF_PERM_COPY | pymupdf.PDF_PERM_ACCESSIBILITY
        for name, way in ways.items():
            with self.subTest(name):
                source = self.guarded(f"{name}.pdf", way, rights)
                turned = self.output / f"{name}.pdf"
                run = self.ask("bind", turned, f"{source}:3-1@90")
                self.assertEqual(run.returncode, 0, run.stderr)
                self.assertIn("nothing lost", run.stdout)
                run = self.ask("split", source, self.output)
                self.assertEqual(run.returncode, 0, run.stderr)
                part = self.output / name / f"{name}-2.pdf"
                for made, texts, turn in ((turned, ["Kept 3", "Kept 2", "Kept 1"], 90), (part, ["Kept 2"], 0)):
                    with pymupdf.open(made) as file, pymupdf.open(source) as before:
                        self.assertFalse(file.needs_pass or file.is_repaired)
                        self.assertEqual([page.get_text().strip() for page in file], texts)
                        self.assertEqual({page.rotation for page in file}, {turn})
                        self.assertEqual([line[1] for line in file.get_toc()], sorted(texts))
                        self.assertEqual(file[0].get_links()[0]["uri"], f"https://example.com/{texts[0][-1]}")
                        self.assertEqual(file.metadata["title"], "Kept")
                        self.assertEqual(file.permissions, before.permissions)
                        self.assertFalse(file.permissions & (pymupdf.PDF_PERM_MODIFY | pymupdf.PDF_PERM_ASSEMBLE))
                        self.assertEqual(file.metadata["encryption"], before.metadata["encryption"])
                    # The owner still opens it as the owner, and other readers understand it too.
                    with pymupdf.open(made) as file:
                        self.assertEqual(file.authenticate("owner") & 4, 4)
                    reader = pypdf.PdfReader(made)
                    self.assertTrue(reader.is_encrypted)
                    self.assertEqual([page.extract_text().strip() for page in reader.pages], texts)
                    document = pypdfium2.PdfDocument(made)
                    self.assertEqual([page.get_textpage().get_text_range().strip() for page in document], texts)
                    document.close()

    def test_files_locked_against_different_things_make_one_that_is_locked_against_all(self):
        allowed = pymupdf.PDF_PERM_PRINT | pymupdf.PDF_PERM_PRINT_HQ | pymupdf.PDF_PERM_COPY | pymupdf.PDF_PERM_ACCESSIBILITY
        one = self.guarded("no prints.pdf", pymupdf.PDF_ENCRYPT_AES_128, pymupdf.PDF_PERM_MODIFY | pymupdf.PDF_PERM_COPY, "One")
        other = self.guarded("no changes.pdf", pymupdf.PDF_ENCRYPT_RC4_40, allowed, "Other")
        made = self.output / "all.pdf"
        run = self.ask("bind", made, self.samples / "photo.jpg", other, one)
        self.assertEqual(run.returncode, 0, run.stderr)
        for name in ("no prints.pdf", "no changes.pdf"):
            self.assertIn(f"{name}: its protection holds for the whole PDF now", run.stdout)
        with pymupdf.open(made) as file:
            self.assertFalse(file.needs_pass)
            self.assertEqual(len(file), 7)
            self.assertEqual([page.get_text().strip() for page in file][1::3], ["Other 1", "One 1"])
            forbidden = pymupdf.PDF_PERM_MODIFY | pymupdf.PDF_PERM_ASSEMBLE | pymupdf.PDF_PERM_PRINT | pymupdf.PDF_PERM_PRINT_HQ
            self.assertEqual(file.permissions & forbidden, 0)
            self.assertTrue(file.permissions & pymupdf.PDF_PERM_COPY)

    def test_what_the_owner_forbids_to_copy_is_not_copied(self):
        rights = pymupdf.PDF_PERM_PRINT | pymupdf.PDF_PERM_ACCESSIBILITY
        closed = self.guarded("no copies.pdf", pymupdf.PDF_ENCRYPT_AES_256, rights)
        free = self.guarded("copies.pdf", pymupdf.PDF_ENCRYPT_AES_256, rights | pymupdf.PDF_PERM_COPY)
        for goal in ("cdr", "txt"):
            run = self.ask(closed, self.output, "--to", goal)
            self.assertEqual(run.returncode, 1)
            self.assertIn("the owner of the PDF does not allow copying from it", run.stderr)
            run = self.ask(free, self.output, "--to", goal)
            self.assertEqual(run.returncode, 0, run.stderr)
        self.assertIn("Kept 2", (self.output / "copies.txt").read_text(encoding="utf-8"))
        self.assertIn("its protection against changes left out", (self.output / "copies.report.json").read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
