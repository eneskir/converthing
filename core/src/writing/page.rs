//! Reads what a web page, or a chapter of a book, says.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::picture::{Picture, dots};
use super::{
    Align, Block, Document, Field, Item, List, Marker, Piece, Shown, Source, Style, Table, What, Words, joined, trimmed,
};
use crate::xml::{Element, Node};

const DRAWINGS: &str = "drawings, charts and films are not in it";

/// Where the pictures of a page are found, by their addresses.
pub type Finder<'a> = &'a dyn Fn(&str) -> Option<Picture>;

/// What a sheet of styles says of elements, by a name or `.class` or both. Longer ways to choose an element are not looked at.
#[derive(Default)]
pub struct Sheet(HashMap<String, String>);

impl Sheet {
    pub fn add(&mut self, text: &str) {
        let text = without_comments(text);
        for rule in text.split('}') {
            let Some((chosen, says)) = rule.rsplit_once('{') else { continue };
            for name in chosen.rsplit('{').next().unwrap_or_default().split(',') {
                let name = name.trim();
                if !name.is_empty() && !name.contains([' ', '>', ':', '[', '#', '+', '~', '*', '@']) {
                    let known = self.0.entry(name.to_ascii_lowercase()).or_default();
                    *known += says;
                    *known += ";";
                }
            }
        }
    }

    /// Everything that is said of this element, the most certain last.
    fn says(&self, element: &Element) -> String {
        let mut out = String::new();
        let mut add = |name: &str| {
            if let Some(says) = self.0.get(name) {
                out += says;
            }
        };
        if !self.0.is_empty() {
            let classes = element.get("class").unwrap_or_default().to_ascii_lowercase();
            add(&element.name);
            classes.split_ascii_whitespace().for_each(|class| add(&format!(".{class}")));
            classes.split_ascii_whitespace().for_each(|class| add(&format!("{}.{class}", element.name)));
        }
        out + element.get("style").unwrap_or_default()
    }
}

fn without_comments(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("/*") {
        out += before;
        rest = after.split_once("*/").map_or("", |(_, rest)| rest);
    }
    out + rest
}

/// How the letters of an element look, and where they stand.
#[derive(Clone, Default)]
struct Look {
    style: Style,
    link: Option<Rc<str>>,
    align: Align,
    is_kept: bool,
}

struct Reader<'a> {
    document: Document,
    sheet: Sheet,
    find: Finder<'a>,
    /// What the names of places in this page begin with, where several pages become one document.
    prefix: &'a dyn Fn(&str) -> Rc<str>,
    notes: HashMap<String, usize>,
    blocks: Vec<Block>,
    line: Words,
    /// Whether room at its edges counts.
    is_line_kept: bool,
    align: Align,
    /// Places that the next words get.
    names: Vec<Rc<str>>,
    known: HashMap<String, usize>,
}

/// Reads a whole page as a document of its own.
pub fn read(text: &str, find: Finder) -> Document {
    let page = crate::html::read(text, false);
    let mut document = Document::default();
    let mut sheet = Sheet::default();
    about(&page, &mut document, &mut sheet);
    let name = |address: &str| address.into();
    document = add(document, &page, sheet, find, &name);
    document.settle();
    document
}

/// Reads a whole page behind what the document has already.
pub fn append(document: Document, text: &str, find: Finder, prefix: &dyn Fn(&str) -> Rc<str>) -> Document {
    let page = crate::html::read(text, false);
    let mut sheet = Sheet::default();
    about(&page, &mut Document::default(), &mut sheet);
    add(document, &page, sheet, find, prefix)
}

/// What the head of the page says.
fn about(element: &Element, document: &mut Document, sheet: &mut Sheet) {
    for child in element.children() {
        match child.name.as_str() {
            "html" => {
                document.language = child.get("lang").unwrap_or_default().to_owned();
                about(child, document, sheet);
            }
            "head" | "body" => about(child, document, sheet),
            "title" if document.title.is_empty() => {
                document.title = child.text().split_whitespace().collect::<Vec<_>>().join(" ")
            }
            "style" => sheet.add(&child.text()),
            "meta" if child.get("name").is_some_and(|name| name.eq_ignore_ascii_case("author")) => {
                document.author = child.get("content").unwrap_or_default().trim().to_owned();
            }
            _ => {}
        }
    }
}

/// Reads a page behind what the document has already. `prefix` gives a link its address, or a place in this page its name.
pub fn add(document: Document, page: &Element, sheet: Sheet, find: Finder, prefix: &dyn Fn(&str) -> Rc<str>) -> Document {
    let mut reader = Reader {
        document,
        sheet,
        find,
        prefix,
        notes: HashMap::new(),
        blocks: Vec::new(),
        line: Vec::new(),
        is_line_kept: false,
        align: Align::Usual,
        names: Vec::new(),
        known: HashMap::new(),
    };
    reader.find_notes(page);
    let blocks = reader.inside(page, &Look::default());
    reader.document.blocks.extend(blocks);
    reader.document
}

fn is_of(element: &Element, words: &[&str]) -> bool {
    let of = |name: &str| {
        element.attributes.iter().filter(|(known, _)| known == name).flat_map(|(_, value)| value.split(' ')).collect::<Vec<_>>()
    };
    [of("role"), of("epub:type"), of("class")].into_iter().flatten().any(|word| words.contains(&word))
}

/// Whether the notes of the page are in this element.
fn holds_notes(element: &Element) -> bool {
    is_of(element, &["doc-endnotes", "footnotes", "endnotes", "rearnotes"]) && !["body", "html"].contains(&element.name.as_str())
}

fn is_note(element: &Element) -> bool {
    is_of(element, &["doc-footnote", "doc-endnote", "footnote", "endnote", "rearnote"]) && element.name != "a"
}

fn is_hidden(says: &str) -> bool {
    value_of(says, "display").is_some_and(|value| value == "none")
}

/// The last value that a style gives to a property.
fn value_of(says: &str, property: &str) -> Option<String> {
    let mut pairs = says.split(';').filter_map(|pair| pair.split_once(':'));
    let value = pairs.rfind(|(name, _)| name.trim().eq_ignore_ascii_case(property))?.1;
    Some(value.split('!').next()?.trim().to_ascii_lowercase())
}

fn align_of(value: &str) -> Option<Align> {
    Some(match value.trim().to_ascii_lowercase().as_str() {
        "left" => Align::Left,
        "center" | "middle" => Align::Middle,
        "right" => Align::Right,
        "justify" => Align::Both,
        "start" => Align::Usual,
        _ => return None,
    })
}

impl Look {
    fn read(&mut self, says: &str) {
        if says.is_empty() {
            return;
        }
        if let Some(weight) = value_of(says, "font-weight") {
            let is_bold = weight.starts_with("bold") || weight.parse::<u32>().is_ok_and(|weight| weight >= 600);
            self.style.set(Style::BOLD, is_bold);
        }
        if let Some(slant) = value_of(says, "font-style") {
            self.style.set(Style::ITALIC, slant == "italic" || slant.starts_with("oblique"));
        }
        for property in ["text-decoration", "text-decoration-line"] {
            if let Some(line) = value_of(says, property) {
                // Links are underlined by themselves.
                self.style.set(Style::UNDER, line.contains("underline") && self.link.is_none());
                self.style.set(Style::STRUCK, line.contains("line-through"));
            }
        }
        match value_of(says, "vertical-align").as_deref() {
            Some("super") => self.style.set(Style::RAISED, true),
            Some("sub") => self.style.set(Style::LOWERED, true),
            _ => {}
        }
        if let Some(align) = value_of(says, "text-align").and_then(|value| align_of(&value)) {
            self.align = align;
        }
        if let Some(room) = value_of(says, "white-space") {
            self.is_kept = room.starts_with("pre") || room == "break-spaces";
        }
    }
}

impl Reader<'_> {
    /// Notes stand at the end of a page, each behind a name that links lead to.
    fn find_notes(&mut self, page: &Element) {
        fn wanted(element: &Element, out: &mut HashSet<String>) {
            if element.name == "a"
                && let Some(name) = element.get("href").and_then(|address| address.strip_prefix('#'))
            {
                out.insert(name.to_owned());
            }
            element.children().for_each(|child| wanted(child, out));
        }
        fn collect<'e>(element: &'e Element, is_inside: bool, wanted: &HashSet<String>, out: &mut Vec<(&'e str, &'e Element)>) {
            let is_inside = is_inside || holds_notes(element);
            let name = element.get("id").filter(|name| wanted.contains(*name));
            match name {
                Some(name)
                    if is_note(element) || is_inside && ["li", "p", "div", "dd", "aside"].contains(&element.name.as_str()) =>
                {
                    out.push((name, element));
                }
                _ => element.children().for_each(|child| collect(child, is_inside, wanted, out)),
            }
        }
        let (mut names, mut found) = (HashSet::new(), Vec::new());
        wanted(page, &mut names);
        collect(page, false, &names, &mut found);
        for (name, _) in &found {
            self.notes.insert((*name).to_owned(), self.document.notes.len());
            self.document.notes.push(Vec::new());
        }
        for (name, element) in found {
            let blocks = self.inside(element, &Look::default());
            self.document.notes[self.notes[name]] = blocks;
        }
    }

    /// The blocks in an element, apart from those that are being read around it.
    fn inside(&mut self, element: &Element, look: &Look) -> Vec<Block> {
        let outer = (
            std::mem::take(&mut self.blocks),
            std::mem::take(&mut self.line),
            self.align,
            std::mem::take(&mut self.is_line_kept),
        );
        self.nodes(element, look);
        self.end_line();
        let blocks = std::mem::replace(&mut self.blocks, outer.0);
        (self.line, self.align, self.is_line_kept) = (outer.1, outer.2, outer.3);
        blocks
    }

    fn nodes(&mut self, element: &Element, look: &Look) {
        for node in &element.nodes {
            match node {
                Node::Text(text) => self.text(text, look),
                Node::Element(child) => self.element(child, look),
            }
        }
    }

    fn end_line(&mut self) {
        let line = std::mem::take(&mut self.line);
        let mut words = if std::mem::take(&mut self.is_line_kept) { joined(line) } else { trimmed(line) };
        while matches!(words.last(), Some(Piece { what: What::Break, .. })) {
            words.pop();
        }
        let has_words = words.iter().any(|piece| match &piece.what {
            What::Text(text) => !text.trim_matches([' ', '\u{A0}']).is_empty(),
            What::Name(_) => false,
            _ => true,
        });
        if has_words {
            self.blocks.push(Block::Paragraph { words, align: self.align });
        } else {
            let names = words.into_iter().filter_map(|piece| if let What::Name(name) = piece.what { Some(name) } else { None });
            self.names.extend(names);
        }
    }

    fn put(&mut self, what: What, look: &Look) {
        if self.line.is_empty() {
            self.align = look.align;
        }
        let names = self.names.drain(..).map(|name| Piece { what: What::Name(name), style: Style::default(), link: None });
        self.line.extend(names);
        self.line.push(Piece { what, style: look.style, link: look.link.clone() });
    }

    /// Ends of lines and rooms that follow each other are one room.
    fn text(&mut self, text: &str, look: &Look) {
        if look.is_kept {
            self.is_line_kept |= !(look.style.has(Style::CODE) || text.trim().is_empty() && text.contains('\n'));
            let mut lines = text.split('\n');
            if let Some(first) = lines.next().filter(|first| !first.is_empty()) {
                self.put(What::Text(first.to_owned()), look);
            }
            for line in lines {
                self.put(What::Break, look);
                if !line.is_empty() {
                    self.put(What::Text(line.to_owned()), look);
                }
            }
            return;
        }
        let mut is_open = match self.line.iter().rev().find(|piece| !matches!(piece.what, What::Name(_))).map(|piece| &piece.what)
        {
            None | Some(What::Break) => true,
            Some(What::Text(before)) => before.ends_with(' '),
            _ => false,
        };
        let mut out = String::with_capacity(text.len());
        for sign in text.chars() {
            let is_room = matches!(sign, ' ' | '\t' | '\n' | '\r' | '\u{C}');
            if !is_room {
                out.push(sign);
            } else if !is_open {
                out.push(' ');
            }
            is_open = is_room;
        }
        // Words that are shown only where a line can break.
        out.retain(|sign| sign != '\u{AD}' && sign != '\u{200B}');
        if !out.is_empty() {
            self.put(What::Text(out), look);
        }
    }

    fn element(&mut self, element: &Element, outer: &Look) {
        let says = self.sheet.says(element);
        if is_hidden(&says) || element.attributes.iter().any(|(name, _)| name == "hidden") {
            return;
        }
        if holds_notes(element) && !self.notes.is_empty() || element.get("id").is_some_and(|id| self.notes.contains_key(id)) {
            return;
        }
        let mut look = outer.clone();
        let name = element.name.as_str();
        let is_block = crate::html::is_block(name) || ["tr", "td", "th", "caption"].contains(&name);
        if let Some(align) = element.get("align").filter(|_| is_block).and_then(align_of) {
            look.align = align;
        }
        if name == "center" {
            look.align = Align::Middle;
        }
        for place in [element.get("id"), element.get("name").filter(|_| name == "a")].into_iter().flatten() {
            let place = (self.prefix)(&format!("#{place}"));
            self.names.push(place.trim_start_matches('#').into());
        }
        match name {
            "head" | "script" | "style" | "template" | "title" | "select" | "textarea" | "button" | "datalist" => return,
            "svg" if let Some(picture) = only_picture(element) => return self.picture(picture, &look),
            "svg" | "video" | "audio" | "canvas" | "object" | "embed" | "iframe" => return self.document.lose(DRAWINGS),
            "br" => return self.put(What::Break, &look),
            "img" | "image" => return self.picture(element, &look),
            "hr" => {
                self.end_line();
                return self.blocks.push(Block::Rule);
            }
            "a" if self.link(element, &mut look) => return,
            _ => {}
        }
        if let Some(style) = style_of(name) {
            look.style = look.style | style;
        }
        look.read(&says);
        match name {
            "q" => {
                self.text("“", &look);
                self.nodes(element, &look);
                self.text("”", &look);
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => self.heading(element, name.as_bytes()[1] - b'0', &look),
            "ul" | "ol" | "menu" | "dir" => self.list(element, &look),
            "table" => self.table(element, &look),
            "pre" => self.code(element),
            "blockquote" => {
                self.end_line();
                let blocks = self.inside(element, &look);
                if !blocks.is_empty() {
                    self.blocks.push(Block::Quote(blocks));
                }
            }
            "dt" => {
                look.style = look.style | Style::BOLD;
                self.apart(element, &look);
            }
            _ if is_block => self.apart(element, &look),
            _ => self.nodes(element, &look),
        }
    }

    fn apart(&mut self, element: &Element, look: &Look) {
        self.end_line();
        self.nodes(element, look);
        self.end_line();
    }

    /// Gives the letters a link, or puts a note there and tells that the element is done.
    fn link(&mut self, element: &Element, look: &mut Look) -> bool {
        let Some(address) = element.get("href").map(str::trim) else { return false };
        if let Some(&note) = address.strip_prefix('#').and_then(|name| self.notes.get(name)) {
            // Its number is often raised by an element around it.
            let mut look = look.clone();
            look.style = look.style.without(Style::RAISED | Style::UNDER);
            self.put(What::Note(note), &look);
            return true;
        }
        if is_of(element, &["doc-backlink", "footnote-back", "data-footnote-backref"]) || element.text().trim() == "↩" {
            return true;
        }
        let is_script = address.get(..11).is_some_and(|start| start.eq_ignore_ascii_case("javascript:"));
        look.link = Some((self.prefix)(address)).filter(|address| !address.is_empty() && &**address != "#" && !is_script);
        false
    }

    fn heading(&mut self, element: &Element, level: u8, look: &Look) {
        self.end_line();
        // A heading is bold by itself.
        let mut look = look.clone();
        look.style = look.style.without(Style::BOLD);
        for block in self.inside(element, &look) {
            self.blocks.push(match block {
                Block::Paragraph { mut words, align } => {
                    let is_all_bold =
                        words.iter().all(|piece| piece.style.has(Style::BOLD) || !matches!(piece.what, What::Text(_)));
                    if is_all_bold {
                        words.iter_mut().for_each(|piece| piece.style.set(Style::BOLD, false));
                    }
                    Block::Heading { level, words, align }
                }
                other => other,
            });
        }
    }

    fn code(&mut self, element: &Element) {
        fn collect(element: &Element, out: &mut String) {
            for node in &element.nodes {
                match node {
                    Node::Text(text) => *out += text,
                    Node::Element(child) if child.name == "br" => out.push('\n'),
                    Node::Element(child) => collect(child, out),
                }
            }
        }
        self.end_line();
        let mut text = String::new();
        collect(element, &mut text);
        // The first end of a line only sets the text apart from its element, and so does the last.
        let is_apart = matches!(element.nodes.first(), Some(Node::Text(first)) if first.starts_with('\n'));
        let text = text.replace("\r\n", "\n");
        let text = text.strip_suffix('\n').unwrap_or(&text);
        let class = |element: &Element| {
            let classes = element.get("class").unwrap_or_default().to_owned();
            classes
                .split(' ')
                .find_map(|class| class.strip_prefix("language-").or(class.strip_prefix("lang-")).map(str::to_owned))
        };
        let language = class(element).or_else(|| element.children().find_map(class)).unwrap_or_default();
        self.blocks.push(Block::Code { language, text: text[usize::from(is_apart && !text.is_empty())..].to_owned() });
    }

    fn list(&mut self, element: &Element, look: &Look) {
        self.end_line();
        let mut list = List { first: 1, is_tight: true, ..List::default() };
        if element.name == "ol" {
            let kind = element.get("type").map(str::to_owned).or_else(|| value_of(&self.sheet.says(element), "list-style-type"));
            list.marker = match kind.as_deref() {
                Some("a" | "lower-alpha" | "lower-latin") => Marker::SmallLetter,
                Some("A" | "upper-alpha" | "upper-latin") => Marker::LargeLetter,
                Some("i" | "lower-roman") => Marker::SmallRoman,
                Some("I" | "upper-roman") => Marker::LargeRoman,
                _ => Marker::Number,
            };
            list.first = element.get("start").and_then(|first| first.trim().parse().ok()).unwrap_or(1);
        }
        let mut look = look.clone();
        look.align = Align::Usual;
        for node in &element.nodes {
            match node {
                Node::Element(child) if child.name == "li" => {
                    let is_done = task(child);
                    let has_paragraphs = child.children().any(|inner| inner.name == "p");
                    let mut blocks = self.inside(child, &look);
                    let is_done = is_done.or_else(|| signed(&mut blocks));
                    list.is_tight &= !has_paragraphs;
                    list.items.push(Item { is_done, blocks });
                }
                // Some pages put a list between the items, and not into one of them.
                Node::Element(child) if !child.nodes.is_empty() => {
                    let blocks = self.inside(&Element { nodes: vec![node.clone()], ..Element::default() }, &look);
                    if list.items.is_empty() {
                        list.items.push(Item::default());
                    }
                    list.items.iter_mut().last().into_iter().for_each(|item| item.blocks.extend(blocks.clone()));
                }
                _ => {}
            }
        }
        if !list.items.is_empty() {
            self.blocks.push(Block::List(list));
        }
    }

    fn table(&mut self, element: &Element, look: &Look) {
        self.end_line();
        let mut look = look.clone();
        look.align = Align::Usual;
        let mut table = Table::default();
        let (mut rows, mut heads, mut feet) = (Vec::new(), 0, Vec::new());
        for part in element.children() {
            match part.name.as_str() {
                "caption" => {
                    let blocks = self.inside(part, &look);
                    table.title = blocks
                        .iter()
                        .find(|block| !block.words().is_empty())
                        .map(|block| block.words().to_vec())
                        .unwrap_or_default();
                }
                "thead" => {
                    rows.splice(heads..heads, part.children().filter(|row| row.name == "tr"));
                    heads = rows.len();
                }
                "tbody" => rows.extend(part.children().filter(|row| row.name == "tr")),
                "tfoot" => feet.extend(part.children().filter(|row| row.name == "tr")),
                "tr" => rows.push(part),
                _ => {}
            }
        }
        rows.extend(feet);
        let is_field = |field: &&Element| ["td", "th"].contains(&field.name.as_str());
        let is_head =
            |row: &&Element| row.children().any(|field| field.name == "th") && !row.children().any(|field| field.name == "td");
        table.heads = if heads > 0 { heads } else { rows.iter().copied().take_while(is_head).count() };
        if table.heads == rows.len() && heads == 0 {
            table.heads = 0;
        }
        let fields: Vec<&Element> = rows.iter().flat_map(|row| row.children().filter(is_field)).collect();
        let is_layout = fields.len() == 1 || ["presentation", "none"].contains(&element.get("role").unwrap_or_default());
        if is_layout {
            for field in fields {
                let blocks = self.inside(field, &look);
                self.blocks.extend(blocks);
            }
            return;
        }
        for row in &rows {
            let mut of_row = look.clone();
            of_row.align = row.get("align").and_then(align_of).unwrap_or_default();
            of_row.read(&self.sheet.says(row));
            let fields = row.children().filter(is_field).map(|field| self.field(field, &of_row)).collect();
            table.rows.push(fields);
        }
        table.rows.retain(|row| !row.is_empty());
        table.heads = table.heads.min(table.rows.len());
        if !table.rows.is_empty() {
            self.blocks.push(Block::Table(table));
        }
    }

    fn field(&mut self, element: &Element, outer: &Look) -> Field {
        const MOST: usize = 1000;
        let mut look = outer.clone();
        look.align = element.get("align").and_then(align_of).unwrap_or(outer.align);
        look.read(&self.sheet.says(element));
        if element.name == "th" {
            look.style = look.style.without(Style::BOLD);
        }
        let align = std::mem::take(&mut look.align);
        let count = |name: &str| element.get(name).and_then(|count| count.trim().parse().ok()).unwrap_or(1).clamp(1, MOST);
        Field { blocks: self.inside(element, &look), align, across: count("colspan"), down: count("rowspan") }
    }

    fn picture(&mut self, element: &Element, look: &Look) {
        let address = element.get("src").filter(|address| !address.trim().is_empty());
        let Some(address) = address.or(element.get("data-src")).or(element.get("href")).map(str::trim) else { return };
        let words = element.get("alt").unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
        let says = self.sheet.says(element);
        let side = |name: &str| value_of(&says, name).as_deref().and_then(dots).or(element.get(name).and_then(dots));
        let size = (side("width"), side("height"));
        // Pages count their readers with pictures of one dot.
        if size == (Some(1.0), Some(1.0)) {
            return;
        }
        let source = match self.known.get(address) {
            Some(&at) => Source::Inside(at),
            None => match (self.find)(address) {
                Some(picture) => {
                    self.known.insert(address.to_owned(), self.document.pictures.len());
                    self.document.pictures.push(picture);
                    Source::Inside(self.document.pictures.len() - 1)
                }
                None => Source::Address(address.into()),
            },
        };
        self.put(What::Picture(Shown { source, words, size }), look);
    }
}

/// Covers of books are often one picture in the frame of a drawing.
fn only_picture(drawing: &Element) -> Option<&Element> {
    let mut children = drawing.children().filter(|child| !matches!(child.local(), "title" | "desc" | "metadata" | "defs"));
    let (only, None) = (children.next()?, children.next()) else { return None };
    match only.local() {
        "image" => Some(only),
        "g" | "a" => only_picture(only),
        _ => None,
    }
}

/// Whether the item is a task, and done.
fn task(item: &Element) -> Option<bool> {
    let is_box = |element: &&Element| {
        element.name == "input" && element.get("type").is_some_and(|kind| kind.eq_ignore_ascii_case("checkbox"))
    };
    let inner = item.children().find(|child| ["p", "label"].contains(&child.name.as_str()));
    let mark = item.children().find(is_box).or_else(|| inner?.children().find(is_box))?;
    Some(mark.attributes.iter().any(|(name, _)| name == "checked"))
}

/// Books and some pages have a sign in the text in place of a box. It is taken out of the text.
fn signed(blocks: &mut [Block]) -> Option<bool> {
    let Some(Block::Paragraph { words, .. }) = blocks.first_mut() else { return None };
    let Some(Piece { what: What::Text(text), .. }) = words.first_mut() else { return None };
    let (is_done, rest) = match text.chars().next()? {
        '☐' => (false, &text['☐'.len_utf8()..]),
        '☑' | '☒' => (true, &text['☑'.len_utf8()..]),
        _ => return None,
    };
    *text = rest.trim_start().to_owned();
    if text.is_empty() {
        words.remove(0);
    }
    Some(is_done)
}

fn style_of(name: &str) -> Option<Style> {
    Some(match name {
        "b" | "strong" => Style::BOLD,
        "i" | "em" | "cite" | "var" | "dfn" => Style::ITALIC,
        "u" | "ins" => Style::UNDER,
        "s" | "strike" | "del" => Style::STRUCK,
        "code" | "kbd" | "samp" | "tt" => Style::CODE,
        "mark" => Style::MARKED,
        "sup" => Style::RAISED,
        "sub" => Style::LOWERED,
        _ => return None,
    })
}
