//! Writes documents for Word, by the published standard (ISO/IEC 29500).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{Seek, Write};
use std::rc::Rc;

use super::super::setting::{Edge, Head, PAGE, Setting};
use super::super::web::{is_mostly_turned, is_turned};
use super::super::{
    Align, Block, Document, Item, List, Marker, Piece, Place, Shown, Source, Style, Table, What, columns, grid, is_wide, plain,
    trimmed,
};
use crate::error::Result;
use crate::kind::Kind;
use crate::parts::{self, HEAD, TIES};
use crate::tables::wide;
use crate::xml::{escaped, quoted};
use crate::zip::Writer as Zip;

pub const WIDE_TABLES: &str = "tables of more than 63 columns are in several parts, since Word has no wider ones";
const MAIN: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const DRAWING: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const PICTURE: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
const PLACED: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const SVG: &str = "http://schemas.microsoft.com/office/drawing/2016/SVG/main";

/// How far a list or a quotation is set in.
const STEP: usize = 720;
const DEEPEST: usize = 8;
/// Of a dot of the screen, in the units of drawings, and how many of them are a twentieth of a point.
const DOT: f64 = 9525.0;
const TWENTIETH: f64 = 635.0;

/// A picture as Word can show it. A drawing of lines has one of dots beside it for older programs.
pub struct Ready {
    pub kind: Kind,
    pub bytes: Vec<u8>,
    pub drawing: Option<Vec<u8>>,
}

/// A part of the document, with what it leads to.
#[derive(Default)]
struct Part {
    out: String,
    ties: Vec<(&'static str, String)>,
}

impl Part {
    fn tie(&mut self, kind: &'static str, target: String) -> usize {
        let known = self.ties.iter().position(|(one, other)| *one == kind && *other == target);
        known.unwrap_or_else(|| {
            self.ties.push((kind, target));
            self.ties.len() - 1
        }) + super::OWN_TIES
    }
}

/// Where a paragraph stands.
#[derive(Clone, Copy)]
struct Spot {
    indent: usize,
    room: usize,
    /// In a quotation: how many lists are around it there.
    quote: Option<usize>,
    /// Of a list: its number and how deep it is.
    number: Option<(usize, usize)>,
    /// How many lists are around it.
    depth: usize,
    is_loose: bool,
}

struct Writer<'a> {
    document: &'a Document,
    pictures: &'a [Option<Ready>],
    part: Part,
    /// The sign, first number and depth of each list.
    lists: Vec<(Sign, u32, usize)>,
    /// The names of places, as Word takes them.
    places: HashMap<Rc<str>, String>,
    /// The notes in the order of their numbers.
    notes: Vec<usize>,
    is_in_note: bool,
    /// Whether the next paragraph follows a table.
    is_after_table: bool,
    next: usize,
    is_turned: bool,
    losses: Vec<&'static str>,
}

#[derive(Clone, Copy, PartialEq)]
enum Sign {
    Of(Marker),
    Task(bool),
}

const SIGNS: [Sign; 8] = [
    Sign::Of(Marker::Dot),
    Sign::Of(Marker::Number),
    Sign::Of(Marker::SmallLetter),
    Sign::Of(Marker::LargeLetter),
    Sign::Of(Marker::SmallRoman),
    Sign::Of(Marker::LargeRoman),
    Sign::Task(false),
    Sign::Task(true),
];

pub fn write(document: &Document, name: &str, pictures: &[Option<Ready>], out: impl Write + Seek) -> Result<Vec<&'static str>> {
    let is_turned = is_mostly_turned(&document.blocks);
    let mut writer = Writer {
        document,
        pictures,
        part: Part::default(),
        lists: Vec::new(),
        places: HashMap::new(),
        notes: Vec::new(),
        is_in_note: false,
        is_after_table: false,
        next: 0,
        is_turned,
        losses: Vec::new(),
    };
    let spot = Spot { indent: 0, room: document.setting.room().0, quote: None, number: None, depth: 0, is_loose: false };
    writer.blocks(&document.blocks, spot);
    // Word wants a paragraph behind a table that ends the document.
    if matches!(document.blocks.last(), Some(Block::Table(_))) {
        writer.part.out += "<w:p/>";
    }
    let body = std::mem::take(&mut writer.part);
    writer.is_in_note = true;
    let mut notes = Vec::new();
    for note in writer.notes.clone() {
        writer.note(document.notes.get(note).map_or(&[], Vec::as_slice), spot);
        notes.push(std::mem::take(&mut writer.part.out));
    }
    let note_ties = std::mem::take(&mut writer.part.ties);
    let names =
        format!("xmlns:w=\"{MAIN}\" xmlns:r=\"{TIES}\" xmlns:wp=\"{PLACED}\" xmlns:a=\"{DRAWING}\" xmlns:pic=\"{PICTURE}\"");

    let mut zip = Zip::new(out);
    zip.pack_all("[Content_Types].xml", content_types(pictures, &document.setting).as_bytes())?;
    let about = [
        (1, "officeDocument", "word/document.xml"),
        (2, "core-properties", "docProps/core.xml"),
        (3, "extended-properties", "docProps/app.xml"),
    ];
    zip.pack_all("_rels/.rels", parts::ties_of(about).as_bytes())?;
    let title = document.name().unwrap_or_else(|| name.to_owned());
    let core = parts::core_properties(&title, &document.author, &document.language);
    zip.pack_all("docProps/core.xml", core.as_bytes())?;
    zip.pack_all("docProps/app.xml", parts::APP.as_bytes())?;
    let ((wide, high), [left, top, right, bottom]) = (document.setting.page, document.setting.margins);
    let lying = if wide > high { " w:orient=\"landscape\"" } else { "" };
    let turned = if is_turned { "<w:bidi/>" } else { "" };
    let [over, below] = [0, 1].map(|at| &document.setting.edges[at]);
    let (first, bare) = (document.setting.first, document.setting.begins_bare());
    let numbers = if first == 1 { String::new() } else { format!("<w:pgNumType w:start=\"{first}\"/>") };
    let mut edges = String::new();
    for (at, kind) in there(&document.setting) {
        let number = at + 5;
        let _ = write!(edges, "<w:{kind}Reference w:type=\"default\" r:id=\"rId{number}\"/>");
        if bare && document.setting.edges[at].is_on_first {
            let _ = write!(edges, "<w:{kind}Reference w:type=\"first\" r:id=\"rId{number}\"/>");
        }
    }
    let far = |edge: &Edge| if edge.lines.is_empty() { 708 } else { edge.far };
    let (over, below) = (far(over), far(below));
    let bare = if bare { "<w:titlePg/>" } else { "" };
    zip.pack("word/document.xml", |part| {
        write!(part, "{HEAD}<w:document {names}><w:body>")?;
        part.write_all(body.out.as_bytes())?;
        Ok(write!(
            part,
            "<w:sectPr>{edges}<w:pgSz w:w=\"{wide}\" w:h=\"{high}\"{lying}/><w:pgMar w:top=\"{top}\" w:right=\"{right}\" w:bottom=\"{bottom}\" \
             w:left=\"{left}\" w:header=\"{over}\" w:footer=\"{below}\" w:gutter=\"0\"/>{numbers}{bare}{turned}</w:sectPr></w:body></w:document>"
        )?)
    })?;
    let own =
        [("styles", "styles.xml"), ("numbering", "numbering.xml"), ("settings", "settings.xml"), ("footnotes", "footnotes.xml")];
    let own = own.into_iter().enumerate().map(|(at, (kind, target))| (at + 1, kind, target));
    let others = |ties: &'_ [(&'static str, String)]| -> Vec<(usize, &'static str, String)> {
        ties.iter().enumerate().map(|(at, (kind, target))| (at + super::OWN_TIES, *kind, target.clone())).collect()
    };
    let body_ties = others(&body.ties);
    let edges = there(&document.setting).map(|(at, name)| (at + 5, name, if at == 0 { "header1.xml" } else { "footer1.xml" }));
    let all = own.chain(edges).chain(body_ties.iter().map(|(number, kind, target)| (*number, *kind, target.as_str())));
    zip.pack_all("word/_rels/document.xml.rels", parts::ties_of(all).as_bytes())?;
    for (at, name) in there(&document.setting) {
        let tag = if at == 0 { "hdr" } else { "ftr" };
        let edge = &document.setting.edges[at];
        let lines: String = edge.lines.iter().map(|line| edge_line(line, edge.is_italic)).collect();
        zip.pack_all(&format!("word/{name}1.xml"), format!("{HEAD}<w:{tag} {names}>{lines}</w:{tag}>").as_bytes())?;
    }
    zip.pack_all("word/styles.xml", styles(document).as_bytes())?;
    zip.pack_all("word/numbering.xml", numbering(&writer.lists).as_bytes())?;
    zip.pack_all("word/settings.xml", SETTINGS.replace("{head}", HEAD).replace("{main}", MAIN).as_bytes())?;
    zip.pack("word/footnotes.xml", |part| {
        write!(part, "{HEAD}<w:footnotes {names}>")?;
        for (id, kind, line) in [(-1, "separator", "separator"), (0, "continuationSeparator", "continuationSeparator")] {
            write!(
                part,
                "<w:footnote w:type=\"{kind}\" w:id=\"{id}\"><w:p><w:pPr><w:spacing w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr>\
                 <w:r><w:{line}/></w:r></w:p></w:footnote>"
            )?;
        }
        for (at, note) in notes.iter().enumerate() {
            write!(part, "<w:footnote w:id=\"{}\">{note}</w:footnote>", at + 1)?;
        }
        Ok(part.write_all(b"</w:footnotes>")?)
    })?;
    if !note_ties.is_empty() {
        let ties = others(&note_ties);
        let ties = ties.iter().map(|(number, kind, target)| (*number, *kind, target.as_str()));
        zip.pack_all("word/_rels/footnotes.xml.rels", parts::ties_of(ties).as_bytes())?;
    }
    for (at, ready) in pictures.iter().enumerate() {
        let Some(ready) = ready else { continue };
        // They are packed already.
        zip.store(&format!("word/{}", media(at, ready.kind)), &ready.bytes)?;
        if let Some(drawing) = &ready.drawing {
            zip.pack_all(&format!("word/{}", media(at, Kind::Svg)), drawing)?;
        }
    }
    zip.finish()?;
    Ok(writer.losses)
}

fn media(at: usize, kind: Kind) -> String {
    format!("media/image{}.{}", at + 1, kind.endings()[0])
}

const EDGES: [(&str, usize); 2] = [("header", 0), ("footer", 1)];

/// Which of what runs over and below the text there is.
fn there(setting: &Setting) -> impl Iterator<Item = (usize, &'static str)> {
    EDGES.into_iter().map(|(name, at)| (at, name)).filter(|(at, _)| !setting.edges[*at].lines.is_empty())
}

/// Its three parts, each at its stop.
fn edge_line([left, middle, right]: &[String; 3], is_italic: bool) -> String {
    let look = if is_italic { "<w:rPr><w:i/></w:rPr>" } else { "" };
    let mut out = String::from("<w:p><w:pPr><w:pStyle w:val=\"Header\"/></w:pPr>");
    let stops = if !right.is_empty() { 2 } else { usize::from(!middle.is_empty()) };
    for (at, part) in [left, middle, right].into_iter().enumerate().take(stops + 1) {
        if at > 0 {
            out += "<w:r><w:tab/></w:r>";
        }
        for (place, text) in part.split(PAGE).enumerate() {
            if place > 0 {
                let _ = write!(out, "<w:fldSimple w:instr=\" PAGE \"><w:r>{look}<w:t>1</w:t></w:r></w:fldSimple>");
            }
            if !text.is_empty() {
                let _ = write!(out, "<w:r>{look}<w:t xml:space=\"preserve\">{}</w:t></w:r>", quoted(text));
            }
        }
    }
    out + "</w:p>"
}

fn content_types(pictures: &[Option<Ready>], setting: &Setting) -> String {
    const OFFICE: &str = "application/vnd.openxmlformats-officedocument";
    let mut out = format!(
        "{HEAD}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>"
    );
    for kind in [Kind::Png, Kind::Jpeg, Kind::Gif, Kind::Bmp, Kind::Tiff, Kind::Svg] {
        let is_there = |ready: &Ready| ready.kind == kind || kind == Kind::Svg && ready.drawing.is_some();
        if pictures.iter().flatten().any(is_there) {
            let name = super::super::picture::name_of(kind);
            let _ = write!(out, "<Default Extension=\"{}\" ContentType=\"{name}\"/>", kind.endings()[0]);
        }
    }
    for (name, kind) in [
        ("word/document", "wordprocessingml.document.main"),
        ("word/styles", "wordprocessingml.styles"),
        ("word/numbering", "wordprocessingml.numbering"),
        ("word/settings", "wordprocessingml.settings"),
        ("word/footnotes", "wordprocessingml.footnotes"),
        ("docProps/app", "extended-properties"),
    ] {
        let _ = write!(out, "<Override PartName=\"/{name}.xml\" ContentType=\"{OFFICE}.{kind}+xml\"/>");
    }
    for (_, name) in there(setting) {
        let _ = write!(out, "<Override PartName=\"/word/{name}1.xml\" ContentType=\"{OFFICE}.wordprocessingml.{name}+xml\"/>");
    }
    out + "<Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/></Types>"
}

const SETTINGS: &str = "{head}<w:settings xmlns:w=\"{main}\"><w:zoom w:percent=\"100\"/><w:defaultTabStop w:val=\"720\"/>\
<w:characterSpacingControl w:val=\"doNotCompress\"/><w:footnotePr><w:footnote w:id=\"-1\"/><w:footnote w:id=\"0\"/></w:footnotePr>\
<w:compat><w:compatSetting w:name=\"compatibilityMode\" w:uri=\"http://schemas.microsoft.com/office/word\" w:val=\"15\"/></w:compat></w:settings>";

/// The letters of East Asia look different in each of its languages.
fn eastern_font(document: &Document) -> &'static str {
    let (mut has_kana, mut has_hangul) = (document.language.starts_with("ja"), document.language.starts_with("ko"));
    super::super::each(&document.blocks, &mut |block| {
        for sign in plain(block.words()).chars() {
            has_kana |= matches!(sign, '\u{3040}'..='\u{30FF}');
            has_hangul |= matches!(sign, '\u{AC00}'..='\u{D7A3}');
        }
    });
    if has_kana {
        "Yu Gothic"
    } else if has_hangul {
        "Malgun Gothic"
    } else {
        "Microsoft YaHei"
    }
}

fn styles(document: &Document) -> String {
    let eastern = eastern_font(document);
    let setting = &document.setting;
    let (font, size, after, small) = (quoted(&setting.font), setting.size, setting.after, setting.smaller());
    let small_edge = setting.edges.iter().map(|edge| edge.size).find(|&size| size > 0).unwrap_or(small);
    let (middle, right) = (setting.room().0 / 2, setting.room().0);
    let line = setting
        .line
        .map_or("w:line=\"264\" w:lineRule=\"auto\"".to_owned(), |line| format!("w:line=\"{line}\" w:lineRule=\"atLeast\""));
    let language =
        if document.language.is_empty() { String::new() } else { format!("<w:lang w:val=\"{}\"/>", quoted(&document.language)) };
    let mut out = format!(
        "{HEAD}<w:styles xmlns:w=\"{MAIN}\"><w:docDefaults><w:rPrDefault><w:rPr>\
         <w:rFonts w:ascii=\"{font}\" w:hAnsi=\"{font}\" w:eastAsia=\"{eastern}\" w:cs=\"Arial\"/><w:sz w:val=\"{size}\"/><w:szCs w:val=\"{size}\"/>{language}\
         </w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after=\"{after}\" {line}/></w:pPr></w:pPrDefault></w:docDefaults>\
         <w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/><w:qFormat/></w:style>\
         <w:style w:type=\"character\" w:default=\"1\" w:styleId=\"DefaultParagraphFont\"><w:name w:val=\"Default Paragraph Font\"/><w:uiPriority w:val=\"1\"/><w:semiHidden/></w:style>\
         <w:style w:type=\"table\" w:default=\"1\" w:styleId=\"TableNormal\"><w:name w:val=\"Normal Table\"/><w:uiPriority w:val=\"99\"/><w:semiHidden/>\
         <w:tblPr><w:tblInd w:w=\"0\" w:type=\"dxa\"/><w:tblCellMar><w:top w:w=\"0\" w:type=\"dxa\"/><w:left w:w=\"108\" w:type=\"dxa\"/>\
         <w:bottom w:w=\"0\" w:type=\"dxa\"/><w:right w:w=\"108\" w:type=\"dxa\"/></w:tblCellMar></w:tblPr></w:style>"
    );
    for (level, Head { font, size, before, is_bold, is_italic, colour }) in (1..).zip(&setting.heads) {
        let font = font.as_ref().map(|font| quoted(font));
        let font = font.map(|font| format!("<w:rFonts w:ascii=\"{font}\" w:hAnsi=\"{font}\"/>")).unwrap_or_default();
        let weight = if *is_bold { "<w:b/><w:bCs/>" } else { "" };
        let slant = if *is_italic { "<w:i/><w:iCs/>" } else { "" };
        let colour = colour.map(|[r, g, b]| format!("<w:color w:val=\"{r:02X}{g:02X}{b:02X}\"/>")).unwrap_or_default();
        let _ = write!(
            out,
            "<w:style w:type=\"paragraph\" w:styleId=\"Heading{level}\"><w:name w:val=\"heading {level}\"/><w:basedOn w:val=\"Normal\"/>\
             <w:next w:val=\"Normal\"/><w:uiPriority w:val=\"9\"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/>\
             <w:spacing w:before=\"{before}\" w:after=\"120\" w:line=\"240\" w:lineRule=\"auto\"/><w:outlineLvl w:val=\"{}\"/></w:pPr>\
             <w:rPr>{font}{weight}{slant}{colour}<w:sz w:val=\"{size}\"/><w:szCs w:val=\"{size}\"/></w:rPr></w:style>",
            level - 1
        );
    }
    let mono = format!(
        "<w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\" w:cs=\"Courier New\"/><w:noProof/><w:sz w:val=\"{small}\"/><w:szCs w:val=\"{small}\"/>"
    );
    let lines = ["top", "left", "bottom", "right", "insideH", "insideV"]
        .map(|side| format!("<w:{side} w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"A6A6A6\"/>"))
        .concat();
    let _ = write!(
        out,
        "<w:style w:type=\"paragraph\" w:styleId=\"Header\"><w:name w:val=\"header\"/><w:basedOn w:val=\"Normal\"/><w:uiPriority w:val=\"99\"/>\
         <w:pPr><w:tabs><w:tab w:val=\"center\" w:pos=\"{middle}\"/><w:tab w:val=\"right\" w:pos=\"{right}\"/></w:tabs>\
         <w:spacing w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr>\
         <w:rPr><w:sz w:val=\"{small_edge}\"/><w:szCs w:val=\"{small_edge}\"/></w:rPr></w:style>\
         <w:style w:type=\"paragraph\" w:styleId=\"ListParagraph\"><w:name w:val=\"List Paragraph\"/><w:basedOn w:val=\"Normal\"/>\
         <w:uiPriority w:val=\"34\"/><w:qFormat/><w:pPr><w:ind w:left=\"720\"/><w:contextualSpacing/></w:pPr></w:style>\
         <w:style w:type=\"paragraph\" w:styleId=\"Quote\"><w:name w:val=\"Quote\"/><w:basedOn w:val=\"Normal\"/><w:uiPriority w:val=\"29\"/><w:qFormat/>\
         <w:pPr><w:pBdr><w:left w:val=\"single\" w:sz=\"18\" w:space=\"10\" w:color=\"BFBFBF\"/></w:pBdr><w:ind w:left=\"720\"/></w:pPr></w:style>\
         <w:style w:type=\"paragraph\" w:customStyle=\"1\" w:styleId=\"QuoteList\"><w:name w:val=\"Quote List\"/><w:basedOn w:val=\"ListParagraph\"/><w:qFormat/></w:style>\
         <w:style w:type=\"paragraph\" w:customStyle=\"1\" w:styleId=\"SourceCode\"><w:name w:val=\"Source Code\"/><w:basedOn w:val=\"Normal\"/><w:qFormat/>\
         <w:pPr><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F2F2F2\"/><w:spacing w:line=\"240\" w:lineRule=\"auto\"/></w:pPr><w:rPr>{mono}</w:rPr></w:style>\
         <w:style w:type=\"character\" w:customStyle=\"1\" w:styleId=\"CodeText\"><w:name w:val=\"Code Text\"/><w:qFormat/><w:rPr>{mono}</w:rPr></w:style>\
         <w:style w:type=\"character\" w:styleId=\"Hyperlink\"><w:name w:val=\"Hyperlink\"/><w:uiPriority w:val=\"99\"/><w:unhideWhenUsed/>\
         <w:rPr><w:color w:val=\"0563C1\"/><w:u w:val=\"single\"/></w:rPr></w:style>\
         <w:style w:type=\"paragraph\" w:styleId=\"Caption\"><w:name w:val=\"caption\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/>\
         <w:uiPriority w:val=\"35\"/><w:qFormat/><w:pPr><w:keepNext/></w:pPr><w:rPr><w:i/><w:iCs/></w:rPr></w:style>\
         <w:style w:type=\"paragraph\" w:styleId=\"FootnoteText\"><w:name w:val=\"footnote text\"/><w:basedOn w:val=\"Normal\"/><w:uiPriority w:val=\"99\"/>\
         <w:unhideWhenUsed/><w:pPr><w:spacing w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr><w:rPr><w:sz w:val=\"{small}\"/><w:szCs w:val=\"{small}\"/></w:rPr></w:style>\
         <w:style w:type=\"character\" w:styleId=\"FootnoteReference\"><w:name w:val=\"footnote reference\"/><w:uiPriority w:val=\"99\"/><w:unhideWhenUsed/>\
         <w:rPr><w:vertAlign w:val=\"superscript\"/></w:rPr></w:style>\
         <w:style w:type=\"table\" w:styleId=\"TableGrid\"><w:name w:val=\"Table Grid\"/><w:basedOn w:val=\"TableNormal\"/><w:uiPriority w:val=\"39\"/>\
         <w:pPr><w:spacing w:after=\"0\" w:line=\"240\" w:lineRule=\"auto\"/></w:pPr><w:tblPr><w:tblBorders>{lines}</w:tblBorders></w:tblPr></w:style></w:styles>"
    );
    out
}

fn numbering(lists: &[(Sign, u32, usize)]) -> String {
    let mut out = format!("{HEAD}<w:numbering xmlns:w=\"{MAIN}\">");
    for (at, sign) in SIGNS.into_iter().enumerate() {
        let _ = write!(out, "<w:abstractNum w:abstractNumId=\"{at}\"><w:multiLevelType w:val=\"hybridMultilevel\"/>");
        for level in 0..=DEEPEST {
            let (kind, text) = match sign {
                Sign::Of(Marker::Dot) => ("bullet", ["•", "◦", "▪"][level % 3].to_owned()),
                Sign::Task(false) => ("bullet", "☐".to_owned()),
                Sign::Task(true) => ("bullet", "☑".to_owned()),
                Sign::Of(marker) => {
                    let kind = match marker {
                        Marker::SmallLetter => "lowerLetter",
                        Marker::LargeLetter => "upperLetter",
                        Marker::SmallRoman => "lowerRoman",
                        Marker::LargeRoman => "upperRoman",
                        _ => "decimal",
                    };
                    (kind, format!("%{}.", level + 1))
                }
            };
            let font = match sign {
                Sign::Task(_) => {
                    "<w:rPr><w:rFonts w:ascii=\"Segoe UI Symbol\" w:hAnsi=\"Segoe UI Symbol\" w:cs=\"Segoe UI Symbol\"/></w:rPr>"
                }
                Sign::Of(Marker::Dot) => "<w:rPr><w:rFonts w:ascii=\"Arial\" w:hAnsi=\"Arial\" w:cs=\"Arial\"/></w:rPr>",
                Sign::Of(_) => "",
            };
            let _ = write!(
                out,
                "<w:lvl w:ilvl=\"{level}\"><w:start w:val=\"1\"/><w:numFmt w:val=\"{kind}\"/><w:lvlText w:val=\"{text}\"/><w:lvlJc w:val=\"left\"/>\
                 <w:pPr><w:ind w:left=\"{}\" w:hanging=\"360\"/></w:pPr>{font}</w:lvl>",
                STEP * (level + 1)
            );
        }
        out += "</w:abstractNum>";
    }
    for (at, (sign, first, depth)) in lists.iter().enumerate() {
        let kind = SIGNS.iter().position(|known| known == sign).unwrap_or(0);
        let _ = write!(
            out,
            "<w:num w:numId=\"{}\"><w:abstractNumId w:val=\"{kind}\"/><w:lvlOverride w:ilvl=\"{depth}\"><w:startOverride w:val=\"{first}\"/></w:lvlOverride></w:num>",
            at + 1
        );
    }
    out + "</w:numbering>"
}

impl Writer<'_> {
    fn blocks(&mut self, blocks: &[Block], spot: Spot) {
        let mut is_after_table = false;
        for block in blocks {
            // Tables that touch each other would be one.
            let is_table = matches!(block, Block::Table(_));
            if is_after_table && is_table {
                self.part.out += "<w:p><w:pPr><w:spacing w:after=\"0\"/></w:pPr></w:p>";
            }
            self.is_after_table = is_after_table;
            self.block(block, spot);
            is_after_table = is_table;
        }
    }

    fn block(&mut self, block: &Block, spot: Spot) {
        match block {
            Block::Heading { level, words, align } => {
                self.paragraph(words, *align, &format!("Heading{}", (*level).clamp(1, 6)), spot, "")
            }
            Block::Paragraph { words, align } => self.paragraph(words, *align, usual_style(spot), spot, ""),
            Block::Rule => {
                let line = "<w:pBdr><w:bottom w:val=\"single\" w:sz=\"6\" w:space=\"1\" w:color=\"A6A6A6\"/></w:pBdr>";
                self.paragraph(&[], Align::Usual, "", spot, line);
            }
            Block::Quote(blocks) => {
                let inner = Spot { indent: spot.indent + STEP, room: spot.room.saturating_sub(STEP), quote: Some(0), ..spot };
                self.blocks(blocks, inner);
            }
            Block::Code { text, .. } => {
                let words = [Piece::text(text.strip_suffix('\n').unwrap_or(text), Style::default())];
                self.paragraph(&words, Align::Usual, "SourceCode", spot, "");
            }
            Block::List(list) => self.list(list, spot),
            Block::Table(table) => self.table(table, spot),
        }
    }

    fn list(&mut self, list: &List, spot: Spot) {
        let depth = spot.depth.min(DEEPEST);
        let mut number_of = |sign: Sign| {
            self.lists.push((sign, list.first.min(32_767), depth));
            self.lists.len()
        };
        let has_plain = list.items.iter().any(|item| item.is_done.is_none());
        let plain = if has_plain { number_of(Sign::Of(list.marker)) } else { 0 };
        let mut tasks = [0; 2];
        for (at, is_done) in [false, true].into_iter().enumerate() {
            if list.items.iter().any(|item| item.is_done == Some(is_done)) {
                tasks[at] = number_of(Sign::Task(is_done));
            }
        }
        let inner = Spot {
            indent: spot.indent + STEP,
            room: spot.room.saturating_sub(STEP),
            depth: spot.depth + 1,
            is_loose: !list.is_tight,
            number: None,
            quote: spot.quote.map(|lists| lists + 1),
        };
        for Item { is_done, blocks } in &list.items {
            let number = is_done.map_or(plain, |is_done| tasks[usize::from(is_done)]);
            let first = Spot { number: Some((number, depth)), ..inner };
            match blocks.split_first() {
                Some((block @ (Block::Paragraph { .. } | Block::Heading { .. }), rest)) => {
                    self.block(block, first);
                    self.blocks(rest, inner);
                }
                _ => {
                    self.paragraph(&[], Align::Usual, usual_style(first), first, "");
                    self.blocks(blocks, inner);
                }
            }
        }
    }

    fn note(&mut self, blocks: &[Block], spot: Spot) {
        let mark = "<w:r><w:rPr><w:rStyle w:val=\"FootnoteReference\"/></w:rPr><w:footnoteRef/></w:r><w:r><w:t xml:space=\"preserve\"> </w:t></w:r>";
        let rest = if let [Block::Paragraph { words, align }, rest @ ..] = blocks {
            self.paragraph(words, *align, "FootnoteText", spot, "");
            rest
        } else {
            self.paragraph(&[], Align::Usual, "FootnoteText", spot, "");
            blocks
        };
        let at = self.part.out.find("</w:pPr>").map_or(0, |at| at + "</w:pPr>".len());
        self.part.out.insert_str(at, mark);
        self.blocks(rest, spot);
    }

    /// `more` is what else is said of the paragraph: a line below it.
    fn paragraph(&mut self, words: &[Piece], align: Align, style: &str, spot: Spot, more: &str) {
        let is_turned = is_turned(&plain(words)).unwrap_or(self.is_turned);
        let out = &mut self.part.out;
        *out += "<w:p><w:pPr>";
        if !style.is_empty() {
            let _ = write!(out, "<w:pStyle w:val=\"{style}\"/>");
        }
        if let Some((number, depth)) = spot.number {
            let _ = write!(out, "<w:numPr><w:ilvl w:val=\"{depth}\"/><w:numId w:val=\"{number}\"/></w:numPr>");
        }
        *out += more;
        if is_turned {
            *out += "<w:bidi/>";
        }
        // Nothing else keeps it off the table.
        if std::mem::take(&mut self.is_after_table) && !style.starts_with("Heading") {
            let _ = write!(out, "<w:spacing w:before=\"{}\"/>", self.document.setting.after);
        }
        let hanging = if spot.number.is_some() { " w:hanging=\"360\"" } else { "" };
        if spot.indent > 0 {
            let _ = write!(out, "<w:ind w:left=\"{}\"{hanging}/>", spot.indent);
        }
        if ["ListParagraph", "QuoteList"].contains(&style) && spot.is_loose {
            *out += "<w:contextualSpacing w:val=\"0\"/>";
        }
        // In a paragraph that runs from right to left, left is where it begins.
        let side = match (align, is_turned) {
            (Align::Usual, _) => "",
            (Align::Left, false) | (Align::Right, true) => "left",
            (Align::Right, false) | (Align::Left, true) => "right",
            (Align::Middle, _) => "center",
            (Align::Both, _) => "both",
        };
        if !side.is_empty() {
            let _ = write!(out, "<w:jc w:val=\"{side}\"/>");
        }
        *out += "</w:pPr>";
        self.words(words, spot, is_turned);
        self.part.out += "</w:p>";
    }

    fn words(&mut self, words: &[Piece], spot: Spot, is_turned: bool) {
        let mut link: Option<&Rc<str>> = None;
        for piece in words {
            if piece.link.as_ref() != link {
                if link.is_some() {
                    self.part.out += "</w:hyperlink>";
                }
                link = piece.link.as_ref();
                if let Some(address) = link {
                    self.begin_link(address);
                }
            }
            self.piece(piece, spot, is_turned);
        }
        if link.is_some() {
            self.part.out += "</w:hyperlink>";
        }
    }

    fn begin_link(&mut self, address: &Rc<str>) {
        let tag = match address.strip_prefix('#') {
            Some(name) => format!("<w:hyperlink w:anchor=\"{}\" w:history=\"1\">", self.place(name)),
            None => {
                let number = self.part.tie("hyperlink", address_of(address));
                format!("<w:hyperlink r:id=\"rId{number}\" w:history=\"1\">")
            }
        };
        self.part.out += &tag;
    }

    /// The name of a place: Word takes few signs, and not many of them.
    fn place(&mut self, name: &str) -> String {
        const LONGEST: usize = 40;
        if let Some(known) = self.places.get(name) {
            return known.clone();
        }
        let is_right = |sign: char| sign.is_alphanumeric() || sign == '_';
        let kept: String = name.chars().map(|sign| if is_right(sign) { sign } else { '_' }).collect();
        let kept = if kept.starts_with(char::is_alphabetic) { kept } else { format!("p{kept}") };
        let kept: String = kept.chars().take(LONGEST - 6).collect();
        let is_free = |wanted: &String| !self.places.values().any(|other| other.eq_ignore_ascii_case(wanted));
        let mut names = std::iter::once(kept.clone()).chain((2..).map(|number| format!("{kept}_{number}")));
        let free = names.find(is_free).unwrap_or(kept);
        self.places.insert(name.into(), free.clone());
        free
    }

    fn next(&mut self) -> usize {
        self.next += 1;
        self.next
    }

    fn piece(&mut self, piece: &Piece, spot: Spot, is_turned: bool) {
        match &piece.what {
            What::Text(text) => {
                for (part, is_right_to_left) in in_directions(text, is_turned) {
                    let look = look(piece, is_right_to_left);
                    let _ = write!(self.part.out, "<w:r>{look}{}</w:r>", signs(part));
                }
            }
            What::Break => self.part.out += "<w:r><w:br/></w:r>",
            What::Name(name) => {
                let (id, name) = (self.next(), self.place(name));
                let _ = write!(self.part.out, "<w:bookmarkStart w:id=\"{id}\" w:name=\"{name}\"/><w:bookmarkEnd w:id=\"{id}\"/>");
            }
            What::Note(note) => self.note_mark(*note),
            What::Picture(shown) => self.picture(shown, piece, spot),
        }
    }

    fn note_mark(&mut self, note: usize) {
        // Word has no notes to notes.
        if self.is_in_note {
            let words = self.document.notes.get(note).into_iter().flatten().map(|block| plain(block.words())).collect::<Vec<_>>();
            let _ = write!(self.part.out, "<w:r>{}</w:r>", signs(&format!(" ({})", words.join(" "))));
            return;
        }
        let known = self.notes.iter().position(|&other| other == note);
        let number = known.unwrap_or(self.notes.len()) + 1;
        let look = "<w:rPr><w:rStyle w:val=\"FootnoteReference\"/></w:rPr>";
        if known.is_some() {
            let _ = write!(
                self.part.out,
                "<w:fldSimple w:instr=\" NOTEREF _Note{number} \\f \\h \"><w:r>{look}<w:t>{number}</w:t></w:r></w:fldSimple>"
            );
            return;
        }
        self.notes.push(note);
        let id = self.next();
        let _ = write!(
            self.part.out,
            "<w:bookmarkStart w:id=\"{id}\" w:name=\"_Note{number}\"/><w:r>{look}<w:footnoteReference w:id=\"{number}\"/></w:r><w:bookmarkEnd w:id=\"{id}\"/>"
        );
    }

    fn picture(&mut self, shown: &Shown, piece: &Piece, spot: Spot) {
        let ready = if let Source::Inside(at) = shown.source {
            self.pictures.get(at).and_then(Option::as_ref).map(|ready| (at, ready))
        } else {
            None
        };
        let Some((at, ready)) = ready else {
            let address = if let Source::Address(address) = &shown.source { address.to_string() } else { String::new() };
            let words = if shown.words.is_empty() { address.clone() } else { shown.words.clone() };
            let is_link = piece.link.is_none() && address.contains("://");
            let piece = Piece { link: is_link.then(|| address.into()), ..Piece::text(words, piece.style) };
            if is_link {
                self.words(&[piece], spot, false);
            } else {
                self.piece(&piece, spot, false);
            }
            return;
        };
        let (width, height) = size_of(shown, self.document.pictures[at].size, (spot.room, self.document.setting.room().1));
        let id = self.next();
        let number = self.part.tie("image", media(at, ready.kind));
        let drawing = ready.drawing.as_ref().map(|_| self.part.tie("image", media(at, Kind::Svg)));
        let drawing = drawing.map_or(String::new(), |number| {
            format!(
                "<a:extLst><a:ext uri=\"{{96DAC541-7B7A-43D3-8B79-37D633B846F1}}\"><asvg:svgBlip xmlns:asvg=\"{SVG}\" r:embed=\"rId{number}\"/></a:ext></a:extLst>"
            )
        });
        let words = quoted(&shown.words);
        let _ = write!(
            self.part.out,
            "<w:r><w:drawing><wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\"><wp:extent cx=\"{width}\" cy=\"{height}\"/>\
             <wp:docPr id=\"{id}\" name=\"Picture {id}\" descr=\"{words}\"/><wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect=\"1\"/></wp:cNvGraphicFramePr>\
             <a:graphic><a:graphicData uri=\"{PICTURE}\"><pic:pic><pic:nvPicPr><pic:cNvPr id=\"{id}\" name=\"Picture {id}\" descr=\"{words}\"/><pic:cNvPicPr/></pic:nvPicPr>\
             <pic:blipFill><a:blip r:embed=\"rId{number}\">{drawing}</a:blip><a:stretch><a:fillRect/></a:stretch></pic:blipFill>\
             <pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{width}\" cy=\"{height}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr>\
             </pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"
        );
    }

    fn table(&mut self, table: &Table, spot: Spot) {
        const MOST: usize = 63;
        if !table.title.is_empty() {
            self.paragraph(&table.title, Align::Usual, "Caption", Spot { number: None, ..spot }, "");
        }
        let rows = grid(table);
        let width = rows.iter().map(Vec::len).max().unwrap_or(0);
        if width <= MOST {
            return self.rows(&rows, table.heads, width, spot);
        }
        if !self.losses.contains(&WIDE_TABLES) {
            self.losses.push(WIDE_TABLES);
        }
        for from in (0..width).step_by(MOST) {
            if from > 0 {
                self.part.out += "<w:p/>";
            }
            let count = MOST.min(width - from);
            self.rows(&columns(&rows, from, count), table.heads, count, spot);
        }
    }

    fn rows(&mut self, rows: &[Vec<Place>], heads: usize, width: usize, spot: Spot) {
        let widths = widths(rows, width, spot.room);
        let first = rows.iter().flatten().filter_map(|place| place.field()).flat_map(|field| &field.blocks);
        let is_turned = first.filter_map(|block| is_turned(&plain(block.words()))).next().unwrap_or(self.is_turned);
        let turned = if is_turned { "<w:bidiVisual/>" } else { "" };
        let _ = write!(
            self.part.out,
            "<w:tbl><w:tblPr><w:tblStyle w:val=\"TableGrid\"/>{turned}<w:tblW w:w=\"0\" w:type=\"auto\"/><w:tblInd w:w=\"{}\" w:type=\"dxa\"/>\
             <w:tblLook w:val=\"04A0\"/></w:tblPr><w:tblGrid>",
            spot.indent
        );
        for width in &widths {
            let _ = write!(self.part.out, "<w:gridCol w:w=\"{width}\"/>");
        }
        self.part.out += "</w:tblGrid>";
        for (number, row) in rows.iter().enumerate() {
            let is_head = number < heads;
            self.part.out += "<w:tr>";
            if is_head {
                self.part.out += "<w:trPr><w:tblHeader/></w:trPr>";
            }
            let mut at = 0;
            while at < width {
                let place = row.get(at).copied().unwrap_or(Place::Empty);
                let across = match place {
                    Place::Cell(_, (across, _)) | Place::Below(across) => across,
                    _ => 1,
                };
                let room = widths[at..(at + across).min(width)].iter().sum();
                self.cell(place, across, room, is_head, spot);
                at += across;
            }
            self.part.out += "</w:tr>";
        }
        self.part.out += "</w:tbl>";
    }

    fn cell(&mut self, place: Place, across: usize, room: usize, is_head: bool, spot: Spot) {
        let out = &mut self.part.out;
        let _ = write!(out, "<w:tc><w:tcPr><w:tcW w:w=\"{room}\" w:type=\"dxa\"/>");
        if across > 1 {
            let _ = write!(out, "<w:gridSpan w:val=\"{across}\"/>");
        }
        match place {
            Place::Below(_) => *out += "<w:vMerge/>",
            Place::Cell(_, (_, down)) if down > 1 => *out += "<w:vMerge w:val=\"restart\"/>",
            _ => {}
        }
        if is_head {
            *out += "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"F2F2F2\"/>";
        }
        *out += "</w:tcPr>";
        let Some(field) = place.field().filter(|field| !field.blocks.is_empty()) else {
            *out += "<w:p/></w:tc>";
            return;
        };
        const EDGES: usize = 216;
        let spot =
            Spot { indent: 0, room: room.saturating_sub(EDGES).max(EDGES), quote: None, number: None, is_loose: false, ..spot };
        for block in &field.blocks {
            let mut block = block.clone();
            if let Block::Paragraph { words, align } = &mut block {
                if *align == Align::Usual {
                    *align = field.align;
                }
                if is_head {
                    words.iter_mut().for_each(|piece| piece.style.set(Style::BOLD, true));
                }
            }
            self.block(&block, spot);
        }
        // A cell has to end with a paragraph.
        if matches!(field.blocks.last(), Some(Block::Table(_))) {
            self.part.out += "<w:p/>";
        }
        self.part.out += "</w:tc>";
    }
}

fn usual_style(spot: Spot) -> &'static str {
    match spot {
        Spot { quote: Some(0), .. } => "Quote",
        Spot { quote: Some(_), .. } => "QuoteList",
        Spot { depth, .. } if depth > 0 => "ListParagraph",
        _ => "",
    }
}

/// An address with nothing in it that Word refuses to open.
fn address_of(address: &str) -> String {
    address.trim().replace(' ', "%20").replace('\\', "/").replace(['<', '>', '"', '{', '}', '|', '^', '`'], "")
}

fn signs(text: &str) -> String {
    let mut out = String::new();
    let mut begin = 0;
    let end = |from: usize, to: usize, mark: &str, out: &mut String| {
        if from < to {
            let _ = write!(out, "<w:t xml:space=\"preserve\">{}</w:t>", escaped(&text[from..to]));
        }
        *out += mark;
    };
    for (at, sign) in text.char_indices() {
        let mark = match sign {
            '\t' => "<w:tab/>",
            '\n' => "<w:br/>",
            _ => continue,
        };
        end(begin, at, mark, &mut out);
        begin = at + 1;
    }
    end(begin, text.len(), "", &mut out);
    out
}

/// How a piece looks, in the order that the standard asks for.
fn look(piece: &Piece, is_right_to_left: bool) -> String {
    let style = piece.style;
    let mut out = String::new();
    if piece.link.is_some() {
        out += "<w:rStyle w:val=\"Hyperlink\"/>";
        if style.has(Style::CODE) {
            out += "<w:rFonts w:ascii=\"Consolas\" w:hAnsi=\"Consolas\" w:cs=\"Courier New\"/>";
        }
    } else if style.has(Style::CODE) {
        out += "<w:rStyle w:val=\"CodeText\"/>";
    }
    for (mark, words) in [
        (Style::BOLD, "<w:b/><w:bCs/>"),
        (Style::ITALIC, "<w:i/><w:iCs/>"),
        (Style::STRUCK, "<w:strike/>"),
        (Style::MARKED, "<w:highlight w:val=\"yellow\"/>"),
        (Style::UNDER, "<w:u w:val=\"single\"/>"),
        (Style::RAISED, "<w:vertAlign w:val=\"superscript\"/>"),
    ] {
        if style.has(mark) {
            out += words;
        }
    }
    if style.has(Style::LOWERED) && !style.has(Style::RAISED) {
        out += "<w:vertAlign w:val=\"subscript\"/>";
    }
    if is_right_to_left {
        out += "<w:rtl/>";
    }
    if out.is_empty() { out } else { format!("<w:rPr>{out}</w:rPr>") }
}

/// The text in pieces that run in one direction; signs that have none go with what stands before them.
fn in_directions(text: &str, is_turned: bool) -> Vec<(&str, bool)> {
    let mut out = Vec::new();
    let (mut begin, mut current) = (0, None);
    for (at, sign) in text.char_indices().filter(|(_, sign)| sign.is_alphabetic()) {
        let own = self::is_turned(sign.encode_utf8(&mut [0; 4]));
        if current.is_some() && own != current {
            out.push((&text[begin..at], current == Some(true)));
            begin = at;
        }
        current = own;
    }
    out.push((&text[begin..], current.unwrap_or(is_turned)));
    out
}

/// How large a picture is shown: as the document says, but never larger than the room it has.
pub fn size_of(shown: &Shown, own: (u32, u32), room: (usize, usize)) -> (u64, u64) {
    let own = (f64::from(own.0.max(1)), f64::from(own.1.max(1)));
    let (width, height) = match shown.size {
        (Some(width), Some(height)) => (width, height),
        (Some(width), None) => (width, width * own.1 / own.0),
        (None, Some(height)) => (height * own.0 / own.1, height),
        (None, None) => own,
    };
    let (width, height) = (width.max(1.0) * DOT, height.max(1.0) * DOT);
    let room = (room.0 as f64 * TWENTIETH / width).min(room.1 as f64 * TWENTIETH / height).min(1.0);
    ((width * room).max(1.0) as u64, (height * room).max(1.0) as u64)
}

/// How wide the columns are: as their longest lines ask, or in shares of the page where these do not fit.
pub fn widths(rows: &[Vec<Place>], count: usize, room: usize) -> Vec<usize> {
    const LETTER: usize = 118;
    const EDGES: usize = 260;
    let (mut wanted, mut least) = (vec![EDGES + LETTER; count], vec![EDGES + LETTER; count]);
    for (at, place) in rows.iter().flat_map(|row| row.iter().enumerate()) {
        let Place::Cell(field, (1, _)) = place else { continue };
        for block in &field.blocks {
            let mut need = |line: usize, word: usize| {
                wanted[at] = wanted[at].max(line * LETTER + EDGES);
                least[at] = least[at].max(word * LETTER + EDGES);
            };
            if !matches!(block, Block::Paragraph { .. } | Block::Heading { .. }) {
                need(40, 12);
            }
            if block.words().iter().any(|piece| matches!(piece.what, What::Picture(_))) {
                need(30, 10);
            }
            for line in plain(&trimmed(block.words().to_vec())).split('\n') {
                let longest = line.split_whitespace().map(|word| if word.contains(is_wide) { 4 } else { wide(word) }).max();
                need(wide(line), longest.unwrap_or(0));
            }
        }
    }
    let sum = |widths: &[usize]| widths.iter().sum::<usize>();
    if sum(&wanted) <= room {
        return wanted;
    }
    if sum(&least) >= room {
        let all = sum(&least);
        return least.iter().map(|&width| (width * room / all).max(1)).collect();
    }
    let (free, asked) = (room - sum(&least), sum(&wanted) - sum(&least));
    least.iter().zip(&wanted).map(|(&least, &wanted)| least + (wanted - least) * free / asked.max(1)).collect()
}
