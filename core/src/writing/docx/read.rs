//! Reads documents of Word: what they say, and not how their pages look.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::super::lines::{
    CONTENTS, Line, Mark, Role, field_of, is_all_code, is_mono, link_of_field, settle_heads, stacked, unframed,
};
use super::super::picture::Album;
use super::super::{Align, Block, Document, Field, Marker, Piece, Shown, Source, Style, Table, What, Words, indented, plain};
use crate::error::Result;
use crate::parts::{Parts, Tie};
use crate::xml::{Element, Node};

const EDGES: &str = "headers, footers and page numbers are not in it";
const DRAWINGS: &str = "drawings, charts and films are not in it";
const FORMULAS: &str = "mathematical formulas are in it as plain text";
const HIDDEN: &str = "hidden text is not in it";
const COMMENTS: &str = "the comments are not in it";
const MARKS: &str = "changes that were marked are in it as if accepted";
const STRANGE: &str = "pictures of a kind that only some programs can show are not in it";
const CUT: &str = "pictures that were cropped are in it whole";

/// What a style says, with all that it takes from others.
#[derive(Clone, Default)]
struct Look {
    name: String,
    style: Style,
    level: Option<u8>,
    number: Option<(String, usize)>,
    align: Option<String>,
    indent: Option<i32>,
    is_hidden: bool,
}

/// One level of a list.
#[derive(Clone)]
struct Level {
    kind: String,
    text: String,
    first: u32,
    indent: Option<i32>,
}

type Levels = Vec<Option<Level>>;

#[derive(Default)]
struct Numbers {
    /// Of a list: whose levels it has, those of its own, and where some of them begin anew.
    lists: HashMap<String, (String, Levels, HashMap<usize, u32>)>,
    kinds: HashMap<String, Levels>,
    /// How far each has counted, and which lists have begun again already.
    counts: HashMap<String, [Option<u32>; 9]>,
    begun: HashSet<String>,
}

/// A piece of the document that is counted by the program: only what it showed last is taken.
struct Counted {
    says: String,
    is_result: bool,
    link: Option<Rc<str>>,
}

struct Reader<'a> {
    parts: &'a Parts,
    looks: HashMap<String, Look>,
    usual: String,
    numbers: Numbers,
    ties: HashMap<String, Tie>,
    /// The notes of the document by their kind and number, and where they stand in the new one.
    notes: HashMap<(bool, String), usize>,
    /// The notes behind the names of places around their marks.
    noted: HashMap<String, usize>,
    open_places: HashMap<String, String>,
    counted: Vec<Counted>,
    album: Album,
    /// What stands in boxes beside the paragraph that is read.
    boxes: Vec<Line>,
    document: Document,
}

pub fn read(bytes: Vec<u8>) -> Result<Document> {
    let parts = Parts::open(bytes)?;
    let main = parts.main("word/document.xml")?;
    let ties = parts.ties(&main)?;
    let part = |kind: &str| ties.iter().find(|tie| tie.kind == kind && !tie.is_outside).map(|tie| tie.target.clone());
    let element = |kind: &str| part(kind).filter(|name| parts.has(name)).map(|name| parts.element(&name)).transpose();
    let styles = element("styles")?.unwrap_or_default();
    let mut reader = Reader {
        parts: &parts,
        looks: looks(&styles),
        usual: String::new(),
        numbers: numbers(&element("numbering")?.unwrap_or_default()),
        ties: HashMap::new(),
        notes: HashMap::new(),
        noted: HashMap::new(),
        open_places: HashMap::new(),
        counted: Vec::new(),
        album: Album::default(),
        boxes: Vec::new(),
        document: Document::default(),
    };
    let is_usual = |style: &&Element| style.get("type") == Some("paragraph") && is_on(style.get("default"));
    let usual = styles.children().filter(|child| child.is("style")).find(is_usual);
    reader.usual = usual.and_then(|style| style.get("styleId")).unwrap_or_default().to_owned();
    reader.about(&styles);

    for (is_end, kind) in [(false, "footnotes"), (true, "endnotes")] {
        let Some(name) = part(kind).filter(|name| parts.has(name)) else { continue };
        reader.ties = parts.ties(&name)?.into_iter().map(|tie| (tie.id.clone(), tie)).collect();
        for note in parts.element(&name)?.children().filter(|note| note.get("type").is_none_or(|kind| kind == "normal")) {
            let blocks = reader.inside(note);
            reader.notes.insert((is_end, note.get("id").unwrap_or_default().to_owned()), reader.document.notes.len());
            reader.document.notes.push(blocks);
        }
    }
    if part("comments").is_some() {
        reader.document.lose(COMMENTS);
    }
    let body = parts.element(&main)?;
    if ties.iter().any(|tie| ["header", "footer"].contains(&tie.kind.as_str()) && reader.has_words(&tie.target)) {
        reader.document.lose(EDGES);
    }
    reader.ties = ties.into_iter().map(|tie| (tie.id.clone(), tie)).collect();
    reader.counted.clear();
    let blocks = body.child("body").map(|body| reader.inside(body)).unwrap_or_default();
    reader.document.blocks = blocks;
    reader.document.settle();
    Ok(reader.document)
}

fn is_on(value: Option<&str>) -> bool {
    value.is_some_and(|value| !["0", "false", "off", "none"].contains(&value))
}

/// Whether an element that stands for yes is there and says so.
fn told(element: &Element, name: &str) -> Option<bool> {
    element.child(name).map(|child| child.get("val").is_none_or(|value| is_on(Some(value))))
}

fn looks(styles: &Element) -> HashMap<String, Look> {
    let all: HashMap<&str, &Element> =
        styles.children().filter(|child| child.is("style")).filter_map(|style| Some((style.get("styleId")?, style))).collect();
    let mut out = HashMap::new();
    for (&id, &style) in &all {
        let mut line = vec![style];
        while let Some(&base) = line[line.len() - 1].value("basedOn").and_then(|base| all.get(base)) {
            // Styles that are made of each other are a mistake of the file.
            if line.len() > all.len() {
                break;
            }
            line.push(base);
        }
        let mut look = Look::default();
        for style in line.into_iter().rev() {
            if let Some(about) = style.child("rPr") {
                look.letters(about);
            }
            if let Some(about) = style.child("pPr") {
                look.place(about);
            }
        }
        look.name = style.value("name").unwrap_or(id).to_lowercase();
        if let Some(level) = look.name.strip_prefix("heading ").and_then(|level| level.trim().parse::<u8>().ok()) {
            look.level = Some(level).filter(|level| (1..=9).contains(level)).map(|level| level.min(6));
        } else if look.name == "title" {
            look.level = Some(1);
        }
        out.insert(id.to_owned(), look);
    }
    out
}

impl Look {
    /// What is said of the letters.
    fn letters(&mut self, about: &Element) {
        for (name, style) in [("b", Style::BOLD), ("i", Style::ITALIC), ("strike", Style::STRUCK), ("dstrike", Style::STRUCK)] {
            if let Some(is_on) = told(about, name) {
                self.style.set(style, is_on);
            }
        }
        if let Some(line) = about.value("u") {
            self.style.set(Style::UNDER, line != "none");
        }
        if let Some(colour) = about.value("highlight") {
            self.style.set(Style::MARKED, colour != "none");
        }
        if let Some(place) = about.value("vertAlign") {
            self.style.set(Style::RAISED, place == "superscript");
            self.style.set(Style::LOWERED, place == "subscript");
        }
        if let Some(font) = about.child("rFonts").and_then(|fonts| fonts.get("ascii").or(fonts.get("hAnsi"))) {
            self.style.set(Style::CODE, is_mono(font));
        }
        if let Some(is_hidden) = told(about, "vanish") {
            self.is_hidden = is_hidden;
        }
    }

    /// What is said of the paragraph.
    fn place(&mut self, about: &Element) {
        if let Some(level) = about.value("outlineLvl").and_then(|level| level.parse::<u8>().ok()) {
            self.level = (level < 9).then(|| (level + 1).min(6));
        }
        if let Some(number) = about.child("numPr") {
            let known = self.number.take().unwrap_or_default();
            let level = number.value("ilvl").and_then(|level| level.parse().ok()).unwrap_or(known.1);
            let list = number.value("numId").map_or(known.0, str::to_owned);
            self.number = Some((list, level)).filter(|(list, _)| !list.is_empty());
        }
        if let Some(side) = about.value("jc") {
            self.align = Some(side.to_owned());
        }
        if let Some(indent) = indent_of(about) {
            self.indent = Some(indent);
        }
    }
}

fn indent_of(about: &Element) -> Option<i32> {
    let indent = about.child("ind")?;
    indent.get("left").or(indent.get("start"))?.parse().ok()
}

fn level(element: &Element) -> Level {
    Level {
        kind: element.value("numFmt").unwrap_or("decimal").to_owned(),
        text: element.value("lvlText").unwrap_or_default().to_owned(),
        first: element.value("start").and_then(|first| first.parse().ok()).unwrap_or(1),
        indent: element.child("pPr").and_then(indent_of),
    }
}

fn numbers(element: &Element) -> Numbers {
    let place = |level: &Element| level.get("ilvl")?.parse::<usize>().ok().filter(|&at| at < 9);
    let mut out = Numbers::default();
    for child in element.children() {
        if child.is("abstractNum") {
            let mut levels = vec![None; 9];
            for one in child.children().filter(|child| child.is("lvl")) {
                if let Some(at) = place(one) {
                    levels[at] = Some(level(one));
                }
            }
            out.kinds.insert(child.get("abstractNumId").unwrap_or_default().to_owned(), levels);
        } else if child.is("num") {
            let (mut own, mut firsts) = (vec![None; 9], HashMap::new());
            for other in child.children().filter(|child| child.is("lvlOverride")) {
                let Some(at) = place(other) else { continue };
                own[at] = other.child("lvl").map(level);
                if let Some(first) = other.value("startOverride").and_then(|first| first.parse().ok()) {
                    firsts.insert(at, first);
                }
            }
            let kind = child.value("abstractNumId").unwrap_or_default().to_owned();
            out.lists.insert(child.get("numId").unwrap_or_default().to_owned(), (kind, own, firsts));
        }
    }
    out
}

impl Numbers {
    fn level(&self, list: &str, at: usize) -> Option<&Level> {
        let (kind, own, _) = self.lists.get(list)?;
        own.get(at)?.as_ref().or(self.kinds.get(kind)?.get(at)?.as_ref())
    }

    /// Counts one further, and tells the number.
    fn count(&mut self, list: &str, at: usize) -> Option<u32> {
        let first = self.level(list, at)?.first;
        let (kind, _, firsts) = self.lists.get(list)?;
        let counts = self.counts.entry(kind.clone()).or_default();
        if self.begun.insert(list.to_owned()) {
            for (&at, &first) in firsts {
                counts[at] = first.checked_sub(1).or(None);
            }
        }
        let number = counts[at].map_or(first, |number| number.saturating_add(1));
        counts[at] = Some(number);
        counts[at + 1..].fill(None);
        Some(number)
    }

    /// The number of a heading as it is shown, such as `2.1`.
    fn shown(&self, list: &str, at: usize) -> Option<String> {
        let level = self.level(list, at).filter(|level| !["bullet", "none"].contains(&level.kind.as_str()))?;
        let counts = self.counts.get(&self.lists.get(list)?.0)?;
        let mut out = level.text.clone();
        for (at, count) in counts.iter().enumerate() {
            let name = format!("%{}", at + 1);
            if out.contains(&name) {
                let other = self.level(list, at)?;
                out = out.replace(&name, &marker_of(&other.kind).shown(count.unwrap_or(other.first)));
            }
        }
        Some(out).filter(|shown| !shown.trim().is_empty())
    }
}

fn marker_of(kind: &str) -> Marker {
    match kind {
        "bullet" | "none" => Marker::Dot,
        "lowerLetter" => Marker::SmallLetter,
        "upperLetter" => Marker::LargeLetter,
        "lowerRoman" => Marker::SmallRoman,
        "upperRoman" => Marker::LargeRoman,
        _ => Marker::Number,
    }
}

impl Reader<'_> {
    /// What the document says of itself.
    fn about(&mut self, styles: &Element) {
        [self.document.title, self.document.author, self.document.language] = self.parts.about();
        let usual = styles.find("rPrDefault").and_then(|usual| usual.find("lang")).and_then(|lang| lang.get("val"));
        if self.document.language.is_empty() {
            self.document.language = usual.unwrap_or_default().to_owned();
        }
    }

    fn has_words(&self, part: &str) -> bool {
        self.parts.element(part).is_ok_and(|part| !part.text().trim().is_empty())
    }

    /// The blocks in a part of the document that stands for itself.
    fn inside(&mut self, element: &Element) -> Vec<Block> {
        let mut lines = Vec::new();
        self.lines(element, &mut lines);
        stacked(lines)
    }

    fn lines(&mut self, element: &Element, out: &mut Vec<Line>) {
        for child in element.children() {
            match child.local() {
                "p" => self.paragraph(child, out),
                "tbl" => self.table(child, out),
                "sdt" => {
                    let is_contents =
                        child.find("docPartGallery").is_some_and(|name| name.get("val") == Some("Table of Contents"));
                    if is_contents {
                        self.document.lose(CONTENTS);
                    } else if let Some(content) = child.child("sdtContent") {
                        self.lines(content, out);
                    }
                }
                "ins" | "moveTo" | "customXml" | "smartTag" => self.lines(child, out),
                "bookmarkStart" | "bookmarkEnd" => {
                    let mut words = Words::new();
                    self.place(child, &mut words);
                    if !words.is_empty() {
                        out.push(Line::of(Block::paragraph(words)));
                    }
                }
                "AlternateContent" => {
                    if let Some(chosen) = child.child("Choice").or(child.child("Fallback")) {
                        self.lines(chosen, out);
                    }
                }
                _ => {}
            }
        }
    }

    fn paragraph(&mut self, element: &Element, out: &mut Vec<Line>) {
        let none = Element::default();
        let about = element.child("pPr").unwrap_or(&none);
        let id = about.value("pStyle").unwrap_or(&self.usual);
        let mut look = self.looks.get(id).cloned().unwrap_or_default();
        let is_title = look.name == "title";
        let code_name = ["html preformatted", "source code", "code", "plain text code", "preformatted text"];
        let is_code = code_name.contains(&look.name.as_str());
        let is_caption = look.name == "caption";
        let is_quote = ["quote", "intense quote", "block text", "quotations"].contains(&look.name.as_str());
        look.place(about);
        if look.name.starts_with("toc ") {
            self.document.lose(CONTENTS);
            // The end of what is counted can stand in it.
            self.runs(element, Style::default(), None, &mut Words::new());
            return;
        }
        // The letters of a heading are bold by themselves.
        let letters = if look.level.is_some() || is_code || is_caption { Style::default() } else { look.style };
        let mut words = Words::new();
        self.runs(element, letters, None, &mut words);
        let words = if is_code { words } else { indented(words) };
        let boxes = std::mem::take(&mut self.boxes);
        let mark = self.mark(&look);
        let is_empty = !words.iter().any(|piece| !matches!(piece.what, What::Name(_)));
        if is_empty {
            let is_line = about.child("pBdr").is_some_and(|edges| edges.child("bottom").or(edges.child("top")).is_some());
            if is_line {
                out.push(Line::of(Block::Rule));
            } else if !words.is_empty() {
                out.push(Line::of(Block::paragraph(words)));
            } else if is_code {
                out.push(Line { role: Role::Code, ..Line::of(Block::paragraph(words)) });
            }
            out.extend(boxes);
            return;
        }
        if is_title && self.document.title.is_empty() {
            self.document.title = plain(&words).replace('\n', " ");
        }
        let is_turned = told(about, "bidi").unwrap_or(false);
        let align = align_of(look.align.as_deref(), is_turned);
        let numbered = look.level.and(look.number.clone()).and_then(|(list, at)| self.numbers.shown(&list, at.min(8)));
        let block = match look.level {
            Some(level) => {
                let mut words = words;
                if let Some(number) = numbered {
                    words.insert(0, Piece::text(format!("{number} "), Style::default()));
                }
                Block::Heading { level, words, align }
            }
            None => Block::Paragraph { words, align },
        };
        let role = match &block {
            _ if is_code => Role::Code,
            _ if is_quote => Role::Quote,
            _ if look.name == "quote list" => Role::QuotedList,
            _ if is_caption => Role::Caption,
            Block::Paragraph { words, .. } if mark.is_none() && is_all_code(words) => Role::MaybeCode,
            _ => Role::Usual,
        };
        let by_list = look.number.as_ref().and_then(|(list, at)| self.numbers.level(list, *at)?.indent);
        let indent = indent_of(about).or(by_list).or(look.indent).unwrap_or(0);
        let is_loose = told(about, "contextualSpacing") == Some(false);
        let mark = mark.filter(|_| look.level.is_none());
        out.push(Line { block, mark, indent, role, is_loose });
        out.extend(boxes);
    }

    /// Where the paragraph stands in its list. Counts further, whether it has words or not.
    fn mark(&mut self, look: &Look) -> Option<Mark> {
        let (list, at) = look.number.as_ref()?;
        let at = (*at).min(8);
        let number = self.numbers.count(list, at)?;
        let level = self.numbers.level(list, at)?;
        if level.kind == "none" && level.text.is_empty() {
            return None;
        }
        let is_done = match level.text.as_str() {
            "☐" | "□" => Some(false),
            "☑" | "☒" | "✓" => Some(true),
            _ => None,
        };
        let marker = marker_of(&level.kind);
        let list = list.parse().unwrap_or_default();
        Some(Mark { list, level: at, marker, number: if marker == Marker::Dot { 1 } else { number }, is_done })
    }

    fn runs(&mut self, element: &Element, style: Style, link: Option<&Rc<str>>, out: &mut Words) {
        for child in element.children() {
            match child.local() {
                "r" => self.run(child, style, link, out),
                "hyperlink" => {
                    let outside = child.get("id").and_then(|id| self.ties.get(id)).map(|tie| tie.target.clone());
                    let address = match (outside, child.get("anchor")) {
                        (Some(address), Some(name)) if !address.contains('#') => Some(format!("{address}#{name}")),
                        (Some(address), _) => Some(address),
                        (None, name) => name.map(|name| format!("#{name}")),
                    };
                    let address: Option<Rc<str>> = address.map(Into::into);
                    self.runs(child, style, address.as_ref().or(link), out);
                }
                "ins" | "moveTo" => {
                    self.document.lose(MARKS);
                    self.runs(child, style, link, out);
                }
                "del" | "moveFrom" => self.document.lose(MARKS),
                "smartTag" | "customXml" | "sdtContent" | "dir" | "bdo" => self.runs(child, style, link, out),
                "sdt" => {
                    if let Some(content) = child.child("sdtContent") {
                        self.runs(content, style, link, out);
                    }
                }
                "fldSimple" => {
                    self.counted.push(counted(child.get("instr").unwrap_or_default(), true));
                    self.runs(child, style, link, out);
                    self.end_counted(out);
                }
                "bookmarkStart" | "bookmarkEnd" => self.place(child, out),
                "oMath" | "oMathPara" => {
                    self.document.lose(FORMULAS);
                    out.push(Piece { link: link.cloned(), ..Piece::text(formula(child), style) });
                }
                "AlternateContent" => self.either(child, style, link, out),
                _ => {}
            }
        }
    }

    fn place(&mut self, element: &Element, out: &mut Words) {
        let id = element.get("id").unwrap_or_default().to_owned();
        if element.is("bookmarkEnd") {
            self.open_places.remove(&id);
            return;
        }
        let Some(name) = element.get("name").filter(|name| *name != "_GoBack") else { return };
        self.open_places.insert(id, name.to_owned());
        out.push(Piece { what: What::Name(name.into()), style: Style::default(), link: None });
    }

    /// What newer programs show, and if that is nothing to us, what the older ones do.
    fn either(&mut self, element: &Element, style: Style, link: Option<&Rc<str>>, out: &mut Words) {
        let (before, boxes) = (out.len(), self.boxes.len());
        for choice in element.children() {
            let losses = self.document.losses.len();
            self.run(choice, style, link, out);
            if out.len() > before || self.boxes.len() > boxes {
                return;
            }
            if choice.is("Choice") {
                self.document.losses.truncate(losses);
            }
        }
    }

    fn is_shown(&self) -> bool {
        self.counted.iter().all(|counted| counted.is_result && !counted.says.trim_start().starts_with("TOC"))
    }

    fn put(&mut self, what: What, style: Style, link: Option<&Rc<str>>, out: &mut Words) {
        if self.is_shown() {
            let link = link.or(self.counted.iter().rev().find_map(|counted| counted.link.as_ref())).cloned();
            // Links are underlined by themselves.
            let style = if link.is_some() { style.without(Style::UNDER) } else { style };
            out.push(Piece { what, style, link });
        }
    }

    fn run(&mut self, element: &Element, outer: Style, link: Option<&Rc<str>>, out: &mut Words) {
        let mut look = Look { style: outer, ..Look::default() };
        if let Some(about) = element.child("rPr") {
            if let Some(own) = about.value("rStyle").and_then(|id| self.looks.get(id)) {
                look.style = look.style | own.style;
                look.is_hidden = own.is_hidden;
            }
            look.letters(about);
        }
        if look.is_hidden {
            if !element.text().trim().is_empty() {
                self.document.lose(HIDDEN);
            }
            return;
        }
        let style = look.style;
        for child in element.children() {
            match child.local() {
                "t" => self.put(What::Text(child.text()), style, link, out),
                "tab" | "ptab" => self.put(What::Text("\t".into()), style, link, out),
                "br" if ["page", "column"].contains(&child.get("type").unwrap_or_default()) => {}
                "br" | "cr" => self.put(What::Break, style, link, out),
                "noBreakHyphen" => self.put(What::Text("\u{2011}".into()), style, link, out),
                "sym" => {
                    if let Some(sign) = symbol(child) {
                        self.put(What::Text(sign.into()), style, link, out);
                    }
                }
                "fldChar" => match child.get("fldCharType").unwrap_or_default() {
                    "begin" => {
                        self.counted.push(counted("", false));
                        if let Some(is_done) = child.find("checkBox").map(is_ticked) {
                            self.counted.last_mut().into_iter().for_each(|last| last.is_result = true);
                            self.put(What::Text(if is_done { "☑" } else { "☐" }.into()), style, link, out);
                            self.counted.last_mut().into_iter().for_each(|last| last.is_result = false);
                        }
                    }
                    "separate" => {
                        if let Some(last) = self.counted.last_mut() {
                            *last = counted(&last.says, true);
                            if last.says.trim_start().starts_with("TOC") {
                                self.document.lose(CONTENTS);
                            }
                        }
                    }
                    _ => self.end_counted(out),
                },
                "instrText" => {
                    if let Some(last) = self.counted.last_mut() {
                        last.says += &child.text();
                    }
                }
                "footnoteReference" | "endnoteReference" => {
                    let id = child.get("id").unwrap_or_default().to_owned();
                    if let Some(&note) = self.notes.get(&(child.is("endnoteReference"), id)) {
                        for name in self.open_places.values() {
                            self.noted.insert(name.clone(), note);
                        }
                        self.put(What::Note(note), Style::default(), None, out);
                    }
                }
                "ruby" => {
                    if let Some(base) = child.child("rubyBase") {
                        self.runs(base, style, link, out);
                    }
                }
                "AlternateContent" => self.either(child, style, link, out),
                "drawing" | "pict" | "object" => self.drawing(child, style, link, out),
                _ => {}
            }
        }
    }

    /// Ends the innermost of the counted pieces. A second mark of a note is one that leads to the first.
    fn end_counted(&mut self, out: &mut Words) {
        let Some(last) = self.counted.pop() else { return };
        let mut words = last.says.split_whitespace();
        if words.next() == Some("NOTEREF")
            && let Some(&note) = words.next().and_then(|name| self.noted.get(name))
        {
            while matches!(out.last(), Some(Piece { what: What::Text(text), .. }) if text.trim().parse::<u32>().is_ok()) {
                out.pop();
            }
            out.push(Piece { what: What::Note(note), style: Style::default(), link: None });
        }
    }

    /// A picture, or a box with text in it.
    fn drawing(&mut self, element: &Element, style: Style, link: Option<&Rc<str>>, out: &mut Words) {
        if let Some(text) = element.find("txbxContent") {
            let mut lines = Vec::new();
            let outer = std::mem::take(&mut self.boxes);
            self.lines(text, &mut lines);
            self.boxes = outer;
            self.boxes.extend(lines);
            return;
        }
        let about = element.find("docPr");
        let own = about.and_then(|about| about.child("hlinkClick")).and_then(|link| self.ties.get(link.get("id")?));
        let link: Option<Rc<str>> = own.filter(|tie| tie.is_outside).map(|tie| tie.target.as_str().into()).or(link.cloned());
        let old = element.find("imagedata");
        let drawn = element.find("svgBlip").and_then(|blip| blip.get("embed"));
        let ids = [
            drawn,
            element.find("blip").and_then(|blip| blip.get("embed").or(blip.get("link"))),
            old.and_then(|old| old.get("id")),
        ];
        let ids: Vec<&str> = ids.into_iter().flatten().collect();
        if ids.is_empty() {
            self.document.lose(DRAWINGS);
            return;
        }
        if element.find("srcRect").is_some_and(|cut| cut.attributes.iter().any(|(_, side)| side != "0")) {
            self.document.lose(CUT);
        }
        let side = |name: &str| {
            const DOT: f64 = 9525.0;
            element.find("extent")?.get(name)?.parse::<f64>().ok().map(|side| side / DOT).filter(|side| *side >= 1.0)
        };
        let words = about.and_then(|about| about.get("descr")).or(old.and_then(|old| old.get("title"))).unwrap_or_default();
        let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
        for id in ids {
            let Some((target, is_outside)) = self.ties.get(id).map(|tie| (tie.target.clone(), tie.is_outside)) else { continue };
            let source = if is_outside {
                Some(Source::Address(target.into()))
            } else {
                self.album.place(self.parts, &target, &mut self.document).map(Source::Inside)
            };
            if let Some(source) = source {
                let shown = Shown { source, words, size: (side("cx"), side("cy")) };
                self.put(What::Picture(shown), style, link.as_ref(), out);
                return;
            }
        }
        self.document.lose(STRANGE);
    }

    fn table(&mut self, element: &Element, out: &mut Vec<Line>) {
        const MOST: usize = 1000;
        let mut table = Table::default();
        // Where the cells that reach down are, by the column they begin in.
        let mut reaching: HashMap<usize, (usize, usize)> = HashMap::new();
        let mut rows = Vec::new();
        rows_of(element, &mut rows);
        let mut are_heads = true;
        for row in &rows {
            let about = row.child("trPr");
            are_heads = are_heads && about.and_then(|about| told(about, "tblHeader")) == Some(true);
            table.heads += usize::from(are_heads);
            let count = |name: &str| about.and_then(|about| about.value(name)).and_then(|count| count.parse().ok()).unwrap_or(0);
            let mut at: usize = count("gridBefore").min(MOST);
            let mut fields: Vec<Field> = (0..at).map(|_| Field::default()).collect();
            let mut cells = Vec::new();
            cells_of(row, &mut cells);
            for cell in cells {
                let none = Element::default();
                let about = cell.child("tcPr").unwrap_or(&none);
                let across = about.value("gridSpan").and_then(|count| count.parse().ok()).unwrap_or(1).clamp(1, MOST);
                let goes_on = about.child("vMerge").is_some_and(|merge| merge.get("val") != Some("restart"));
                if let Some(&(row, place)) = reaching.get(&at).filter(|_| goes_on) {
                    table.rows[row][place].down += 1;
                } else {
                    let blocks = self.inside(cell);
                    fields.push(Field { across, ..field_of(blocks) });
                    if about.child("vMerge").is_some() {
                        reaching.insert(at, (table.rows.len(), fields.len() - 1));
                    } else {
                        reaching.remove(&at);
                    }
                }
                at += across;
            }
            table.rows.push(fields);
        }
        settle_heads(&mut table);
        if let Some(blocks) = unframed(&mut table) {
            return out.extend(blocks.into_iter().map(Line::of));
        }
        if table.rows.iter().any(|row| !row.is_empty()) {
            let indent =
                element.child("tblPr").and_then(|about| about.child("tblInd")).and_then(|indent| indent.get("w")?.parse().ok());
            if let Some(title) = out.pop_if(|line| line.role == Role::Caption).map(|line| line.block) {
                table.title = title.words().to_vec();
            }
            out.push(Line { indent: indent.unwrap_or(0), ..Line::of(Block::Table(table)) });
        }
    }
}

fn rows_of<'e>(element: &'e Element, out: &mut Vec<&'e Element>) {
    for child in element.children() {
        match child.local() {
            "tr" => out.push(child),
            "sdt" | "sdtContent" | "ins" | "customXml" => rows_of(child, out),
            _ => {}
        }
    }
}

fn cells_of<'e>(element: &'e Element, out: &mut Vec<&'e Element>) {
    for child in element.children() {
        match child.local() {
            "tc" => out.push(child),
            "sdt" | "sdtContent" | "customXml" => cells_of(child, out),
            _ => {}
        }
    }
}

fn align_of(side: Option<&str>, is_turned: bool) -> Align {
    match (side.unwrap_or_default(), is_turned) {
        ("center", _) => Align::Middle,
        ("both" | "distribute", _) => Align::Both,
        ("right", false) | ("left", true) => {
            if is_turned {
                Align::Usual
            } else {
                Align::Right
            }
        }
        ("right", true) => Align::Left,
        ("end", is_turned) => {
            if is_turned {
                Align::Left
            } else {
                Align::Right
            }
        }
        _ => Align::Usual,
    }
}

fn is_ticked(element: &Element) -> bool {
    told(element, "checked").or(told(element, "default")).unwrap_or(false)
}

/// What a counted piece says of itself, and the address if it is a link.
fn counted(says: &str, is_result: bool) -> Counted {
    Counted { says: says.to_owned(), is_result, link: link_of_field(says) }
}

/// Signs of the fonts that have pictures for letters.
fn symbol(element: &Element) -> Option<char> {
    let code = u32::from_str_radix(element.get("char")?, 16).ok()?;
    let is_wingdings = element.get("font").is_some_and(|font| font.starts_with("Wingdings"));
    let own = code & 0xFF;
    match own {
        _ if !(0xF000..=0xF0FF).contains(&code) => char::from_u32(code),
        0xFC if is_wingdings => Some('✓'),
        0xFB if is_wingdings => Some('✗'),
        0xFE if is_wingdings => Some('☑'),
        0xFD if is_wingdings => Some('☒'),
        0xA8 | 0x6F if is_wingdings => Some('☐'),
        0xE0 if is_wingdings => Some('→'),
        0xDF if is_wingdings => Some('←'),
        0x4A if is_wingdings => Some('☺'),
        0xA7 | 0x6C | 0x9F if is_wingdings => Some('•'),
        0xB7 => Some('•'),
        0xAE => Some('→'),
        0x20..=0x7E if !is_wingdings => char::from_u32(own),
        _ => None,
    }
}

/// A formula in one line, with the signs that are written by hand for what stands above and below.
pub fn formula(element: &Element) -> String {
    let part = |name: &str| element.child(name).map(formula).unwrap_or_default();
    let grouped = |text: String| if text.chars().count() > 1 { format!("({text})") } else { text };
    let sign = |name: &str, usual: &str| {
        let about = element.children().find(|child| child.local().ends_with("Pr"));
        about.and_then(|about| about.value(name)).unwrap_or(usual).to_owned()
    };
    match element.local() {
        "f" => format!("{}/{}", grouped(part("num")), grouped(part("den"))),
        "sSup" => format!("{}^{}", part("e"), grouped(part("sup"))),
        "sSub" => format!("{}_{}", part("e"), grouped(part("sub"))),
        "sSubSup" => format!("{}_{}^{}", part("e"), grouped(part("sub")), grouped(part("sup"))),
        "rad" => format!("{}√{}", part("deg"), grouped(part("e"))),
        "nary" => {
            let (below, above) = (part("sub"), part("sup"));
            let below = if below.is_empty() { below } else { format!("_{}", grouped(below)) };
            let above = if above.is_empty() { above } else { format!("^{}", grouped(above)) };
            format!("{}{below}{above} {}", sign("chr", "∫"), part("e"))
        }
        "d" => {
            let inner: Vec<String> = element.children().filter(|child| child.is("e")).map(formula).collect();
            format!("{}{}{}", sign("begChr", "("), inner.join(", "), sign("endChr", ")"))
        }
        "mr" => element.children().map(formula).collect::<Vec<_>>().join(" "),
        "m" => format!("[{}]", element.children().filter(|child| child.is("mr")).map(formula).collect::<Vec<_>>().join("; ")),
        "t" => element.text(),
        _ => {
            let inner = |node: &Node| if let Node::Element(child) = node { formula(child) } else { String::new() };
            element.nodes.iter().map(inner).collect()
        }
    }
}
