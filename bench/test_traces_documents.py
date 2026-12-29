"""What a document tells beside what stands on its pages is found, and goes one by one: its words leave the file, whatever is packed in it,
and the pages stay as they are. Word, Excel and PowerPoint open what is left, where they are installed.

Usage: python -X utf8 -m unittest discover -s bench   (from the repository root)
"""
from __future__ import annotations

import io
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
import zipfile
import zlib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import docx
import numpy as np
import openpyxl
import pymupdf
import pypdf
from openpyxl.chart import BarChart, Reference
from openpyxl.comments import Comment
from openpyxl.formatting.rule import FormulaRule
from openpyxl.workbook.defined_name import DefinedName
from openpyxl.worksheet.datavalidation import DataValidation
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
from patience import HANGS_AFTER  # noqa: E402
from test_converter import PANIC, build  # noqa: E402
from test_office import OFFICE, has_office, packed, running, show  # noqa: E402
from test_pictures import scene  # noqa: E402

WORDS = {
    "date": ["2019-03-04", "20190304", "2019:03:04"],
    "author": ["Qauthor", "Qreviewer", "Qcompany"],
    "folders": ["Qserver"],
    "camera": ["Qcamera"],
    "program": ["Qprogram"],
    "title": ["Qtitle"],
    "caption": ["Qsubject"],
    "keywords": ["Qkeyword"],
    "attachments": ["Qattached"],
    "comments": ["Qremark"],
    "changes": ["Qdeleted"],
    "notes": ["Qnotes"],
    "hidden": ["Qhidden"],
    "versions": ["Qolder"],
    "editing": ["Qediting"],
    "other": ["Qsomething"],
}
MAIN = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
TIES = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
KINDS = "application/vnd.openxmlformats-officedocument."
WHO = 'w:author="Qreviewer" w:date="2019-03-04T05:06:07Z"'
PACKET = ('<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">'
          '<rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:CreatorTool="Qprogram" '
          'xmp:CreateDate="2019-03-04T05:06:07Z"><dc:title><rdf:Alt><rdf:li xml:lang="x-default">Qtitle</rdf:li></rdf:Alt></dc:title>'
          "<dc:creator><rdf:Seq><rdf:li>Qauthor</rdf:li></rdf:Seq></dc:creator></rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>").encode()


def photo():
    exif = Image.Exif()
    exif[271] = "Qcamera"
    out = io.BytesIO()
    Image.fromarray(scene(160, 120)).save(out, "JPEG", exif=exif, quality=90)
    return out.getvalue()


def changed(path, parts=(), **texts):
    """The archive again with parts that are new or whose text is another one: what stands before `=>` becomes what stands behind it."""
    with zipfile.ZipFile(path) as archive:
        held = {entry.filename: archive.read(entry) for entry in archive.infolist()}
    held |= dict(parts)
    for name, pairs in texts.pop("swaps", {}).items():
        text = held[name].decode("utf-8")
        for old, new in pairs:
            assert text.count(old) >= 1, (name, old, text[:3000])
            text = text.replace(old, new, 1)
        held[name] = text.encode("utf-8")
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
        for name, body in held.items():
            archive.writestr(name, body)


def pdf(path):
    book = pymupdf.open()
    for number in range(2):
        page = book.new_page(width=400, height=300)
        page.insert_text((40, 60), f"Page {number + 1} stays", fontsize=20)
        page.insert_image(pymupdf.Rect(40, 90, 200, 210), stream=photo())
    first = book[0]
    note = first.add_text_annot((300, 60), "Qremark one")
    note.set_info(title="Qreviewer", creationDate="D:20190304050607Z", modDate="D:20190304050607Z")
    note.update()
    marked = first.add_highlight_annot(pymupdf.Rect(40, 40, 160, 66))
    marked.set_info(content="Qremark two", title="Qreviewer")
    marked.update()
    first.insert_link({"kind": pymupdf.LINK_URI, "from": pymupdf.Rect(40, 40, 100, 60), "uri": "https://example.com/"})
    first.add_file_annot((300, 120), b"Qattached here", "here.txt")
    book.embfile_add("list", b"Qattached inside", filename="list.txt")
    book.set_metadata({"title": "Qtitle", "author": "Qauthor", "subject": "Qsubject", "keywords": "Qkeyword", "creator": "Qprogram",
                       "producer": "Qprogram", "creationDate": "D:20190304050607Z", "modDate": "D:20190304050607Z"})
    book.set_xml_metadata(PACKET.decode())
    book.set_toc([[1, "A chapter", 1]])
    book.save(path, deflate=True, garbage=3)
    book.close()


def make(folder):
    pdf(folder / "plain.pdf")
    # Somebody changed it twice, and each time it was saved behind the last end.
    pdf(folder / "older.pdf")
    for title in ("Qolder", "Qtitle"):
        book = pymupdf.open(folder / "older.pdf")
        book.set_metadata(book.metadata | {"title": title})
        book.saveIncr()
        book.close()
    # What a drawing program keeps for itself.
    book = pymupdf.open(folder / "plain.pdf")
    kept = book.get_new_xref()
    book.update_object(kept, "<<>>")
    book.update_stream(kept, b"Qediting Qauthor")
    book.xref_set_key(book[0].xref, "PieceInfo", f"<</Illustrator<</LastModified(D:20190304050607Z)/Private<</AIPrivateData1 {kept} 0 R>>>>>>")
    book.save(folder / "drawn.pdf", deflate=True)
    book.close()
    # Printing is allowed, changing is not.
    book = pymupdf.open(folder / "plain.pdf")
    book.save(folder / "limited.pdf", encryption=pymupdf.PDF_ENCRYPT_AES_256, owner_pw="test", permissions=pymupdf.PDF_PERM_PRINT | pymupdf.PDF_PERM_COPY, deflate=True)
    book.close()
    letter(folder / "letter.docx")
    table(folder / "table.xlsx")
    open_document(folder / "letter.odt")
    open_sheets(folder / "sheets.ods")
    open_slides(folder / "slides.odp")


def letter(path):
    paper = docx.Document()
    paper.add_heading("What stays", 1)
    paper.add_paragraph("CHANGED")
    paper.add_paragraph("JOINED")
    paper.add_paragraph("second half")
    paper.add_paragraph("HIDDEN")
    paper.add_paragraph("COMMENTED")
    rows = paper.add_table(2, 1)
    rows.cell(0, 0).text, rows.cell(1, 0).text = "row that stays", "ROW"
    paper.add_picture(io.BytesIO(photo()))
    about = paper.core_properties
    about.author, about.last_modified_by, about.title, about.subject, about.keywords = "Qauthor", "Qreviewer", "Qtitle", "Qsubject", "Qkeyword"
    about.comments = ""
    paper.save(path)
    run = lambda words, look="": f'<w:r>{look}<w:t xml:space="preserve">{words}</w:t></w:r>'  # noqa: E731
    notes = (f'<?xml version="1.0" encoding="UTF-8"?><w:comments xmlns:w="{MAIN}"><w:comment w:id="0" {WHO} w:initials="Q"><w:p><w:r><w:t>Qremark'
             "</w:t></w:r></w:p></w:comment></w:comments>")
    company = (f'<?xml version="1.0" encoding="UTF-8"?><Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties">'
               "<Template>Normal.dotm</Template><TotalTime>77</TotalTime><Application>Qprogram</Application><Company>Qcompany</Company></Properties>")
    own = ('<?xml version="1.0" encoding="UTF-8"?><Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties" '
           'xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes"><property fmtid="{D5CDD505-2E9C-101B-9397-08002B2CF9AE}" pid="2" '
           'name="Case"><vt:lpwstr>Qsomething</vt:lpwstr></property></Properties>')
    template = (f'<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" '
                f'Type="{TIES}/attachedTemplate" Target="file:///Qserver/office/house.dotx" TargetMode="External"/></Relationships>')
    changed(path, {"word/comments.xml": notes, "docProps/app.xml": company, "docProps/custom.xml": own, "word/_rels/settings.xml.rels": template}, swaps={
        "word/document.xml": [
            ("<w:t>CHANGED</w:t></w:r>", f'<w:t xml:space="preserve">one </w:t></w:r><w:del w:id="11" {WHO}><w:r><w:delText xml:space="preserve">Qdeleted </w:delText></w:r></w:del>'
             f'<w:ins w:id="12" {WHO}>{run("new ")}</w:ins><w:r><w:rPr><w:b/><w:rPrChange w:id="13" {WHO}><w:rPr/></w:rPrChange></w:rPr><w:t>two</w:t></w:r>'),
            ("<w:p><w:r><w:t>JOINED</w:t></w:r></w:p>", f'<w:p w:rsidR="00AB12CD"><w:pPr><w:rPr><w:del w:id="14" {WHO}/></w:rPr></w:pPr>{run("first half and ")}</w:p>'),
            ("<w:t>HIDDEN</w:t></w:r>", "<w:t>seen</w:t></w:r>" + run("Qhidden", "<w:rPr><w:vanish/></w:rPr>")),
            ("<w:r><w:t>COMMENTED</w:t></w:r>", f'<w:commentRangeStart w:id="0"/>{run("spoken of")}<w:commentRangeEnd w:id="0"/><w:r><w:commentReference w:id="0"/></w:r>'),
            ("<w:tr><w:tc><w:tcPr><w:tcW w:type=\"dxa\" w:w=\"8640\"/></w:tcPr><w:p><w:r><w:t>ROW</w:t>",
             f'<w:tr><w:trPr><w:del w:id="15" {WHO}/></w:trPr><w:tc><w:tcPr><w:tcW w:type="dxa" w:w="8640"/></w:tcPr><w:p><w:r><w:t>Qdeleted row</w:t>'),
        ],
        "word/settings.xml": [("<w:defaultTabStop", f'<w:attachedTemplate xmlns:r="{TIES}" r:id="rId1"/><w:defaultTabStop')],
        "word/_rels/document.xml.rels": [("</Relationships>", f'<Relationship Id="rId77" Type="{TIES}/comments" Target="comments.xml"/></Relationships>')],
        "_rels/.rels": [("</Relationships>", f'<Relationship Id="rId78" Type="{TIES}/custom-properties" Target="docProps/custom.xml"/></Relationships>')],
        "[Content_Types].xml": [("</Types>", f'<Override PartName="/word/comments.xml" ContentType="{KINDS}wordprocessingml.comments+xml"/>'
                                 f'<Override PartName="/docProps/custom.xml" ContentType="{KINDS}custom-properties+xml"/></Types>')],
    })
    stamp(path)


def archive_text(path):
    with zipfile.ZipFile(path) as archive:
        return archive.read("word/document.xml").decode("utf-8")


def stamp(path):
    """Every day in the core properties is the one that the tests look for."""
    with zipfile.ZipFile(path) as archive:
        core = archive.read("docProps/core.xml").decode("utf-8")
    changed(path, {"docProps/core.xml": re.sub(r"\d{4}-\d\d-\d\dT[\d:]+Z", "2019-03-04T05:06:07Z", core)})


def table(path):
    book = openpyxl.Workbook()
    secret, seen, last = book.active, book.create_sheet("Seen"), book.create_sheet("Last")
    secret.title = "Qhidden sheet"
    for row, (name, worth) in enumerate([("Qhidden words", 11), ("shared", 22), ("Qhidden more", 33)], 1):
        secret.cell(row, 1, name), secret.cell(row, 2, worth)
    seen["A1"], seen["B1"], seen["A2"] = "shared", 5, "alone"
    seen["C1"] = "='Qhidden sheet'!B1*2"
    seen["C2"] = "=B1*2"
    seen["A1"].comment = Comment("Qremark", "Qreviewer")
    last["A1"] = "at the end"
    chart = BarChart()
    chart.add_data(Reference(secret, min_col=2, min_row=1, max_row=3), titles_from_data=False)
    chart.set_categories(Reference(secret, min_col=1, min_row=1, max_row=3))
    seen.add_chart(chart, "E2")
    choice = DataValidation(type="list", formula1="'Qhidden sheet'!$A$1:$A$3")
    choice.add("B5")
    seen.add_data_validation(choice)
    seen.conditional_formatting.add("B1:B4", FormulaRule(formula=["'Qhidden sheet'!$B$1>3"], stopIfTrue=True))
    book.defined_names["Worth"] = DefinedName("Worth", attr_text="'Qhidden sheet'!$B$1:$B$3")
    last.print_title_rows = "1:1"
    secret.sheet_state = "veryHidden"
    book.active = 1
    about = book.properties
    about.creator, about.lastModifiedBy, about.title, about.subject, about.keywords = "Qauthor", "Qreviewer", "Qtitle", "Qsubject", "Qkeyword"
    book.save(path)
    place = ('<mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:x15="http://schemas.microsoft.com/office/spreadsheetml/2010/11/main">'
             '<mc:Choice Requires="x15"><x15ac:absPath xmlns:x15ac="http://schemas.microsoft.com/office/spreadsheetml/2010/11/ac" url="C:/Qserver/"/></mc:Choice></mc:AlternateContent>')
    # The numbers that Excel would have written beside the formulas.
    changed(path, swaps={
        "xl/worksheets/sheet2.xml": [("<f>'Qhidden sheet'!B1*2</f><v></v>", "<f>'Qhidden sheet'!B1*2</f><v>22</v>"), ("<f>B1*2</f><v></v>", "<f>B1*2</f><v>10</v>")],
        "xl/workbook.xml": [("<workbookProtection", place + "<workbookProtection")],
        "docProps/app.xml": [("<Application>Microsoft Excel", "<Application>Qprogram")],
    })
    with zipfile.ZipFile(path) as archive:
        chart = archive.read("xl/charts/chart1.xml").decode("utf-8")
    numbers = '<numCache><formatCode>General</formatCode><ptCount val="3"/><pt idx="0"><v>11</v></pt><pt idx="1"><v>22</v></pt><pt idx="2"><v>33</v></pt></numCache>'
    chart = re.sub(r"(<numRef><f>'Qhidden sheet'!\$B[^<]*</f>)(</numRef>)", rf"\1{numbers}\2", chart)
    assert numbers in chart, chart
    changed(path, {"xl/charts/chart1.xml": chart})
    stamp(path)


def open_document(path):
    kind = "application/vnd.oasis.opendocument.text"
    names = [("office", "office"), ("text", "text"), ("meta", "meta"), ("manifest", "manifest"), ("style", "style")]
    spaces = " ".join(f'xmlns:{short}="{OFFICE}{long}:1.0"' for short, long in names) + ' xmlns:dc="http://purl.org/dc/elements/1.1/"'
    who = "<dc:creator>Qreviewer</dc:creator><dc:date>2019-03-04T05:06:07</dc:date>"
    packed(path, {
        "mimetype": kind,
        "content.xml": f'<office:document-content {spaces} office:version="1.2"><office:body><office:text><text:tracked-changes><text:changed-region text:id="c1">'
                       f"<text:deletion><office:change-info>{who}</office:change-info><text:p>Qdeleted</text:p></text:deletion></text:changed-region></text:tracked-changes>"
                       f'<text:p>What <text:change text:change-id="c1"/>stays<office:annotation>{who}<text:p>Qremark</text:p></office:annotation></text:p>'
                       "</office:text></office:body></office:document-content>",
        "styles.xml": f'<office:document-styles {spaces} office:version="1.2"><office:styles/></office:document-styles>',
        "meta.xml": f'<office:document-meta {spaces} office:version="1.2"><office:meta><meta:generator>Qprogram</meta:generator><dc:title>Qtitle</dc:title>'
                    "<dc:subject>Qsubject</dc:subject><meta:keyword>Qkeyword</meta:keyword><meta:initial-creator>Qauthor</meta:initial-creator>"
                    '<meta:creation-date>2019-03-04T05:06:07</meta:creation-date><meta:user-defined meta:name="Case">Qsomething</meta:user-defined>'
                    "</office:meta></office:document-meta>",
        "Thumbnails/thumbnail.png": "small",
        "META-INF/manifest.xml": f'<manifest:manifest {spaces} manifest:version="1.2"><manifest:file-entry manifest:full-path="/" manifest:media-type="{kind}"/>'
                                 + "".join(f'<manifest:file-entry manifest:full-path="{name}" manifest:media-type="text/xml"/>' for name in ("content.xml", "styles.xml", "meta.xml"))
                                 + '<manifest:file-entry manifest:full-path="Thumbnails/thumbnail.png" manifest:media-type="image/png"/></manifest:manifest>',
    })


SPACES = " ".join(f'xmlns:{name}="{OFFICE}{long}:1.0"' for name, long in {
    "office": "office", "text": "text", "table": "table", "style": "style", "draw": "drawing", "svg": "svg-compatible", "chart": "chart",
    "presentation": "presentation", "manifest": "manifest", "fo": "xsl-fo-compatible"}.items()) + ' xmlns:xlink="http://www.w3.org/1999/xlink"'


def opened(path, kind, styles, body, more=(), master=""):
    """An OpenDocument of few parts; `more` holds others by their folder."""
    kind = f"application/vnd.oasis.opendocument.{kind}"
    head = f'<office:document-content {SPACES} office:version="1.2"><office:automatic-styles>{styles}</office:automatic-styles><office:body>'
    parts = {"content.xml": f"{head}{body}</office:body></office:document-content>",
             "styles.xml": f'<office:document-styles {SPACES} office:version="1.2"><office:styles/>{master}</office:document-styles>'}
    parts |= {f"{folder}/content.xml": text for folder, text in dict(more).items()}
    listed = "".join(f'<manifest:file-entry manifest:full-path="{name}" manifest:media-type="text/xml"/>' for name in parts)
    listed += "".join(f'<manifest:file-entry manifest:full-path="{folder}/" manifest:media-type="application/vnd.oasis.opendocument.chart"/>' for folder in dict(more))
    packed(path, {"mimetype": kind, **parts, "META-INF/manifest.xml":
                  f'<manifest:manifest {SPACES} manifest:version="1.2"><manifest:file-entry manifest:full-path="/" manifest:media-type="{kind}"/>{listed}</manifest:manifest>'})


def open_sheets(path):
    """A sheet that nobody sees: another one reckons with it, draws a chart of it and has a name for one of its cells."""
    def number(value, more=""):
        return f'<table:table-cell office:value-type="float" office:value="{value}"{more}><text:p>{value}</text:p></table:table-cell>'

    def word(value):
        return f'<table:table-cell office:value-type="string"><text:p>{value}</text:p></table:table-cell>'

    def row(*cells):
        return f'<table:table-row>{"".join(cells)}</table:table-row>'

    def sheet(name, look, *rows, first=""):
        return f'<table:table table:name="{name}" table:style-name="{look}">{first}<table:table-column/>{"".join(rows)}</table:table>'

    looks = "".join(f'<style:style style:name="{name}" style:family="table"><style:table-properties table:display="{shown}"/></style:style>'
                    for name, shown in (("shown", "true"), ("away", "false")))
    series = "".join(f'<chart:series chart:values-cell-range-address="$Qhidden.$B${at}:$Qhidden.$B${at + 1}" chart:label-cell-address="$Qhidden.$A${at}" chart:class="chart:bar"/>'
                     for at in (1, 3))
    chart = (f'<office:document-content {SPACES} office:version="1.2"><office:body><office:chart><chart:chart svg:width="8cm" svg:height="6cm" chart:class="chart:bar">'
             '<chart:plot-area table:cell-range-address="$Qhidden.$A$1:$Qhidden.$B$4"><chart:axis chart:dimension="x">'
             '<chart:categories table:cell-range-address="$Qhidden.$A$1:$Qhidden.$A$2"/></chart:axis>'
             f'<chart:axis chart:dimension="y"/>{series}</chart:plot-area><table:table table:name="local-table"><table:table-header-columns><table:table-column/></table:table-header-columns>'
             f'<table:table-header-rows>{row(word(""), word("One"), word("Two"))}</table:table-header-rows>'
             f'<table:table-rows>{row(word("a"), number(33), number(44))}{row(word("b"), number(55), number(66))}</table:table-rows>'
             "</table:table></chart:chart></office:chart></office:body></office:document-content>")
    framed = ('<table:shapes><draw:frame svg:width="8cm" svg:height="6cm" svg:x="1cm" svg:y="4cm"><draw:object draw:notify-on-update-of-ranges="$Qhidden.$A$1:$Qhidden.$B$4" '
              'xlink:href="./Object 1" xlink:type="simple"/></draw:frame></table:shapes>')
    seen = sheet("Seen", "shown", row(word("stays"), number(5)), row(number(22, ' table:formula="of:=[$Qhidden.B1]*2"'), number(10, ' table:formula="of:=[.B1]*2"')), first=framed)
    names = ('<table:named-expressions><table:named-range table:name="Worth" table:base-cell-address="$Seen.$A$1" table:cell-range-address="$Qhidden.$B$1"/>'
             '<table:named-range table:name="Own" table:base-cell-address="$Seen.$A$1" table:cell-range-address="$Seen.$B$1"/></table:named-expressions>')
    hidden = sheet("Qhidden", "away", *(row(word(f"Qhidden {at}"), number(11 * at)) for at in range(1, 5)))
    opened(path, "spreadsheet", looks, f"<office:spreadsheet>{seen}{hidden}{names}</office:spreadsheet>", {"Object 1": chart})


def open_slides(path):
    """A slide that is not shown, and on another one words that are not."""
    def page(name, look, words):
        return (f'<draw:page draw:name="{name}" draw:style-name="{look}" draw:master-page-name="Plain"><draw:frame svg:width="10cm" svg:height="3cm" svg:x="1cm" svg:y="1cm">'
                f"<draw:text-box><text:p>{words}</text:p></draw:text-box></draw:frame></draw:page>")

    styles = "".join(f'<style:style style:name="{name}" style:family="drawing-page"><style:drawing-page-properties presentation:visibility="{seen}"/></style:style>'
                     for name, seen in (("shown", "visible"), ("away", "hidden")))
    styles += '<style:style style:name="T1" style:family="text"><style:text-properties text:display="none"/></style:style>'
    pages = page("one", "shown", 'What stays<text:span text:style-name="T1">Qhidden words</text:span>') + page("two", "away", "Qhidden slide") + page("three", "shown", "and this")
    master = ('<office:automatic-styles><style:page-layout style:name="L1"><style:page-layout-properties fo:page-width="25cm" fo:page-height="14cm"/></style:page-layout></office:automatic-styles>'
              '<office:master-styles><style:master-page style:name="Plain" style:page-layout-name="L1"/></office:master-styles>')
    opened(path, "presentation", styles, f"<office:presentation>{pages}</office:presentation>", master=master)


def bytes_of(path):
    """Everything in a file, with what is packed or locked in it."""
    data = path.read_bytes()
    if data.startswith(b"PK"):
        with zipfile.ZipFile(path) as archive:
            assert archive.testzip() is None
            return b"\n".join(name.encode() + b"\n" + archive.read(name) for name in archive.namelist())
    book = pypdf.PdfReader(io.BytesIO(data), strict=False)
    parts = [data]
    # Streams of older versions, which nothing names any more.
    for found in re.finditer(rb"stream\r?\n", data):
        try:
            parts.append(zlib.decompressobj().decompress(data[found.end():]))
        except zlib.error:
            continue
    for number in range(1, pymupdf.open(stream=data).xref_length()):
        try:
            thing = book.get_object(number)
        except Exception:  # noqa: BLE001  a number that nothing uses
            continue
        parts.append(repr(thing).encode())
        if hasattr(thing, "get_data"):
            parts.append(thing._data if thing.get("/Subtype") == "/Image" else thing.get_data())
    return b"\n".join(parts)


def held(path):
    data = bytes_of(path)
    return {trace: [word for word in words if word.encode() in data] for trace, words in WORDS.items()}


def looks(path, notes):
    """The pages as they are drawn."""
    with pymupdf.open(path) as book:
        return [np.frombuffer(page.get_pixmap(annots=notes).samples, np.uint8).copy() for page in book], [page.get_text() for page in book], book.get_toc(), [
            [link.get("uri") for link in page.get_links()] for page in book], book.permissions


class TracesDocumentsTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.program = build()
        cls.kept = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.kept.cleanup)
        cls.files = Path(cls.kept.name)
        make(cls.files)
        if has_office():
            show(cls.files / "talk.odp")
            subprocess.run([cls.program, cls.files / "talk.odp", cls.files, "--to", "pptx"], check=True, capture_output=True, timeout=HANGS_AFTER)
            (cls.files / "talk.odp").unlink()
            cls.dress(cls.files / "talk.pptx")

    @staticmethod
    def dress(path) -> None:
        """Notes below the first slide, a note on it, and a second slide that is not shown."""
        spaces = f'xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="{TIES}" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"'
        with zipfile.ZipFile(path) as archive:
            names = archive.namelist()
            second = archive.read("ppt/slides/slide2.xml").decode("utf-8")
        assert not any("comments" in name for name in names), names
        remark = f'<?xml version="1.0" encoding="UTF-8"?><p:cmLst {spaces}><p:cm authorId="0" dt="2019-03-04T05:06:07" idx="1"><p:pos x="10" y="10"/><p:text>Qremark</p:text></p:cm></p:cmLst>'
        people = f'<?xml version="1.0" encoding="UTF-8"?><p:cmAuthorLst {spaces}><p:cmAuthor id="0" name="Qreviewer" initials="Q" lastIdx="1" clrIdx="0"/></p:cmAuthorLst>'
        second = re.sub(r"<p:sld ", '<p:sld show="0" ', second, count=1)
        second = second.replace("two</a:t>", "Qhidden</a:t>", 1)
        assert "Qhidden" in second, second
        parts = {"ppt/comments/comment1.xml": remark, "ppt/commentAuthors.xml": people, "ppt/slides/slide2.xml": second}
        changed(path, parts, swaps={
            "ppt/slides/_rels/slide1.xml.rels": [("</Relationships>", f'<Relationship Id="rId71" Type="{TIES}/comments" Target="../comments/comment1.xml"/></Relationships>')],
            "ppt/_rels/presentation.xml.rels": [("</Relationships>", f'<Relationship Id="rId72" Type="{TIES}/commentAuthors" Target="commentAuthors.xml"/></Relationships>')],
            "[Content_Types].xml": [("</Types>", f'<Override PartName="/ppt/comments/comment1.xml" ContentType="{KINDS}presentationml.comments+xml"/>'
                                     f'<Override PartName="/ppt/commentAuthors.xml" ContentType="{KINDS}presentationml.commentAuthors+xml"/></Types>')],
        })
        core = ('<?xml version="1.0" encoding="UTF-8"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" '
                'xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><dc:title>Qtitle</dc:title>'
                '<dc:creator>Qauthor</dc:creator><dcterms:created xsi:type="dcterms:W3CDTF">2019-03-04T05:06:07Z</dcterms:created></cp:coreProperties>')
        changed(path, {"docProps/core.xml": core})

    def setUp(self) -> None:
        home = tempfile.TemporaryDirectory()
        self.addCleanup(home.cleanup)
        self.home = Path(home.name)

    def ask(self, *words, fails=False):
        done = subprocess.run([self.program, *map(str, words)], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER)
        self.assertNotEqual(done.returncode, PANIC, done.stderr)
        self.assertEqual(done.returncode != 0, fails, done.stdout + done.stderr)
        return done.stdout + done.stderr

    def told(self, path):
        lines = [line.removeprefix(f"{path}: ") for line in self.ask(path, "--traces").splitlines()]
        return dict(line.split(": ", 1) for line in lines)

    def without(self, path, *traces, more=()):
        folder = self.home / ("-".join([*more, *traces])[:40] or "all") / path.name.replace(".", "-")
        said = self.ask(path, folder, "--overwrite", *more, *(word for trace in traces for word in ("--remove", trace)))
        return next(folder.iterdir()), said

    def test_each_goes_alone(self) -> None:
        for path in sorted(self.files.iterdir()):
            first, before, told = path.read_bytes(), held(path), self.told(path)
            with self.subTest(path.name, told=told):
                self.assertLessEqual({trace for trace, words in before.items() if words}, set(told))
            drawn = path.name == "drawn.pdf"
            for trace in told:
                if drawn and trace != "editing":
                    continue
                with self.subTest(path.name, trace=trace):
                    result, _ = self.without(path, trace)
                    after = held(result)
                    self.assertEqual(after[trace] if trace in after else [], [])
                    left = self.told(result)
                    self.assertNotIn(trace, left)
                    # What stood only in a note or an older version goes with it.
                    within = {"comments", "changes", "hidden", "versions", "attachments", "editing", "notes"}
                    lost = {name for name in told if name != trace and name not in left}
                    self.assertLessEqual(lost, {"author", "date", "versions"} if trace in within else {"versions"})
                    if trace not in within:
                        same = {name: words for name, words in before.items() if name not in (trace, "versions", "attachments")}
                        self.assertEqual({name: after[name] for name in same}, same)
                    if path.suffix == ".pdf":
                        shows = trace not in ("comments", "attachments")
                        (drawn_before, *before_it), (drawn_after, *after_it) = looks(path, shows), looks(result, shows)
                        self.assertEqual(before_it, after_it)
                        # A marker makes the reader mix all colours of the page another way.
                        for one, other in zip(drawn_before, drawn_after, strict=True):
                            np.testing.assert_allclose(one.astype(int), other.astype(int), atol=1)
            self.assertEqual(path.read_bytes(), first)

    def test_all_together(self) -> None:
        for path in sorted(self.files.iterdir()):
            with self.subTest(path.name):
                result, _ = self.without(path, *self.told(path))
                self.assertEqual({trace: words for trace, words in held(result).items() if words}, {})
                self.assertEqual(self.told(result), {})

    def test_changes_are_accepted(self) -> None:
        result, _ = self.without(self.files / "letter.docx", "changes")
        paper = docx.Document(result)
        words = [paragraph.text for paragraph in paper.paragraphs]
        self.assertEqual(words[:3], ["What stays", "one new two", "first half and second half"])
        self.assertEqual([cell.text for row in paper.tables[0].rows for cell in row.cells], ["row that stays"])
        self.assertIn(b"Qremark", bytes_of(result))
        self.assertNotRegex(bytes_of(result), rb"<w:(ins|del|rPrChange)\b")

    def test_changes_are_refused(self) -> None:
        """The text is again what it was before somebody changed it, with its old look."""
        path = self.files / "refused.docx"
        paper = docx.Document()
        for words in ("CHANGED", "JOINED", "second half", "LOOK", "ADDED", "behind it", "MOVED"):
            paper.add_paragraph(words)
        for _ in range(2):
            paper.add_table(2, 1)
            paper.add_paragraph("between")
        paper.save(path)
        run = lambda words, look="": f'<w:r>{look}<w:t xml:space="preserve">{words}</w:t></w:r>'  # noqa: E731
        with zipfile.ZipFile(path) as archive:
            text = archive.read("word/document.xml").decode("utf-8")
        for old, new in [
            ("<w:r><w:t>CHANGED</w:t></w:r>",
             f'{run("one ")}<w:del w:id="11" {WHO}><w:r><w:delText xml:space="preserve">old </w:delText></w:r></w:del><w:ins w:id="12" {WHO}>{run("new ")}'
             f'<w:del w:id="21" {WHO}><w:r><w:delText>neither</w:delText></w:r></w:del></w:ins>'
             + run("two", f'<w:rPr><w:b/><w:rPrChange w:id="13" {WHO}><w:rPr><w:i/></w:rPr></w:rPrChange></w:rPr>')),
            ("<w:p><w:r><w:t>JOINED</w:t></w:r></w:p>", f'<w:p><w:pPr><w:rPr><w:del w:id="14" {WHO}/></w:rPr></w:pPr>{run("first half")}</w:p>'),
            ("<w:p><w:r><w:t>LOOK</w:t></w:r></w:p>",
             f'<w:p><w:pPr><w:jc w:val="center"/><w:rPr><w:b/></w:rPr><w:pPrChange w:id="16" {WHO}><w:pPr><w:jc w:val="right"/></w:pPr></w:pPrChange></w:pPr>{run("looks")}</w:p>'),
            ("<w:p><w:r><w:t>ADDED</w:t></w:r></w:p>", f'<w:p><w:pPr><w:rPr><w:ins w:id="17" {WHO}/></w:rPr></w:pPr><w:ins w:id="18" {WHO}>{run("added")}</w:ins></w:p>'),
            ("<w:r><w:t>MOVED</w:t></w:r>",
             f'<w:moveFromRangeStart w:id="30" {WHO} w:name="m"/><w:moveFrom w:id="31" {WHO}>{run("here")}</w:moveFrom><w:moveFromRangeEnd w:id="30"/>{run(" then ")}'
             f'<w:moveToRangeStart w:id="32" {WHO} w:name="m"/><w:moveTo w:id="33" {WHO}>{run("here")}</w:moveTo><w:moveToRangeEnd w:id="32"/>'),
        ]:
            self.assertEqual(text.count(old), 1, old)
            text = text.replace(old, new)
        # All of the first table was added, and one row of the second went.
        rows = text.split("<w:tr>")
        self.assertEqual(len(rows), 5)
        marks = [f'<w:trPr><w:{kind} w:id="{40 + at}" {WHO}/></w:trPr>' if kind else "" for at, kind in enumerate(("ins", "ins", "del", ""))]
        changed(path, swaps={"word/document.xml": [(archive_text(path), rows[0] + "".join(f"<w:tr>{mark}{row}" for mark, row in zip(marks, rows[1:])))]})
        self.addCleanup(path.unlink)
        for more, words, tables in (
            ([], ["one new two", "first halfsecond half", "looks", "added", "behind it", " then here", "between", "between"], [2, 1]),
            (["--refuse-changes"], ["one old two", "first half", "second half", "looks", "behind it", "here then ", "between", "between"], [2]),
        ):
            with self.subTest(more):
                result, _ = self.without(path, "changes", more=more)
                paper = docx.Document(result)
                self.assertEqual([paragraph.text for paragraph in paper.paragraphs], words)
                self.assertEqual([len(table.rows) for table in paper.tables], tables)
                last, looks = paper.paragraphs[0].runs[-1], next(one for one in paper.paragraphs if one.text == "looks")
                self.assertEqual((last.bold, last.italic, int(looks.alignment)), (None, True, 2) if more else (True, None, 1))
                said = self.ask(path, self.home / f"text{len(more)}", "--to", "txt", *more)
                read = next((self.home / f"text{len(more)}").iterdir()).read_text(encoding="utf-8-sig")
                self.assertEqual(("one old two" in read, "added" in read, "as if accepted" in said), (bool(more), not more, not more))
                self.assertNotRegex(bytes_of(result), rb"<w:(ins|del|move|delText|[a-zA-Z]+PrChange)\b")

    def test_a_hidden_sheet_leaves_nothing_behind(self) -> None:
        result, said = self.without(self.files / "table.xlsx", "hidden")
        self.assertIn("without the formula", said)
        book = openpyxl.load_workbook(result)
        self.assertEqual(book.sheetnames, ["Seen", "Last"])
        seen = book["Seen"]
        self.assertEqual([seen[cell].value for cell in ("A1", "B1", "A2", "C1", "C2")], ["shared", 5, "alone", 22, "=B1*2"])
        self.assertEqual(book["Last"]["A1"].value, "at the end")
        self.assertEqual(book["Last"].print_title_rows, "$1:$1")
        self.assertEqual(seen["A1"].comment.text.strip(), "Qremark")
        self.assertNotIn("Worth", book.defined_names)
        with zipfile.ZipFile(result) as archive:
            chart = archive.read("xl/charts/chart1.xml").decode("utf-8")
        self.assertIn("<v>33</v>", chart)

    def test_a_hidden_sheet_of_an_open_document_too(self) -> None:
        result, said = self.without(self.files / "sheets.ods", "hidden")
        self.assertIn("without the formula", said)
        with zipfile.ZipFile(result) as archive:
            sheets, chart = (archive.read(name).decode("utf-8") for name in ("content.xml", "Object 1/content.xml"))
        self.assertEqual(re.findall(r'<table:table table:name="(\w+)"', sheets), ["Seen"])
        self.assertEqual(re.findall(r'table:formula="([^"]*)"', sheets), ["of:=[.B1]*2"])
        self.assertEqual(re.findall(r'named-range table:name="(\w+)"', sheets), ["Own"])
        self.assertIn('office:value="22"', sheets)
        self.assertEqual(re.findall(r'values-cell-range-address="([^"]*)" chart:label-cell-address="([^"]*)"', chart),
                         [("local-table.$B$2:.$B$3", "local-table.$B$1"), ("local-table.$C$2:.$C$3", "local-table.$C$1")])
        self.assertIn('categories table:cell-range-address="local-table.$A$2:.$A$3"', chart)
        result, _ = self.without(self.files / "slides.odp", "hidden")
        with zipfile.ZipFile(result) as archive:
            slides = archive.read("content.xml").decode("utf-8")
        self.assertEqual(re.findall(r'<draw:page draw:name="(\w+)"', slides), ["one", "three"])
        self.assertIn("<text:p>What stays</text:p>", slides)

    def test_an_illustrator_file_says_what_has_to_go_too(self) -> None:
        said = self.ask(self.files / "drawn.pdf", self.home, "--remove", "author", fails=True)
        self.assertIn("editing data", said)
        self.assertEqual(list(self.home.iterdir()), [])
        result, _ = self.without(self.files / "drawn.pdf", "author", "editing")
        self.assertEqual((held(result)["author"], held(result)["editing"]), ([], []))

    def test_a_file_without_it_stays_as_it_is(self) -> None:
        for name in ("plain.pdf", "letter.docx"):
            result, _ = self.without(self.files / name, "rating")
            self.assertEqual(result.read_bytes(), (self.files / name).read_bytes())

    @unittest.skipUnless(has_office(), "Office is not installed")
    def test_office_opens_what_is_left(self) -> None:
        before = running()
        cleaned = self.home / "cleaned"
        cleaned.mkdir()
        for path in sorted(self.files.glob("*.*x")) + sorted(self.files.glob("*.od*")):
            told = self.told(path)
            for name, traces in {"all": list(told), "hidden": ["hidden"], "changes": ["changes"], "comments": ["comments"], "author": ["author"]}.items():
                if set(traces) <= set(told):
                    result, _ = self.without(path, *traces)
                    shutil.copy(result, cleaned / f"{path.stem}-{path.suffix[1:]}-{name}{path.suffix}")
        said = self.ask(cleaned, self.home / "pages", "--to", "pdf")
        pages = {path.stem: pymupdf.open(path) for path in (self.home / "pages").glob("*.pdf")}
        self.assertEqual(set(pages), {path.stem for path in cleaned.iterdir()}, said)
        words = {name: " ".join(page.get_text() for page in book).split() for name, book in pages.items()}
        self.assertEqual(len(pages["talk-pptx-hidden"]), 1)
        self.assertIn("22", words["table-xlsx-hidden"])
        self.assertIn("first half and second half", " ".join(words["letter-docx-changes"]))
        for name, all_words in words.items():
            if name.endswith("-all"):
                self.assertNotRegex(" ".join(all_words), r"Q[a-z]{4,}")
        self.assertLessEqual(running(), before)

    def test_damaged_files_do_not_break_it(self) -> None:
        chance = np.random.default_rng(7)
        broken = []
        for path in sorted(self.files.iterdir()):
            for number in range(10):
                data = bytearray(path.read_bytes())
                for place in chance.integers(0, len(data), 12):
                    data[place] = int(chance.integers(0, 256))
                if number % 4 == 0:
                    data = data[: int(chance.integers(30, len(data)))]
                broken.append(self.home / f"broken-{number}-{path.name}")
                broken[-1].write_bytes(data)

        def attempt(path):
            asks = ((path, "--traces"), (path, self.home / "out" / path.name, "--remove", "author", "--remove", "hidden", "--to", path.suffix[1:]))
            return [subprocess.run([self.program, *map(str, words)], capture_output=True, text=True, encoding="utf-8", timeout=HANGS_AFTER) for words in asks]

        with ThreadPoolExecutor(4) as pool:
            for path, results in zip(broken, pool.map(attempt, broken), strict=True):
                for done in results:
                    with self.subTest(path.name):
                        self.assertNotEqual(done.returncode, PANIC, done.stderr)
                        self.assertNotIn("broke off", done.stderr)


if __name__ == "__main__":
    unittest.main()
