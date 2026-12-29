//! Tables: read from one kind of file and written as another, without a program of Office.

mod csv;
mod flat;
mod guess;
mod listed;
mod look;
mod ods;
mod page;
mod paint;
mod pieces;
mod xlsx;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::rc::Rc;

use crate::data::{self, Data};
use crate::error::{Error, Result};
use crate::kind::Kind;
use crate::mail;
use crate::maps;
use crate::media::Progress;
use crate::parts;
use csv::Dialect;
pub use listed::{exact_rows, lists_of, names_of};
use look::Marks;
pub use ods::{refuse_locked, restore as restore_names};
use paint::Paint;

const UNSURE_NUMBERS: &str = "numbers and days that can be read in two ways stayed text";
const LINKS: &str = "the addresses that its links lead to are not in it";
const APART: &str = "cells that were joined are apart, with the value in the first of them";
const COLOURS: &str = "colours and fonts are not in it";
const FRAMES: &str = "fonts, borders and colours that follow a rule are not in it";

/// Which of the codes in its book shows a cell. The first one shows a number as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Look(u16);

/// How a file writes what is true or false.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Case {
    Large,
    Small,
    Title,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Cell {
    #[default]
    Empty,
    Text(Rc<str>),
    /// With all its digits, and a point before the decimals.
    Number(Rc<str>, Look),
    Truth(bool, Case),
    /// In days since the end of 1899, as spreadsheets count.
    Moment(f64, Look),
}

/// Hostile files name cells that are far apart, and the ones between them take room as well.
fn check_size(cells: usize) -> Result<()> {
    const MOST: usize = 60_000_000;
    if cells > MOST { Err(Error::Unsupported("tables of more than 60 million cells".into())) } else { Ok(()) }
}

impl Cell {
    fn is_empty(&self) -> bool {
        *self == Self::Empty
    }
}

/// Cells that are shown as one, counted from 0; the last row and column belong to them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    top: usize,
    left: usize,
    bottom: usize,
    right: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Sheet {
    name: String,
    /// Rows can be shorter than others.
    rows: Vec<Vec<Cell>>,
    /// Whether the first row names the columns.
    has_header: bool,
    joined: Vec<Area>,
    is_hidden: bool,
    /// Whether some of its rows or columns are not shown.
    has_hidden: bool,
    /// Where cells lead to, by row and column.
    links: BTreeMap<(usize, usize), String>,
    /// How cells look, each the number of a paint in the book. Rows can be missing, and shorter or longer than those above.
    paints: Vec<Vec<u16>>,
    /// Of the columns, in points; 0 where nobody said it.
    widths: Vec<f32>,
}

impl Sheet {
    fn width(&self) -> usize {
        self.rows.iter().map(Vec::len).max().unwrap_or(0)
    }

    fn is_empty(&self) -> bool {
        self.rows.iter().flatten().all(Cell::is_empty)
    }

    fn paint(&self, row: usize, column: usize) -> u16 {
        self.paints.get(row).and_then(|paints| paints.get(column)).copied().unwrap_or_default()
    }

    /// How many cells of a row there is something to say of.
    fn length(&self, row: usize) -> usize {
        self.rows[row].len().max(self.paints.get(row).map_or(0, Vec::len))
    }

    fn set_paint(&mut self, row: usize, column: usize, paint: u16) {
        if self.paints.len() <= row {
            self.paints.resize_with(row + 1, Vec::new);
        }
        let paints = &mut self.paints[row];
        if paints.len() <= column {
            paints.resize(column + 1, 0);
        }
        paints[column] = paint;
    }

    /// Without empty rows below, and empty columns on the right.
    fn trim(&mut self) {
        for row in &mut self.rows {
            row.truncate(row.iter().rposition(|cell| !cell.is_empty()).map_or(0, |last| last + 1));
        }
        self.rows.truncate(self.rows.iter().rposition(|row| !row.is_empty()).map_or(0, |last| last + 1));
        let width = self.width();
        self.paints.truncate(self.rows.len());
        for paints in &mut self.paints {
            paints.truncate(paints.iter().rposition(|&paint| paint > 0).map_or(0, |last| last + 1).min(width));
        }
    }
}

/// Where the cells come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    /// Plain text: a cell is shown as somebody wrote it.
    Written,
    /// A program that counts: a cell has a number, and a code that shows it.
    Counted,
    /// Nested values: a cell is what the file says it is.
    Told,
}

pub struct Book {
    sheets: Vec<Sheet>,
    source: Source,
    looks: Vec<Rc<str>>,
    /// The first one is that of a cell that nobody painted.
    paints: Vec<Paint>,
    /// Whether it comes from a program in which somebody could have painted its cells.
    is_painted: bool,
    /// Whether it has colours, and what no other file gets of its looks.
    has_colours: bool,
    has_frames: bool,
    /// How its numbers are written.
    marks: Marks,
    /// How the plain file writes its values, for the way back.
    dialect: Option<Dialect>,
    /// How nested values became its sheets, for the way back.
    nested: Option<String>,
    /// Whether these had names around the values that are in the sheets.
    has_names_around: bool,
    losses: Vec<String>,
}

impl Book {
    fn new(source: Source) -> Self {
        Self {
            sheets: Vec::new(),
            source,
            looks: vec!["".into()],
            paints: vec![Paint::default()],
            is_painted: false,
            has_colours: false,
            has_frames: false,
            marks: Marks::POINT,
            dialect: None,
            nested: None,
            has_names_around: false,
            losses: Vec::new(),
        }
    }

    fn look(&mut self, code: &str) -> Look {
        // Files have few of them, and the last one is often asked for again.
        if let Some(at) = self.looks.iter().rposition(|known| **known == *code) {
            return Look(at as u16);
        }
        if self.looks.len() > usize::from(u16::MAX) {
            return Look::default();
        }
        self.looks.push(code.into());
        Look((self.looks.len() - 1) as u16)
    }

    fn code(&self, look: Look) -> &str {
        &self.looks[usize::from(look.0)]
    }

    /// The number of a paint.
    fn painted(&mut self, paint: Paint) -> u16 {
        let known = self.paints.iter().rposition(|known| *known == paint);
        known
            .or_else(|| {
                (self.paints.len() <= usize::from(u16::MAX)).then(|| self.paints.push(paint)).map(|()| self.paints.len() - 1)
            })
            .map_or(0, |at| at as u16)
    }

    fn unpaint_links(&mut self, sheet: &mut Sheet) {
        for &(row, column) in sheet.links.keys() {
            let paint = self.paints[usize::from(sheet.paint(row, column))];
            if paint.without_link() != paint {
                sheet.paints[row][column] = self.painted(paint.without_link());
            }
        }
    }

    /// How a cell looks, with the colour that its number has by itself, and names that stand out where nobody painted.
    fn paint_of(&self, sheet: &Sheet, row: usize, column: usize) -> Paint {
        let paint = self.paints[usize::from(sheet.paint(row, column))];
        let cell = sheet.rows[row].get(column).unwrap_or(&Cell::Empty);
        let own = match cell {
            Cell::Number(digits, look) if look.0 > 0 => look::ink(digits.parse().unwrap_or(0.0), self.code(*look)),
            _ => None,
        };
        let is_name = !self.is_painted && row == 0 && sheet.has_header && !cell.is_empty();
        Paint { ink: own.or(paint.ink), is_bold: paint.is_bold || is_name, ..paint }
    }

    fn lose(&mut self, what: &str) {
        if !self.losses.iter().any(|loss| loss == what) {
            self.losses.push(what.to_owned());
        }
    }

    fn count(&self) -> usize {
        self.sheets.iter().flat_map(|sheet| &sheet.rows).map(|row| row.len() + 1).sum()
    }

    /// The cell as a person sees it.
    fn shown<'a>(&'a self, cell: &'a Cell) -> Cow<'a, str> {
        match cell {
            Cell::Number(digits, look) => match self.code(*look) {
                "" if self.marks == Marks::POINT => Cow::Borrowed(digits),
                code => look::number(digits, code, self.marks)
                    .map_or_else(|| Cow::Borrowed(&**digits), |shown| shown.trim().to_owned().into()),
            },
            Cell::Moment(value, look) => match self.code(*look) {
                "" => look::iso(*value).into(),
                code => look::moment(*value, code).into(),
            },
            other => other.bare(),
        }
    }

    /// The cell as a program reads it best: numbers with every digit, and nothing beside them.
    fn plain<'a>(&'a self, cell: &'a Cell) -> Cow<'a, str> {
        match cell {
            Cell::Number(digits, look) if self.source == Source::Counted && self.dialect.is_none() && look.0 > 0 => {
                look::plain(digits, self.code(*look)).into()
            }
            _ => self.shown(cell),
        }
    }
}

impl Cell {
    fn bare(&self) -> Cow<'_, str> {
        Cow::Borrowed(match self {
            Self::Text(text) | Self::Number(text, _) => text,
            Self::Truth(true, Case::Large) => "TRUE",
            Self::Truth(false, Case::Large) => "FALSE",
            Self::Truth(true, Case::Small) => "true",
            Self::Truth(false, Case::Small) => "false",
            Self::Truth(true, Case::Title) => "True",
            Self::Truth(false, Case::Title) => "False",
            Self::Empty | Self::Moment(..) => "",
        })
    }
}

/// A value as a program reads it best that shows it with this code: `25%`, or `Mar 26`.
pub fn plainly(value: &str, code: &str) -> String {
    match value.parse() {
        Ok(moment) if look::is_moment(code) => look::moment(moment, code),
        Ok(_) => look::plain(value, code),
        Err(_) => value.to_owned(),
    }
}

/// How much room a text takes, in letters: signs of East Asia are as wide as two.
pub fn wide(text: &str) -> usize {
    let is_wide = |sign: char| matches!(sign, '\u{1100}'..='\u{115F}' | '\u{2E80}'..='\u{A4CF}' | '\u{AC00}'..='\u{D7A3}' | '\u{F900}'..='\u{FAFF}' | '\u{FE30}'..='\u{FE6F}' | '\u{FF00}'..='\u{FF60}' | '\u{1F300}'..='\u{1FAFF}' | '\u{20000}'..='\u{3FFFD}');
    text.chars().map(|sign| 1 + usize::from(is_wide(sign))).sum()
}

/// Whether most texts of the sheet begin with a letter of Arabic or Hebrew.
fn is_right_to_left(sheet: &Sheet) -> bool {
    const SAMPLE: usize = 1000;
    let is_turned = |sign: char| matches!(sign, '\u{590}'..='\u{8FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFC}');
    let texts = sheet.rows.iter().flatten().filter_map(|cell| if let Cell::Text(text) = cell { Some(text) } else { None });
    let first = texts.filter_map(|text| text.chars().find(|sign| sign.is_alphabetic())).take(SAMPLE);
    first.map(|sign| if is_turned(sign) { 1 } else { -1 }).sum::<i32>() > 0
}

/// Names that only differ in their capitals, in Turkish as well, are one name for Windows and Excel.
fn folded(name: &str) -> String {
    name.to_lowercase().replace('ı', "i").replace('\u{307}', "")
}

fn is_plain(kind: Kind) -> bool {
    matches!(kind, Kind::Csv | Kind::Tsv)
}

fn is_workbook(kind: Kind) -> bool {
    matches!(kind, Kind::Xlsx | Kind::Ods)
}

/// Kinds that have tables beside other things.
fn is_page(kind: Kind) -> bool {
    matches!(kind, Kind::Html | Kind::Md)
}

pub fn can(from: Kind, to: Kind) -> bool {
    let is_one = |kind: Kind| is_plain(kind) || is_workbook(kind) || data::is_data(kind) || is_page(kind);
    if from == Kind::Pdf {
        return is_one(to) && !is_page(to);
    }
    if mail::can_be_lists(from) {
        return is_one(to) && !is_page(to);
    }
    if maps::is(from) {
        return is_plain(to) || is_workbook(to) || from == Kind::GeoJson && matches!(to, Kind::Xml | Kind::Yaml);
    }
    from != to && is_one(from) && is_one(to) && !(is_page(from) && is_page(to))
}

/// Whether a file of a kind that can have tables has one, by a short look: where that does not tell, it may.
pub fn may_have_table(path: &Path, from: Kind) -> bool {
    !is_page(from) || page::may_have_table(path, from).unwrap_or(true)
}

/// Whether the result can be a file for each sheet.
pub fn can_be_several(from: Kind, to: Kind) -> bool {
    can(from, to) && is_plain(to) && !is_plain(from)
}

/// The tables of a file, on their way into another kind.
pub struct Tables {
    content: Content,
    to: Kind,
}

enum Content {
    Book(Book),
    /// Nested values that go into another kind of file for them, with what is lost.
    Values(Data, Vec<String>),
}

impl Tables {
    pub fn open(input: &Path, from: Kind, to: Kind, progress: Progress) -> Result<Self> {
        // Such a map is JSON as well.
        let plain = if from == Kind::GeoJson { Kind::Json } else { from };
        let content = if data::is_data(plain) && data::is_data(to) {
            let tree = data::read(&parts::whole(input)?, plain)?;
            Content::Values(tree.data, tree.losses)
        } else {
            let book = match from {
                Kind::Pdf => page::read_pdf(input, progress)?,
                _ if mail::can_be_lists(from) => listed::read(input, from, progress)?,
                _ if maps::is(from) => listed::read_map(input, from)?,
                _ => Self::read(parts::whole(input)?, from, progress)?,
            };
            let book = Self::settled(book, to)?;
            if data::is_data(to) { Content::Values(flat::data_of(&book), book.losses) } else { Content::Book(book) }
        };
        Ok(Self { content, to })
    }

    fn read(bytes: Vec<u8>, from: Kind, progress: Progress) -> Result<Book> {
        match from {
            Kind::Csv | Kind::Tsv => csv::read(&bytes, from == Kind::Tsv),
            Kind::Xlsx => xlsx::read(bytes, progress),
            Kind::Ods => ods::read(bytes, progress),
            Kind::Html | Kind::Md => page::read(&bytes, from),
            _ => flat::read_book(&bytes, from),
        }
    }

    /// Without what the other kind has no place for.
    fn settled(mut book: Book, to: Kind) -> Result<Book> {
        book.sheets.iter_mut().for_each(Sheet::trim);
        if !is_workbook(to) {
            book.sheets.retain(|sheet| !sheet.is_empty());
            if to != Kind::Html && book.sheets.iter().any(|sheet| !sheet.joined.is_empty()) {
                book.lose(APART);
            }
            if !is_page(to) && book.sheets.iter().any(|sheet| !sheet.links.is_empty()) {
                book.lose(LINKS);
            }
        }
        if is_workbook(to) || to == Kind::Html {
            if book.has_frames {
                book.lose(FRAMES);
            }
        } else if book.has_colours || book.has_frames {
            book.lose(COLOURS);
        }
        if book.sheets.is_empty() {
            return Err(Error::Lacks("table"));
        }
        Ok(book)
    }

    /// How many files they become: plain text has room for one sheet.
    pub fn count(&self) -> usize {
        match &self.content {
            Content::Book(book) if is_plain(self.to) => book.sheets.len(),
            _ => 1,
        }
    }

    /// Writes the first of the files.
    pub fn write_first(&self, output: &Path, name: &str) -> Result<Vec<String>> {
        let book = match &self.content {
            Content::Book(book) => book,
            Content::Values(data, losses) => {
                fs::write(output, data::write(data, self.to))?;
                return Ok(losses.clone());
            }
        };
        let mut losses = book.losses.clone();
        if is_plain(self.to) {
            self.write_plain(book, &book.sheets[0], output)?;
            losses.extend(flat::lost_names(book).map(str::to_owned));
            if self.count() > 1 {
                losses.push("only the first of its sheets is there".to_owned());
            }
            return Ok(losses);
        }
        let mut file = BufWriter::new(File::create(output)?);
        match self.to {
            Kind::Html => page::write_html(book, name, &mut file)?,
            Kind::Md => page::write_markdown(book, &mut file)?,
            Kind::Ods => return Ok(losses.into_iter().chain(ods::write(book, name, file)?).collect()),
            _ => return Ok(losses.into_iter().chain(xlsx::write(book, name, file)?).collect()),
        }
        file.flush()?;
        Ok(losses)
    }

    /// Writes a file for each sheet, named after it.
    pub fn write_all(&self, folder: &Path) -> Result<Vec<String>> {
        let Content::Book(book) = &self.content else { return Err(Error::Broken) };
        let mut taken = Vec::new();
        for sheet in &book.sheets {
            self.write_plain(book, sheet, &folder.join(file_name(&sheet.name, self.to.endings()[0], &mut taken)))?;
        }
        Ok(book.losses.iter().cloned().chain(flat::lost_names(book).map(str::to_owned)).collect())
    }

    fn write_plain(&self, book: &Book, sheet: &Sheet, output: &Path) -> Result<()> {
        let remembered = book.dialect.filter(|_| self.to == Kind::Csv && book.source == Source::Counted);
        let bytes = match remembered {
            Some(dialect) => csv::write(book, sheet, &dialect),
            None => {
                let separator = match self.to {
                    Kind::Tsv => '\t',
                    // Numbers with a comma would all need quotation marks.
                    _ if book.marks.decimal == ',' => ';',
                    _ => ',',
                };
                let bytes = csv::write(book, sheet, &Dialect::usual(separator, book.marks));
                // Excel takes the letters for older ones without the mark.
                if bytes.is_ascii() { bytes } else { [b"\xEF\xBB\xBF", &bytes[..]].concat() }
            }
        };
        Ok(fs::write(output, bytes)?)
    }
}

/// A name that Windows takes, and that no other file here has. The ending can be missing.
pub fn file_name(name: &str, ending: &str, taken: &mut Vec<String>) -> String {
    let clean = |name: &str| -> String {
        name.chars().map(|sign| if sign.is_control() || r#"\/:*?"<>|"#.contains(sign) { '_' } else { sign }).collect()
    };
    let kept = clean(name);
    let ending = clean(ending.trim());
    let whole = |name: String| if ending.is_empty() { name } else { format!("{name}.{ending}") };
    let kept = Some(kept.trim().trim_end_matches('.')).filter(|name| !name.is_empty()).unwrap_or("table").to_owned();
    // Windows keeps some names for its devices.
    let is_device = ["CON", "PRN", "AUX", "NUL"].iter().any(|device| kept.eq_ignore_ascii_case(device))
        || kept.len() == 4
            && ["COM", "LPT"].iter().any(|device| kept.to_uppercase().starts_with(device))
            && kept.ends_with(|sign: char| sign.is_ascii_digit());
    let kept = if is_device { format!("{kept}_") } else { kept };
    let mut names = std::iter::once(kept.clone()).chain((2..).map(|number| format!("{kept} ({number})"))).map(whole);
    let free = names.find(|name| !taken.contains(&folded(name))).unwrap_or_else(|| kept.clone());
    taken.push(folded(&free));
    free
}
