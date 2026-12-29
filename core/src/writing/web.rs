//! Writes documents as web pages, and as the chapters of books.

use std::borrow::Cow;
use std::fmt::Write;

use super::{
    Align, Block, Document, Field, List, Mark, Marker, Piece, Shown, Source, Style, Table, Turn, What, epub, nested, plain,
};
use crate::xml::{escaped, quoted};

/// What a page needs to be read with ease on every screen.
const SHEET: &str = "\
:root { color-scheme: light dark; }
body { max-width: 46em; margin: 2em auto; padding: 0 1em; font: 1em/1.6 system-ui, sans-serif; overflow-wrap: break-word; }
h1, h2, h3, h4, h5, h6 { line-height: 1.25; }
img { max-width: 100%; height: auto; }
table { border-collapse: collapse; margin: 1em 0; }
th, td { border: 1px solid #8888; padding: .3em .7em; vertical-align: top; }
th > p, td > p { margin: .3em 0; }
code { white-space: pre-wrap; }
pre { padding: .8em 1em; overflow-x: auto; background: #8882; }
blockquote { margin: 1em 0; padding: 0 1em; border-inline-start: 3px solid #8888; }
";

/// How the pictures and places of a page are named.
pub struct Names<'a> {
    /// The address of a picture by its number.
    pub picture: &'a dyn Fn(usize) -> String,
    /// The address of a place by its name.
    pub place: &'a dyn Fn(&str) -> String,
    /// Whether every element is closed, as books ask.
    pub is_strict: bool,
}

struct Writer<'a> {
    out: String,
    names: &'a Names<'a>,
    is_turned: bool,
    /// The notes of this page, by their numbers in the document.
    notes: Vec<usize>,
}

/// Whether a text runs from right to left, by its first letter.
pub fn is_turned(text: &str) -> Option<bool> {
    let first = text.chars().find(|sign| sign.is_alphabetic())?;
    Some(matches!(first, '\u{590}'..='\u{8FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFC}'))
}

/// Whether most of the paragraphs run from right to left.
pub fn is_mostly_turned(blocks: &[Block]) -> bool {
    let mut balance = 0;
    super::each(blocks, &mut |block| match is_turned(&plain(block.words())) {
        Some(true) => balance += 1,
        Some(false) => balance -= 1,
        None => {}
    });
    balance > 0
}

pub const END: &str = "</body>\n</html>\n";

/// One file with everything in it.
pub fn whole(document: &Document, name: &str) -> String {
    let picture = |at: usize| document.pictures.get(at).map(super::Picture::address).unwrap_or_default();
    let names = Names { picture: &picture, place: &|name| format!("#{name}"), is_strict: false };
    let is_turned = is_mostly_turned(&document.blocks);
    begin(document, name, is_turned, "", "") + &body(document, &document.blocks, is_turned, &names) + END
}

/// The page up to its first block. `more` stands in its head, and `sheet` below the usual styles.
pub fn begin(document: &Document, name: &str, is_turned: bool, more: &str, sheet: &str) -> String {
    let title = document.name().unwrap_or_else(|| name.to_owned());
    let mut out = String::from("<!DOCTYPE html>\n<html");
    if !document.language.is_empty() {
        let _ = write!(out, " lang=\"{}\"", quoted(&document.language));
    }
    if is_turned {
        out += " dir=\"rtl\"";
    }
    out += ">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n";
    let _ = writeln!(out, "<title>{}</title>", escaped(&title));
    if !document.author.is_empty() {
        let _ = writeln!(out, "<meta name=\"author\" content=\"{}\">", quoted(&document.author));
    }
    let _ = write!(out, "{more}<style>\n{SHEET}{sheet}</style>\n</head>\n<body>\n");
    out
}

/// The blocks, with the notes they have below them.
pub fn body(document: &Document, blocks: &[Block], is_turned: bool, names: &Names) -> String {
    let mut writer = Writer { out: String::new(), names, is_turned, notes: Vec::new() };
    writer.blocks(blocks);
    if !writer.notes.is_empty() {
        writer.out += if names.is_strict {
            "<section epub:type=\"footnotes\">\n<hr/>\n<ol>\n"
        } else {
            "<section class=\"footnotes\" role=\"doc-endnotes\">\n<hr>\n<ol>\n"
        };
        // A note can have notes itself.
        let mut at = 0;
        while let Some(&note) = writer.notes.get(at) {
            at += 1;
            writer.note(at, document.notes.get(note).map_or(&[], Vec::as_slice));
        }
        writer.out += "</ol>\n</section>\n";
    }
    writer.out
}

/// A table alone.
pub fn table(table: &Table, names: &Names) -> String {
    let mut writer = Writer { out: String::new(), names, is_turned: false, notes: Vec::new() };
    writer.table(table);
    writer.out
}

/// The element that every reader has for a style.
pub fn element_of(style: Style) -> &'static str {
    match style {
        Style::BOLD => "strong",
        Style::ITALIC => "em",
        Style::UNDER => "u",
        Style::STRUCK => "s",
        Style::MARKED => "mark",
        Style::RAISED => "sup",
        Style::LOWERED => "sub",
        _ => "code",
    }
}

impl Writer<'_> {
    fn blocks(&mut self, blocks: &[Block]) {
        blocks.iter().for_each(|block| self.block(block));
    }

    fn end(&self) -> &'static str {
        if self.names.is_strict { "/>" } else { ">" }
    }

    /// What a paragraph says of its place: only what is not usual for the page.
    fn placed(&self, words: &[Piece], align: Align) -> String {
        let mut out = String::new();
        let is_turned = is_turned(&plain(words)).unwrap_or(self.is_turned);
        if is_turned != self.is_turned {
            out += if is_turned { " dir=\"rtl\"" } else { " dir=\"ltr\"" };
        }
        out + &aligned(align)
    }

    /// The name of a place, as the links to it have it.
    fn name_of<'n>(&self, name: &'n str) -> Cow<'n, str> {
        if self.names.is_strict { Cow::Owned(epub::id_of(name)) } else { quoted(name) }
    }

    fn block(&mut self, block: &Block) {
        match block {
            Block::Heading { level, words, align } => {
                let name = |piece: &Piece| if let What::Name(name) = &piece.what { Some(name.clone()) } else { None };
                let id = words.iter().find_map(name);
                let placed = self.placed(words, *align);
                let _ = write!(self.out, "<h{level}");
                if let Some(id) = &id {
                    let _ = write!(self.out, " id=\"{}\"", self.name_of(id));
                }
                let _ = write!(self.out, "{placed}>");
                let rest: Vec<Piece> = words.iter().filter(|piece| id.is_none() || name(piece) != id).cloned().collect();
                self.words(&rest);
                let _ = writeln!(self.out, "</h{level}>");
            }
            Block::Paragraph { words, align } => {
                let placed = self.placed(words, *align);
                let _ = write!(self.out, "<p{placed}>");
                self.words(words);
                self.out += "</p>\n";
            }
            Block::Quote(blocks) => {
                self.out += "<blockquote>\n";
                self.blocks(blocks);
                self.out += "</blockquote>\n";
            }
            Block::Code { language, text } => {
                let class = if language.is_empty() { String::new() } else { format!(" class=\"language-{}\"", quoted(language)) };
                let _ = writeln!(self.out, "<pre><code{class}>{}</code></pre>", escaped(text));
            }
            Block::Rule => {
                let end = self.end();
                let _ = writeln!(self.out, "<hr{end}");
            }
            Block::List(list) => self.list(list),
            Block::Table(table) => self.table(table),
        }
    }

    fn list(&mut self, list: &List) {
        let kind = match list.marker {
            Marker::Dot | Marker::Number => "",
            Marker::SmallLetter => " type=\"a\"",
            Marker::LargeLetter => " type=\"A\"",
            Marker::SmallRoman => " type=\"i\"",
            Marker::LargeRoman => " type=\"I\"",
        };
        let name = if list.marker == Marker::Dot { "ul" } else { "ol" };
        let first =
            if list.marker == Marker::Dot || list.first == 1 { String::new() } else { format!(" start=\"{}\"", list.first) };
        let _ = writeln!(self.out, "<{name}{first}{kind}>");
        for item in &list.items {
            self.out += "<li>";
            self.out += match item.is_done {
                None => "",
                Some(true) if self.names.is_strict => "☑ ",
                Some(false) if self.names.is_strict => "☐ ",
                Some(true) => "<input type=\"checkbox\" checked disabled> ",
                Some(false) => "<input type=\"checkbox\" disabled> ",
            };
            let is_bare = list.is_tight || item.is_done.is_some();
            let rest = if is_bare { self.bare(&item.blocks) } else { &item.blocks };
            if !rest.is_empty() {
                self.out.push('\n');
                self.blocks(rest);
            }
            self.out += "</li>\n";
        }
        let _ = writeln!(self.out, "</{name}>");
    }

    /// Writes the paragraph that comes first without its element, and gives the blocks behind it.
    fn bare<'b>(&mut self, blocks: &'b [Block]) -> &'b [Block] {
        match blocks {
            [Block::Paragraph { words, .. }, rest @ ..] => {
                self.words(words);
                rest
            }
            _ => blocks,
        }
    }

    fn table(&mut self, table: &Table) {
        self.out += "<table>\n";
        if !table.title.is_empty() {
            self.out += "<caption>";
            self.words(&table.title);
            self.out += "</caption>\n";
        }
        let heads = table.heads.min(table.rows.len());
        for (part, rows, cell) in [("thead", &table.rows[..heads], "th"), ("tbody", &table.rows[heads..], "td")] {
            if rows.is_empty() {
                continue;
            }
            let _ = writeln!(self.out, "<{part}>");
            for row in rows {
                self.out += "<tr>\n";
                row.iter().for_each(|field| self.field(field, cell));
                self.out += "</tr>\n";
            }
            let _ = writeln!(self.out, "</{part}>");
        }
        self.out += "</table>\n";
    }

    fn field(&mut self, field: &Field, name: &str) {
        let _ = write!(self.out, "<{name}");
        for (word, count) in [("colspan", field.across), ("rowspan", field.down)] {
            if count > 1 {
                let _ = write!(self.out, " {word}=\"{count}\"");
            }
        }
        self.out += &aligned(field.align);
        self.out.push('>');
        if let [Block::Paragraph { align: Align::Usual, .. }] = &field.blocks[..] {
            self.bare(&field.blocks);
        } else if !field.blocks.is_empty() {
            self.out.push('\n');
            self.blocks(&field.blocks);
        }
        let _ = writeln!(self.out, "</{name}>");
    }

    fn words(&mut self, words: &[Piece]) {
        nested(words, Style::default(), &mut |turn| match turn {
            Turn::Begin(Mark::Link(address)) => {
                let address = address.strip_prefix('#').map_or_else(|| address.to_string(), |name| (self.names.place)(name));
                let _ = write!(self.out, "<a href=\"{}\">", quoted(&address));
            }
            Turn::End(Mark::Link(_)) => self.out += "</a>",
            Turn::Begin(Mark::Style(style)) => {
                let _ = write!(self.out, "<{}>", element_of(*style));
            }
            Turn::End(Mark::Style(style)) => {
                let _ = write!(self.out, "</{}>", element_of(*style));
            }
            Turn::Piece(piece) => self.piece(piece),
        });
    }

    fn piece(&mut self, piece: &Piece) {
        match &piece.what {
            What::Text(text) if piece.style.has(Style::CODE) => self.out += &escaped(text),
            // A browser shows a tab as a room like others, unless it is told that this one counts.
            What::Text(text) => {
                self.out += &with_room(&escaped(text)).replace('\t', "<span style=\"white-space: pre\">\t</span>");
            }
            What::Break => {
                let end = self.end();
                let _ = writeln!(self.out, "<br{end}");
            }
            What::Picture(shown) => self.picture(shown),
            What::Name(name) => {
                let _ = write!(self.out, "<a id=\"{}\"></a>", self.name_of(name));
            }
            What::Note(note) => {
                let known = self.notes.iter().position(|known| known == note);
                let number = known.unwrap_or(self.notes.len()) + 1;
                // Only the first mark is the place that its note leads back to.
                let id = if known.is_none() { format!(" id=\"fnref{number}\"") } else { String::new() };
                if known.is_none() {
                    self.notes.push(*note);
                }
                let kind = if self.names.is_strict { "epub:type=\"noteref\"" } else { "role=\"doc-noteref\"" };
                let _ = write!(self.out, "<a href=\"#fn{number}\"{id} {kind}><sup>{number}</sup></a>");
            }
        }
    }

    fn picture(&mut self, shown: &Shown) {
        let address = match &shown.source {
            Source::Inside(at) => (self.names.picture)(*at),
            Source::Address(address) => address.to_string(),
        };
        let _ = write!(self.out, "<img src=\"{}\" alt=\"{}\"", quoted(&address), quoted(&shown.words));
        for (name, side) in [("width", shown.size.0), ("height", shown.size.1)] {
            if let Some(side) = side {
                let _ = write!(self.out, " {name}=\"{}\"", side.round());
            }
        }
        self.out += self.end();
    }

    fn note(&mut self, number: usize, blocks: &[Block]) {
        let kind = if self.names.is_strict { " epub:type=\"footnote\"" } else { "" };
        let _ = write!(self.out, "<li id=\"fn{number}\"{kind}>");
        let rest = self.bare(blocks);
        let back = if self.names.is_strict { "" } else { " role=\"doc-backlink\"" };
        let _ = write!(self.out, " <a href=\"#fnref{number}\"{back}>↩</a>");
        if !rest.is_empty() {
            self.out.push('\n');
            self.blocks(rest);
        }
        self.out += "</li>\n";
    }
}

fn aligned(align: Align) -> String {
    let side = match align {
        Align::Usual => return String::new(),
        Align::Left => "left",
        Align::Middle => "center",
        Align::Right => "right",
        Align::Both => "justify",
    };
    format!(" style=\"text-align: {side}\"")
}

/// Browsers show rooms that follow each other as one, so all but the last become signs of their own.
fn with_room(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut signs = text.chars().peekable();
    while let Some(sign) = signs.next() {
        out.push(if sign == ' ' && signs.peek() == Some(&' ') { '\u{A0}' } else { sign });
    }
    out
}
