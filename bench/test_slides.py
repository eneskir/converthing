"""Presentations become Markdown and plain text: titles are headings, and lists, tables, charts and notes stay.

The presentation is written here part by part, as PowerPoint writes them. Where Office is installed it is also turned into
an OpenDocument one by PowerPoint, which has to say the same.
"""

from __future__ import annotations

import io
import re
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path
from xml.sax.saxutils import escape

from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402
from test_office import has_office  # noqa: E402

FORMATS = "http://schemas.openxmlformats.org/"
OFFICE = f"{FORMATS}officeDocument/2006/relationships"
KINDS = "application/vnd.openxmlformats-officedocument"
SPACES = f'xmlns:a="{FORMATS}drawingml/2006/main" xmlns:r="{OFFICE}" xmlns:p="{FORMATS}presentationml/2006/main"'
TREE = '<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>'
ROOM = '<a:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></a:xfrm>'
BOX = '<a:prstGeom prst="rect"><a:avLst/></a:prstGeom>'


def run(text: str, about: str = "", inner: str = "") -> str:
    return f'<a:r><a:rPr lang="tr-TR" {about}>{inner}</a:rPr><a:t>{escape(text)}</a:t></a:r>'


def line(*runs: str, about: str = "", sign: str = "") -> str:
    return f"<a:p><a:pPr {about}>{sign}</a:pPr>{''.join(one if one.startswith('<') else run(one) for one in runs)}</a:p>"


class Deck:
    """A presentation of a few slides, with one master and two layouts."""

    def __init__(self) -> None:
        self.parts: dict[str, bytes | str] = {}
        self.kinds: dict[str, str] = {}
        self.ties: dict[str, list[tuple[str, str]]] = {}
        self.number = 10
        self.slides: list[str] = []
        levels = "".join(f'<a:lvl{at}pPr marL="{at * 342900}" indent="-342900"><a:buFont typeface="Arial"/><a:buChar char="•"/><a:defRPr sz="1800"/></a:lvl{at}pPr>'
                         for at in range(1, 6))
        body = self.place("body", "x", 'type="body" idx="1"', (600000, 1600000, 10800000, 4400000), line("m"))
        title = self.place("title", "t", 'type="title"', (600000, 300000, 10800000, 1000000), line("m"))
        clear = "".join(f'<p:clrMap {" ".join(pairs)}/>' for pairs in [[f'{one}="{other}"' for one, other in (
            ("bg1", "lt1"), ("tx1", "dk1"), ("bg2", "lt2"), ("tx2", "dk2"), *((f"accent{at}", f"accent{at}") for at in range(1, 7)),
            ("hlink", "hlink"), ("folHlink", "folHlink"))]])
        self.add("ppt/slideMasters/m.xml", "presentationml.slideMaster+xml",
                 f'<p:sldMaster {SPACES}><p:cSld><p:bg><p:bgRef idx="1001"><a:schemeClr val="bg1"/></p:bgRef></p:bg><p:spTree>{TREE}{title}{body}</p:spTree></p:cSld>{clear}'
                 f'<p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/><p:sldLayoutId id="2147483650" r:id="rId2"/></p:sldLayoutIdLst>'
                 f'<p:txStyles><p:titleStyle><a:lvl1pPr><a:buNone/><a:defRPr sz="4400" b="1"/></a:lvl1pPr></p:titleStyle>'
                 f'<p:bodyStyle>{levels}</p:bodyStyle><p:otherStyle/></p:txStyles></p:sldMaster>',
                 [("slideLayout", "../slideLayouts/first.xml"), ("slideLayout", "../slideLayouts/text.xml"), ("theme", "../theme/theme.xml")])
        first = (self.place("title", "t", 'type="ctrTitle"', (600000, 1000000, 10800000, 2000000), line("m"))
                 + self.place("under", "s", 'type="subTitle" idx="1"', (600000, 3400000, 10800000, 1500000), line("m"),
                              '<a:lvl1pPr><a:buNone/></a:lvl1pPr>'))
        for name, kind, shapes in (("first", "title", first), ("text", "obj", title + body.replace('type="body" ', ""))):
            self.add(f"ppt/slideLayouts/{name}.xml", "presentationml.slideLayout+xml",
                     f'<p:sldLayout {SPACES} type="{kind}"><p:cSld><p:spTree>{TREE}{shapes}</p:spTree></p:cSld></p:sldLayout>', [("slideMaster", "../slideMasters/m.xml")])
        self.add("ppt/theme/theme.xml", "theme+xml", self.theme())

    @staticmethod
    def theme() -> str:
        colours = "".join(f'<a:{name}><a:srgbClr val="{value}"/></a:{name}>' for name, value in (
            ("dk1", "000000"), ("lt1", "FFFFFF"), ("dk2", "222222"), ("lt2", "EEEEEE"), *((f"accent{at}", f"{at}0{at}0{at}0") for at in range(1, 7)),
            ("hlink", "0000FF"), ("folHlink", "800080")))
        fonts = "".join(f'<a:{name}><a:latin typeface="Arial"/><a:ea typeface=""/><a:cs typeface=""/></a:{name}>' for name in ("majorFont", "minorFont"))
        fill = '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
        effect = "<a:effectStyle><a:effectLst/></a:effectStyle>"
        return (f'<a:theme xmlns:a="{FORMATS}drawingml/2006/main" name="t"><a:themeElements><a:clrScheme name="t">{colours}</a:clrScheme><a:fontScheme name="t">{fonts}</a:fontScheme>'
                f'<a:fmtScheme name="t"><a:fillStyleLst>{fill * 3}</a:fillStyleLst><a:lnStyleLst>{f"<a:ln>{fill}</a:ln>" * 3}</a:lnStyleLst>'
                f'<a:effectStyleLst>{effect * 3}</a:effectStyleLst><a:bgFillStyleLst>{fill * 3}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>')

    def add(self, name: str, kind: str, content: str | bytes, ties: list[tuple[str, str]] = ()) -> str:
        head = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
        self.parts[name] = content if isinstance(content, bytes) else head + content
        self.kinds[name] = f"{KINDS}.{kind}"
        self.ties[name] = list(ties)
        return name

    def shape(self, about: str, area: tuple[int, ...] | None, text: str, styles: str = "", is_box: bool = True) -> str:
        self.number += 1
        room = ROOM.format(*area) + (BOX if is_box else "") if area else ""
        return (f'<p:sp><p:nvSpPr><p:cNvPr id="{self.number}" name="s{self.number}"/><p:cNvSpPr/><p:nvPr>{about}</p:nvPr></p:nvSpPr><p:spPr>{room}</p:spPr>'
                f'<p:txBody><a:bodyPr/><a:lstStyle>{styles}</a:lstStyle>{text}</p:txBody></p:sp>')

    def place(self, _kind: str, _name: str, about: str, area: tuple[int, ...] | None, text: str, styles: str = "") -> str:
        return self.shape(f"<p:ph {about}/>", area, text, styles, False)

    def frame(self, area: tuple[int, ...], kind: str, inner: str) -> str:
        self.number += 1
        room = ROOM.format(*area).replace("a:xfrm", "p:xfrm")
        return (f'<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="{self.number}" name="f"/><p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr>{room}'
                f'<a:graphic><a:graphicData uri="{FORMATS}drawingml/2006/{kind}">{inner}</a:graphicData></a:graphic></p:graphicFrame>')

    def picture(self, area: tuple[int, ...], tie: int, words: str) -> str:
        self.number += 1
        return (f'<p:pic><p:nvPicPr><p:cNvPr id="{self.number}" name="p" descr="{escape(words)}"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr>'
                f'<p:blipFill><a:blip r:embed="rId{tie}"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr>{ROOM.format(*area)}{BOX}</p:spPr></p:pic>')

    def slide(self, layout: str, shapes: str, ties: list[tuple[str, str]] = (), notes: str = "", about: str = "") -> None:
        name = f"ppt/slides/slide{len(self.slides) + 1}.xml"
        ties = [("slideLayout", f"../slideLayouts/{layout}.xml"), *ties]
        if notes:
            place = self.place("notes", "n", 'type="body" idx="1"', None, notes)
            own = self.add(f"ppt/notesSlides/notes{len(self.slides) + 1}.xml", "presentationml.notesSlide+xml",
                           f"<p:notes {SPACES}><p:cSld><p:spTree>{TREE}{place}</p:spTree></p:cSld></p:notes>",
                           [("slide", f"../slides/slide{len(self.slides) + 1}.xml"), ("notesMaster", "../notesMasters/n.xml")])
            ties.append(("notesSlide", f"../{own[4:]}"))
        self.add(name, "presentationml.slide+xml", f"<p:sld {SPACES} {about}><p:cSld><p:spTree>{TREE}{shapes}</p:spTree></p:cSld></p:sld>", ties)
        self.slides.append(name)

    def save(self, path: Path, order: list[int]) -> Path:
        master = self.parts["ppt/slideMasters/m.xml"]
        colours = re.search(r"<p:clrMap .*?/>", str(master))[0]
        body = self.place("body", "n", 'type="body" idx="1"', (600000, 4400000, 5400000, 3600000), line("m"))
        self.add("ppt/notesMasters/n.xml", "presentationml.notesMaster+xml",
                 f'<p:notesMaster {SPACES}><p:cSld><p:bg><p:bgRef idx="1001"><a:schemeClr val="bg1"/></p:bgRef></p:bg><p:spTree>{TREE}{body}</p:spTree></p:cSld>{colours}</p:notesMaster>',
                 [("theme", "../theme/theme2.xml")])
        self.add("ppt/theme/theme2.xml", "theme+xml", self.theme())
        slides = "".join(f'<p:sldId id="{256 + at}" r:id="rId{at + 3}"/>' for at in order)
        self.add("ppt/presentation.xml", "presentationml.presentation.main+xml",
                 f'<p:presentation {SPACES}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:notesMasterIdLst><p:notesMasterId r:id="rId2"/></p:notesMasterIdLst>'
                 f'<p:sldIdLst>{slides}</p:sldIdLst><p:sldSz cx="12192000" cy="6858000"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>',
                 [("slideMaster", "slideMasters/m.xml"), ("notesMaster", "notesMasters/n.xml"), *(("slide", name[4:]) for name in self.slides)])
        head = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
        tied = f'{head}<Relationships xmlns="{FORMATS}package/2006/relationships">{{}}</Relationships>'
        with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
            kinds = "".join(f'<Override PartName="/{name}" ContentType="{kind}"/>' for name, kind in self.kinds.items() if not name.endswith(".png"))
            archive.writestr("[Content_Types].xml", f'{head}<Types xmlns="{FORMATS}package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
                                                    f'<Default Extension="png" ContentType="image/png"/>{kinds}</Types>')
            archive.writestr("_rels/.rels", tied.format(f'<Relationship Id="rId1" Type="{OFFICE}/officeDocument" Target="ppt/presentation.xml"/>'))
            for name, content in self.parts.items():
                archive.writestr(name, content)
                if self.ties[name]:
                    folder, file = name.rsplit("/", 1)
                    lines = (f'<Relationship Id="rId{at}" Type="{OFFICE}/{kind}" Target="{escape(target)}"{" TargetMode=" + chr(34) + "External" + chr(34) if "://" in target else ""}/>'
                             for at, (kind, target) in enumerate(self.ties[name], 1))
                    archive.writestr(f"{folder}/_rels/{file}.rels", tied.format("".join(lines)))
        return path


def table(rows: list[list[str]]) -> str:
    cell = lambda text: f"<a:tc><a:txBody><a:bodyPr/><a:lstStyle/>{line(text)}</a:txBody><a:tcPr/></a:tc>"  # noqa: E731
    grid = '<a:gridCol w="2000000"/>' * len(rows[0])
    return (f'<a:tbl><a:tblPr firstRow="1"/><a:tblGrid>{grid}</a:tblGrid>'
            + "".join(f'<a:tr h="400000">{"".join(map(cell, row))}</a:tr>' for row in rows) + "</a:tbl>")


def chart(names: list[str], series: dict[str, list[float]]) -> str:
    texts = lambda items: f'<c:ptCount val="{len(items)}"/>' + "".join(f'<c:pt idx="{at}"><c:v>{item}</c:v></c:pt>' for at, item in enumerate(items))  # noqa: E731
    lines = "".join(
        f'<c:ser><c:idx val="{at}"/><c:order val="{at}"/><c:tx><c:strRef><c:f>S!$B$1</c:f><c:strCache>{texts([name])}</c:strCache></c:strRef></c:tx>'
        f"<c:cat><c:strRef><c:f>S!$A$2</c:f><c:strCache>{texts(names)}</c:strCache></c:strRef></c:cat>"
        f"<c:val><c:numRef><c:f>S!$B$2</c:f><c:numCache><c:formatCode>General</c:formatCode>{texts(values)}</c:numCache></c:numRef></c:val></c:ser>"
        for at, (name, values) in enumerate(series.items()))
    axes = ('<c:catAx><c:axId val="1"/><c:scaling/><c:delete val="0"/><c:axPos val="b"/><c:crossAx val="2"/></c:catAx>'
            '<c:valAx><c:axId val="2"/><c:scaling/><c:delete val="0"/><c:axPos val="l"/><c:crossAx val="1"/></c:valAx>')
    return (f'<c:chartSpace xmlns:c="{FORMATS}drawingml/2006/chart" xmlns:a="{FORMATS}drawingml/2006/main" xmlns:r="{OFFICE}"><c:chart><c:autoTitleDeleted val="1"/><c:plotArea>'
            f'<c:barChart><c:barDir val="col"/><c:grouping val="clustered"/>{lines}<c:axId val="1"/><c:axId val="2"/></c:barChart>{axes}</c:plotArea></c:chart></c:chartSpace>')


WANTED = """# Işık ve İğne

İlk toplantı

## Alınacaklar

- süt **taze** ve *soğuk*
  - tam yağlı
- [ekmek](https://example.com/a?b=1&c=2)

Sırayla:

1. bir
2. iki

> Burada *yavaşla*.

## Fiyatlar

| Ad      | Fiyat |
| ------- | ----- |
| Elma    | 1,50  |
| Şeftali | 12,00 |

![Kırmızı bir kutu](resim.png)

Altındaki yazı

## Satış

|      | Çay | Kahve |
| ---- | --: | ----: |
| Ocak | 4.5 |     2 |
| 北京 |   3 |     1 |

---

Sol üst

Sol alt

Sağ üst

Sağ alt
"""


def deck(path: Path) -> Path:
    deck = Deck()
    title = lambda text, kind="title": deck.place("title", "t", f'type="{kind}"', None, text)  # noqa: E731
    deck.slide("first", title(line("Işık ve İğne"), "ctrTitle") + deck.place("under", "s", 'type="subTitle" idx="1"', None, line("İlk toplantı")))
    link = '<a:hlinkClick r:id="rId2"/>'
    body = (line("süt ", run("taze", 'b="1"'), " ve ", run("soğuk", 'i="1"')) + line("tam yağlı", about='lvl="1"') + line(run("ekmek", "", link))
            + line() + line("Sırayla:", about='marL="0" indent="0"', sign="<a:buNone/>")
            + "".join(line(text, about='marL="342900" indent="-342900"', sign='<a:buFont typeface="+mj-lt"/><a:buAutoNum type="arabicPeriod"/>') for text in ("bir", "iki")))
    deck.slide("text", title(line("Alınacaklar")) + deck.place("body", "b", 'idx="1"', None, body), [("hyperlink", "https://example.com/a?b=1&c=2")],
               line("Burada ", run("yavaşla", 'i="1"'), "."))
    picture = io.BytesIO()
    Image.new("RGB", (40, 20), "red").save(picture, "PNG")
    deck.add("ppt/media/image1.png", "", picture.getvalue())
    # The words below the picture were made first.
    deck.slide("text", deck.shape("", (600000, 5600000, 4000000, 400000), line("Altındaki yazı")) + title(line("Fiyatlar"))
               + deck.frame((600000, 1600000, 4000000, 1200000), "table", table([["Ad", "Fiyat"], ["Elma", "1,50"], ["Şeftali", "12,00"]]))
               + deck.picture((600000, 3200000, 4000000, 2000000), 2, "Kırmızı bir kutu"), [("image", "../media/image1.png")])
    deck.add("ppt/charts/chart1.xml", "drawingml.chart+xml", chart(["Ocak", "北京"], {"Çay": [4.5, 3], "Kahve": [2, 1]}))
    own = f'<c:chart xmlns:c="{FORMATS}drawingml/2006/chart" r:id="rId2"/>'
    deck.slide("text", title(line("Satış")) + deck.frame((600000, 1600000, 8000000, 4000000), "chart", own), [("chart", "../charts/chart1.xml")])
    columns = [(600000, 1000000, "Sol üst"), (600000, 2600000, "Sol alt"), (6600000, 1000000, "Sağ üst"), (6600000, 2600000, "Sağ alt")]
    deck.slide("text", "".join(deck.shape("", (left, top, 4000000, 800000), line(text)) for left, top, text in columns))
    deck.slide("text", title(line("Gizli")), about='show="0"')
    return deck.save(path, list(range(6)))


class Slides(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()

    def setUp(self) -> None:
        holder = tempfile.TemporaryDirectory()
        self.addCleanup(holder.cleanup)
        self.folder = Path(holder.name)

    def made(self, source: Path, to: str, out: str) -> tuple[str, str]:
        done = subprocess.run([self.program, str(source), str(self.folder / out), "--to", to], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(done.returncode, 0, done.stderr)
        found = sorted((self.folder / out).rglob(f"*.{to}"))
        self.assertEqual(len(found), 1, found)
        for picture in found[0].parent.glob("*.png"):
            with Image.open(picture) as image:
                self.assertEqual(image.size, (40, 20))
        return re.sub(r"\([^()]*\.png\)", "(resim.png)", found[0].read_text(encoding="utf-8-sig")), done.stdout + done.stderr

    def test_slides_become_markdown(self) -> None:
        text, told = self.made(deck(self.folder / "a.pptx"), "md", "out")
        self.assertEqual(text, WANTED)
        for loss in ("hidden slides are not in it", "what the speaker noted is in it as quotations", "charts and diagrams are in it as tables and lists"):
            self.assertIn(loss, told)
        self.assertNotIn("Gizli", text)

    def test_slides_become_plain_text(self) -> None:
        text, _ = self.made(deck(self.folder / "a.pptx"), "txt", "out")
        words = [text.index(word) for word in ("Işık ve İğne", "tam yağlı", "Sırayla:", "yavaşla", "Şeftali", "北京", "Sol alt", "Sağ üst")]
        self.assertEqual(words, sorted(words))

    @unittest.skipUnless(has_office(), "Office is not installed")
    def test_open_slides_that_powerpoint_wrote_say_the_same(self) -> None:
        source = deck(self.folder / "a.pptx")
        done = subprocess.run([self.program, str(source), str(self.folder / "open"), "--to", "odp"], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertEqual(done.returncode, 0, done.stderr)
        text, told = self.made(self.folder / "open/a.odp", "md", "out")
        self.assertEqual(text, WANTED)
        self.assertIn("hidden slides are not in it", told)

    def test_broken_slides_do_no_harm(self) -> None:
        whole = deck(self.folder / "a.pptx")
        with zipfile.ZipFile(whole) as archive:
            parts = {name: archive.read(name) for name in archive.namelist()}
        changes = {
            "no master": lambda parts: parts.pop("ppt/slideMasters/m.xml"),
            "no slide": lambda parts: parts.pop("ppt/slides/slide2.xml"),
            "a layout of itself": lambda parts: parts.update({"ppt/slideLayouts/_rels/text.xml.rels": parts["ppt/slideLayouts/_rels/text.xml.rels"].replace(b"../slideMasters/m.xml", b"text.xml")}),
            "half a slide": lambda parts: parts.update({"ppt/slides/slide3.xml": parts["ppt/slides/slide3.xml"][:900]}),
            "levels that are none": lambda parts: parts.update({"ppt/slides/slide2.xml": parts["ppt/slides/slide2.xml"].replace(b'lvl="1"', b'lvl="99"')}),
            "a table without end": lambda parts: parts.update({"ppt/slides/slide3.xml": parts["ppt/slides/slide3.xml"].replace(b"<a:tc>", b'<a:tc gridSpan="99999999" rowSpan="99999999">')}),
        }
        for name, change in changes.items():
            with self.subTest(name):
                own = dict(parts)
                change(own)
                path = self.folder / f"{name}.pptx"
                with zipfile.ZipFile(path, "w") as archive:
                    for part, content in own.items():
                        archive.writestr(part, content)
                done = subprocess.run([self.program, str(path), str(self.folder / name), "--to", "md"], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
                self.assertNotEqual(done.returncode, PANIC, done.stderr)
                self.assertIn(done.returncode, (0, 1), done.stderr)


if __name__ == "__main__":
    unittest.main()
