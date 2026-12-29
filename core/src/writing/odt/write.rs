//! Writes documents for LibreOffice and its relatives, by the published standard (OpenDocument 1.3).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{Seek, Write};
use std::rc::Rc;

use super::super::docx::{Ready, size_of, widths};
use super::super::picture::name_of;
use super::super::setting::{Head, PAGE};
use super::super::web::{is_mostly_turned, is_turned};
use super::super::{Align, Block, Document, List, Marker, Piece, Place, Shown, Source, Style, Table, What, grid, plain};
use crate::error::Result;
use crate::kind::Kind;
use crate::xml::{escaped, quoted};
use crate::zip::Writer as Zip;

const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";
const NAMES: &str = "xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" \
xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" \
xmlns:draw=\"urn:oasis:names:tc:opendocument:xmlns:drawing:1.0\" xmlns:fo=\"urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0\" \
xmlns:xlink=\"http://www.w3.org/1999/xlink\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:meta=\"urn:oasis:names:tc:opendocument:xmlns:meta:1.0\" \
xmlns:svg=\"urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0\" office:version=\"1.3\"";
const TYPE: &str = "application/vnd.oasis.opendocument.text";

const STEP: usize = 720;
const LEVELS: usize = 10;
/// Units of drawings in an inch.
const INCH: f64 = 914_400.0;

struct Writer<'a> {
    document: &'a Document,
    pictures: &'a [Option<Ready>],
    out: String,
    /// Styles made on the way, by what they say.
    styles: HashMap<String, String>,
    in_order: String,
    notes: Vec<usize>,
    places: HashMap<Rc<str>, usize>,
    is_turned: bool,
    /// How many lists, tables and pictures there are, for their names.
    counts: [usize; 3],
}

pub fn write(document: &Document, name: &str, pictures: &[Option<Ready>], out: impl Write + Seek) -> Result<()> {
    let is_turned = is_mostly_turned(&document.blocks);
    let mut writer = Writer {
        document,
        pictures,
        out: String::new(),
        styles: HashMap::new(),
        in_order: String::new(),
        notes: Vec::new(),
        places: HashMap::new(),
        is_turned,
        counts: [0; 3],
    };
    writer.blocks(&document.blocks, "Standard", document.setting.room().0, 0);
    let mut zip = Zip::new(out);
    // Programs look for this at the very beginning, unpacked.
    zip.store("mimetype", TYPE.as_bytes())?;
    zip.pack("content.xml", |part| {
        write!(
            part,
            "{HEAD}<office:document-content {NAMES}><office:automatic-styles>{}</office:automatic-styles>",
            writer.in_order
        )?;
        Ok(write!(part, "<office:body><office:text>{}</office:text></office:body></office:document-content>", writer.out)?)
    })?;
    zip.pack_all("styles.xml", styles(document, is_turned).as_bytes())?;
    let told =
        |name: &str, what: &str| if what.is_empty() { String::new() } else { format!("<{name}>{}</{name}>", escaped(what)) };
    let title = document.name().unwrap_or_else(|| name.to_owned());
    let about = format!(
        "{HEAD}<office:document-meta {NAMES}><office:meta><meta:generator>Converthing</meta:generator>{}{}{}{}</office:meta></office:document-meta>",
        told("dc:title", &title),
        told("meta:initial-creator", &document.author),
        told("dc:creator", &document.author),
        told("dc:language", &document.language)
    );
    zip.pack_all("meta.xml", about.as_bytes())?;
    let mut list = format!(
        "{HEAD}<manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\" manifest:version=\"1.3\">\
         <manifest:file-entry manifest:full-path=\"/\" manifest:version=\"1.3\" manifest:media-type=\"{TYPE}\"/>"
    );
    let mut enter = |name: &str, kind: &str| {
        let _ = write!(list, "<manifest:file-entry manifest:full-path=\"{name}\" manifest:media-type=\"{kind}\"/>");
    };
    for name in ["content.xml", "styles.xml", "meta.xml"] {
        enter(name, "text/xml");
    }
    for (at, ready) in pictures.iter().enumerate() {
        let Some(ready) = ready else { continue };
        zip.store(&media(at, ready.kind), &ready.bytes)?;
        enter(&media(at, ready.kind), name_of(ready.kind));
        if let Some(drawing) = &ready.drawing {
            zip.pack_all(&media(at, Kind::Svg), drawing)?;
            enter(&media(at, Kind::Svg), name_of(Kind::Svg));
        }
    }
    zip.pack_all("META-INF/manifest.xml", (list + "</manifest:manifest>").as_bytes())?;
    zip.finish()?;
    Ok(())
}

fn media(at: usize, kind: Kind) -> String {
    format!("Pictures/image{}.{}", at + 1, kind.endings()[0])
}

fn styles(document: &Document, is_turned: bool) -> String {
    let mut language = document.language.split('-');
    let language = match (language.next().filter(|language| !language.is_empty()), language.next()) {
        (Some(language), country) => {
            format!(" fo:language=\"{}\" fo:country=\"{}\"", quoted(language), quoted(country.unwrap_or("none")))
        }
        _ => String::new(),
    };
    let mode = if is_turned { "rl-tb" } else { "lr-tb" };
    let setting = &document.setting;
    let points = |twentieths: usize| twentieths as f64 / 20.0;
    let (font, size, small) = (quoted(&setting.font), setting.size as f64 / 2.0, setting.smaller() as f64 / 2.0);
    let line = setting
        .line
        .map_or("fo:line-height=\"110%\"".to_owned(), |line| format!("style:line-height-at-least=\"{}pt\"", points(line)));
    let after = points(setting.after);
    let ((wide, high), [left, top, right, bottom]) = (setting.page, setting.margins.map(points));
    let (wide, high) = (points(wide), points(high));
    let heads = setting.heads.iter().filter_map(|head| head.font.as_ref());
    let faces: std::collections::BTreeSet<&String> = heads.chain([&setting.font]).collect();
    let face = |name: &&String| {
        let name = quoted(name);
        format!("<style:font-face style:name=\"{name}\" svg:font-family=\"{name}\"/>")
    };
    let faces: String = faces.iter().map(face).collect();
    let edges = setting.edges.each_ref();
    // The room of an edge belongs to the page here, and its margin begins at the edge.
    let own = |at: usize, margin: f64| {
        let edge = edges[at];
        if edge.lines.is_empty() {
            return (margin, String::new(), String::new());
        }
        let far = points(edge.far).min(margin);
        let name = ["header", "footer"][at];
        let (look, side) = (margin - far, ["bottom", "top"][at]);
        let style = format!(
            "<style:{name}-style><style:header-footer-properties fo:min-height=\"{look}pt\" fo:margin-{side}=\"0pt\"/></style:{name}-style>"
        );
        let lines: String = edge.lines.iter().map(|line| edge_line(line, setting.first == 1)).collect();
        let first = if edge.is_on_first { String::new() } else { format!("<style:{name}-first><text:p/></style:{name}-first>") };
        (far, style, format!("<style:{name}>{lines}</style:{name}>{first}"))
    };
    let ((top, head_style, head), (bottom, foot_style, foot)) = (own(0, top), own(1, bottom));
    let edge_size = edges.iter().map(|edge| edge.size).find(|&size| size > 0).unwrap_or(setting.smaller()) as f64 / 2.0;
    let edge_look = if edges.iter().any(|edge| edge.is_italic) { " fo:font-style=\"italic\"" } else { "" };
    let (middle, end) = (points(setting.room().0 / 2), points(setting.room().0));
    let mono =
        format!("<style:text-properties style:font-name=\"Consolas\" fo:font-family=\"Consolas\" fo:font-size=\"{small}pt\"/>");
    let mut out = format!(
        "{HEAD}<office:document-styles {NAMES}><office:font-face-decls>\
         {faces}<style:font-face style:name=\"Consolas\" svg:font-family=\"Consolas\"/>\
         </office:font-face-decls><office:styles><style:default-style style:family=\"paragraph\">\
         <style:paragraph-properties style:writing-mode=\"{mode}\"/><style:text-properties style:font-name=\"{font}\" fo:font-size=\"{size}pt\"{language}/></style:default-style>\
         <style:style style:name=\"Standard\" style:family=\"paragraph\"><style:paragraph-properties fo:margin-bottom=\"{after}pt\" {line}/></style:style>\
         <style:style style:name=\"Heading\" style:family=\"paragraph\" style:parent-style-name=\"Standard\"><style:paragraph-properties fo:keep-with-next=\"always\"/></style:style>"
    );
    for (level, Head { font, size, before, is_bold, is_italic, colour }) in (1..).zip(&setting.heads) {
        let (size, before) = (*size as f64 / 2.0, points(*before));
        let mut more = String::new();
        if let Some(font) = font {
            let _ = write!(more, " style:font-name=\"{}\"", quoted(font));
        }
        if *is_bold {
            more += " fo:font-weight=\"bold\"";
        }
        if *is_italic {
            more += " fo:font-style=\"italic\"";
        }
        if let Some([r, g, b]) = colour {
            let _ = write!(more, " fo:color=\"#{r:02x}{g:02x}{b:02x}\"");
        }
        let _ = write!(
            out,
            "<style:style style:name=\"Heading_20_{level}\" style:display-name=\"Heading {level}\" style:family=\"paragraph\" style:parent-style-name=\"Heading\" \
             style:default-outline-level=\"{level}\"><style:paragraph-properties fo:margin-top=\"{before}pt\" fo:margin-bottom=\"6pt\"/>\
             <style:text-properties fo:font-size=\"{size}pt\"{more}/></style:style>"
        );
    }
    let _ = write!(
        out,
        "<style:style style:name=\"List\" style:family=\"paragraph\" style:parent-style-name=\"Standard\"><style:paragraph-properties fo:margin-bottom=\"0pt\"/></style:style>\
         <style:style style:name=\"Loose_20_List\" style:display-name=\"Loose List\" style:family=\"paragraph\" style:parent-style-name=\"Standard\"/>\
         <style:style style:name=\"Header\" style:family=\"paragraph\" style:parent-style-name=\"Standard\">\
         <style:paragraph-properties fo:margin-bottom=\"0pt\"><style:tab-stops><style:tab-stop style:position=\"{middle}pt\" style:type=\"center\"/>\
         <style:tab-stop style:position=\"{end}pt\" style:type=\"right\"/></style:tab-stops></style:paragraph-properties><style:text-properties fo:font-size=\"{edge_size}pt\"{edge_look}/></style:style>\
         <style:style style:name=\"Quotations\" style:family=\"paragraph\" style:parent-style-name=\"Standard\">\
         <style:paragraph-properties fo:margin-left=\"0.5in\" fo:padding-left=\"0.14in\" fo:border-left=\"2.25pt solid #bfbfbf\"/></style:style>\
         <style:style style:name=\"Preformatted_20_Text\" style:display-name=\"Preformatted Text\" style:family=\"paragraph\" style:parent-style-name=\"Standard\">\
         <style:paragraph-properties fo:line-height=\"100%\" fo:background-color=\"#f2f2f2\"/>{mono}</style:style>\
         <style:style style:name=\"Caption\" style:family=\"paragraph\" style:parent-style-name=\"Standard\"><style:paragraph-properties fo:keep-with-next=\"always\"/>\
         <style:text-properties fo:font-style=\"italic\"/></style:style>\
         <style:style style:name=\"Horizontal_20_Line\" style:display-name=\"Horizontal Line\" style:family=\"paragraph\" style:parent-style-name=\"Standard\">\
         <style:paragraph-properties fo:border-bottom=\"0.75pt solid #a6a6a6\"/></style:style>\
         <style:style style:name=\"Table_20_Contents\" style:display-name=\"Table Contents\" style:family=\"paragraph\" style:parent-style-name=\"Standard\">\
         <style:paragraph-properties fo:margin-bottom=\"0pt\"/></style:style>\
         <style:style style:name=\"Footnote\" style:family=\"paragraph\" style:parent-style-name=\"Standard\"><style:paragraph-properties fo:margin-bottom=\"0pt\"/>\
         <style:text-properties fo:font-size=\"{small}pt\"/></style:style>\
         <style:style style:name=\"Source_20_Text\" style:display-name=\"Source Text\" style:family=\"text\">{mono}</style:style>\
         <style:style style:name=\"Footnote_20_anchor\" style:display-name=\"Footnote anchor\" style:family=\"text\"><style:text-properties style:text-position=\"super 58%\"/></style:style>\
         <style:style style:name=\"Internet_20_link\" style:display-name=\"Internet link\" style:family=\"text\">\
         <style:text-properties fo:color=\"#0563c1\" style:text-underline-style=\"solid\"/></style:style>\
         <text:notes-configuration text:note-class=\"footnote\" text:citation-body-style-name=\"Footnote_20_anchor\" style:num-format=\"1\" text:start-value=\"0\" \
         text:footnotes-position=\"page\" text:start-numbering-at=\"document\"/></office:styles>\
         <office:automatic-styles><style:page-layout style:name=\"Page\"><style:page-layout-properties fo:page-width=\"{wide}pt\" fo:page-height=\"{high}pt\" \
         fo:margin-top=\"{top}pt\" fo:margin-bottom=\"{bottom}pt\" fo:margin-left=\"{left}pt\" fo:margin-right=\"{right}pt\" style:writing-mode=\"{mode}\"/>{head_style}{foot_style}</style:page-layout></office:automatic-styles>\
         <office:master-styles><style:master-page style:name=\"Standard\" style:page-layout-name=\"Page\">{head}{foot}</style:master-page></office:master-styles></office:document-styles>"
    );
    out
}

/// What runs over the text or below it, its three parts each at its stop.
fn edge_line([left, middle, right]: &[String; 3], is_numbered: bool) -> String {
    let mut out = String::from("<text:p text:style-name=\"Header\">");
    let stops = if !right.is_empty() { 2 } else { usize::from(!middle.is_empty()) };
    for (at, part) in [left, middle, right].into_iter().enumerate().take(stops + 1) {
        out += if at > 0 { "<text:tab/>" } else { "" };
        for (place, text) in part.split(PAGE).enumerate() {
            out +=
                if place > 0 && is_numbered { "<text:page-number text:select-page=\"current\">1</text:page-number>" } else { "" };
            out += &quoted(text);
        }
    }
    out + "</text:p>"
}

impl Writer<'_> {
    /// The name of a style that says this, made where there is none yet.
    fn style(&mut self, family: &str, more: &str, says: &str) -> String {
        let key = format!("{family} {more} {says}");
        if let Some(name) = self.styles.get(&key) {
            return name.clone();
        }
        let name = format!("S{}", self.styles.len() + 1);
        let _ = write!(self.in_order, "<style:style style:name=\"{name}\" style:family=\"{family}\"{more}>{says}</style:style>");
        self.styles.insert(key, name.clone());
        name
    }

    fn next(&mut self, what: usize) -> usize {
        self.counts[what] += 1;
        self.counts[what]
    }

    fn blocks(&mut self, blocks: &[Block], style: &str, room: usize, depth: usize) {
        for block in blocks {
            match block {
                Block::Heading { level, words, align } => {
                    let level = (*level).clamp(1, 6);
                    let style = self.placed(words, *align, &format!("Heading_20_{level}"));
                    let _ = write!(self.out, "<text:h text:style-name=\"{style}\" text:outline-level=\"{level}\">");
                    self.words(words, room);
                    self.out += "</text:h>";
                }
                Block::Paragraph { words, align } => self.paragraph(words, *align, style, room),
                Block::Rule => self.out += "<text:p text:style-name=\"Horizontal_20_Line\"/>",
                Block::Quote(blocks) => self.blocks(blocks, "Quotations", room.saturating_sub(STEP), depth),
                Block::Code { text, .. } => {
                    let words = [Piece::text(text.strip_suffix('\n').unwrap_or(text), Style::default())];
                    self.paragraph(&words, Align::Usual, "Preformatted_20_Text", room);
                }
                Block::List(list) => self.list(list, room, depth),
                Block::Table(table) => self.table(table, room),
            }
        }
    }

    /// The style of a paragraph with its side and direction, where these are not the usual ones.
    fn placed(&mut self, words: &[Piece], align: Align, parent: &str) -> String {
        let is_turned = is_turned(&plain(words)).unwrap_or(self.is_turned);
        let side = match align {
            Align::Usual if is_turned == self.is_turned => return parent.to_owned(),
            Align::Usual => "start",
            Align::Left => "left",
            Align::Middle => "center",
            Align::Right => "right",
            Align::Both => "justify",
        };
        let mode = if is_turned { "rl-tb" } else { "lr-tb" };
        let says = format!("<style:paragraph-properties fo:text-align=\"{side}\" style:writing-mode=\"{mode}\"/>");
        self.style("paragraph", &format!(" style:parent-style-name=\"{parent}\""), &says)
    }

    fn paragraph(&mut self, words: &[Piece], align: Align, style: &str, room: usize) {
        let style = self.placed(words, align, style);
        let _ = write!(self.out, "<text:p text:style-name=\"{style}\">");
        self.words(words, room);
        self.out += "</text:p>";
    }

    fn list(&mut self, list: &List, room: usize, depth: usize) {
        let style = if list.is_tight { "List" } else { "Loose_20_List" };
        let room = room.saturating_sub(STEP);
        // The signs of tasks are those of a list, so each run of the same ones is a list of its own.
        for items in list.items.chunk_by(|one, other| one.is_done == other.is_done) {
            let name = self.list_style(list.marker, items[0].is_done, list.first);
            let number = self.next(0);
            let _ = write!(self.out, "<text:list xml:id=\"list{number}\" text:style-name=\"{name}\">");
            for item in items {
                self.out += "<text:list-item>";
                if !matches!(item.blocks.first(), Some(Block::Paragraph { .. } | Block::Heading { .. })) {
                    let _ = write!(self.out, "<text:p text:style-name=\"{style}\"/>");
                }
                self.blocks(&item.blocks, style, room, depth + 1);
                self.out += "</text:list-item>";
            }
            self.out += "</text:list>";
        }
    }

    fn list_style(&mut self, marker: Marker, is_done: Option<bool>, first: u32) -> String {
        let key = format!("{marker:?} {is_done:?} {first}");
        if let Some(name) = self.styles.get(&key) {
            return name.clone();
        }
        let name = format!("L{}", self.styles.len() + 1);
        let _ = write!(self.in_order, "<text:list-style style:name=\"{name}\">");
        for level in 1..=LEVELS {
            let place = format!(
                "<style:list-level-properties text:list-level-position-and-space-mode=\"label-alignment\"><style:list-level-label-alignment \
                 text:label-followed-by=\"listtab\" fo:text-indent=\"-0.25in\" fo:margin-left=\"{}in\"/></style:list-level-properties>",
                level as f64 / 2.0
            );
            let sign = match is_done {
                Some(true) => "☑",
                Some(false) => "☐",
                None => ["•", "◦", "▪"][(level - 1) % 3],
            };
            let format = match marker {
                Marker::SmallLetter => "a",
                Marker::LargeLetter => "A",
                Marker::SmallRoman => "i",
                Marker::LargeRoman => "I",
                _ => "1",
            };
            let _ = if is_done.is_some() || marker == Marker::Dot {
                write!(
                    self.in_order,
                    "<text:list-level-style-bullet text:level=\"{level}\" text:bullet-char=\"{sign}\">{place}</text:list-level-style-bullet>"
                )
            } else {
                write!(
                    self.in_order,
                    "<text:list-level-style-number text:level=\"{level}\" style:num-format=\"{format}\" style:num-suffix=\".\" text:start-value=\"{first}\">{place}</text:list-level-style-number>"
                )
            };
        }
        self.in_order += "</text:list-style>";
        self.styles.insert(key, name.clone());
        name
    }

    fn words(&mut self, words: &[Piece], room: usize) {
        let mut link: Option<&Rc<str>> = None;
        for piece in words {
            if piece.link.as_ref() != link {
                if link.is_some() {
                    self.out += "</text:a>";
                }
                link = piece.link.as_ref();
                if let Some(address) = link {
                    let address = match address.strip_prefix('#') {
                        Some(name) => format!("#{}", self.place(name)),
                        None => address.to_string(),
                    };
                    let _ = write!(
                        self.out,
                        "<text:a xlink:type=\"simple\" xlink:href=\"{}\" text:style-name=\"Internet_20_link\">",
                        quoted(&address)
                    );
                }
            }
            self.piece(piece, room);
        }
        if link.is_some() {
            self.out += "</text:a>";
        }
    }

    fn place(&mut self, name: &str) -> String {
        let next = self.places.len() + 1;
        format!("place{}", self.places.entry(name.into()).or_insert(next))
    }

    fn piece(&mut self, piece: &Piece, room: usize) {
        match &piece.what {
            What::Text(text) => {
                let is_begin = self.out.ends_with('>');
                match self.letters(piece.style) {
                    Some(style) => {
                        let _ = write!(self.out, "<text:span text:style-name=\"{style}\">{}</text:span>", signs(text, true));
                    }
                    None => self.out += &signs(text, is_begin),
                }
            }
            What::Break => self.out += "<text:line-break/>",
            What::Name(name) => {
                let name = self.place(name);
                let _ = write!(self.out, "<text:bookmark text:name=\"{name}\"/>");
            }
            What::Note(note) => self.note(*note),
            What::Picture(shown) => self.picture(shown, piece, room),
        }
    }

    /// The style for letters that look like this.
    fn letters(&mut self, style: Style) -> Option<String> {
        if style == Style::default() {
            return None;
        }
        if style == Style::CODE {
            return Some("Source_20_Text".to_owned());
        }
        let mut says = String::new();
        for (mark, words) in [
            (Style::BOLD, " fo:font-weight=\"bold\""),
            (Style::ITALIC, " fo:font-style=\"italic\""),
            (
                Style::UNDER,
                " style:text-underline-style=\"solid\" style:text-underline-width=\"auto\" style:text-underline-color=\"font-color\"",
            ),
            (Style::STRUCK, " style:text-line-through-style=\"solid\""),
            (Style::MARKED, " fo:background-color=\"#ffff00\""),
            (Style::CODE, " style:font-name=\"Consolas\" fo:font-family=\"Consolas\" fo:font-size=\"10pt\""),
        ] {
            if style.has(mark) {
                says += words;
            }
        }
        if style.has(Style::RAISED) {
            says += " style:text-position=\"super 58%\"";
        } else if style.has(Style::LOWERED) {
            says += " style:text-position=\"sub 58%\"";
        }
        Some(self.style("text", "", &format!("<style:text-properties{says}/>")))
    }

    fn note(&mut self, note: usize) {
        let known = self.notes.iter().position(|&other| other == note);
        if let Some(at) = known {
            let _ = write!(
                self.out,
                "<text:note-ref text:note-class=\"footnote\" text:reference-format=\"text\" text:ref-name=\"note{}\">{}</text:note-ref>",
                at + 1,
                at + 1
            );
            return;
        }
        self.notes.push(note);
        let number = self.notes.len();
        let _ = write!(
            self.out,
            "<text:note text:id=\"note{number}\" text:note-class=\"footnote\"><text:note-citation>{number}</text:note-citation><text:note-body>"
        );
        let blocks = self.document.notes.get(note).map_or(&[][..], Vec::as_slice);
        self.blocks(blocks, "Footnote", self.document.setting.room().0, 0);
        if blocks.is_empty() {
            self.out += "<text:p text:style-name=\"Footnote\"/>";
        }
        self.out += "</text:note-body></text:note>";
    }

    fn picture(&mut self, shown: &Shown, piece: &Piece, room: usize) {
        let ready = if let Source::Inside(at) = shown.source {
            self.pictures.get(at).and_then(Option::as_ref).map(|ready| (at, ready))
        } else {
            None
        };
        let Some((at, ready)) = ready else {
            let address = if let Source::Address(address) = &shown.source { address.to_string() } else { String::new() };
            let words = if shown.words.is_empty() { address.clone() } else { shown.words.clone() };
            let link = piece.link.clone().or(address.contains("://").then(|| address.into()));
            let is_new = link != piece.link;
            let piece = Piece { link, ..Piece::text(words, piece.style) };
            return if is_new { self.words(&[piece], room) } else { self.piece(&piece, room) };
        };
        let (width, height) = size_of(shown, self.document.pictures[at].size, (room, self.document.setting.room().1));
        let number = self.next(2);
        let _ = write!(
            self.out,
            "<draw:frame draw:name=\"Picture {number}\" text:anchor-type=\"as-char\" svg:width=\"{:.4}in\" svg:height=\"{:.4}in\">",
            width as f64 / INCH,
            height as f64 / INCH
        );
        // Programs take the first of them that they can show.
        for kind in ready.drawing.iter().map(|_| Kind::Svg).chain([ready.kind]) {
            let _ = write!(
                self.out,
                "<draw:image xlink:href=\"{}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\"/>",
                media(at, kind)
            );
        }
        if !shown.words.is_empty() {
            let _ = write!(self.out, "<svg:desc>{}</svg:desc>", escaped(&shown.words));
        }
        self.out += "</draw:frame>";
    }

    fn table(&mut self, table: &Table, room: usize) {
        if !table.title.is_empty() {
            self.paragraph(&table.title, Align::Usual, "Caption", room);
        }
        let rows = grid(table);
        let width = rows.iter().map(Vec::len).max().unwrap_or(0);
        if width == 0 {
            return;
        }
        let number = self.next(1);
        let widths: Vec<_> = widths(&rows, width, room).into_iter().collect();
        let whole = widths.iter().map(|width| *width as f64).sum::<f64>() / 1440.0;
        let after = self.document.setting.after as f64 / 20.0;
        let says =
            format!("<style:table-properties style:width=\"{whole:.4}in\" table:align=\"left\" fo:margin-bottom=\"{after}pt\"/>");
        let style = self.style("table", "", &says);
        let _ = write!(self.out, "<table:table table:name=\"Table{number}\" table:style-name=\"{style}\">");
        for width in widths {
            let says = format!("<style:table-column-properties style:column-width=\"{:.4}in\"/>", width as f64 / 1440.0);
            let style = self.style("table-column", "", &says);
            let _ = write!(self.out, "<table:table-column table:style-name=\"{style}\"/>");
        }
        let lines = "fo:border=\"0.5pt solid #a6a6a6\" fo:padding=\"0.05in\"";
        let usual = self.style("table-cell", "", &format!("<style:table-cell-properties {lines}/>"));
        let head =
            self.style("table-cell", "", &format!("<style:table-cell-properties {lines} fo:background-color=\"#f2f2f2\"/>"));
        for (at, row) in rows.iter().enumerate() {
            let is_head = at < table.heads;
            if is_head && at == 0 {
                self.out += "<table:table-header-rows>";
            }
            self.out += "<table:table-row>";
            for left in 0..width {
                let place = row.get(left).copied().unwrap_or(Place::Empty);
                let style = if is_head { &head } else { &usual };
                self.cell(place, style, is_head, room / width);
            }
            self.out += "</table:table-row>";
            if is_head && at + 1 == table.heads {
                self.out += "</table:table-header-rows>";
            }
        }
        self.out += "</table:table>";
    }

    fn cell(&mut self, place: Place, style: &str, is_head: bool, room: usize) {
        let (across, down) = match place {
            Place::Cell(_, size) => size,
            Place::Empty => (1, 1),
            Place::Below(_) | Place::Beside => {
                self.out += "<table:covered-table-cell/>";
                return;
            }
        };
        let _ = write!(self.out, "<table:table-cell table:style-name=\"{style}\" office:value-type=\"string\"");
        if across * down > 1 {
            let _ = write!(self.out, " table:number-columns-spanned=\"{across}\" table:number-rows-spanned=\"{down}\"");
        }
        self.out.push('>');
        for block in place.field().into_iter().flat_map(|field| &field.blocks) {
            let mut block = block.clone();
            if let Block::Paragraph { words, align } = &mut block {
                if *align == Align::Usual {
                    *align = place.field().map(|field| field.align).unwrap_or_default();
                }
                if is_head {
                    words.iter_mut().for_each(|piece| piece.style.set(Style::BOLD, true));
                }
            }
            self.blocks(&[block], "Table_20_Contents", room, 0);
        }
        self.out += "</table:table-cell>";
    }
}

/// A paragraph of plain text in which no room is lost.
pub fn spaced(text: &str) -> String {
    signs(text, true)
}

/// Text in which no room is lost: programs show several signs of it as one.
fn signs(text: &str, is_begin: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut is_after_room = is_begin;
    while let Some(sign) = rest.chars().next() {
        let length = rest.find(|other| other != sign).unwrap_or(rest.len());
        let count = if matches!(sign, ' ' | '\t' | '\n') { length } else { 0 };
        match sign {
            ' ' => {
                let is_plain = !is_after_room && length < rest.len();
                if is_plain {
                    out.push(' ');
                }
                let more = count - usize::from(is_plain);
                if more > 0 {
                    let _ = write!(out, "<text:s text:c=\"{more}\"/>");
                }
            }
            '\t' => out += &"<text:tab/>".repeat(count),
            '\n' => out += &"<text:line-break/>".repeat(count),
            _ => {
                let end = rest.find([' ', '\t', '\n']).unwrap_or(rest.len());
                out += &escaped(&rest[..end]);
                rest = &rest[end..];
                is_after_room = false;
                continue;
            }
        }
        rest = &rest[length..];
        is_after_room = true;
    }
    out
}
