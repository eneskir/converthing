"""Web pages and Markdown texts become each other, plain text and tables, and other readers find in the result what was written.

With OOXML_SCHEMAS=<folder of the published schemas of ISO/IEC 29500> every document of Word is checked against them as well.

Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
from __future__ import annotations

import base64
import csv
import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
import zipfile
from html.parser import HTMLParser
from pathlib import Path

import docx
import openpyxl
from lxml import etree, html
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

SCHEMAS = os.environ.get("OOXML_SCHEMAS")

MARKDOWN = """# Işık ve İğne

Bir **kalın**, bir *eğik*, bir ~~çizik~~ ve `kod`. [Bağ](https://example.com/a?b=1&c=2) ve 北京 ile Москва.

## Liste

- süt
- ekmek
  - tam buğday
- [aşağı](#son-söz)

3. üç
4. dört

- [x] oldu
- [ ] olacak

> Alıntı
>
> ikinci satır

| Ad      | Fiyat |
| ------- | ----: |
| Elma    |  1,50 |
| Şeftali | 12,00 |

```python
print("<b>")
```

![Resim](resim.png)

Dipnot[^1].

## Son söz

مرحبا بالعالم

[^1]: Dipnotun *metni*.
"""

PAGE = """<!DOCTYPE html><html lang="tr"><head><meta charset="windows-1254"><title>Şirket &amp; Ortağı</title>
<style>.k { font-weight: bold } nav { color: red }</style><script>var a = "<p>no</p>";</script></head><body>
<h1>Başlık</h1><p>Bir <span class="k">kalın</span> ve <i>eğik</i> söz.<br>Yeni satır.
<p>İkinci <a href="https://example.com/ş">bağ</a>
<ul><li>bir<li>iki<ol><li>iç</ol></ul>
<table><tr><th>Ürün<th>Adet<tr><td>Çay<td>12<tr><td colspan=2>toplam</table>
<pre>  iki   boşluk
satır</pre></body></html>"""


class Words(HTMLParser):
    """The elements of a page with the words in them, by Python's own reader."""

    def __init__(self) -> None:
        super().__init__()
        self.open: list[str] = []
        self.found: dict[str, list[str]] = {}

    def handle_starttag(self, tag: str, attrs: list) -> None:
        if tag not in ("meta", "br", "hr", "img", "input", "link"):
            self.open.append(tag)

    def handle_endtag(self, tag: str) -> None:
        assert self.open.pop() == tag, tag

    def handle_data(self, data: str) -> None:
        for tag in set(self.open):
            self.found.setdefault(tag, []).append(data)


def words(page: str) -> dict[str, str]:
    reader = Words()
    reader.feed(page)
    assert not reader.open, reader.open
    return {tag: " ".join("".join(found).split()) for tag, found in reader.found.items()}


class WritingTest(unittest.TestCase):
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

    def ask(self, source: Path, to: str, out: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run([self.program, str(source), str(self.folder / out), "--to", to], capture_output=True, text=True,
                              encoding="utf-8", timeout=HANGS_AFTER)

    def made(self, source: Path, to: str, out: str = "out") -> tuple[Path, str]:
        run = self.ask(source, to, out)
        self.assertEqual(run.returncode, 0, run.stderr)
        found = sorted((self.folder / out).rglob(f"*.{to}"))
        self.assertEqual(len(found), 1, found)
        return found[0], run.stdout + run.stderr

    def markdown(self) -> Path:
        Image.new("RGB", (40, 20), "red").save(self.folder / "resim.png")
        return self.written("a.md", MARKDOWN)

    def test_markdown_becomes_a_page_that_browsers_read(self) -> None:
        result, _ = self.made(self.markdown(), "html")
        page = result.read_text(encoding="utf-8")
        found = words(page)
        self.assertEqual(found["title"], "Işık ve İğne")
        self.assertEqual(found["h2"], "ListeSon söz")
        self.assertEqual((found["strong"], found["s"]), ("kalın", "çizik"))
        tree = html.fromstring(page)
        self.assertEqual([cell.text for cell in tree.xpath("//table//td")], ["Elma", "1,50", "Şeftali", "12,00"])
        self.assertEqual(tree.xpath("//ol/@start"), ["3"])
        self.assertEqual(len(tree.xpath("//ul/li/ul/li")), 1)
        self.assertEqual(len(tree.xpath("//input[@checked]")), 1)
        self.assertEqual(tree.xpath("//pre/code[@class='language-python']")[0].text.strip(), 'print("<b>")')
        self.assertEqual(tree.xpath("//p[@dir='rtl']")[0].text, "مرحبا بالعالم")
        # Every link in the page leads somewhere.
        for address in tree.xpath("//a/@href"):
            if address.startswith("#"):
                self.assertEqual(len(tree.xpath("//*[@id=$name]", name=address[1:])), 1, address)
        kind, data = tree.xpath("//img/@src")[0].split(",")
        self.assertEqual(kind, "data:image/png;base64")
        self.assertEqual(Image.open(io.BytesIO(base64.b64decode(data))).size, (40, 20))

    def test_markdown_comes_back_from_a_page(self) -> None:
        page, _ = self.made(self.markdown(), "html")
        result, _ = self.made(page, "md", "back")
        self.assertEqual(result.parent.name, "a")
        picture = next(result.parent.glob("*.png"))
        self.assertEqual(picture.read_bytes(), (self.folder / "resim.png").read_bytes())
        self.assertEqual(result.read_text(encoding="utf-8"), MARKDOWN.replace("resim.png", picture.name))

    def test_old_pages_are_read_as_browsers_read_them(self) -> None:
        source = self.written("b.html", PAGE.encode("cp1254"))
        result, _ = self.made(source, "md")
        self.assertEqual(result.read_text(encoding="utf-8"),
                         "# Başlık\n\nBir **kalın** ve *eğik* söz.  \nYeni satır.\n\nİkinci [bağ](https://example.com/ş)\n\n- bir\n- iki\n  1. iç\n\n"
                         "<table>\n<thead>\n<tr>\n<th>Ürün</th>\n<th>Adet</th>\n</tr>\n</thead>\n<tbody>\n<tr>\n<td>Çay</td>\n<td>12</td>\n</tr>\n"
                         "<tr>\n<td colspan=\"2\">toplam</td>\n</tr>\n</tbody>\n</table>\n\n```\n  iki   boşluk\nsatır\n```\n")

    def test_plain_text_says_the_same(self) -> None:
        result, told = self.made(self.markdown(), "txt")
        text = result.read_bytes().decode("utf-8")
        self.assertNotIn("\n", text.replace("\r\n", ""))
        text = text.replace("\r\n", "\n")
        for part in ("Işık ve İğne\n", "Bağ <https://example.com/a?b=1&c=2>", "- ekmek\n  - tam buğday\n", "3. üç\n4. dört", "[x] oldu", "Dipnot[1].",
                     "Ad       Fiyat\n-------  -----\nElma     1,50\n", 'print("<b>")', "[1] Dipnotun metni."):
            self.assertIn(part, text)
        self.assertIn("bold, colours and other looks", told)

    def test_plain_text_becomes_a_page(self) -> None:
        source = self.written("c.txt", "Bölüm 1\r\n\r\nMerhaba dünya\r\nikinci satır\r\n\r\n- a\r\n- b\r\n".encode("cp1254"))
        result, _ = self.made(source, "html")
        tree = html.fromstring(result.read_text(encoding="utf-8"))
        self.assertEqual([tree.xpath(f"string(//{tag})").split() for tag in ("h1", "p")], [["Bölüm", "1"], ["Merhaba", "dünya", "ikinci", "satır"]])
        self.assertEqual([item.text for item in tree.xpath("//li")], ["a", "b"])

    def test_tables_of_a_page_become_workbooks(self) -> None:
        source = self.written("d.html", "<h2>Yaz</h2><table><tr><th>Kod<th>Fiyat<th>Gün<tr><td>00420<td>1.234,50<td>2024-03-05<tr><td>06100<td>7,00<td>2024-03-06</table>"
                                        "<h2>Kış</h2><p>söz</p><table><tr><td rowspan=2>北京<td>1<tr><td>2</table>")
        result, told = self.made(source, "xlsx")
        book = openpyxl.load_workbook(result)
        self.assertEqual(book.sheetnames, ["Yaz", "Kış"])
        rows = [[cell.value for cell in row] for row in book["Yaz"].iter_rows()]
        self.assertEqual(rows[0], ["Kod", "Fiyat", "Gün"])
        self.assertEqual((rows[1][0], rows[1][1], rows[1][2].date().isoformat()), ("00420", 1234.5, "2024-03-05"))
        self.assertEqual([str(area) for area in book["Kış"].merged_cells.ranges], ["A1:A2"])
        self.assertIn("the text around the tables is not in it", told)
        result, _ = self.made(source, "json", "json")
        self.assertEqual(json.loads(result.read_text(encoding="utf-8"))["Yaz"][0], {"Kod": "00420", "Fiyat": 1234.5, "Gün": "2024-03-05"})

    def test_a_table_comes_back_from_a_page_byte_by_byte(self) -> None:
        text = "Ad;Fiyat;Kod\r\nIşık & <b>;1.234,50;00420\r\n\"a;b\";7,00;06100\r\n"
        source = self.written("e.csv", text.encode("cp1254"))
        page, _ = self.made(source, "html")
        rows = [[cell.text_content() for cell in row] for row in html.fromstring(page.read_text(encoding="utf-8")).xpath("//tr")]
        self.assertEqual(rows, list(csv.reader(io.StringIO(text, newline=""), delimiter=";")))
        self.assertEqual(self.made(page, "csv", "back")[0].read_bytes(), source.read_bytes())
        table, _ = self.made(source, "md", "md")
        again = self.made(table, "csv", "again")[0].read_text(encoding="utf-8-sig")
        self.assertEqual(list(csv.reader(io.StringIO(again, newline=""), delimiter=";")), rows)

    def check_word(self, path: Path) -> None:
        """What Word would refuse to open: parts that are missing or not named, and elements that the standard does not have there."""
        with zipfile.ZipFile(path) as parts:
            self.assertIsNone(parts.testzip())
            names = set(parts.namelist())
            kinds = etree.fromstring(parts.read("[Content_Types].xml"))
            endings = {kind.get("Extension") for kind in kinds if kind.get("Extension")}
            told = {kind.get("PartName").lstrip("/") for kind in kinds if kind.get("PartName")}
            self.assertLessEqual(told, names)
            for name in names - told - {"[Content_Types].xml"}:
                self.assertIn(name.rsplit(".", 1)[1], endings)
            for name in names:
                if name.endswith(".rels"):
                    base = Path(name).parent.parent
                    ties = etree.fromstring(parts.read(name))
                    self.assertEqual(len({tie.get("Id") for tie in ties}), len(ties))
                    for tie in ties:
                        if tie.get("TargetMode") != "External":
                            self.assertIn((base / tie.get("Target")).as_posix(), names)
            if not SCHEMAS:
                return
            schema = etree.XMLSchema(etree.parse(str(Path(SCHEMAS) / "ISO-IEC29500-4_2016" / "wml.xsd")))
            for name in names:
                if name.startswith("word/") and name.endswith(".xml"):
                    schema.assertValid(etree.fromstring(parts.read(name)))

    def test_markdown_becomes_a_document_of_word(self) -> None:
        result, _ = self.made(self.markdown(), "docx")
        self.check_word(result)
        paper = docx.Document(result)
        looks = [(paragraph.style.name, paragraph.text) for paragraph in paper.paragraphs if paragraph.text]
        for look in (("Heading 1", "Işık ve İğne"), ("Heading 2", "Liste"), ("List Paragraph", "tam buğday"), ("Quote", "Alıntı"), ("Normal", "مرحبا بالعالم")):
            self.assertIn(look, looks)
        self.assertEqual([[cell.text for cell in row.cells] for row in paper.tables[0].rows], [["Ad", "Fiyat"], ["Elma", "1,50"], ["Şeftali", "12,00"]])
        runs = {run.text: run for paragraph in paper.paragraphs for run in paragraph.runs}
        self.assertTrue(runs["kalın"].bold and runs["eğik"].italic and runs["çizik"].font.strike)
        self.assertEqual(len(paper.inline_shapes), 1)
        self.assertEqual(paper.core_properties.title, "Işık ve İğne")

    def test_documents_come_back_as_markdown(self) -> None:
        source = self.markdown()
        for kind in ("docx", "odt", "rtf"):
            with self.subTest(kind):
                paper, told = self.made(source, kind, kind)
                result, more = self.made(paper, "md", f"{kind}-back")
                picture = next(result.parent.glob("*.png"))
                self.assertEqual(picture.read_bytes(), (self.folder / "resim.png").read_bytes())
                # Only the language of the code has no place in them.
                self.assertEqual(result.read_text(encoding="utf-8"), MARKDOWN.replace("resim.png", picture.name).replace("```python", "```"))
                self.assertNotIn("not in it", told + more)

    def test_markdown_becomes_a_book(self) -> None:
        source = self.markdown()
        result, _ = self.made(source, "epub")
        with zipfile.ZipFile(result) as parts:
            first = parts.infolist()[0]
            self.assertEqual((first.filename, first.compress_type, parts.read(first)), ("mimetype", zipfile.ZIP_STORED, b"application/epub+zip"))
            names = set(parts.namelist())
            place = etree.fromstring(parts.read("META-INF/container.xml")).xpath("string(//@full-path)")
            package = etree.fromstring(parts.read(place))
            find = lambda path: package.xpath(path, namespaces={"o": "http://www.idpf.org/2007/opf", "dc": "http://purl.org/dc/elements/1.1/"})  # noqa: E731
            self.assertEqual(find("string(//dc:title)"), "Işık ve İğne")
            items = {item.get("id"): (Path(place).parent / item.get("href")).as_posix() for item in find("//o:item")}
            # Every file of the book is in its list, and nothing else.
            self.assertEqual(set(items.values()), names - {"mimetype", "META-INF/container.xml", place})
            order = [items[item.get("idref")] for item in find("//o:spine/*")]
            self.assertGreater(len(order), 1)
            pages = {name: etree.fromstring(parts.read(name)) for name in names if name.endswith(".xhtml")}
            for name, page in pages.items():
                for address in page.xpath("//@href | //@src"):
                    if "://" in address:
                        continue
                    file, _, spot = address.partition("#")
                    target = (Path(name).parent / file).as_posix() if file else name
                    self.assertIn(target, names)
                    if spot:
                        self.assertEqual(len(pages[target].xpath("//*[@id=$spot]", spot=spot)), 1, address)
        back, told = self.made(result, "md", "back")
        picture = next(back.parent.glob("*.png"))
        self.assertEqual(back.read_text(encoding="utf-8"), MARKDOWN.replace("resim.png", picture.name))
        self.assertNotIn("not in it", told)

    def test_a_document_that_another_program_wrote_is_read(self) -> None:
        paper = docx.Document()
        paper.add_heading("Başlık", 0)
        paper.add_heading("Bölüm", 1)
        paragraph = paper.add_paragraph("Bir ")
        paragraph.add_run("kalın").bold = True
        paragraph.add_run(" söz.")
        for text in ("bir", "iki"):
            paper.add_paragraph(text, style="List Bullet")
        for text in ("üç", "dört"):
            paper.add_paragraph(text, style="List Number")
        table = paper.add_table(3, 2)
        for row, words in zip(table.rows, (("Ad", "Kod"), ("Çay", "00420"), ("北京", "7"))):
            for cell, text in zip(row.cells, words):
                cell.text = text
        table.cell(1, 1).merge(table.cell(2, 1))
        paper.sections[0].header.paragraphs[0].text = "Üst bilgi"
        paper.save(self.folder / "b.docx")
        result, told = self.made(self.folder / "b.docx", "md")
        text = result.read_text(encoding="utf-8")
        self.assertTrue(text.startswith("# Başlık\n\n# Bölüm\n\nBir **kalın** söz.\n\n- bir\n- iki\n\n1. üç\n2. dört\n\n<table>"), text)
        self.assertIn('rowspan="2"', text)
        self.assertIn("headers, footers and page numbers are not in it", told)

    def test_rich_text_of_other_programs_is_read(self) -> None:
        # As WordPad writes it, with letters of two alphabets.
        text = (r"{\rtf1\ansi\ansicpg1254\deff0{\fonttbl{\f0\fnil\fcharset162 Calibri;}{\f1\fnil\fcharset204 Calibri;}{\f2\fnil Symbol;}}"
                r"\pard\sa200\b\fs28 I\'fe\'fdk\b0\fs22  ve \f1\'cc\'ee\'f1\'ea\'e2\'e0\f0 , \u21271?\u20140? \{a\}\par"
                r"\pard{\pntext\f2\'B7\tab}{\*\pn\pnlvlblt\pnf2{\pntxtb\'B7}}\fi-360\li720 s\'fct\par{\pntext\f2\'B7\tab}ekmek\par\pard son\par}")
        result, _ = self.made(self.written("c.rtf", text.encode("ascii")), "md")
        self.assertEqual(result.read_text(encoding="utf-8"), "**Işık** ve Москва, 北京 {a}\n\n- süt\n- ekmek\n\nson\n")

    def test_many_lists_keep_rich_text_small_and_their_numbers(self) -> None:
        text = "\n\nText\n\n".join(f"{at}. a\n{at + 1}. b\n\n   3. c\n   4. d\n{at + 2}. e" for at in range(1, 8)) + "\n"
        source = self.written("a.md", text)
        rich, _ = self.made(source, "rtf")
        self.assertEqual(self.made(rich, "md", "back")[0].read_text(encoding="utf-8"), text)
        many, _ = self.made(self.written("many.md", text * 100), "rtf", "many")
        self.assertLess(many.stat().st_size, 1_000_000)

    def test_tables_of_open_documents_become_data(self) -> None:
        names = " ".join(f'xmlns:{name}="urn:oasis:names:tc:opendocument:xmlns:{name}:1.0"' for name in ("office", "text", "table"))
        cell = '<table:table-cell office:value-type="{}" {}><text:p>{}</text:p></table:table-cell>'
        rows = [[("string", "", "Kod"), ("string", "", "Tutar"), ("string", "", "Gün")],
                [("string", "", "00420"), ("float", 'office:value="1234.5"', "1.234,50"), ("date", 'office:date-value="2024-03-05"', "5 Mart")]]
        rows = "".join("<table:table-row>" + "".join(cell.format(*one) for one in row) + "</table:table-row>" for row in rows)
        with zipfile.ZipFile(self.folder / "d.ods", "w") as parts:
            parts.writestr("mimetype", "application/vnd.oasis.opendocument.spreadsheet")
            parts.writestr("content.xml", f'<office:document-content {names}><office:body><office:spreadsheet><table:table table:name="Yaz">{rows}'
                                          "</table:table></office:spreadsheet></office:body></office:document-content>")
        result, _ = self.made(self.folder / "d.ods", "json")
        self.assertEqual(json.loads(result.read_text(encoding="utf-8")), [{"Kod": "00420", "Tutar": 1234.5, "Gün": "2024-03-05"}])

    def test_nothing_outside_of_the_folder_gets_into_a_page(self) -> None:
        inner = self.folder / "in"
        inner.mkdir()
        Image.new("RGB", (4, 4)).save(self.folder / "secret.png")
        text = f"![a](../secret.png) ![b]({self.folder.as_posix()}/secret.png)\n"
        (inner / "a.md").write_text(text, encoding="utf-8")
        result, told = self.made(inner / "a.md", "html")
        self.assertNotIn("data:image", result.read_text(encoding="utf-8"))
        self.assertIn("do not lie beside it are missing", told)

    def test_hostile_files_do_no_harm(self) -> None:
        for name, content in {"a.html": "<div>" * 50_000, "b.html": "<table><tr><td rowspan=65534 colspan=1000>x" * 500, "c.md": "> " * 20_000 + "x", "d.md": "[" * 50_000,
                              "e.md": "*a **b " * 10_000, "f.html": "<p" * 50_000, "g.md": "", "h.txt": " \n" * 100, "i.html": "&" * 100_000,
                              "j.rtf": "{\\rtf1" + "{" * 50_000, "k.rtf": "{\\rtf1\\bin99999999999 a\\u", "l.docx": "PK", "m.odt": ""}.items():
            with self.subTest(name):
                run = self.ask(self.written(name, content), "html" if name.endswith("txt") else "txt", name + "-out")
                self.assertNotEqual(run.returncode, PANIC)
                self.assertIn(run.returncode, (0, 1), run.stderr[:300])


if __name__ == "__main__":
    unittest.main()
