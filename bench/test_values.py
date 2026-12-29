"""JSON, XML and YAML go into each other and into tables, and other readers find every value in the result.

Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
from __future__ import annotations

import csv
import io
import json
import random
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

import openpyxl
import yaml
from lxml import etree

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

WORDS = ["", " ", "Işık", "İĞÜŞÖÇ ığüşöç", "Москва", "北京の東京", "שלום", "مرحبا", "😀", "yes", "No", "null", "~", "true", "on", "1.5", "00420", "1e3", "0x1F",
         "12:30", "2024-03-05", "2024-03-05T14:30:00Z", "5321234567", "- a", "a: b", "a #b", "#a", "a:", " a", "a ", "*a", "&a", "!a", "%a", "@a", "`a", "=", "<<", ".",
         "...", "---", "[a]", "{a}", "a, b", "'a'", '"a"', "it's", "a" + chr(92) + "n", "one\ntwo", "one\ntwo\n", "one\n\n\ntwo\n\n", " one\ntwo", "one \ntwo", "\n", "\t", "a\tb",
         "a\r\nb", "\x07", "\x85", "\u2028", "\ufeff", "<b>&amp;</b>", "]]>", "x" * 300, "long words " * 40, "? a", "|", ">", "-", "+1", ".inf", "NaN", "a.b", "a[0]"]


def value(chance: random.Random, depth: int = 0) -> object:
    """Something as JSON has it."""
    kind = chance.randrange(10 if depth < 4 else 6)
    if kind < 3:
        return chance.choice(WORDS)
    if kind < 6:
        return chance.choice([None, True, False, 0, -1, 12, 1.5, -2.25e-7, 1e21, 12345678901234567890, 0.1])
    if kind < 8:
        return [value(chance, depth + 1) for _ in range(chance.randrange(5))]
    return {chance.choice(WORDS) + chance.choice(["", str(chance.randrange(9))]): value(chance, depth + 1) for _ in range(chance.randrange(5))}


XML = {
    "news": '<rss version="2.0" xmlns:dc="http://purl.org/dc/elements/1.1/"><channel><title>Haberler</title><item><title>Bir &amp; iki</title>'
            '<dc:creator>Ş</dc:creator></item><item><title>Üç</title><category>a</category><category>b</category></item></channel></rss>',
    "settings": "<plist version='1.0'><dict><key>a</key><string>x</string><key>b</key><integer>5</integer><key>c</key><true/></dict></plist>",
    "words": "<p>One <b>bold</b> and <i>slanted <b>both</b></i>, <br/> and more.</p>",
    "space": '<x:a xmlns:x="urn:x" xmlns="urn:y" x:id="1" xml:lang="tr"><b x:c="d">1</b><x:b> two </x:b></x:a>',
    "invoice": '<Invoice xmlns="urn:oasis:names:specification:ubl:schema:xsd:Invoice-2"><ID>TR0001</ID><Line><ID>1</ID><Price currencyID="TRY">12.50</Price></Line>'
               '<Line><ID>2</ID><Price currencyID="TRY">007</Price><Note/></Line></Invoice>',
}


class ValuesTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()

    def setUp(self) -> None:
        holder = tempfile.TemporaryDirectory()
        self.addCleanup(holder.cleanup)
        self.work = Path(holder.name)

    def ask(self, source: Path, to: str, folder: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run([self.program, source, self.work / folder, "--to", to, "--overwrite"], capture_output=True, text=True, encoding="utf-8",
                              timeout=HANGS_AFTER)

    def made(self, source: Path, to: str, folder: str = "out") -> Path:
        run = self.ask(source, to, folder)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.said = run.stdout
        whole = self.work / folder / f"{source.stem}.{to}"
        return whole if whole.exists() else self.work / folder / source.stem

    def written(self, name: str, data: str | bytes) -> Path:
        path = self.work / name
        path.write_bytes(data if isinstance(data, bytes) else data.encode())
        return path

    def through(self, source: Path, to: str) -> bytes:
        """What comes back from another kind of file."""
        return self.made(self.made(source, to), source.suffix[1:], "back").read_bytes()

    def test_random_values_are_the_same_for_other_readers(self) -> None:
        chance = random.Random(11)
        values = [value(chance) for _ in range(1500)] + WORDS + [{word: number} for number, word in enumerate(WORDS)]
        text = json.dumps(values, indent=2, ensure_ascii=False).replace("\x7f", "") + "\n"
        source = self.written("a.json", text)
        made = self.made(source, "yaml")
        self.assertIn("nothing lost", self.said)
        # Python writes numbers above that size with a point that its own reader of YAML asks for.
        self.assertEqual(json.dumps(plain(yaml.load(made.read_bytes(), Loader))), json.dumps(plain(values)))
        self.assertEqual(json.loads(self.through(source, "yaml")), values)
        made = self.made(source, "xml")
        self.assertIn("nothing lost", self.said)
        etree.parse(made, etree.XMLParser(huge_tree=True))
        self.assertEqual(json.loads(self.through(source, "xml")), values)
        self.assertEqual(self.made(made, "json", "again").read_text(encoding="utf-8").count("\n"), text.count("\n"))

    def test_json_comes_back_byte_by_byte(self) -> None:
        data = {"ad": "Işık", "adres": {"il": "İzmir", "posta": "00420"}, "etiket": ["a", "b"], "boş": [], "yok": None, "sayı": [1, 2.5, 1e-7], "ok": True}
        source = self.written("a.json", json.dumps(data, indent=2, ensure_ascii=False) + "\n")
        for to in ("yaml", "xml", "xlsx", "csv"):
            with self.subTest(to):
                self.assertEqual(self.through(source, to).decode(), source.read_text(encoding="utf-8"))

    def test_yaml_of_every_style_is_read(self) -> None:
        chance = random.Random(12)
        # The older standard, which Python writes, ends lines with these as well.
        text = json.dumps([value(chance) for _ in range(400)]).replace("u2028", "u2030").replace("u0085", "u00a5")
        # It writes a name such as 1e3 without marks, which is a number for the reader below.
        text = re.sub(r'"([0-9]+)e([0-9]+)": ', r'"\1 e\2": ', text)
        values = json.loads(text)
        for number, style in enumerate(({"default_flow_style": False}, {"default_flow_style": True}, {}, {"default_style": '"', "width": 30}, {"default_style": "'"},
                                        {"default_style": "|"}, {"default_style": ">", "width": 20}, {"indent": 6, "allow_unicode": False}, {"canonical": True})):
            with self.subTest(style):
                text = yaml.dump(values, **{"allow_unicode": True, "sort_keys": False, **style})
                found = json.loads(self.made(self.written(f"{number}.yaml", text), "json").read_bytes())
                # What is meant by a word is another matter: the older standard has more numbers.
                self.assertEqual(found, plain(yaml.load(text, Loader)))

    def test_xml_comes_back_the_same(self) -> None:
        for name, text in XML.items():
            for to in ("json", "yaml"):
                with self.subTest(name, to=to):
                    source = self.written(f"{name}.xml", text)
                    back = etree.fromstring(self.through(source, to), etree.XMLParser(remove_blank_text=name != "words"))
                    self.assertEqual(etree.tostring(back, method="c14n"), etree.tostring(etree.fromstring(text), method="c14n"))

    def test_records_become_a_table_and_come_back(self) -> None:
        orders = [{"id": number, "müşteri": {"ad": name, "posta": "00420"}, "ürünler": [{"kod": "0012", "adet": number * 2}] * (number % 3 + 1),
                   "gün": f"2024-03-{number:02}", "ödendi": number % 2 == 0, "not": None} for number, name in enumerate(["Işık", "Şule", "Oğuz", "İnci"], 1)]
        source = self.written("a.json", json.dumps(orders, indent=2, ensure_ascii=False) + "\n")
        rows = [*csv.reader(io.StringIO(self.made(source, "csv").read_text(encoding="utf-8-sig"), newline=""))]
        self.assertEqual(rows[0][:6], ["id", "müşteri.ad", "müşteri.posta", "ürünler[0].kod", "ürünler[0].adet", "ürünler[1].kod"])
        self.assertEqual(rows[1][:5], ["1", "Işık", "00420", "0012", "2"])
        sheet = openpyxl.load_workbook(self.made(source, "xlsx")).active
        titles = [cell.value for cell in sheet[1]]
        self.assertEqual([sheet.cell(3, titles.index(name) + 1).value for name in ("id", "müşteri.posta", "ödendi")], [2, "00420", True])
        self.assertTrue(sheet.cell(2, titles.index("gün") + 1).is_date)
        for to in ("csv", "xlsx"):
            self.assertEqual(json.loads(self.through(source, to)), orders)

    def test_a_table_becomes_records(self) -> None:
        source = self.written("a.csv", "kod;ad;fiyat;oran;gün\r\n00420;Işık;1.234,50;%5;05.03.2024\r\n11000;Ağaç;7,00;%10;31.12.2023\r\n")
        wanted = [{"kod": "00420", "ad": "Işık", "fiyat": 1234.5, "oran": "%5", "gün": "05.03.2024"}, {"kod": "11000", "ad": "Ağaç", "fiyat": 7, "oran": "%10", "gün": "31.12.2023"}]
        self.assertEqual(json.loads(self.made(source, "json").read_bytes()), wanted)
        self.assertEqual(yaml.safe_load(self.made(source, "yaml").read_bytes()), wanted)
        found = etree.parse(self.made(source, "xml")).getroot()
        self.assertEqual([row.findtext("kod") for row in found], ["00420", "11000"])

    def test_several_lists_become_several_tables(self) -> None:
        data = {"kişiler": [{"ad": "Işık"}, {"ad": "Oğuz"}], "şehirler": [{"il": "İzmir", "no": 35}], "sürüm": 2}
        source = self.written("a.json", json.dumps(data, ensure_ascii=False))
        folder = self.made(source, "csv")
        self.assertEqual({path.name for path in folder.iterdir()}, {"kişiler.csv", "şehirler.csv", "values.csv"})
        self.assertEqual(openpyxl.load_workbook(self.made(source, "xlsx")).sheetnames, ["kişiler", "şehirler", "values"])
        self.assertEqual(json.loads(self.through(source, "xlsx")), data)

    def test_long_numbers_and_empty_names_come_back_from_excel(self) -> None:
        for value in ({"n": 12345678901234567890, "": "", "x": None}, [{"id": 1234567890123456789, "t": "5"}, {"id": 2, "t": "6"}],
                      {"card": "4111111111111111", "n": 7}):
            with self.subTest(value=value):
                source = self.written("long.json", json.dumps(value))
                self.assertEqual(json.loads(self.through(source, "xlsx")), value)

    def test_xml_becomes_a_table(self) -> None:
        rows = [*csv.reader(io.StringIO(self.made(self.written("a.xml", XML["invoice"]), "csv").joinpath("Line.csv").read_text(encoding="utf-8"), newline=""))]
        self.assertEqual(rows, [["ID", "Price.@currencyID", "Price.#text", "Note"], ["1", "TRY", "12.50", ""], ["2", "TRY", "007", ""]])

    def test_broken_and_hostile_files_are_refused(self) -> None:
        deep = 200_000
        laughs = '<!DOCTYPE a [<!ENTITY a "' + "ha" * 400 + '">' + "".join(f'<!ENTITY {chr(98 + at)} "{f"&{chr(97 + at)};" * 10}">' for at in range(9)) + "]><a>&j;</a>"
        files = {"a.json": '{"a": 1', "b.json": "[" * deep, "c.json": "", "a.yaml": "a: b: c", "b.yaml": "[" * deep, "c.yaml": "- " * deep, "a.xml": "<a><b></a>",
                 "b.xml": "<a>" * deep, "d.yaml": "a: &a [x,x]\n" + "".join(f"b{at}: &{chr(98 + at)} [{f'*{chr(97 + at)},' * 20}]\n" for at in range(20))}
        for name, text in files.items():
            for to in ("json", "yaml", "xml", "csv", "xlsx"):
                if not name.endswith(to):
                    run = self.ask(self.written(name, text), to, "none")
                    self.assertEqual(run.returncode, 1, f"{name} {to}")
        self.assertIn("in line 1", self.ask(self.work / "a.json", "yaml", "none").stderr)
        self.made(self.written("laughs.xml", laughs), "json")
        chance = random.Random(3)
        for number in range(40):
            whole = bytearray(chance.choice([XML["news"], yaml.dump(value(chance)), json.dumps(value(chance))]).encode())
            for _ in range(6):
                whole[chance.randrange(len(whole))] = chance.choice(b"<>[]{}:-\"'&*#|\n x\xe7\x00")
            for ending in ("json", "xml", "yaml"):
                run = self.ask(self.written(f"noise.{ending}", bytes(whole)), "csv", f"noise{number}")
                self.assertIn(run.returncode, (0, 1), run.stderr)
                self.assertNotEqual(run.returncode, PANIC)
                self.assertNotIn("broke off", run.stderr)


class Loader(yaml.SafeLoader):
    """Without what only the older standard takes for days and numbers in base 60."""


Loader.yaml_implicit_resolvers = {
    first: [(tag, words) for tag, words in known if tag not in ("tag:yaml.org,2002:timestamp", "tag:yaml.org,2002:float", "tag:yaml.org,2002:int", "tag:yaml.org,2002:value")]
    for first, known in yaml.SafeLoader.yaml_implicit_resolvers.items()
}
Loader.add_implicit_resolver("tag:yaml.org,2002:int", re.compile("^-?(0|[1-9][0-9]*)$"), list("-0123456789"))
Loader.add_implicit_resolver("tag:yaml.org,2002:float", re.compile(r"^-?(0|[1-9][0-9]*)([.][0-9]+)?([eE][-+]?[0-9]+)?$"), list("-0123456789"))
Loader.add_constructor("tag:yaml.org,2002:float", lambda loader, node: float(node.value))


def plain(data: object) -> object:
    """With names as JSON has them, which are text always."""
    if isinstance(data, dict):
        return {name if isinstance(name, str) else json.dumps(name): plain(inner) for name, inner in data.items()}
    return [plain(inner) for inner in data] if isinstance(data, list) else data


if __name__ == "__main__":
    unittest.main()
