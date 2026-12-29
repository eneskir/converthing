//! Written documents: headings, paragraphs, lists, tables and pictures, read from one kind of file and written as another.

mod docx;
mod epub;
mod files;
mod kindle;
mod lines;
mod markdown;
mod odt;
mod page;
mod paper;
mod pdf;
mod picture;
mod rtf;
mod setting;
mod slides;
mod txt;
pub mod web;

use std::collections::HashSet;
use std::ops::BitOr;
use std::rc::Rc;

pub use epub::chapters;
pub use files::{Writing, can, can_be_several};
pub use lines::is_mono;
pub use markdown::{barred, may_have_table, piped, read as read_markdown};
pub use odt::spaced;
pub use page::{append as add_page, read as read_page};
pub use paper::{as_page, can as can_print, joins, turns, write as print};
pub use pdf::from_source;
pub use pdf::read as read_pdf;
pub use pdf::seen as seen_pdf;
pub use picture::Picture;
pub use picture::{base64, bytes_of_address};
pub use rtf::{letters_of_font, read as read_rich};
pub use txt::read as read_text;

use crate::charset::{self, BROKEN_LETTERS};
pub use setting::Setting;

/// How letters look, as far as every kind of document knows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Style(u8);

impl Style {
    pub const BOLD: Self = Self(1);
    pub const ITALIC: Self = Self(2);
    pub const UNDER: Self = Self(4);
    pub const STRUCK: Self = Self(8);
    pub const CODE: Self = Self(16);
    pub const RAISED: Self = Self(32);
    pub const LOWERED: Self = Self(64);
    pub const MARKED: Self = Self(128);
    pub const ALL: [Self; 8] =
        [Self::BOLD, Self::ITALIC, Self::UNDER, Self::STRUCK, Self::MARKED, Self::RAISED, Self::LOWERED, Self::CODE];

    pub fn has(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    pub fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    pub fn set(&mut self, other: Self, is_on: bool) {
        *self = if is_on { *self | other } else { self.without(other) };
    }
}

impl BitOr for Style {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// A piece of a line.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub what: What,
    pub style: Style,
    /// An address, or `#` and a name in this document.
    pub link: Option<Rc<str>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Text(String),
    /// The line ends, but not the paragraph.
    Break,
    Picture(Shown),
    /// The number of a note, counted from 0.
    Note(usize),
    /// A place that links lead to.
    Name(Rc<str>),
}

/// A picture where it stands in the text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    /// Its number in the document, or its address where it is not a part of that.
    pub source: Source,
    pub words: String,
    /// In dots of a screen, where the document says it.
    pub size: (Option<f64>, Option<f64>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Inside(usize),
    Address(Rc<str>),
}

impl Default for Source {
    fn default() -> Self {
        Self::Inside(0)
    }
}

pub type Words = Vec<Piece>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    /// As the document has it: on the side where its writing begins.
    #[default]
    Usual,
    Left,
    Middle,
    Right,
    Both,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading {
        level: u8,
        words: Words,
        align: Align,
    },
    Paragraph {
        words: Words,
        align: Align,
    },
    List(List),
    Quote(Vec<Self>),
    Code {
        language: String,
        text: String,
    },
    Table(Table),
    /// A line across the page.
    Rule,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Marker {
    #[default]
    Dot,
    Number,
    SmallLetter,
    LargeLetter,
    SmallRoman,
    LargeRoman,
}

impl Marker {
    /// How it shows a number.
    pub fn shown(self, number: u32) -> String {
        match self {
            Self::Dot => "•".to_owned(),
            Self::Number => number.to_string(),
            Self::LargeLetter => in_letters(number),
            Self::SmallLetter => in_letters(number).to_lowercase(),
            Self::LargeRoman => in_roman(number),
            Self::SmallRoman => in_roman(number).to_lowercase(),
        }
    }
}

fn in_letters(mut number: u32) -> String {
    let mut out = Vec::new();
    while number > 0 {
        out.insert(0, char::from(b'A' + ((number - 1) % 26) as u8));
        number = (number - 1) / 26;
    }
    out.into_iter().collect()
}

fn in_roman(mut number: u32) -> String {
    const SIGNS: [(u32, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    if !(1..4000).contains(&number) {
        return number.to_string();
    }
    let mut out = String::new();
    for (value, sign) in SIGNS {
        while number >= value {
            out += sign;
            number -= value;
        }
    }
    out
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct List {
    pub marker: Marker,
    /// Of its first item.
    pub first: u32,
    /// Whether its items stand without room between them.
    pub is_tight: bool,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    /// Of a task: whether it is done.
    pub is_done: Option<bool>,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub title: Words,
    /// Rows of cells as they stand in the file: what is joined to a cell above or before is not there.
    pub rows: Vec<Vec<Field>>,
    /// How many of its rows name the columns.
    pub heads: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub blocks: Vec<Block>,
    pub align: Align,
    pub across: usize,
    pub down: usize,
}

impl Default for Field {
    fn default() -> Self {
        Self { blocks: Vec::new(), align: Align::Usual, across: 1, down: 1 }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Document {
    pub title: String,
    pub author: String,
    /// As in web pages, such as `tr` or `en-GB`.
    pub language: String,
    pub blocks: Vec<Block>,
    /// The blocks with which the later chapters of a book begin.
    pub chapters: Vec<usize>,
    pub notes: Vec<Vec<Block>>,
    pub pictures: Vec<Picture>,
    /// Of a book, when it names one.
    pub cover: Option<Picture>,
    pub setting: Setting,
    pub losses: Vec<String>,
}

/// What stands at one place of a table.
#[derive(Clone, Copy)]
pub enum Place<'a> {
    /// A cell, with how many columns and rows it really has.
    Cell(&'a Field, (usize, usize)),
    /// The part of a cell above that is in this row, with its columns.
    Below(usize),
    /// Belongs to the place before it.
    Beside,
    Empty,
}

impl<'a> Place<'a> {
    pub fn field(self) -> Option<&'a Field> {
        if let Self::Cell(field, _) = self { Some(field) } else { None }
    }
}

/// The places of a table, row by row. Rows can be shorter than others.
pub fn grid(table: &Table) -> Vec<Vec<Place<'_>>> {
    /// Hostile files have cells that reach over millions of others.
    const MOST_COVERED: usize = 5_000_000;
    let count = table.rows.len();
    let mut rows: Vec<Vec<Option<Place>>> = vec![Vec::new(); count];
    let mut covered = 0;
    for (top, fields) in table.rows.iter().enumerate() {
        let mut left = 0;
        for field in fields {
            while matches!(rows[top].get(left), Some(Some(_))) {
                left += 1;
            }
            let (mut across, mut down) = (field.across.max(1), field.down.clamp(1, count - top));
            if across * down > 1 {
                covered += across * down;
                let is_free = |row: &Vec<Option<Place>>| row.iter().skip(left).take(across).all(Option::is_none);
                if covered > MOST_COVERED || !rows[top..top + down].iter().all(is_free) {
                    (across, down) = (1, 1);
                }
            }
            for (number, row) in rows[top..top + down].iter_mut().enumerate() {
                row.resize(row.len().max(left + across), None);
                row[left..left + across].fill(Some(Place::Beside));
                row[left] = Some(if number == 0 { Place::Cell(field, (across, down)) } else { Place::Below(across) });
            }
            left += across;
        }
    }
    rows.into_iter().map(|row| row.into_iter().map(|place| place.unwrap_or(Place::Empty)).collect()).collect()
}

/// Some of the columns, for programs that have no more. A cell that reaches over their edge ends there.
pub fn columns<'a>(rows: &[Vec<Place<'a>>], from: usize, count: usize) -> Vec<Vec<Place<'a>>> {
    let cut = |row: &Vec<Place<'a>>| -> Vec<Place<'a>> {
        let places = row.iter().skip(from).take(count).enumerate();
        places
            .map(|(at, &place)| match place {
                Place::Cell(field, (across, down)) => Place::Cell(field, (across.min(count - at), down)),
                Place::Below(across) => Place::Below(across.min(count - at)),
                place => place,
            })
            .collect()
    };
    rows.iter().map(cut).collect()
}

/// Letters of East Asia, which have no room between words.
pub fn is_wide(sign: char) -> bool {
    matches!(sign, '\u{1100}'..='\u{11FF}' | '\u{2E80}'..='\u{A4CF}' | '\u{AC00}'..='\u{D7FF}' | '\u{F900}'..='\u{FAFF}' | '\u{FE30}'..='\u{FE4F}' | '\u{FF00}'..='\u{FFEF}' | '\u{20000}'..='\u{3FFFF}')
}

/// The text of a plain file, with one sign for the end of a line.
pub fn text_of(bytes: &[u8], losses: &mut Vec<String>) -> String {
    let letters = charset::read(bytes, None);
    losses.extend(letters.losses().map(str::to_owned));
    if letters.text.contains('\r') { letters.text.replace("\r\n", "\n").replace('\r', "\n") } else { letters.text }
}

/// Joins what looks the same, and takes away the room around lines that nobody sees.
pub fn joined(words: Words) -> Words {
    let mut out: Words = Vec::with_capacity(words.len());
    for piece in words {
        match (out.last_mut(), &piece.what) {
            (_, What::Text(text)) if text.is_empty() => {}
            (Some(Piece { what: What::Text(before), style, link }), What::Text(text))
                if *style == piece.style && *link == piece.link =>
            {
                *before += text;
            }
            _ => out.push(piece),
        }
    }
    out
}

/// The words without the room before the first and after the last of them, and around ends of lines.
pub fn trimmed(words: Words) -> Words {
    without_room(words, false)
}

/// As `trimmed`, but the tabs that set the first word in stay.
pub fn indented(words: Words) -> Words {
    without_room(words, true)
}

fn without_room(words: Words, are_tabs_kept: bool) -> Words {
    let is_room = |sign: char| matches!(sign, ' ' | '\t' | '\n');
    let mut out = joined(words);
    let mut is_begin = true;
    for piece in &mut out {
        if let What::Text(text) = &mut piece.what {
            if is_begin {
                let rest = text.trim_start_matches(is_room);
                let tabs = if are_tabs_kept { text[..text.len() - rest.len()].matches('\t').count() } else { 0 };
                is_begin = rest.is_empty();
                *text = "\t".repeat(tabs) + rest;
            }
        } else {
            is_begin = matches!(piece.what, What::Break) || is_begin && matches!(piece.what, What::Name(_));
        }
    }
    let mut is_end = true;
    for piece in out.iter_mut().rev() {
        if let What::Text(text) = &mut piece.what {
            if is_end {
                text.truncate(text.trim_end_matches(is_room).len());
            }
            is_end = is_end && text.is_empty();
        } else {
            is_end = matches!(piece.what, What::Break) || is_end && matches!(piece.what, What::Name(_));
        }
    }
    while matches!(out.last(), Some(Piece { what: What::Break, .. })) {
        out.pop();
    }
    out.retain(|piece| !matches!(&piece.what, What::Text(text) if text.is_empty()));
    out
}

/// The words alone.
pub fn plain(words: &[Piece]) -> String {
    let mut out = String::new();
    for piece in words {
        match &piece.what {
            What::Text(text) => out += text,
            What::Break => out.push('\n'),
            What::Picture(picture) => out += &picture.words,
            What::Note(_) | What::Name(_) => {}
        }
    }
    out
}

impl Piece {
    pub fn text(text: impl Into<String>, style: Style) -> Self {
        Self { what: What::Text(text.into()), style, link: None }
    }
}

impl Block {
    pub fn paragraph(words: Words) -> Self {
        Self::Paragraph { words, align: Align::Usual }
    }

    pub fn children(&self) -> Vec<&[Self]> {
        match self {
            Self::Quote(blocks) => vec![blocks],
            Self::List(list) => list.items.iter().map(|item| item.blocks.as_slice()).collect(),
            Self::Table(table) => table.rows.iter().flatten().map(|field| field.blocks.as_slice()).collect(),
            _ => Vec::new(),
        }
    }

    fn children_mut(&mut self) -> Vec<&mut Vec<Self>> {
        match self {
            Self::Quote(blocks) => vec![blocks],
            Self::List(list) => list.items.iter_mut().map(|item| &mut item.blocks).collect(),
            Self::Table(table) => table.rows.iter_mut().flatten().map(|field| &mut field.blocks).collect(),
            _ => Vec::new(),
        }
    }

    fn words(&self) -> &[Piece] {
        match self {
            Self::Heading { words, .. } | Self::Paragraph { words, .. } => words,
            Self::Table(table) => &table.title,
            _ => &[],
        }
    }

    fn words_mut(&mut self) -> Option<&mut Words> {
        match self {
            Self::Heading { words, .. } | Self::Paragraph { words, .. } => Some(words),
            Self::Table(table) => Some(&mut table.title),
            _ => None,
        }
    }
}

/// Its words, as a plain file has them.
pub fn plain_text(document: &Document) -> String {
    txt::write(document).0
}

#[cfg(test)]
pub fn in_markdown(document: &Document) -> String {
    markdown::write(document, &|_| String::new()).0
}

/// Every block with all that is in it, the outer ones first.
pub fn each<'a>(blocks: &'a [Block], see: &mut dyn FnMut(&'a Block)) {
    for block in blocks {
        see(block);
        block.children().into_iter().for_each(|inner| each(inner, see));
    }
}

pub fn each_mut(blocks: &mut [Block], change: &mut dyn FnMut(&mut Block)) {
    for block in blocks {
        change(block);
        block.children_mut().into_iter().for_each(|inner| each_mut(inner, change));
    }
}

impl Document {
    pub fn lose(&mut self, what: &str) {
        if !self.losses.iter().any(|loss| loss == what) {
            self.losses.push(what.to_owned());
        }
    }

    fn all_blocks(&self) -> impl Iterator<Item = &Block> {
        let mut all = Vec::new();
        std::iter::once(&self.blocks).chain(&self.notes).for_each(|blocks| each(blocks, &mut |block| all.push(block)));
        all.into_iter()
    }

    fn change_words(&mut self, change: &mut dyn FnMut(&mut Words)) {
        for blocks in std::iter::once(&mut self.blocks).chain(&mut self.notes) {
            each_mut(blocks, &mut |block| block.words_mut().into_iter().for_each(&mut *change));
        }
    }

    pub fn change_pieces(&mut self, change: &mut dyn FnMut(&mut Piece)) {
        self.change_words(&mut |words| words.iter_mut().for_each(&mut *change));
    }

    /// Takes away the names of places that no link leads to, and links to places that are not there.
    pub fn settle(&mut self) {
        let mut wanted: HashSet<Rc<str>> = HashSet::new();
        let mut there: HashSet<Rc<str>> = HashSet::new();
        for piece in self.all_blocks().flat_map(Block::words) {
            if let Some(name) = piece.link.as_ref().and_then(|link| link.strip_prefix('#')) {
                wanted.insert(name.into());
            }
            if let What::Name(name) = &piece.what {
                there.insert(name.clone());
            }
        }
        self.change_words(&mut |words| {
            let mut seen = HashSet::new();
            words
                .retain(|piece| !matches!(&piece.what, What::Name(name) if !wanted.contains(name) || !seen.insert(name.clone())));
            for piece in words.iter_mut() {
                let is_lost = |link: &Rc<str>| link.strip_prefix('#').is_some_and(|name| !there.contains(name));
                piece.link.take_if(|link| is_lost(link));
            }
            *words = joined(std::mem::take(words));
        });
    }

    /// The text of the first heading, or what the document says it is called.
    pub fn name(&self) -> Option<String> {
        let heading = || {
            self.blocks.iter().find_map(|block| match block {
                Block::Heading { words, .. } => Some(plain(words).replace('\n', " ")),
                _ => None,
            })
        };
        Some(self.title.clone()).filter(|title| !title.is_empty()).or_else(heading)
    }
}

/// What begins and ends around pieces of a line, in an order that nests.
#[derive(Clone, Debug, PartialEq)]
pub enum Mark {
    Link(Rc<str>),
    Style(Style),
}

pub enum Turn<'a> {
    Begin(&'a Mark),
    End(&'a Mark),
    Piece(&'a Piece),
}

/// Goes over a line with its marks nested: the one that lasts longest is the outer one. The styles in `left` are not looked at.
pub fn nested(words: &[Piece], left: Style, turn: &mut dyn FnMut(Turn)) {
    let marks = |piece: &Piece| {
        let styles = Style::ALL.into_iter().filter(|&style| piece.style.without(left).has(style)).map(Mark::Style);
        piece.link.clone().map(Mark::Link).into_iter().chain(styles).collect::<Vec<_>>()
    };
    let marked: Vec<Vec<Mark>> = words.iter().map(marks).collect();
    let mut open: Vec<Mark> = Vec::new();
    for (at, piece) in words.iter().enumerate() {
        let kept = open.iter().position(|mark| !marked[at].contains(mark)).unwrap_or(open.len());
        for mark in open.drain(kept..).rev() {
            turn(Turn::End(&mark));
        }
        let mut new: Vec<&Mark> = marked[at].iter().filter(|mark| !open.contains(mark)).collect();
        let lasts = |mark: &&Mark| marked[at..].iter().take_while(|marks| marks.contains(mark)).count();
        new.sort_by_cached_key(|mark| std::cmp::Reverse(lasts(mark)));
        for mark in new {
            turn(Turn::Begin(mark));
            open.push(mark.clone());
        }
        turn(Turn::Piece(piece));
    }
    for mark in open.iter().rev() {
        turn(Turn::End(mark));
    }
}
