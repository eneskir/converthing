"""Letters, calendars and cards of people become documents, tables and files, and tables become calendars and cards.

Python writes and reads the letters, and the library of Windows itself writes the files of Outlook.
"""

from __future__ import annotations

import ctypes
import csv
import email
import email.policy
import io
import mailbox
import random
import struct
import subprocess
import sys
import tempfile
import unittest
from datetime import datetime, timezone
from email.message import EmailMessage
from pathlib import Path

import openpyxl
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402

PAGE = (
    '<html><head><meta charset="iso-8859-9"><title>x</title></head><body bgcolor="#ffffff"><table width="600"><tr><td>'
    "<h1>Sipariş</h1><p>Merhaba <b>İrem</b>, ığüşöç</p></td></tr><tr><td><table><tr><td>Kalem</td><td>2</td></tr>"
    '<tr><td>Mürekkep</td><td>1</td></tr></table></td></tr><tr><td><img src="cid:logo@x"><script>alert(1)</script></td></tr></table></body></html>'
)


def picture(colour: str = "red") -> bytes:
    out = io.BytesIO()
    Image.new("RGB", (40, 30), colour).save(out, "PNG")
    return out.getvalue()


def letter(subject: str = "Sipariş özeti: ığüşöç, uzun bir konu satırı ki iki satıra bölünsün", page: str | None = PAGE) -> EmailMessage:
    message = EmailMessage(policy=email.policy.SMTP)
    message["From"] = "Şule Örnek <sule@example.com>"
    message["To"] = "A B <a@example.com>, c@example.com"
    message["Date"] = "Tue, 5 Mar 2024 14:03:22 +0300"
    message["Subject"] = subject
    message.set_content("Merhaba,\n\nbu düz metin.\n\n> eski satır\n> ikinci\n", cte="quoted-printable")
    if page:
        message.add_alternative(page, subtype="html", charset="utf-8")
        message.get_payload()[1].add_related(picture(), "image", "png", cid="<logo@x>")
    message.add_attachment(b"1;2\r\n3;4\r\n", maintype="text", subtype="csv", filename="özet tablo.csv")
    return message


class Storage:
    """A file of streams, written by Windows."""

    MODE = 0x1012

    def __init__(self, path: Path | None = None, pointer: ctypes.c_void_p | None = None) -> None:
        self.own = pointer or ctypes.c_void_p()
        if path:
            made = ctypes.oledll.ole32.StgCreateDocfile
            made(ctypes.c_wchar_p(str(path)), self.MODE, 0, ctypes.byref(self.own))

    @staticmethod
    def call(pointer: ctypes.c_void_p, place: int, *said: object) -> None:
        table = ctypes.cast(ctypes.cast(pointer, ctypes.POINTER(ctypes.c_void_p))[0], ctypes.POINTER(ctypes.c_void_p))
        kinds = [ctypes.c_wchar_p if isinstance(one, str) else ctypes.c_char_p if isinstance(one, bytes) else ctypes.c_void_p if one is None or isinstance(one, ctypes.c_void_p)
                 else ctypes.c_ulong if isinstance(one, int) else type(one) for one in said]
        code = ctypes.WINFUNCTYPE(ctypes.c_long, ctypes.c_void_p, *kinds)(table[place])(pointer, *said)
        # Releasing tells how many still hold it.
        assert place == 2 or code >= 0, hex(code & 0xFFFFFFFF)

    def made(self, place: int, name: str) -> ctypes.c_void_p:
        out = ctypes.c_void_p()
        self.call(self.own, place, name, self.MODE, 0, 0, ctypes.pointer(out))
        return out

    def stream(self, name: str, data: bytes) -> None:
        stream = self.made(3, name)
        self.call(stream, 4, data, len(data), None)
        self.call(stream, 2)

    def folder(self, name: str) -> "Storage":
        return Storage(pointer=self.made(5, name))

    def values(self, head: int, said: dict[int, object]) -> None:
        """The values of a letter, a person or an attached file, by their numbers."""
        short = b""
        for tag, value in said.items():
            kind = tag & 0xFFFF
            if kind in (0x001F, 0x0102, 0x001E):
                data = value.encode("utf-16-le") if isinstance(value, str) and kind == 0x001F else value.encode("cp1254") if isinstance(value, str) else value
                self.stream(f"__substg1.0_{tag:08X}", data)
                short += struct.pack("<IIII", tag, 6, len(data) + (2 if kind == 0x001F else 0), 0)
            else:
                short += struct.pack("<IIq", tag, 6, value)
        self.stream("__properties_version1.0", bytes(head) + short)

    def close(self) -> None:
        self.call(self.own, 9, 0)
        self.call(self.own, 2)


KNOWN = (b"{\\rtf1\\ansi\\mac\\deff0\\deftab720{\\fonttbl;}{\\f0\\fnil \\froman \\fswiss \\fmodern \\fscript \\fdecor MS Sans SerifSymbolArialTimes New RomanCourier"
         b"{\\colortbl\\red0\\green0\\blue0\r\n\\par \\pard\\plain\\f0\\fs20\\b\\i\\u\\tab\\tx")


def packed(rich: bytes) -> bytes:
    """Rich text as Outlook packs it."""
    room = bytearray(KNOWN.ljust(4096, b" "))
    end, at, out, parts = len(KNOWN), 0, bytearray(), []
    while at < len(rich):
        best = (0, 0)
        for length in range(min(17, len(rich) - at), 1, -1):
            place = bytes(room).find(rich[at : at + length])
            # What is written meanwhile must not lie in the part that is told.
            if place >= 0 and not (place <= end < place + length) and not (place <= end + length - 1 and end <= place + length - 1):
                best = (place, length)
                break
        place, length = best
        parts.append(struct.pack(">H", place << 4 | length - 2) if length else rich[at : at + 1])
        for byte in rich[at : at + max(length, 1)]:
            room[end] = byte
            end = (end + 1) % 4096
        at += max(length, 1)
    parts.append(struct.pack(">H", end << 4))
    for first in range(0, len(parts), 8):
        eight = parts[first : first + 8]
        out.append(sum((len(part) == 2) << bit for bit, part in enumerate(eight)))
        out += b"".join(eight)
    return struct.pack("<II4sI", len(out) + 12, len(rich), b"LZFu", 0) + bytes(out)


def ticks(moment: datetime) -> int:
    return int((moment - datetime(1601, 1, 1, tzinfo=timezone.utc)).total_seconds()) * 10_000_000


def outlook(path: Path, body: dict[int, object], inner: bool = False) -> Path:
    file = Storage(path)
    sent = ticks(datetime(2024, 3, 5, 11, 3, 22, tzinfo=timezone.utc))
    file.values(32, {0x0037001F: "Sipariş özeti", 0x0C1A001F: "Örnek, Şule", 0x5D01001F: "sule@example.com", 0x00390040: sent, 0x3FDE0003: 65001, **body})
    for at, (name, address, how) in enumerate((("A B", "a@example.com", 1), ("c@example.com", "c@example.com", 1), ("D", "d@example.com", 2))):
        one = file.folder(f"__recip_version1.0_#{at:08X}")
        one.values(8, {0x3001001F: name, 0x39FE001F: address, 0x0C150003: how})
        one.close()
    files = [{0x3707001F: "özet tablo.csv", 0x37010102: b"1;2\r\n3;4\r\n" * 2000}, {0x3707001F: "logo.png", 0x37010102: picture(), 0x3712001F: "logo@x", 0x370E001F: "image/png"}]
    for at, said in enumerate(files):
        one = file.folder(f"__attach_version1.0_#{at:08X}")
        one.values(8, said)
        one.close()
    if inner:
        one = file.folder("__attach_version1.0_#00000002")
        one.values(8, {0x3001001F: "letter", 0x37050003: 5})
        own = one.folder("__substg1.0_3701000D")
        own.values(24, {0x0037001F: "İçteki", 0x1000001F: "Selam", 0x0C1F001F: "x@example.com"})
        own.close()
        one.close()
    file.close()
    return path


CALENDAR = """BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//Google Inc//Google Calendar 70.9054//EN
X-WR-CALNAME:Ev
BEGIN:VTIMEZONE
TZID:Europe/Istanbul
BEGIN:STANDARD
DTSTART:19700101T000000
TZOFFSETFROM:+0300
TZOFFSETTO:+0300
END:STANDARD
END:VTIMEZONE
BEGIN:VEVENT
DTSTART;TZID=Europe/Istanbul:20260305T140000
DTEND;TZID=Europe/Istanbul:20260305T153000
RRULE:FREQ=WEEKLY;BYDAY=TH
UID:one@example.com
SUMMARY:Çay\\, kurabiye
DESCRIPTION:İlk satır\\nikinci satır çok uzun olsun ki bir sonraki satıra ta
 şsın
LOCATION:Kadıköy
END:VEVENT
BEGIN:VEVENT
DTSTART;VALUE=DATE:20260423
DTEND;VALUE=DATE:20260425
UID:two@example.com
SUMMARY:Bayram
END:VEVENT
END:VCALENDAR
""".replace("\n", "\r\n")

CARDS = """BEGIN:VCARD
VERSION:2.1
N;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:=C5=9Een;=C4=B0rem;;;
FN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:=C4=B0rem=20=C5=9Een
TEL;CELL;PREF:+90 555 000 11 22
EMAIL;HOME:irem@example.com
END:VCARD
BEGIN:VCARD
VERSION:3.0
N:Doe;John;;;
FN:John Doe
ORG:Mill\\, Inc.;
item1.TEL:0212 000 00 00
item1.X-ABLabel:Shop
ADR;TYPE=WORK:;;Long Street 1;Town;;34000;Land
END:VCARD
""".replace("\n", "\r\n")


def winmail(own: dict[int, object], people: list[dict[int, object]], files: list[dict[int, object]]) -> bytes:
    """What Outlook sends beside a letter, as MS-OXTNEF tells it."""
    def padded(data: bytes) -> bytes:
        return data + bytes(-len(data) % 4)

    def values(said: dict[int, object]) -> bytes:
        out = struct.pack("<I", len(said))
        for tag, value in said.items():
            out += struct.pack("<HH", tag & 0xFFFF, tag >> 16)
            if isinstance(value, int):
                out += struct.pack("<I", value)
                continue
            data = value if isinstance(value, bytes) else (str(value) + "\0").encode("utf-16-le")
            out += struct.pack("<II", 1, len(data)) + padded(data)
        return out

    def part(level: int, name: int, data: bytes) -> bytes:
        return struct.pack("<BII", level, name, len(data)) + data + struct.pack("<H", sum(data) & 0xFFFF)

    out = struct.pack("<IH", 0x223E9F78, 1) + part(1, 0x00089006, struct.pack("<I", 0x10000)) + part(1, 0x00069007, struct.pack("<II", 1254, 0))
    out += part(1, 0x00069004, struct.pack("<I", len(people)) + b"".join(map(values, people)))
    out += part(1, 0x00069003, values(own))
    for said in files:
        said = dict(said)
        out += part(2, 0x00069002, bytes(14)) + part(2, 0x0006800F, said.pop(0x37010102))
        out += part(2, 0x00018010, "KISA~1.CSV\0".encode("cp1254")) + part(2, 0x00069005, values(said))
    return out


class Mail(unittest.TestCase):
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

    def convert(self, source: Path, *said: str) -> Path:
        out = self.room / f"out{len(list(self.room.iterdir()))}"
        run = self.run_program(source, out, *said)
        self.assertEqual(run.returncode, 0, run.stderr)
        self.told = run.stdout + run.stderr
        (made,) = out.iterdir()
        return made

    def written(self, name: str, data: bytes) -> Path:
        path = self.room / name
        path.write_bytes(data)
        return path

    def test_a_letter_becomes_a_document_without_the_tables_around_it(self) -> None:
        source = self.written("a.eml", letter().as_bytes())
        made = self.convert(source, "--to", "md")
        text = (made / "a.md").read_text(encoding="utf-8")
        for part in ("# Sipariş özeti: ığüşöç, uzun bir konu satırı ki iki satıra bölünsün", "**From:** Şule Örnek", "**Files:** özet tablo.csv", "# Sipariş\n", "Merhaba **İrem**, ığüşöç", "Mürekkep | 1"):
            self.assertIn(part, text)
        self.assertNotIn("alert", text)
        self.assertEqual((made / "a-1.png").read_bytes(), picture())
        self.assertIn("files attached to the e-mails", self.told)
        self.assertIn("Sipariş", self.convert(source, "--to", "txt").read_text(encoding="utf-8"))
        self.assertEqual(self.convert(source, "--to", "pdf").read_bytes()[:5], b"%PDF-")
        self.assertEqual(self.convert(source, "--to", "docx").read_bytes()[:2], b"PK")

    def test_a_letter_as_a_page_is_the_one_that_was_sent(self) -> None:
        made = self.convert(self.written("a.eml", letter().as_bytes()), "--to", "html")
        page = made.read_bytes()
        self.assertEqual(page[:3], b"\xef\xbb\xbf")
        text = page.decode("utf-8-sig")
        self.assertIn('<table width="600">', text)
        self.assertIn('src="data:image/png;base64,', text)
        self.assertIn("default-src 'none'", text)
        self.assertIn("ığüşöç", text)

    def test_plain_letters_keep_what_was_quoted(self) -> None:
        text = self.convert(self.written("a.eml", letter(page=None).as_bytes()), "--to", "md").read_text(encoding="utf-8")
        self.assertIn("bu düz metin.\n\n> eski satır", text)

    def test_the_files_of_a_letter_come_out_as_they_were(self) -> None:
        made = self.convert(self.written("a.eml", letter().as_bytes()), "--unpack")
        self.assertTrue(made.is_dir())
        self.assertEqual((made / "özet tablo.csv").read_bytes(), b"1;2\r\n3;4\r\n")
        run = self.run_program(self.written("b.eml", b"From: a@b.c\r\nTo: d@e.f\r\nSubject: x\r\n\r\nHi\r\n"), self.room / "none", "--unpack")
        self.assertNotEqual(run.returncode, 0)
        self.assertFalse((self.room / "none" / "b").exists())

    def test_letters_of_outlook_become_letters_for_everybody(self) -> None:
        rich = (br"{\rtf1\ansi\ansicpg1254\fromhtml1 \deff0{\fonttbl{\f0\fswiss\fcharset162 Arial;}}{\*\htmltag64 <p>}\htmlrtf {\htmlrtf0 "
                br"S\'fdra {\*\htmltag84 <b>}\htmlrtf {\b \htmlrtf0 bizde\htmlrtf }\htmlrtf0 {\*\htmltag92 </b>}{\*\htmltag84 <img src='cid:logo@x'>}\htmlrtf\par}\htmlrtf0 {\*\htmltag72 </p>}}")
        for name, body, part in (
            ("page", {0x1000001F: "Merhaba", 0x10130102: PAGE.replace("iso-8859-9", "utf-8").encode()}, "ığüşöç"),
            ("rich", {0x1000001F: "Sıra bizde", 0x10090102: packed(rich)}, "<p>Sıra <b>bizde</b>"),
            ("plain", {0x1000001F: "Yalnız düz metin, ığüşöç"}, "ığüşöç"),
        ):
            with self.subTest(name):
                source = outlook(self.room / f"{name}.msg", body, inner=True)
                made = self.convert(source, "--to", "eml")
                message = email.message_from_bytes(made.read_bytes(), policy=email.policy.default)
                self.assertEqual(message["Subject"], "Sipariş özeti")
                self.assertEqual([(one.display_name, one.addr_spec) for one in message["From"].addresses], [("Örnek, Şule", "sule@example.com")])
                self.assertEqual([one.addr_spec for one in message["To"].addresses], ["a@example.com", "c@example.com"])
                self.assertEqual([one.addr_spec for one in message["Cc"].addresses], ["d@example.com"])
                self.assertEqual(message["Date"].datetime, datetime(2024, 3, 5, 11, 3, 22, tzinfo=timezone.utc))
                self.assertIn(part, message.get_body(("html", "plain")).get_content())
                files = {one.get_filename(): one for one in message.iter_attachments()}
                self.assertEqual(files["özet tablo.csv"].get_payload(decode=True), b"1;2\r\n3;4\r\n" * 2000)
                self.assertEqual(files["İçteki.eml"].get_content()["Subject"], "İçteki")
                self.assertIn(b"%PDF-", self.convert(source, "--to", "pdf").read_bytes()[:10])
                folder = self.convert(source, "--unpack")
                self.assertEqual({one.name for one in folder.iterdir()}, {"özet tablo.csv", "logo.png", "İçteki.eml"})

    def test_what_outlook_packs_beside_a_letter_opens(self) -> None:
        own = {0x0037001F: "Sipariş özeti", 0x1000001F: "Merhaba,\r\n\r\nığüşöç\r\n", 0x10130102: PAGE.encode("cp1254"), 0x0C1A001F: "Şule Örnek", 0x5D01001F: "sule@example.com"}
        people = [{0x3001001F: "A B", 0x39FE001F: "a@example.com", 0x0C150003: 1}]
        table = "1;2\r\n3;ı\r\n".encode()
        files = [{0x37010102: table, 0x3707001F: "özet tablo.csv", 0x370E001F: "text/csv"}, {0x37010102: picture(), 0x3707001F: "logo.png", 0x3712001F: "logo@x"}]
        source = self.written("winmail.dat", winmail(own, people, files))
        made = email.message_from_bytes(self.convert(source, "--to", "eml").read_bytes(), policy=email.policy.default)
        self.assertEqual(made["Subject"], "Sipariş özeti")
        self.assertIn("a@example.com", made["To"])
        self.assertIn("sule@example.com", made["From"])
        self.assertIn("ığüşöç", made.get_body(("plain",)).get_content())
        names = {part.get_filename(): part.get_payload(decode=True) for part in made.walk() if part.get_filename()}
        self.assertEqual(names["özet tablo.csv"], table)
        out = self.convert(source, "--unpack")
        self.assertEqual((out / "özet tablo.csv").read_bytes(), table)
        self.assertEqual((out / "logo.png").read_bytes(), picture())
        self.assertIn("Sipariş özeti", self.convert(source, "--to", "txt").read_text("utf-8-sig"))

    def test_a_box_becomes_its_letters_and_a_list_of_them(self) -> None:
        box = mailbox.mbox(self.room / "a.mbox")
        for at in range(3):
            one = EmailMessage()
            one["From"], one["To"], one["Subject"] = "a@example.com", "b@example.com", f"Konu {at}: ş/"
            one["Date"] = f"Tue, {at + 5} Mar 2024 14:03:22 +0300"
            one.set_content(f"From here on it is {at}\n\nFrom now on as well\n")
            box.add(one)
        box.close()
        folder = self.convert(self.room / "a.mbox", "--unpack")
        names = sorted(one.name for one in folder.iterdir())
        self.assertEqual(names, [f"2024-03-0{at + 5} Konu {at}_ ş_.eml" for at in range(3)])
        first = email.message_from_bytes((folder / names[0]).read_bytes(), policy=email.policy.default)
        self.assertEqual(first.get_content().splitlines(), ["From here on it is 0", "", "From now on as well"])
        sheet = openpyxl.load_workbook(self.convert(self.room / "a.mbox", "--to", "xlsx")).active
        rows = list(sheet.iter_rows(values_only=True))
        self.assertEqual(rows[0], ("Date", "From", "To", "Subject", "Text"))
        self.assertEqual(rows[3][3], "Konu 2: ş/")
        self.assertIsInstance(rows[1][0], datetime)

    def test_a_calendar_goes_into_a_table_and_back(self) -> None:
        source = self.written("a.ics", CALENDAR.encode())
        made = self.convert(source, "--to", "csv")
        rows = list(csv.DictReader(io.StringIO(made.read_text(encoding="utf-8-sig"))))
        self.assertEqual([row["Subject"] for row in rows], ["Çay, kurabiye", "Bayram"])
        self.assertEqual((rows[0]["Start Date"], rows[0]["Start Time"], rows[0]["End Time"]), ("2026-03-05", "14:00", "15:30"))
        self.assertEqual((rows[1]["End Date"], rows[1]["All Day Event"]), ("2026-04-24", "TRUE"))
        self.assertIn("ikinci satır çok uzun olsun ki bir sonraki satıra taşsın", rows[0]["Description"])
        for kind in ("csv", "xlsx", "ods", "tsv"):
            with self.subTest(kind):
                again = self.convert(self.convert(source, "--to", kind), "--to", "ics").read_bytes().decode()
                for line in ("DTSTART;TZID=Europe/Istanbul:20260305T140000", "DTEND;TZID=Europe/Istanbul:20260305T153000", "RRULE:FREQ=WEEKLY;BYDAY=TH", "UID:one@example.com",
                             "SUMMARY:Çay\\, kurabiye", "DTSTART;VALUE=DATE:20260423", "DTEND;VALUE=DATE:20260425"):
                    self.assertIn(line + "\r\n", again)
                self.assertTrue(all(len(line.encode()) <= 75 for line in again.split("\r\n")))
        text = self.convert(source, "--to", "txt").read_text(encoding="utf-8")
        self.assertIn("every week on Thursday", text)

    def test_cards_go_into_a_table_and_back(self) -> None:
        source = self.written("a.vcf", CARDS.encode())
        rows = list(csv.DictReader(io.StringIO(self.convert(source, "--to", "csv").read_text(encoding="utf-8-sig"))))
        self.assertEqual([(row["First Name"], row["Last Name"]) for row in rows], [("İrem", "Şen"), ("John", "Doe")])
        self.assertEqual([row["Phone 1 - Value"] for row in rows], ["+90 555 000 11 22", "0212 000 00 00"])
        for kind in ("csv", "xlsx", "ods"):
            with self.subTest(kind):
                again = self.convert(self.convert(source, "--to", kind), "--to", "vcf").read_bytes().decode()
                for line in ("N:Şen;İrem;;;", "TEL;TYPE=CELL:+90 555 000 11 22", "ORG:Mill\\, Inc.", "item1.X-ABLabel:Shop", "ADR;TYPE=WORK:;;Long Street 1;Town;;34000;Land"):
                    self.assertIn(line + "\r\n", again)

    def test_any_table_with_names_and_phones_becomes_cards(self) -> None:
        book = openpyxl.Workbook()
        for row in (("Ad Soyad", "Cep Telefonu", "E-posta", "Not"), ("İrem Şen", 5550001122, "irem@example.com", "x"), ("Ali Can", "0555 111 22 33", None, None)):
            book.active.append(row)
        book.save(self.room / "a.xlsx")
        text = self.convert(self.room / "a.xlsx", "--to", "vcf").read_bytes().decode()
        self.assertEqual(text.count("BEGIN:VCARD"), 2)
        for line in ("N:Şen;İrem;;;", "TEL;TYPE=CELL:5550001122", "EMAIL:irem@example.com", "TEL;TYPE=CELL:0555 111 22 33", "NOTE:x"):
            self.assertIn(line + "\r\n", text)
        plain = self.written("prices.csv", b"thing;price\r\npen;2\r\n")
        self.assertNotIn("vcf", self.run_program(plain, self.room / "no", "--to", "exe").stderr.split("can become")[-1])
        self.assertNotEqual(self.run_program(plain, self.room / "no", "--to", "vcf").returncode, 0)

    def test_what_is_cut_or_damaged_never_crashes_it(self) -> None:
        chance = random.Random(7)
        rich = {0x10090102: packed(br"{\rtf1\ansi\fromhtml1 {\*\htmltag64 <p>}a\'e7\u351?{\*\htmltag72 </p>}}")}
        wholes = {
            "a.msg": outlook(self.room / "whole.msg", rich, inner=True).read_bytes(),
            "a.eml": letter().as_bytes(),
            "a.ics": CALENDAR.encode(),
            "a.vcf": CARDS.encode(),
        }
        for name, whole in wholes.items():
            for at in range(25):
                data = bytearray(whole[: chance.randrange(len(whole) // 3, len(whole))] if at % 2 else whole)
                for _ in range(chance.randrange(1, 40)):
                    data[chance.randrange(len(data))] = chance.randrange(256)
                source = self.written(name, bytes(data))
                for said in (("--to", "txt"), ("--unpack",) if name[2:] in ("msg", "eml") else ("--to", "csv")):
                    self.run_program(source, self.room / "damaged", "--overwrite", *said)


if __name__ == "__main__":
    unittest.main()
