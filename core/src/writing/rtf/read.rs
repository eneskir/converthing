//! Reads rich text: a stream of words with a backslash that change how the next letters look, in groups that end the change.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use super::super::lines::{
    CONTENTS, Line, Mark, Role, field_of, is_all_code, is_mono, link_of_field, settle_heads, stacked, unframed,
};
use super::super::picture::Picture;
use super::super::{Align, Block, Document, Field, Marker, Piece, Shown, Source, Style, Table, What, Words, indented};
use crate::charset::Charset;
use crate::error::{Result, damaged};

const EDGES: &str = "headers, footers and page numbers are not in it";
const HIDDEN: &str = "hidden text is not in it";
const COMMENTS: &str = "the comments are not in it";
const MARKS: &str = "changes that were marked are in it as if accepted";
const DRAWINGS: &str = "drawings, charts and films are not in it";
const STRANGE: &str = "pictures of a kind that only some programs can show are not in it";

/// Where the letters go that are read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Goal {
    Text,
    Nowhere,
    Fonts,
    Styles,
    Lists,
    Links,
    Info,
    Title,
    Author,
    Picture,
    /// What a field says of itself.
    Field,
    Place,
    Edge,
    /// The sign before a line of a list, as older programs show it.
    Sign,
    /// A drawing: only a picture or a text in it is of use.
    Shape,
    /// What a drawing says of itself.
    Property,
}

/// What ends with a group.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Ends {
    #[default]
    Nothing,
    Note,
    Field,
    Shape,
    /// A text beside the others.
    Box,
}

/// What a group changes, and what its end takes back.
#[derive(Clone)]
struct State {
    goal: Goal,
    style: Style,
    font: i32,
    is_hidden: bool,
    is_deleted: bool,
    /// How many signs stand behind a letter by number for programs that do not know it.
    skipped: usize,
    link: Option<Rc<str>>,
    place: Placed,
    ends: Ends,
}

/// What is said of a paragraph.
#[derive(Clone, Default)]
struct Placed {
    align: Align,
    is_turned: bool,
    indent: i32,
    style: i32,
    level: Option<u8>,
    list: Option<i32>,
    depth: usize,
    is_cell: bool,
    has_line: bool,
    /// The sign before this line, as the file shows it to programs that count no lists.
    sign: Option<String>,
}

/// One cell as its row says it.
#[derive(Clone, Copy, Default)]
struct Edge {
    right: i32,
    is_beside: bool,
    is_below: bool,
}

/// A text that stands for itself: the document, or a note.
#[derive(Default)]
struct Flow {
    lines: Vec<Line>,
    words: Words,
    cell: Vec<Line>,
    cells: Vec<Vec<Line>>,
    rows: Vec<Row>,
    /// Texts of boxes, which follow the paragraph that they hang on.
    boxes: Vec<Line>,
}

struct Row {
    edges: Vec<Edge>,
    cells: Vec<Vec<Line>>,
    is_head: bool,
}

#[derive(Default)]
struct Tables {
    fonts: HashMap<i32, (Option<Charset>, String)>,
    /// The names of styles, and how deep a heading is.
    styles: HashMap<i32, (String, Option<u8>)>,
    /// The levels of each list by its number: its sign and where it begins.
    lists: HashMap<i32, Vec<(Option<Marker>, u32)>>,
    /// Of a list: whose levels it has, and where it begins anew.
    links: HashMap<i32, (i32, Vec<Option<u32>>)>,
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    state: State,
    outer: Vec<State>,
    /// Bytes that wait for the ones that belong to them.
    letters: Vec<u8>,
    pairs: Vec<u16>,
    text: String,
    charset: Option<Charset>,
    tables: Tables,
    number: i32,
    levels: Vec<(Option<Marker>, u32)>,
    flows: Vec<Flow>,
    edges: Vec<Edge>,
    edge: Edge,
    is_head: bool,
    is_in_row: bool,
    picture: Shot,
    /// Whether anything in a drawing was of use.
    is_shape_read: bool,
    usual_font: i32,
    /// Whether Word wrote the file, which means what it says of its fonts.
    is_exact: bool,
    counts: HashMap<(i32, usize), u32>,
    begun: HashSet<i32>,
    noted: HashMap<Rc<str>, usize>,
    document: Document,
}

#[derive(Default)]
struct Shot {
    bytes: Vec<u8>,
    half: Option<u8>,
    size: (Option<f64>, Option<f64>),
    scale: (Option<f64>, Option<f64>),
    words: String,
}

pub fn read(bytes: &[u8]) -> Result<Document> {
    let Some(begin) = bytes.windows(5).take(1000).position(|part| part == br"{\rtf") else {
        return damaged("it does not begin as rich text does");
    };
    let state = State {
        goal: Goal::Text,
        style: Style::default(),
        font: -1,
        is_hidden: false,
        is_deleted: false,
        skipped: 1,
        link: None,
        place: Placed::default(),
        ends: Ends::Nothing,
    };
    let mut reader = Reader {
        bytes,
        at: begin,
        state,
        outer: Vec::new(),
        letters: Vec::new(),
        pairs: Vec::new(),
        text: String::new(),
        charset: Charset::named("windows-1252"),
        tables: Tables::default(),
        number: 0,
        levels: Vec::new(),
        flows: vec![Flow::default()],
        edges: Vec::new(),
        edge: Edge::default(),
        is_head: false,
        is_in_row: false,
        picture: Shot::default(),
        is_shape_read: false,
        usual_font: -1,
        is_exact: bytes.windows(6).any(|part| part == br"\stshf"),
        counts: HashMap::new(),
        begun: HashSet::new(),
        noted: HashMap::new(),
        document: Document::default(),
    };
    reader.all()?;
    while reader.flows.len() > 1 {
        reader.end_note();
    }
    let blocks = reader.end_flow();
    let mut document = reader.document;
    document.blocks = blocks;
    document.settle();
    Ok(document)
}

impl Reader<'_> {
    fn all(&mut self) -> Result<()> {
        const DEEPEST: usize = 10_000;
        while let Some(&byte) = self.bytes.get(self.at) {
            self.at += 1;
            match byte {
                b'{' => {
                    self.flush();
                    if self.outer.len() > DEEPEST {
                        return damaged("its groups are too deep");
                    }
                    self.outer.push(self.state.clone());
                    self.state.ends = Ends::Nothing;
                }
                b'}' => {
                    self.end_group();
                    if self.outer.is_empty() {
                        break;
                    }
                }
                b'\\' => self.word(),
                b'\r' | b'\n' => {}
                byte if self.state.goal == Goal::Picture => self.digit(byte),
                byte => self.letter(byte),
            }
        }
        self.flush();
        Ok(())
    }

    fn digit(&mut self, byte: u8) {
        let Some(value) = char::from(byte).to_digit(16) else { return };
        match self.picture.half.take() {
            Some(high) => self.picture.bytes.push(high << 4 | value as u8),
            None => self.picture.half = Some(value as u8),
        }
    }

    fn letter(&mut self, byte: u8) {
        self.end_pairs();
        self.letters.push(byte);
    }

    /// Letters by number come in halves where they are rare.
    fn end_pairs(&mut self) {
        if !self.pairs.is_empty() {
            let text = String::from_utf16_lossy(&std::mem::take(&mut self.pairs));
            self.say(&text);
        }
    }

    fn end_letters(&mut self) {
        if !self.letters.is_empty() {
            let bytes = std::mem::take(&mut self.letters);
            let own = self.tables.fonts.get(&self.state.font).and_then(|(charset, _)| *charset);
            let charset = own.filter(|_| self.state.goal == Goal::Text).or(self.charset);
            let text = charset.map_or_else(|| String::from_utf8_lossy(&bytes).into_owned(), |charset| charset.read(&bytes).0);
            self.say(&text);
        }
    }

    fn flush(&mut self) {
        self.end_letters();
        self.end_pairs();
    }

    fn say(&mut self, text: &str) {
        match self.state.goal {
            Goal::Text if self.state.is_deleted => self.document.lose(MARKS),
            Goal::Text if self.state.is_hidden => {
                if !text.trim().is_empty() {
                    self.document.lose(HIDDEN);
                }
            }
            Goal::Text => self.put(What::Text(text.to_owned())),
            Goal::Edge => {
                if !text.trim().is_empty() {
                    self.document.lose(EDGES);
                }
            }
            Goal::Nowhere | Goal::Picture | Goal::Shape => {}
            // Each entry of these tables ends with a sign.
            Goal::Fonts | Goal::Styles => {
                self.text += text;
                while let Some((name, rest)) = self.text.split_once(';') {
                    let (name, rest) = (name.trim().to_owned(), rest.to_owned());
                    self.text = rest;
                    self.entry(name);
                }
            }
            _ => self.text += text,
        }
    }

    fn entry(&mut self, name: String) {
        if self.state.goal == Goal::Fonts {
            self.tables.fonts.entry(self.number).or_default().1 = name;
            return;
        }
        let name = name.split(',').next().unwrap_or_default().trim().to_lowercase();
        let level = name.strip_prefix("heading ").and_then(|level| level.trim().parse::<u8>().ok());
        let level = level.or(self.state.place.level).or((name == "title").then_some(1)).map(|level| level.clamp(1, 6));
        self.tables.styles.insert(self.number, (name, level));
        self.number = 0;
    }

    fn put(&mut self, what: What) {
        let is_plain = matches!(what, What::Note(_) | What::Name(_));
        let mut style = if is_plain { Style::default() } else { self.state.style };
        if self.tables.fonts.get(&self.state.font).is_some_and(|(_, name)| is_mono(name)) && !is_plain {
            style.set(Style::CODE, true);
        }
        let link = self.state.link.clone().filter(|_| !is_plain);
        if link.is_some() {
            style.set(Style::UNDER, false);
        }
        let Some(flow) = self.flows.last_mut() else { return };
        if let (What::Note(note), Some(Piece { what: What::Name(name), .. })) = (&what, flow.words.last()) {
            self.noted.insert(name.clone(), *note);
        }
        flow.words.push(Piece { what, style, link });
    }

    fn end_group(&mut self) {
        self.flush();
        let Some(outer) = self.outer.pop() else { return };
        let goal = self.state.goal;
        let text = if goal == outer.goal { None } else { Some(std::mem::take(&mut self.text)) };
        match self.state.ends {
            Ends::Note => self.end_note(),
            Ends::Shape if !self.is_shape_read => self.document.lose(DRAWINGS),
            Ends::Box => {
                let blocks = self.end_flow();
                if let Some(flow) = self.flows.last_mut() {
                    flow.boxes.extend(blocks.into_iter().map(Line::of));
                }
            }
            _ => {}
        }
        match (goal, text) {
            (Goal::Title, Some(text)) => self.document.title = text.trim().to_owned(),
            (Goal::Author, Some(text)) => self.document.author = text.trim().to_owned(),
            (Goal::Picture, Some(_)) => self.end_picture(&outer),
            (Goal::Field, Some(text)) => {
                // The group around holds what the field says and, behind it, what it shows.
                self.state = outer;
                self.begin_field(&text);
                return;
            }
            (Goal::Property, Some(text)) => {
                if let Some(words) = text.strip_prefix("wzDescription") {
                    self.picture.words = words.trim().to_owned();
                }
            }
            (Goal::Place, Some(text)) => {
                self.state = outer;
                return self.put(What::Name(text.trim().into()));
            }
            (Goal::Sign, Some(text)) => {
                self.state = outer;
                self.state.place.sign = Some(text.trim().to_owned());
                return;
            }
            _ => {}
        }
        self.state = outer;
    }

    fn begin_field(&mut self, says: &str) {
        let mut words = says.split_whitespace();
        match words.next().unwrap_or_default() {
            "TOC" => {
                self.document.lose(CONTENTS);
                self.state.goal = Goal::Nowhere;
            }
            "NOTEREF" => {
                if let Some(&note) = words.next().and_then(|name| self.noted.get(name)) {
                    self.put(What::Note(note));
                    self.state.goal = Goal::Nowhere;
                }
            }
            _ => self.state.link = link_of_field(says).or(self.state.link.take()),
        }
    }

    fn end_picture(&mut self, outer: &State) {
        let shot = std::mem::take(&mut self.picture);
        let is_wanted = matches!(outer.goal, Goal::Text | Goal::Property | Goal::Shape);
        if !is_wanted || shot.bytes.is_empty() {
            return;
        }
        let Some(picture) = Picture::of(shot.bytes) else { return self.document.lose(STRANGE) };
        let side = |goal: Option<f64>, scale: Option<f64>| goal.map(|goal| goal / 15.0 * scale.unwrap_or(100.0) / 100.0);
        let size = (side(shot.size.0, shot.scale.0), side(shot.size.1, shot.scale.1));
        self.is_shape_read = true;
        self.document.pictures.push(picture);
        let source = Source::Inside(self.document.pictures.len() - 1);
        self.put(What::Picture(Shown { source, words: shot.words, size }));
    }

    fn end_note(&mut self) {
        let blocks = self.end_flow();
        self.document.notes.push(blocks);
        let note = self.document.notes.len() - 1;
        self.put(What::Note(note));
    }

    /// The word behind a backslash, or a sign.
    fn word(&mut self) {
        let rest = &self.bytes[self.at..];
        let length = rest.iter().take_while(|byte| byte.is_ascii_alphabetic()).count();
        if length == 0 {
            let Some(&sign) = rest.first() else { return };
            self.at += 1;
            return self.sign(sign);
        }
        let name = String::from_utf8_lossy(&rest[..length]).into_owned();
        let digits = &rest[length..];
        let is_negative = digits.first() == Some(&b'-');
        let begin = usize::from(is_negative);
        let count = digits[begin..].iter().take_while(|byte| byte.is_ascii_digit()).count();
        let number = std::str::from_utf8(&digits[begin..begin + count]).ok().and_then(|digits| digits.parse::<i32>().ok());
        let number = number.map(|number| if is_negative { -number } else { number });
        self.at += length + if count > 0 { begin + count } else { 0 };
        if self.bytes.get(self.at) == Some(&b' ') {
            self.at += 1;
        }
        self.end_letters();
        if name != "u" {
            self.end_pairs();
        }
        self.control(&name, number);
    }

    fn sign(&mut self, sign: u8) {
        match sign {
            b'\'' => {
                let code = self.bytes.get(self.at..self.at + 2).and_then(|two| std::str::from_utf8(two).ok());
                if let Some(byte) = code.and_then(|code| u8::from_str_radix(code, 16).ok()) {
                    self.at += 2;
                    self.letter(byte);
                }
                return;
            }
            // The group is one that may be passed over; those that are known say so themselves.
            b'*' => {
                self.flush();
                if matches!(self.state.goal, Goal::Text | Goal::Picture) {
                    self.state.goal = Goal::Nowhere;
                }
                return;
            }
            b'\\' | b'{' | b'}' => return self.letter(sign),
            _ => self.flush(),
        }
        match sign {
            b'~' => self.say("\u{A0}"),
            b'_' => self.say("\u{2011}"),
            b'-' => self.say("\u{AD}"),
            b'\r' | b'\n' => self.end_paragraph(),
            _ => {}
        }
    }

    /// Passes over the signs that stand there for programs that do not know a letter.
    fn skip(&mut self) {
        for _ in 0..self.state.skipped {
            match self.bytes.get(self.at..) {
                Some([b'\\', b'\'', _, _, ..]) => self.at += 4,
                Some([b'{' | b'}' | b'\\', ..]) | Some([]) | None => return,
                Some(_) => self.at += 1,
            }
        }
    }

    fn control(&mut self, name: &str, number: Option<i32>) {
        let is_on = number != Some(0);
        let value = number.unwrap_or(0);
        match name {
            "u" => {
                self.pairs.push(value as u16);
                self.skip();
            }
            "uc" => self.state.skipped = value.clamp(0, 10) as usize,
            "bin" => {
                let length = (value.max(0) as usize).min(self.bytes.len() - self.at);
                if self.state.goal == Goal::Picture {
                    self.picture.bytes.extend_from_slice(&self.bytes[self.at..self.at + length]);
                }
                self.at += length;
            }
            "ansicpg" => self.charset = of_page(value).or(self.charset),
            "mac" | "pc" | "pca" => {
                self.charset = Charset::named(if name == "pca" { "cp850" } else { "windows-1252" }).or(self.charset)
            }
            "f" if self.state.goal == Goal::Fonts => self.number = value,
            "f" => self.state.font = value,
            "deff" => (self.state.font, self.usual_font) = (value, value),
            // Simple programs say 0 for every font and mean the letters of the whole file.
            "fcharset" if value == 0 && !self.is_exact => {}
            "fcharset" => self.tables.fonts.entry(self.number).or_default().0 = of_font(value),
            "s" if self.state.goal == Goal::Styles => self.number = value,
            "cs" | "ts" | "ds" if self.state.goal == Goal::Styles => self.number = -1 - value.max(0),
            "b" => self.state.style.set(Style::BOLD, is_on),
            "i" => self.state.style.set(Style::ITALIC, is_on),
            "ul" | "uld" | "uldb" | "ulw" | "uldash" | "ulwave" => self.state.style.set(Style::UNDER, is_on),
            "ulnone" => self.state.style.set(Style::UNDER, false),
            "strike" | "striked" => self.state.style.set(Style::STRUCK, is_on),
            "super" | "up" => self.raise(is_on && (name == "super" || value > 0), false),
            "sub" | "dn" => self.raise(false, is_on && (name == "sub" || value > 0)),
            "nosupersub" => self.raise(false, false),
            "highlight" => self.state.style.set(Style::MARKED, value > 0),
            "v" => self.state.is_hidden = is_on,
            "deleted" => self.state.is_deleted = is_on,
            "revised" => self.document.lose(MARKS),
            "plain" => {
                (self.state.style, self.state.is_hidden, self.state.font) = (Style::default(), false, self.usual_font);
            }
            _ => {
                if !self.goal_of(name) && !self.of_paragraph(name, value) && !self.of_table(name, value) {
                    self.of_text(name, value);
                }
            }
        }
    }

    fn raise(&mut self, is_raised: bool, is_lowered: bool) {
        self.state.style.set(Style::RAISED, is_raised);
        self.state.style.set(Style::LOWERED, is_lowered);
    }

    /// Words that say what a group holds.
    fn goal_of(&mut self, name: &str) -> bool {
        let around = self.outer.last().map_or(Goal::Text, |outer| outer.goal);
        if around == Goal::Nowhere {
            self.state.goal = Goal::Nowhere;
            return false;
        }
        self.state.goal = match name {
            "fonttbl" => Goal::Fonts,
            "stylesheet" => Goal::Styles,
            "listtable" => Goal::Lists,
            "listoverridetable" => Goal::Links,
            "info" => Goal::Info,
            "title" if self.state.goal == Goal::Info => Goal::Title,
            "author" if self.state.goal == Goal::Info => Goal::Author,
            "pict" => {
                self.picture = Shot::default();
                Goal::Picture
            }
            "shppict" => around,
            "picprop" => Goal::Shape,
            "sp" => Goal::Property,
            "fldinst" => Goal::Field,
            "bkmkstart" => Goal::Place,
            "listtext" | "pntext" => Goal::Sign,
            "header" | "headerl" | "headerr" | "headerf" | "footer" | "footerl" | "footerr" | "footerf" => Goal::Edge,
            "colortbl" | "nonshppict" | "bkmkend" | "xe" | "tc" | "filetbl" | "revtbl" | "rsidtbl" | "themedata"
            | "generator" | "objdata" | "listpicture" | "pnseclvl" | "falt" | "fname" | "panose" | "fontemb" => Goal::Nowhere,
            "atnid" | "atnauthor" | "annotation" => {
                self.document.lose(COMMENTS);
                Goal::Nowhere
            }
            "object" => return true,
            "shpinst" => {
                (self.state.ends, self.is_shape_read) = (Ends::Shape, false);
                Goal::Shape
            }
            "shprslt" => Goal::Nowhere,
            "shptxt" | "footnote" => {
                self.is_shape_read = true;
                self.flows.push(Flow::default());
                let ends = if name == "footnote" { Ends::Note } else { Ends::Box };
                self.state = State { goal: Goal::Text, ends, link: None, place: Placed::default(), ..self.state.clone() };
                return true;
            }
            "field" => {
                self.state.ends = Ends::Field;
                return true;
            }
            "fldrslt" => return true,
            _ => return false,
        };
        self.text.clear();
        true
    }

    fn of_paragraph(&mut self, name: &str, value: i32) -> bool {
        let place = &mut self.state.place;
        match name {
            "pard" => *place = Placed::default(),
            "ql" => place.align = Align::Left,
            "qr" => place.align = Align::Right,
            "qc" => place.align = Align::Middle,
            "qj" => place.align = Align::Both,
            "rtlpar" => place.is_turned = true,
            "li" | "lin" => place.indent = value,
            "s" => place.style = value,
            "outlinelevel" => place.level = u8::try_from(value + 1).ok().filter(|level| *level < 10).map(|level| level.min(6)),
            "ls" if self.state.goal == Goal::Links => {
                let firsts = std::mem::take(&mut self.levels).into_iter().map(|(marker, first)| marker.map(|_| first)).collect();
                self.tables.links.insert(value, (self.number, firsts));
            }
            "ls" => place.list = Some(value),
            "ilvl" => place.depth = value.clamp(0, 8) as usize,
            "intbl" => place.is_cell = true,
            "brdrb" | "brdrt" => place.has_line = true,
            "listid" if self.state.goal == Goal::Links => self.number = value,
            "listid" => {
                self.tables.lists.insert(value, std::mem::take(&mut self.levels));
            }
            "listlevel" => self.levels.push((Some(Marker::Number), 1)),
            "levelnfc" | "levelnfcn" => {
                if let Some(level) = self.levels.last_mut() {
                    level.0 = match value {
                        1 => Some(Marker::LargeRoman),
                        2 => Some(Marker::SmallRoman),
                        3 => Some(Marker::LargeLetter),
                        4 => Some(Marker::SmallLetter),
                        23 => Some(Marker::Dot),
                        255 => None,
                        _ => Some(Marker::Number),
                    };
                }
            }
            "lfolevel" => self.levels.push((None, 1)),
            "levelstartat" => {
                if let Some(level) = self.levels.last_mut() {
                    *level = (
                        level.0.or(Some(Marker::Number)).filter(|_| self.state.goal == Goal::Links).or(level.0),
                        value.max(0) as u32,
                    );
                }
            }
            _ => return false,
        }
        true
    }

    fn of_table(&mut self, name: &str, value: i32) -> bool {
        if self.state.goal != Goal::Text {
            return false;
        }
        match name {
            "trowd" => {
                self.edges.clear();
                (self.edge, self.is_head, self.is_in_row) = (Edge::default(), false, true);
            }
            "trhdr" => self.is_head = true,
            "clmrg" => self.edge.is_beside = true,
            "clvmrg" => self.edge.is_below = true,
            "cellx" => {
                self.edges.push(Edge { right: value, ..self.edge });
                self.edge = Edge::default();
            }
            "cell" => {
                let is_cell = std::mem::replace(&mut self.state.place.is_cell, true);
                self.end_line();
                self.state.place.is_cell = is_cell;
                if let Some(flow) = self.flows.last_mut() {
                    let lines = std::mem::take(&mut flow.cell);
                    flow.cells.push(lines);
                }
            }
            "nestcell" | "nestrow" => self.end_paragraph(),
            "nonesttables" => self.state.goal = Goal::Nowhere,
            "row" => {
                self.is_in_row = false;
                let (edges, is_head) = (self.edges.clone(), self.is_head);
                if let Some(flow) = self.flows.last_mut() {
                    let cells = std::mem::take(&mut flow.cells);
                    if !cells.is_empty() {
                        flow.rows.push(Row { edges, cells, is_head });
                    }
                }
            }
            _ => return false,
        }
        true
    }

    fn of_text(&mut self, name: &str, value: i32) {
        let text = match name {
            "par" | "sect" => return self.end_paragraph(),
            "line" | "softline" => {
                if self.state.goal == Goal::Text {
                    self.put(What::Break);
                }
                return;
            }
            "tab" => "\t",
            "emdash" => "\u{2014}",
            "endash" => "–",
            "lquote" => "‘",
            "rquote" => "’",
            "ldblquote" => "“",
            "rdblquote" => "”",
            "bullet" => "•",
            "emspace" => "\u{2003}",
            "enspace" => "\u{2002}",
            "zwj" => "\u{200D}",
            "zwnj" => "\u{200C}",
            "picwgoal" => return self.picture.size.0 = Some(f64::from(value)).filter(|side| *side > 0.0),
            "pichgoal" => return self.picture.size.1 = Some(f64::from(value)).filter(|side| *side > 0.0),
            "picscalex" => return self.picture.scale.0 = Some(f64::from(value)).filter(|side| *side > 0.0),
            "picscaley" => return self.picture.scale.1 = Some(f64::from(value)).filter(|side| *side > 0.0),
            _ => return,
        };
        self.say(text);
    }

    fn end_paragraph(&mut self) {
        if self.state.goal == Goal::Text {
            self.end_line();
        }
    }

    fn end_line(&mut self) {
        self.flush();
        let mut place = self.state.place.clone();
        self.state.place.sign = None;
        place.is_cell |= self.is_in_row;
        place.align = match (place.align, place.is_turned) {
            (Align::Left, false) | (Align::Right, true) => Align::Usual,
            (align, _) => align,
        };
        let words = self.flows.last_mut().map(|flow| std::mem::take(&mut flow.words)).unwrap_or_default();
        let (name, level) = self.tables.styles.get(&place.style).cloned().unwrap_or_default();
        let level = place.level.or(level);
        let is_code = ["source code", "html preformatted", "code"].contains(&name.as_str());
        let mut words = if is_code { words } else { indented(words) };
        let boxes = self.flows.last_mut().map(|flow| std::mem::take(&mut flow.boxes)).unwrap_or_default();
        let mark = self.mark(&place);
        let is_empty = !words.iter().any(|piece| !matches!(piece.what, What::Name(_)));
        let block = if place.has_line && words.is_empty() {
            Block::Rule
        } else if words.is_empty() && !is_code {
            self.end_table_before(&place);
            return self.lines(&place, boxes);
        } else if let Some(level) = level.filter(|_| !is_empty) {
            if words.iter().all(|piece| piece.style.has(Style::BOLD) || !matches!(piece.what, What::Text(_))) {
                words.iter_mut().for_each(|piece| piece.style.set(Style::BOLD, false));
            }
            Block::Heading { level, words, align: place.align }
        } else {
            Block::Paragraph { words, align: place.align }
        };
        let role = match &block {
            _ if is_code => Role::Code,
            _ if name == "quote" || name == "intense quote" => Role::Quote,
            _ if name == "quote list" => Role::QuotedList,
            _ if name == "caption" => Role::Caption,
            Block::Paragraph { words, .. } if mark.is_none() && is_all_code(words) => Role::MaybeCode,
            _ => Role::Usual,
        };
        self.end_table_before(&place);
        let mark = mark.filter(|_| level.is_none());
        let line = Line { mark, indent: place.indent, role, ..Line::of(block) };
        self.lines(&place, std::iter::once(line).chain(boxes).collect());
    }

    fn lines(&mut self, place: &Placed, lines: Vec<Line>) {
        if let Some(flow) = self.flows.last_mut() {
            if place.is_cell { flow.cell.extend(lines) } else { flow.lines.extend(lines) }
        }
    }

    fn end_table_before(&mut self, place: &Placed) {
        if !place.is_cell
            && let Some(flow) = self.flows.last_mut()
        {
            flow.end_table();
        }
    }

    fn mark(&mut self, place: &Placed) -> Option<Mark> {
        let sign = place.sign.as_deref().unwrap_or_default();
        let digits = sign.trim_matches(|sign: char| !sign.is_alphanumeric());
        let Some(list) = place.list.filter(|&list| list > 0) else {
            // Older programs only show the sign.
            place.sign.as_ref().filter(|sign| !sign.is_empty())?;
            let number = digits.parse().ok();
            let marker = if number.is_some() { Marker::Number } else { Marker::Dot };
            return Some(Mark { list: 0, level: 0, marker, number: number.unwrap_or(1), is_done: None });
        };
        let level = place.depth;
        let (id, firsts) = self.tables.links.get(&list).cloned().unwrap_or((-list, Vec::new()));
        let known = self.tables.lists.get(&id).and_then(|levels| levels.get(level)).copied();
        let (marker, first) = known.unwrap_or((Some(if digits.is_empty() { Marker::Dot } else { Marker::Number }), 1));
        let marker = marker?;
        if self.begun.insert(list) && !firsts.is_empty() {
            self.counts.retain(|&(other, depth), _| other != id || firsts.get(depth).copied().flatten().is_none());
        }
        self.counts.retain(|&(other, depth), _| other != id || depth <= level);
        let first = firsts.get(level).copied().flatten().unwrap_or(first);
        let count = self.counts.entry((id, level)).and_modify(|count| *count = count.saturating_add(1)).or_insert(first);
        let is_done = match sign {
            "☐" => Some(false),
            "☑" | "☒" => Some(true),
            _ => None,
        };
        let number = if marker == Marker::Dot { 1 } else { *count };
        Some(Mark { list: list as u32, level, marker, number, is_done })
    }

    fn end_flow(&mut self) -> Vec<Block> {
        self.end_line();
        let Some(mut flow) = self.flows.pop() else { return Vec::new() };
        flow.lines.append(&mut flow.boxes);
        if !flow.cells.is_empty() || !flow.cell.is_empty() {
            let last = std::mem::take(&mut flow.cell);
            let mut cells = std::mem::take(&mut flow.cells);
            cells.push(last);
            flow.rows.push(Row { edges: self.edges.clone(), cells, is_head: false });
        }
        flow.end_table();
        if self.flows.is_empty() {
            self.flows.push(Flow::default());
        }
        stacked(flow.lines)
    }
}

impl Flow {
    /// Makes a table of the rows. Cells reach over as many columns as edges of other rows are in them.
    fn end_table(&mut self) {
        let rows = std::mem::take(&mut self.rows);
        if rows.is_empty() {
            return;
        }
        let edges: BTreeSet<i32> = rows.iter().flat_map(|row| &row.edges).map(|edge| edge.right).collect();
        let edges: Vec<i32> = edges.into_iter().collect();
        let mut table = Table { heads: rows.iter().take_while(|row| row.is_head).count(), ..Table::default() };
        // Where the cell is that reaches down into a column.
        let mut above: HashMap<usize, (usize, usize)> = HashMap::new();
        for row in rows {
            let mut fields: Vec<Field> = Vec::new();
            let mut column = 0;
            for (at, lines) in row.cells.into_iter().enumerate() {
                let edge = row.edges.get(at).copied().unwrap_or_default();
                let end = edges.binary_search(&edge.right).map_or(column + 1, |place| place + 1).max(column + 1);
                let across = end - column;
                if edge.is_beside
                    && let Some(field) = fields.last_mut()
                {
                    field.across += across;
                } else if let Some(&(row, place)) = above.get(&column).filter(|_| edge.is_below) {
                    let field: &mut Field = &mut table.rows[row][place];
                    field.down += 1;
                } else {
                    above.insert(column, (table.rows.len(), fields.len()));
                    fields.push(Field { across, ..field_of(stacked(lines)) });
                }
                column = end;
            }
            table.rows.push(fields);
        }
        settle_heads(&mut table);
        if let Some(blocks) = unframed(&mut table) {
            return self.lines.extend(blocks.into_iter().map(Line::of));
        }
        if let Some(title) = self.lines.pop_if(|line| line.role == Role::Caption) {
            table.title = title.block.words().to_vec();
        }
        self.lines.push(Line::of(Block::Table(table)));
    }
}

/// The letters by the number that Windows has for them.
fn of_page(page: i32) -> Option<Charset> {
    Charset::named(&match page {
        874 | 1250..=1258 => format!("windows-{page}"),
        932 => "shift_jis".to_owned(),
        936 => "gbk".to_owned(),
        949 => "euc-kr".to_owned(),
        950 => "big5".to_owned(),
        65001 => "utf-8".to_owned(),
        page => format!("cp{page}"),
    })
}

/// By the number that fonts have for their letters.
pub fn of_font(charset: i32) -> Option<Charset> {
    of_page(match charset {
        0 => 1252,
        128 => 932,
        129 => 949,
        134 => 936,
        136 => 950,
        161 => 1253,
        162 => 1254,
        163 => 1258,
        177 => 1255,
        178 => 1256,
        186 => 1257,
        204 => 1251,
        222 => 874,
        238 => 1250,
        255 => 437,
        _ => return None,
    })
}
