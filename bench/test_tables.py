"""Tables go from one kind of file into another, and other readers find every value in the result as it was written.

Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
With OOXML_SCHEMAS=<folder of the published schemas of ISO/IEC 29500> every workbook is checked against them as well.
"""
from __future__ import annotations

import csv
import datetime
import io
import os
import random
import re
import subprocess
import sys
import tempfile
import unittest
import zipfile
from decimal import ROUND_HALF_UP, Decimal
from pathlib import Path

import openpyxl
from lxml import etree
from openpyxl.comments import Comment
from openpyxl.styles import Alignment, Font, PatternFill

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

BACKSLASH = chr(92)
SCHEMAS = os.environ.get("OOXML_SCHEMAS")
MAIN = "{http://schemas.openxmlformats.org/spreadsheetml/2006/main}"

# What Excel changes when it opens a CSV itself, as Microsoft and many papers describe it.
CHANGED_BY_EXCEL = {
    "Postal code": ["00420", "06100", "34000"],
    "Card": ["4111111111111111", "5500005555555559", "0000123412341234"],
    "IBAN": ["TR330006100519786457841326", "DE89370400440532013000", "GB29NWBK60161331926819"],
    "Telephone": ["+905321234567", "05321234567", "0212 555 01 02"],
    "Gene": ["MARCH1", "SEPT2", "DEC1"],
    "Part": ["1-2", "3/4", "10-12"],
    "Code": ["2E10", "1E5", "12E3"],
    "Version": ["1.10", "1.2.3", "2.0.0"],
    "Formula": ["=1+1", "-x", "@name"],
    "Ratio": ["16:09", "2:1", "4:03"],
    "Name": ["Işık", "İĞÜŞÖÇ ığüşöç", "TRUEST"],
    "Long": ["123456789012", "98765432109876543210", "1234567890123456"],
}

LETTERS = {
    "cp1254": "Ad;Şehir;Ülke\r\nIşık Çağrı;İzmir;Türkiye\r\nGül Öz;Muğla;Türkiye\r\n",
    "cp1252": "Name;Stadt;Größe\r\nJürgen Müller;Köln;groß\r\nChloé;Besançon;très\r\n",
    "cp1251": "Имя;Город;Цена\r\nИван;Москва;12\r\nОльга;Казань;7\r\n",
    "cp1250": "Jméno;Město;Číslo\r\nJiří Dvořák;Plzeň;7\r\nŽofie Šťastná;Příbram;8\r\n",
    "cp1253": "Όνομα;Πόλη;Τιμή\r\nΓιώργος;Αθήνα;12\r\nΕλένη;Θεσσαλονίκη;7\r\n",
    "cp1255": "שם;עיר;מחיר\r\nדוד;ירושלים;12\r\nשרה;חיפה;7\r\n",
    "cp1256": "الاسم;المدينة;السعر\r\nأحمد;القاهرة;12\r\nفاطمة;بيروت;7\r\n",
    "gbk": "姓名,城市,价格\r\n王小明,北京,12\r\n李华,上海,7\r\n",
    "big5": "姓名,城市,價格\r\n王小明,臺北,12\r\n李華,高雄,7\r\n",
    "shift_jis": "名前,都市,価格\r\n田中さん,東京,12\r\nスズキ,大阪,7\r\n",
    "euc_kr": "이름,도시,가격\r\n김철수,서울,12\r\n이영희,부산,7\r\n",
    "koi8_r": "Имя;Город;Цена\r\nИван;Москва;12\r\nОльга;Казань;7\r\n",
    "cp857": "Ad;Şehir;Ülke\r\nIşık Çağrı;İzmir;Türkiye\r\nGül Öz;Muğla;Türkiye\r\n",
    "utf-8": "Ad;Şehir;城市\r\nIşık;Москва;北京\r\n",
    "utf-8-sig": "Ad;Şehir;城市\r\nIşık;Москва;北京\r\n",
    "utf-16": "Ad\tŞehir\t城市\r\nIşık\tМосква\t北京\r\n",
}

# Files that come back byte by byte from a workbook, each with its separator.
SAME = {
    "excel": ("Ad;Fiyat;Tarih\r\nElma;1.234,50;05.03.2024\r\nArmut;7,00;31.12.2023\r\n", ";"),
    "python": ("name,count,when\r\nx,1,2024-03-05\r\n\"a,b\",2,2024-03-06\r\n", ","),
    "pandas": ("id,value,ok\n1,0.30000000000000004,True\n2,1.5e-05,False\n", ","),
    "quoted": ('"id","name"\n"1","x"\n"2","y ""z"""\n', ","),
    "in R": ('"id","name"\n1,"x"\n2,NA\n', ","),
    "money": ("item,price,share\nx,\"$1,234.50\",12%\ny,$7.00,7.5%\n", ","),
    "codes": ("code,count\n00420,7\n12345,8\n", ","),
    "tabs": ("a\tb\n1\t\n\t2\n", "\t"),
    "told": ("sep=|\r\na|b\r\n1|2\r\n", "|"),
    "no end": ("a,b\n1,2", ","),
    "lines": ('a,b\n"one\ntwo",2\n', ","),
    "marked": ("\ufeffad,yer\nIşık,Şişli\n", ","),
    "right to left": ("الاسم,السعر\nأحمد,12\n", ","),
}


def rows_of(text: str, separator: str) -> list[list[str]]:
    return [row for row in csv.reader(io.StringIO(text, newline=""), delimiter=separator)]


def number_shown(value: float, code: str) -> str:
    """A number as the few codes that are used here show it."""
    exact = Decimal(repr(value))
    if code in ("General", "@"):
        return repr(value) if isinstance(value, int) else format(exact, "f") if 1e-7 <= abs(value) < 1e21 else str(value)
    before, digits, after = re.fullmatch(r'("[^"]*")?((?:#,##0|0)?(?:\.0+)?(?:[eE]\+0+)?)(%|"[^"]*"%?)?', code).groups()
    mark = "e" if "e" in digits else "E" if "E" in digits else ""
    places = len(digits.partition(".")[2].split(mark)[0] if mark else digits.partition(".")[2])
    if mark:
        shown = f"{value:.{places}{mark}}"
    else:
        exact = exact * 100 if after and after.endswith("%") else exact
        shown = f"{abs(exact).quantize(Decimal(1).scaleb(-places), ROUND_HALF_UP):{',' if '#' in digits else ''}.{places}f}"
        shown = ("-" if value < 0 else "") + (before or "").strip('"') + shown
        return shown + (after or "").replace('"', "")
    return shown


def shown(cell) -> str:
    value, code = cell.value, cell.number_format
    if value is None:
        return ""
    if isinstance(value, bool):
        return str(value).upper()
    if isinstance(value, (datetime.datetime, datetime.date)):
        words = {"yyyy": "%Y", "mm": "%m", "dd": "%d", "hh": "%H", "ss": "%S", "T": "T", "MM": "%M"}
        code = re.sub("(?<=hh:)mm", "MM", code.replace(BACKSLASH, ""))
        return value.strftime(re.sub("yyyy|MM|mm|dd|hh|ss", lambda found: words[found[0]], code))
    return value if isinstance(value, str) else number_shown(value, code)


def table(path: Path) -> list[list[str]]:
    """The first sheet as openpyxl reads it."""
    sheet = openpyxl.load_workbook(path).worksheets[0]
    return [[shown(cell) for cell in row] for row in sheet.iter_rows()]


def points(text: str) -> str:
    """A number with a comma for its decimals, as the other half of the world writes it."""
    return text.translate({44: 46, 46: 44}) if re.fullmatch(r"-?[\d.]+,\d+", text) else text


class TablesTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()

    def setUp(self) -> None:
        holder = tempfile.TemporaryDirectory()
        self.addCleanup(holder.cleanup)
        self.work = Path(holder.name)

    def ask(self, source: Path, to: str, folder: str = "out") -> subprocess.CompletedProcess[str]:
        return subprocess.run([self.program, source, self.work / folder, "--to", to, "--overwrite"], capture_output=True, text=True, encoding="utf-8",
                              timeout=HANGS_AFTER)

    def made(self, source: Path, to: str, folder: str = "out") -> tuple[Path, str]:
        run = self.ask(source, to, folder)
        self.assertEqual(run.returncode, 0, run.stderr)
        folder = self.work / folder
        whole = folder / f"{source.stem}.{to}"
        return whole if whole.exists() else folder / source.stem, run.stdout

    def written(self, name: str, data: str | bytes) -> Path:
        path = self.work / name
        path.write_bytes(data if isinstance(data, bytes) else data.encode())
        return path

    def check(self, path: Path) -> None:
        """Every part is right XML, listed and tied, and follows the published schema where it is at hand."""
        with zipfile.ZipFile(path) as parts:
            self.assertIsNone(parts.testzip())
            names = set(parts.namelist())
            trees = {name: etree.fromstring(parts.read(name)) for name in names if name.endswith((".xml", ".rels"))}
        listed = {item.get("PartName", "").lstrip("/") for item in trees["[Content_Types].xml"]} - {""}
        self.assertEqual({name for name in names if name.endswith(".xml") and name != "[Content_Types].xml"}, listed)
        for name, tree in trees.items():
            if name.endswith(".rels"):
                base = Path(name).parent.parent
                for tie in tree:
                    if tie.get("TargetMode") != "External":
                        self.assertIn((base / tie.get("Target")).as_posix().removeprefix("./"), names)
        if SCHEMAS:
            schema = etree.XMLSchema(etree.parse(str(Path(SCHEMAS) / "ISO-IEC29500-4_2016" / "sml.xsd")))
            for name, tree in trees.items():
                if name.startswith("xl/") and name.endswith(".xml"):
                    # Excel writes this itself, though the schema forgot it.
                    etree.strip_attributes(tree, "{http://www.w3.org/XML/1998/namespace}space")
                    schema.assertValid(tree)

    def test_no_value_is_changed_on_its_way_into_excel(self) -> None:
        names = list(CHANGED_BY_EXCEL)
        rows = [names, *map(list, zip(*CHANGED_BY_EXCEL.values()))]
        text = io.StringIO()
        csv.writer(text).writerows(rows)
        result, said = self.made(self.written("a.csv", text.getvalue()), "xlsx")
        self.check(result)
        self.assertIn("nothing lost", said)
        self.assertEqual(table(result), rows)
        sheet = openpyxl.load_workbook(result).active
        self.assertEqual(sheet.freeze_panes, "A2")
        self.assertTrue(all(cell.font.b for cell in sheet[1]) and not any(cell.font.b for cell in sheet[2]))
        self.assertGreater(sheet.column_dimensions["C"].width, 26)
        self.assertEqual({cell.data_type for row in sheet.iter_rows() for cell in row}, {"s", "n"})

    def test_values_are_what_they_mean(self) -> None:
        source = self.written("a.csv", "n,d,e,p,m,t\r\n1.50,2024-03-05,05.03.2024,12.5%,$7.00,TRUE\r\n-2.25,2023-12-31,31.12.2023,7%,$1.25,FALSE\r\n")
        result, _ = self.made(source, "xlsx")
        self.check(result)
        sheet = openpyxl.load_workbook(result).active
        day = datetime.datetime(2024, 3, 5)
        self.assertEqual([cell.value for cell in sheet[2]], [1.5, day, day, 0.125, 7, True])

    def test_every_letter_and_separator_is_found_by_looking(self) -> None:
        for name, text in LETTERS.items():
            with self.subTest(name):
                source = self.written(f"{name}.csv", text.encode(name))
                result, said = self.made(source, "xlsx")
                separator = next(sign for sign in ";,\t" if sign in text)
                self.assertEqual(table(result), rows_of(text, separator))
                self.assertIn("nothing lost", said)
                self.assertEqual(self.made(result, "csv", "back")[0].read_bytes(), source.read_bytes())

    def test_a_plain_table_comes_back_byte_by_byte(self) -> None:
        for name, (text, separator) in SAME.items():
            with self.subTest(name):
                source = self.written(f"{name}.csv", text)
                result, _ = self.made(source, "xlsx")
                self.check(result)
                wanted = [row for row in rows_of(re.sub("^\ufeff?(sep=.\r\n)?", "", text), separator)]
                found = [[value for value in row] for row in table(result)]
                self.assertEqual([[points(value) for value in row] for row in wanted], [[value.replace("TRUE", "True") if name == "pandas" else value for value in row] for row in found])
                self.assertEqual(self.made(result, "csv", "back")[0].read_bytes(), source.read_bytes())

    def workbook(self) -> Path:
        book = openpyxl.Workbook()
        sheet = book.active
        sheet.title = "Satış 2024"
        sheet.append(["Kod", "Ürün", "Fiyat", "Tarih", "Oran", "Tamam", "Toplam"])
        sheet.append([420, "Işıklı tabela", 1234.5, datetime.datetime(2024, 3, 5), 0.125, True, "=C2*2"])
        sheet.append([7, "Kutu, küçük", 1.1, datetime.datetime(2024, 3, 5, 14, 30), 0.5, False, None])
        for row, code in ((2, "dd.mm.yyyy"), (3, "yyyy-mm-dd hh:mm")):
            sheet.cell(row, 1).number_format = "00000"
            sheet.cell(row, 3).number_format = "#,##0.00"
            sheet.cell(row, 4).number_format = code
            sheet.cell(row, 5).number_format = "0.0%"
        sheet.merge_cells("A5:C5")
        sheet["A5"] = "joined"
        sheet["A5"].comment = Comment("a word", "somebody")
        sheet["B2"].fill = PatternFill("solid", "FFCC00")
        sheet["B2"].font = Font(b=True)
        hidden = book.create_sheet("Gizli")
        hidden.append(["a", 1])
        hidden.sheet_state = "hidden"
        book.create_sheet("Empty")
        path = self.work / "book.xlsx"
        book.save(path)
        return path

    def test_every_sheet_of_a_workbook_becomes_a_table(self) -> None:
        folder, said = self.made(self.workbook(), "csv")
        self.assertEqual({path.name for path in folder.iterdir()}, {"Satış 2024.csv", "Gizli.csv"})
        rows = rows_of((folder / "Satış 2024.csv").read_text(encoding="utf-8-sig"), ",")
        self.assertEqual(rows, [
            ["Kod", "Ürün", "Fiyat", "Tarih", "Oran", "Tamam", "Toplam"],
            ["00420", "Işıklı tabela", "1234.50", "05.03.2024", "12.5%", "TRUE", "=C2*2"],
            ["00007", "Kutu, küçük", "1.10", "2024-03-05 14:30", "50.0%", "FALSE", ""],
            [],
            ["joined", "", "", "", "", "", ""],
        ])
        for what in ("no program has counted", "cells that were joined are apart", "comments are not in it", "was hidden", "colours and fonts"):
            self.assertIn(what, said)

    def painted(self) -> Path:
        book = openpyxl.Workbook()
        sheet = book.active
        sheet.title = "Fiyatlar & Günler"
        sheet.append(["Kod", "Ürün", "Fiyat", "Tarih", "Oran"])
        sheet.append(["00420", " Işıklı  tabela ", 1234.5, datetime.datetime(2024, 3, 5), 0.125])
        sheet.append(["7", "Kutu\nküçük", -1.25, datetime.datetime(2024, 3, 5, 14, 30), 0.5])
        for column, codes in {"C": ("#,##0.00", "#,##0.00;[Red]-#,##0.00"), "D": ("dd.mm.yyyy", "yyyy-mm-dd hh:mm"), "E": ("0.0%", "# ?/?")}.items():
            for row, code in enumerate(codes, 2):
                sheet[f"{column}{row}"].number_format = code
        for cell in sheet[1]:
            cell.font, cell.fill = Font(b=True, color="FFFFFFFF"), PatternFill("solid", "FF1F4E78")
        sheet["B2"].font = Font(i=True, u="single", strike=True, color="FFC00000")
        sheet["B3"].alignment = Alignment(horizontal="center")
        sheet.merge_cells("A5:C5")
        sheet["A5"] = "joined"
        sheet["A2"].hyperlink = "https://example.com/a?b=1&c=2"
        for column, width in {"A": 9, "B": 31, "C": 14}.items():
            sheet.column_dimensions[column].width = width
        book.create_sheet("Second").append([1, 2.5])
        path = self.work / "painted.xlsx"
        book.save(path)
        return path

    def test_a_workbook_comes_back_from_an_open_document(self) -> None:
        source = self.painted()
        middle, _ = self.made(source, "ods")
        with zipfile.ZipFile(middle) as parts:
            self.assertEqual(parts.namelist()[0], "mimetype")
            self.assertEqual(parts.read("mimetype"), b"application/vnd.oasis.opendocument.spreadsheet")
            self.assertEqual(parts.getinfo("mimetype").compress_type, zipfile.ZIP_STORED)
            for name in parts.namelist():
                if name.endswith(".xml"):
                    etree.fromstring(parts.read(name))
        result, _ = self.made(middle, "xlsx", "back")
        self.check(result)
        before, after = openpyxl.load_workbook(source), openpyxl.load_workbook(result)
        self.assertEqual(after.sheetnames, before.sheetnames)
        colour = lambda told: told.rgb if told is not None and told.type == "rgb" and told.rgb != "FF000000" else None
        for name in before.sheetnames:
            one, other = before[name], after[name]
            self.assertEqual({str(area) for area in other.merged_cells.ranges}, {str(area) for area in one.merged_cells.ranges})
            for row in one.iter_rows():
                for cell in row:
                    back = other[cell.coordinate]
                    with self.subTest(sheet=name, cell=cell.coordinate):
                        self.assertEqual(back.value, cell.value)
                        self.assertEqual(back.number_format.lower().replace("\\", "").replace('"', ""), cell.number_format.lower())
                        self.assertEqual((back.font.b, back.font.i, back.font.strike), (cell.font.b, cell.font.i, cell.font.strike))
                        self.assertEqual(back.fill.fill_type and back.fill.fgColor.rgb, cell.fill.fill_type and cell.fill.fgColor.rgb)
                        self.assertEqual(back.alignment.horizontal, cell.alignment.horizontal)
                        if not cell.hyperlink:
                            self.assertEqual(colour(back.font.color), colour(cell.font.color))
                        else:
                            self.assertEqual(back.hyperlink.target, cell.hyperlink.target)
        for column in "ABC":
            wanted = before.worksheets[0].column_dimensions[column].width
            self.assertAlmostEqual(after.worksheets[0].column_dimensions[column].width, wanted, delta=0.3)

    def test_room_at_the_edges_of_cells_stays(self) -> None:
        text = "a;b\r\n  x ;\ty\tz\r\np  q;\" one\r\n two \"\r\n"
        source = self.written("room.csv", text)
        for kind in ("xlsx", "ods", "html"):
            with self.subTest(kind):
                self.assertEqual(self.made(self.made(source, kind)[0], "csv", "back")[0].read_bytes(), text.encode())
        result, _ = self.made(self.made(source, "md")[0], "xlsx", "back")
        self.assertEqual(table(result), [[value.replace("\r\n", "\n") for value in row] for row in rows_of(text, ";")])

    def test_the_last_values_of_formulas_are_taken(self) -> None:
        path = self.workbook()
        with zipfile.ZipFile(path) as parts:
            files = {name: parts.read(name) for name in parts.namelist()}
        sheet = files["xl/worksheets/sheet1.xml"]
        self.assertEqual(sheet.count(b"<f>C2*2</f><v />") + sheet.count(b"<f>C2*2</f><v></v>") + sheet.count(b"<f>C2*2</f><v/>"), 1)
        files["xl/worksheets/sheet1.xml"] = re.sub(rb"<f>C2\*2</f><v( /|></v|/)>", b"<f>C2*2</f><v>2469</v>", sheet)
        with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as parts:
            for name, data in files.items():
                parts.writestr(name, data)
        folder, said = self.made(path, "tsv")
        rows = rows_of((folder / "Satış 2024.tsv").read_text(encoding="utf-8-sig"), "\t")
        self.assertEqual(rows[1][6], "2469")
        self.assertIn("formulas are in it as their last values", said)

    def test_commas_become_tabs_and_come_back(self) -> None:
        text = "a,b,c\r\n1,x\ty,\"p,q\"\r\n2,,\r\n"
        result, _ = self.made(self.written("a.csv", text), "tsv")
        self.assertEqual(rows_of(result.read_text(encoding="utf-8"), "\t"), rows_of(text, ","))
        self.assertEqual(self.made(result, "csv", "back")[0].read_bytes(), text.encode())

    def test_what_excel_has_no_room_for_goes_on_or_is_told(self) -> None:
        source = self.written("long.csv", "a,b\r\n" + "".join(f"{number},x\r\n" for number in range(1_048_580)))
        result, said = self.made(source, "xlsx")
        self.assertIn("so they go on in the next sheet", said)
        book = openpyxl.load_workbook(result, read_only=True)
        self.assertEqual([sheet.title for sheet in book.worksheets], ["long", "long (2)"])
        self.assertEqual([row for row in book["long (2)"].iter_rows(values_only=True)][:2], [("a", "b"), (1_048_575, "x")])
        book.close()
        source = self.written("wide.csv", "a\r\n" + "x" * 40_000 + "\r\n")
        result, said = self.made(source, "xlsx")
        self.assertIn("are cut", said)
        self.assertEqual(len(openpyxl.load_workbook(result).active["A2"].value), 32_767)

    def test_broken_and_hostile_files_never_crash_it(self) -> None:
        whole = self.workbook().read_bytes()
        chance = random.Random(5)
        for number in range(60):
            data = bytearray(whole[: chance.randrange(len(whole))] if number % 3 == 0 else whole)
            for _ in range(number % 3 * 3):
                data[chance.randrange(len(data))] = chance.randrange(256)
            run = self.ask(self.written("broken.xlsx", bytes(data)), "csv", f"broken{number}")
            self.assertNotIn("broke off", run.stderr)
            self.assertIn(run.returncode, (0, 1), run.stderr)
            self.assertNotEqual(run.returncode, PANIC)
        for number in range(40):
            run = self.ask(self.written("noise.csv", b"a,b\n" + bytes(chance.choice(b'",;\n\r\t ab1.\xe7\xfe\xfd') for _ in range(400))), "xlsx", f"noise{number}")
            self.assertEqual(run.returncode, 0, run.stderr)
            self.check(self.work / f"noise{number}" / "noise.xlsx")
        far = "".join(f'<row r="{row}"><c r="XFD{row}"><v>1</v></c></row>' for row in range(1, 20_000))
        with zipfile.ZipFile(self.workbook()) as parts:
            files = {name: parts.read(name) for name in parts.namelist()}
        files["xl/worksheets/sheet1.xml"] = f'<worksheet xmlns="{MAIN[1:-1]}"><sheetData>{far}</sheetData></worksheet>'.encode()
        with zipfile.ZipFile(self.work / "far.xlsx", "w", zipfile.ZIP_DEFLATED) as parts:
            for name, data in files.items():
                parts.writestr(name, data)
        self.assertIn("more than 60 million cells", self.ask(self.work / "far.xlsx", "csv").stderr)


if __name__ == "__main__":
    unittest.main()
