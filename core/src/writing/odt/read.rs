//! Reads what a document of text says, and not how its pages look.

mod slides;

use std::collections::HashMap;
use std::rc::Rc;

use super::super::lines::{CONTENTS, Line, Role, field_of, is_all_code, is_mono, settle_heads, stacked, unframed};
use super::super::picture::{Album, without_percent};
use super::super::{
    Align, Block, Document, Field, Item, List, Marker, Piece, Shown, Source, Style, Table, What, Words, indented,
};
use crate::error::{Result, damaged};
use crate::parts::{Parts, resolved};
use crate::tables::refuse_locked;
use crate::xml::{Element, Node};

pub use slides::read_slides;

const EDGES: &str = "headers, footers and page numbers are not in it";
const DRAWINGS: &str = "drawings, charts and films are not in it";
const HIDDEN: &str = "hidden text is not in it";
const COMMENTS: &str = "the comments are not in it";
const MARKS: &str = "changes that were marked are in it as if accepted";
const STRANGE: &str = "pictures of a kind that only some programs can show are not in it";

/// What a style says, with all that it takes from others.
#[derive(Clone, Default)]
struct Look {
    style: Style,
    align: Align,
    is_turned: bool,
    is_hidden: bool,
    has_line: bool,
    /// The names of the style and of those it is made of.
    names: Vec<String>,
}

type Levels = HashMap<usize, (Marker, u32, String)>;

struct Reader<'a> {
    parts: &'a Parts,
    looks: HashMap<String, Look>,
    lists: HashMap<String, Levels>,
    fonts: HashMap<String, String>,
    /// How far each list has counted, for one that goes on with it.
    counts: HashMap<String, u32>,
    last: String,
    album: Album,
    notes: HashMap<String, usize>,
    boxes: Vec<Line>,
    /// Whether it is on slides, where every paragraph can stand in a list.
    is_shown: bool,
    /// What the cells of all tables take, about in bytes.
    taken: usize,
    document: Document,
}

/// Rows and cells that are told once and stand there many times can grow without end.
const MOST_TAKEN: usize = 200_000_000;

pub fn read(bytes: Vec<u8>) -> Result<Document> {
    let parts = Parts::open(bytes)?;
    let (mut reader, content, styles) = opened(&parts)?;
    let edges = styles.child("master-styles").into_iter().flat_map(Element::children).flat_map(Element::children);
    if edges.filter(|edge| edge.is("header") || edge.is("footer")).any(|edge| !edge.text().trim().is_empty()) {
        reader.document.lose(EDGES);
    }
    let blocks = content.find("text").map(|text| reader.inside(text)).unwrap_or_default();
    reader.document.blocks = blocks;
    reader.done()
}

/// A reader that knows the styles, with the content and the styles of the file.
fn opened(parts: &Parts) -> Result<(Reader<'_>, Element, Element)> {
    refuse_locked(parts)?;
    let content = parts.element("content.xml")?;
    let styles = if parts.has("styles.xml") { parts.element("styles.xml")? } else { Element::default() };
    let mut reader = Reader {
        parts,
        looks: HashMap::new(),
        lists: HashMap::new(),
        fonts: HashMap::new(),
        counts: HashMap::new(),
        last: String::new(),
        album: Album::default(),
        notes: HashMap::new(),
        boxes: Vec::new(),
        is_shown: false,
        taken: 0,
        document: Document::default(),
    };
    reader.styles(&[&styles, &content]);
    if parts.has("meta.xml") {
        let about = parts.element("meta.xml")?;
        let told = |name: &str| about.find(name).map(|child| child.text().trim().to_owned()).unwrap_or_default();
        let author = Some(told("initial-creator")).filter(|author| !author.is_empty()).unwrap_or_else(|| told("creator"));
        (reader.document.title, reader.document.author, reader.document.language) = (told("title"), author, told("language"));
    }
    Ok((reader, content, styles))
}

fn count_of(element: &Element, name: &str) -> usize {
    element.get(name).and_then(|count| count.parse().ok()).unwrap_or(1).max(1)
}

impl Reader<'_> {
    fn done(mut self) -> Result<Document> {
        if self.taken > MOST_TAKEN {
            return damaged("its tables repeat their cells too often");
        }
        self.document.settle();
        Ok(self.document)
    }

    /// How often something stands there that took what was taken since `before`: only once when there is no room for more.
    fn times(&mut self, count: usize, before: usize) -> usize {
        self.taken = before.saturating_add((self.taken - before).saturating_mul(count));
        if self.taken > MOST_TAKEN { 1 } else { count }
    }

    fn styles(&mut self, files: &[&Element]) {
        let groups = || files.iter().flat_map(|file| file.children()).filter(|child| child.local().ends_with("styles"));
        for font in files.iter().filter_map(|file| file.child("font-face-decls")).flat_map(Element::children) {
            let family = font.get("font-family").unwrap_or_default().trim_matches('\'').to_owned();
            self.fonts.insert(font.get("name").unwrap_or_default().to_owned(), family);
        }
        let all: HashMap<&str, &Element> = groups()
            .flat_map(Element::children)
            .filter(|style| style.is("style"))
            .filter_map(|style| Some((style.get("name")?, style)))
            .collect();
        for (&name, &style) in &all {
            let mut line = vec![style];
            while let Some(&base) = line[line.len() - 1].get("parent-style-name").and_then(|base| all.get(base)) {
                // Styles that are made of each other are a mistake of the file.
                if line.len() > all.len() {
                    break;
                }
                line.push(base);
            }
            let mut look = Look::default();
            let names =
                line.iter().flat_map(|style| [style.get("name"), style.get("display-name"), style.get("parent-style-name")]);
            look.names = names.flatten().map(|name| name.replace("_20_", " ").to_lowercase()).collect();
            line.into_iter().rev().for_each(|style| self.take(style, &mut look));
            self.looks.insert(name.to_owned(), look);
        }
        for list in groups().flat_map(Element::children).filter(|style| style.is("list-style")) {
            let level = |element: &Element| {
                let marker = match element.get("num-format") {
                    _ if !element.is("list-level-style-number") => Marker::Dot,
                    None | Some("") => Marker::Dot,
                    Some("a") => Marker::SmallLetter,
                    Some("A") => Marker::LargeLetter,
                    Some("i") => Marker::SmallRoman,
                    Some("I") => Marker::LargeRoman,
                    Some(_) => Marker::Number,
                };
                let first = element.get("start-value").and_then(|first| first.parse().ok()).unwrap_or(1);
                let usual = if element.is("list-level-style-image") { "•" } else { "" };
                (count_of(element, "level"), (marker, first, element.get("bullet-char").unwrap_or(usual).to_owned()))
            };
            self.lists.insert(list.get("name").unwrap_or_default().to_owned(), list.children().map(level).collect());
        }
    }

    fn take(&self, style: &Element, look: &mut Look) {
        if let Some(about) = style.child("paragraph-properties") {
            if let Some(side) = about.get("text-align") {
                look.align = match side {
                    "center" => Align::Middle,
                    "justify" => Align::Both,
                    "end" | "right" => Align::Right,
                    "left" => Align::Left,
                    _ => Align::Usual,
                };
            }
            if let Some(mode) = about.get("writing-mode") {
                look.is_turned = mode.starts_with("rl");
            }
            look.has_line |= about.get("border-bottom").or(about.get("border-top")).is_some_and(|line| line != "none");
        }
        let Some(about) = style.child("text-properties") else { return };
        let mut set = |name: &str, style: Style, is_on: &dyn Fn(&str) -> bool| {
            if let Some(value) = about.get(name) {
                look.style.set(style, is_on(value));
            }
        };
        set("font-weight", Style::BOLD, &|weight| weight == "bold" || weight.parse::<u32>().is_ok_and(|weight| weight > 500));
        set("font-style", Style::ITALIC, &|slant| slant != "normal");
        set("text-underline-style", Style::UNDER, &|line| line != "none");
        set("text-line-through-style", Style::STRUCK, &|line| line != "none");
        set("background-color", Style::MARKED, &|colour| colour != "transparent" && !colour.eq_ignore_ascii_case("#ffffff"));
        set("text-position", Style::RAISED, &|place| {
            place.starts_with("super") || place.starts_with(|sign: char| sign.is_ascii_digit() && sign != '0')
        });
        set("text-position", Style::LOWERED, &|place| place.starts_with("sub") || place.starts_with('-'));
        set("font-name", Style::CODE, &|font| is_mono(self.fonts.get(font).map_or(font, String::as_str)));
        if let Some(display) = about.get("display") {
            look.is_hidden = display == "none";
        }
    }

    fn look(&self, element: &Element) -> Look {
        element.get("style-name").and_then(|name| self.looks.get(name)).cloned().unwrap_or_default()
    }

    fn inside(&mut self, element: &Element) -> Vec<Block> {
        let mut lines = Vec::new();
        self.lines(element, &mut lines);
        stacked(lines)
    }

    fn lines(&mut self, element: &Element, out: &mut Vec<Line>) {
        for child in element.children() {
            match child.local() {
                "h" | "p" => self.paragraph(child, out),
                "list" => {
                    let Some(mut list) = self.list(child, None, 1) else { continue };
                    let is_task = |list: &List| list.items.iter().all(|item| item.is_done.is_some());
                    match out.last_mut() {
                        // Done and open tasks have signs of their own, and so a list for each run of them.
                        Some(Line { block: Block::List(before), .. }) if is_task(before) && is_task(&list) => {
                            before.is_tight &= list.is_tight;
                            before.items.append(&mut list.items);
                        }
                        _ => out.push(Line::of(Block::List(list))),
                    }
                }
                "table" => self.table(child, out),
                "section" | "numbered-paragraph" => self.lines(child, out),
                "table-of-content" | "alphabetical-index" | "illustration-index" | "table-index" | "object-index"
                | "user-index" => {
                    self.document.lose(CONTENTS);
                }
                "bibliography" => child.child("index-body").into_iter().for_each(|body| self.lines(body, out)),
                "tracked-changes" => self.document.lose(MARKS),
                "frame" | "custom-shape" | "g" | "rect" | "line" | "path" => {
                    let mut words = Words::new();
                    self.frame(child, Style::default(), None, &mut words);
                    if !words.is_empty() {
                        out.push(Line::of(Block::paragraph(words)));
                    }
                    out.append(&mut self.boxes);
                }
                _ => {}
            }
        }
    }

    fn paragraph(&mut self, element: &Element, out: &mut Vec<Line>) {
        let look = self.look(element);
        let is_like = |wanted: &[&str]| look.names.iter().any(|name| wanted.contains(&name.as_str()));
        let is_code = is_like(&["preformatted text", "source code"]);
        let level = element.is("h").then(|| count_of(element, "outline-level").min(6) as u8).or(is_like(&["title"]).then_some(1));
        let letters = if level.is_some() || is_code || is_like(&["caption", "table"]) { Style::default() } else { look.style };
        let mut words = Words::new();
        self.words(element, letters, None, &mut words);
        let mut words = if is_code { words } else { indented(words) };
        let boxes = std::mem::take(&mut self.boxes);
        if words.is_empty() && !is_code {
            if look.has_line || is_like(&["horizontal line"]) {
                out.push(Line::of(Block::Rule));
            }
            return out.extend(boxes);
        }
        if level.is_some() {
            words.iter_mut().for_each(|piece| piece.style.set(Style::BOLD, false));
        }
        // The sides are those of the page, and usual is where the writing begins.
        let align = match (look.align, look.is_turned) {
            (Align::Right, true) | (Align::Left, false) => Align::Usual,
            (align, _) => align,
        };
        let role = if is_code {
            Role::Code
        } else if is_like(&["quotations", "quote"]) {
            Role::Quote
        } else if is_like(&["caption", "table"]) {
            Role::Caption
        } else if level.is_none() && is_all_code(&words) {
            Role::MaybeCode
        } else {
            Role::Usual
        };
        let block = match level {
            Some(level) => Block::Heading { level, words, align },
            None => Block::Paragraph { words, align },
        };
        out.push(Line { role, ..Line::of(block) });
        out.extend(boxes);
    }

    fn list(&mut self, element: &Element, outer: Option<&str>, level: usize) -> Option<List> {
        let name = element.get("style-name").or(outer).unwrap_or_default().to_owned();
        let known = self.lists.get(&name).and_then(|levels| levels.get(&level)).cloned();
        let (marker, mut first, sign) = known.unwrap_or((Marker::Dot, 1, String::new()));
        let before = element
            .get("continue-list")
            .map(str::to_owned)
            .or_else(|| (element.get("continue-numbering") == Some("true")).then(|| self.last.clone()));
        if let Some(count) = before.and_then(|before| self.counts.get(&before)) {
            first = count.saturating_add(1);
        }
        let is_done = match sign.as_str() {
            "☐" => Some(false),
            "☑" | "☒" => Some(true),
            _ => None,
        };
        let mut list = List { marker, first, is_tight: true, items: Vec::new() };
        for item in element.children().filter(|child| child.is("list-item") || child.is("list-header")) {
            if let Some(start) = item.get("start-value").and_then(|start| start.parse().ok()).filter(|_| list.items.is_empty()) {
                list.first = start;
            }
            let mut lines = Vec::new();
            for child in &item.nodes {
                let Node::Element(child) = child else { continue };
                if child.is("list") {
                    lines.extend(self.list(child, Some(&name), level + 1).map(|list| Line::of(Block::List(list))));
                } else {
                    let holder = Element { nodes: vec![Node::Element(child.clone())], ..Element::default() };
                    self.lines(&holder, &mut lines);
                }
            }
            let is_apart =
                item.children().next().is_some_and(|first| self.look(first).names.iter().any(|name| name == "loose list"));
            let blocks = stacked(lines);
            list.is_tight &= !is_apart && blocks.iter().filter(|block| !matches!(block, Block::List(_))).count() < 2;
            // The words of a header belong to what stands before them.
            match list.items.last_mut().filter(|_| item.is("list-header")) {
                Some(before) => before.blocks.extend(blocks),
                None => list.items.push(Item { is_done, blocks }),
            }
        }
        // Some files have a list only to set something in.
        list.items.retain(|item| !item.blocks.is_empty());
        let end = list.first.saturating_add(list.items.len() as u32).saturating_sub(1);
        self.last = element.get("id").unwrap_or(&name).to_owned();
        self.counts.insert(self.last.clone(), end);
        (!list.items.is_empty()).then_some(list)
    }

    fn words(&mut self, element: &Element, style: Style, link: Option<&Rc<str>>, out: &mut Words) {
        const MOST: usize = 10_000;
        for node in &element.nodes {
            let child = match node {
                Node::Text(text) => {
                    let mut kept = String::with_capacity(text.len());
                    let is_room = |sign: char| matches!(sign, ' ' | '\t' | '\n' | '\r');
                    let is_after_room =
                        matches!(out.last(), Some(Piece { what: What::Text(before), .. }) if before.ends_with(' '));
                    for sign in text.chars() {
                        if !is_room(sign) {
                            kept.push(sign);
                        } else if !kept.ends_with(' ') && (!kept.is_empty() || !is_after_room) {
                            kept.push(' ');
                        }
                    }
                    if !kept.is_empty() {
                        out.push(Piece { link: link.cloned(), ..Piece::text(kept, style) });
                    }
                    continue;
                }
                Node::Element(child) => child,
            };
            let mut put = |text: String| out.push(Piece { link: link.cloned(), ..Piece::text(text, style) });
            match child.local() {
                "s" => put(" ".repeat(count_of(child, "c").min(MOST))),
                "tab" => put("\t".into()),
                "line-break" => out.push(Piece { what: What::Break, style, link: link.cloned() }),
                "span" => {
                    let look = self.look(child);
                    if look.is_hidden {
                        self.document.lose(HIDDEN);
                        continue;
                    }
                    let mut own = style | look.style;
                    if link.is_some() {
                        own = own.without(Style::UNDER);
                    }
                    if look.names.iter().any(|name| name == "source text") {
                        own.set(Style::CODE, true);
                    }
                    self.words(child, own, link, out);
                }
                "a" => {
                    let address: Option<Rc<str>> = child.get("href").map(Into::into);
                    self.words(child, style.without(Style::UNDER), address.as_ref().or(link), out);
                }
                "bookmark" | "bookmark-start" | "reference-mark" | "reference-mark-start" => {
                    if let Some(name) = child.get("name") {
                        out.push(Piece { what: What::Name(name.into()), style: Style::default(), link: None });
                    }
                }
                "note" => {
                    let blocks = child.child("note-body").map(|body| self.inside(body)).unwrap_or_default();
                    self.document.notes.push(blocks);
                    let note = self.document.notes.len() - 1;
                    self.notes.insert(child.get("id").unwrap_or_default().to_owned(), note);
                    out.push(Piece { what: What::Note(note), style: Style::default(), link: None });
                }
                "note-ref" if child.get("ref-name").is_some_and(|name| self.notes.contains_key(name)) => {
                    let note = child.get("ref-name").and_then(|name| self.notes.get(name)).copied().unwrap_or_default();
                    out.push(Piece { what: What::Note(note), style: Style::default(), link: None });
                }
                "annotation" => self.document.lose(COMMENTS),
                "annotation-end" | "tracked-changes" => {}
                "hidden-text" | "hidden-paragraph" => self.document.lose(HIDDEN),
                "ruby" => child.child("ruby-base").into_iter().for_each(|base| self.words(base, style, link, out)),
                "frame" | "custom-shape" | "g" | "rect" | "line" | "path" => self.frame(child, style, link, out),
                _ => self.words(child, style, link, out),
            }
        }
    }

    /// A picture, or a box with text in it.
    fn frame(&mut self, element: &Element, style: Style, link: Option<&Rc<str>>, out: &mut Words) {
        if let Some(text) = element.child("text-box") {
            let mut lines = Vec::new();
            let outer = std::mem::take(&mut self.boxes);
            self.lines(text, &mut lines);
            self.boxes = outer;
            self.boxes.extend(lines);
            return;
        }
        let words = element.child("desc").or(element.child("title")).map(Element::text).unwrap_or_default();
        let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
        let size = (element.get("width").and_then(dots), element.get("height").and_then(dots));
        let mut is_strange = false;
        for image in element.children().filter(|child| child.is("image")) {
            let address = image.get("href").unwrap_or_default();
            let source = if address.contains("://") {
                Some(Source::Address(address.into()))
            } else {
                let part = resolved("", &without_percent(address));
                self.album.place(self.parts, &part, &mut self.document).map(Source::Inside)
            };
            if let Some(source) = source {
                let shown = Shown { source, words, size };
                return out.push(Piece { what: What::Picture(shown), style, link: link.cloned() });
            }
            is_strange = true;
        }
        self.document.lose(if is_strange { STRANGE } else { DRAWINGS });
    }

    fn table(&mut self, element: &Element, out: &mut Vec<Line>) {
        /// More rows of one kind than this are only there to fill a sheet.
        const MOST: usize = 1000;
        const CELL: usize = 50;
        let mut rows = Vec::new();
        rows_of(element, false, &mut rows);
        let mut table = Table::default();
        for (row, is_head) in rows {
            let mut fields = Vec::new();
            let before_row = self.taken;
            for cell in row.children().filter(|cell| cell.is("table-cell")) {
                let before = self.taken;
                let mut blocks = if self.is_shown { self.told(cell) } else { self.inside(cell) };
                // Some programs leave it to the reader to show a number.
                if let Some(value) = cell.get("value").filter(|_| blocks.is_empty()) {
                    blocks.push(Block::paragraph(vec![Piece::text(value, Style::default())]));
                }
                let field = field_of(blocks);
                let (across, down) = (count_of(cell, "number-columns-spanned").min(MOST), count_of(cell, "number-rows-spanned"));
                let field = Field { across, down, ..field };
                self.taken += CELL + cell.text().len();
                let times = self.times(count_of(cell, "number-columns-repeated").min(MOST), before);
                fields.extend(std::iter::repeat_n(field, times));
            }
            let times = self.times(count_of(row, "number-rows-repeated").min(MOST), before_row);
            table.heads += usize::from(is_head && table.heads == table.rows.len());
            table.rows.extend(std::iter::repeat_n(fields, times));
        }
        if self.is_shown && table.heads == 0 && element.get("use-first-row-styles") == Some("true") {
            table.heads = 1;
        }
        settle_heads(&mut table);
        if let Some(blocks) = unframed(&mut table) {
            return out.extend(blocks.into_iter().map(Line::of));
        }
        if table.rows.iter().any(|row| !row.is_empty()) {
            if let Some(title) = out.pop_if(|line| line.role == Role::Caption) {
                table.title = title.block.words().to_vec();
            }
            out.push(Line::of(Block::Table(table)));
        }
    }
}

fn rows_of<'e>(element: &'e Element, is_head: bool, out: &mut Vec<(&'e Element, bool)>) {
    for child in element.children() {
        match child.local() {
            "table-row" => out.push((child, is_head)),
            "table-header-rows" => rows_of(child, true, out),
            "table-rows" | "table-row-group" => rows_of(child, is_head, out),
            _ => {}
        }
    }
}

fn dots(length: &str) -> Option<f64> {
    self::length(length).filter(|value| *value > 0.0)
}

/// A length such as `2.5cm` in dots of a screen.
fn length(length: &str) -> Option<f64> {
    let at = length.find(|sign: char| sign.is_ascii_alphabetic())?;
    let factor = match &length[at..] {
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        "in" => 96.0,
        "pt" => 96.0 / 72.0,
        "pc" => 16.0,
        "px" => 1.0,
        _ => return None,
    };
    length[..at].parse::<f64>().ok().map(|value| value * factor)
}
