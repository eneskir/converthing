//! Sets documents on pages of paper and writes them as PDF, without any other program.

mod blocks;
mod breaks;
mod code;
mod ink;
pub mod joins;
mod letters;
mod line;
mod pages;
mod pictures;
mod small;
mod table;
mod tree;
pub mod turns;

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::Path;
use std::rc::Rc;

use super::picture::Picture;
use super::web::is_mostly_turned;
use super::{Align, Block, Document, Source, Style, What, docx, epub, kindle, markdown, odt, page, rtf, text_of, txt};
use crate::error::{Error, Result};
use crate::html;
use crate::kind::Kind;
use crate::mail;
use crate::media::Progress;
use crate::pdf::Writer;
use letters::{Cast, Role};
use line::Look;
use pictures::Pictures;
pub use pictures::as_page;
use table::Rows;
use tree::{Slot, Tree};

const FAR: &str = "pictures from the internet are not in it, only their addresses";
const MISSING: &str = "pictures that the file names but that do not lie beside it are missing";
const LACKING: &str = "letters that no font of this computer has became empty boxes";

/// A4, in points.
const PAPER: (f64, f64) = (595.28, 841.89);
/// Where text stands on it. Its height is to its width as the paper's is, or a little more: 41 lines of the usual text.
const TEXT: Area = Area { left: 92.64, right: 502.64 };
const TOP: f64 = 78.0;
const FOOT: f64 = TOP + 41.0 * 16.0;

const READ: [Kind; 8] = [Kind::Docx, Kind::Odt, Kind::Epub, Kind::Mobi, Kind::Rtf, Kind::Html, Kind::Md, Kind::Txt];

pub fn can(from: Kind, to: Kind) -> bool {
    to == Kind::Pdf && (READ.contains(&from) || mail::is(from))
}

/// From one side to the other, in points from the left edge of the paper.
#[derive(Clone, Copy, Debug)]
struct Area {
    left: f64,
    right: f64,
}

impl Area {
    fn width(self) -> f64 {
        self.right - self.left
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Colour([f64; 3]);

impl Colour {
    const INK: Self = Self([0.0; 3]);
    const GREY: Self = Self([0.42; 3]);
    const HAIR: Self = Self([0.75; 3]);
    const LINK: Self = Self([0.08, 0.31, 0.60]);
    const SHADE: Self = Self([0.957; 3]);
    const MARKED: Self = Self([1.0, 0.94, 0.62]);
}

/// How a run of text is set.
#[derive(Clone, Copy, Debug)]
struct Manner {
    size: f64,
    /// From one line to the next.
    leading: f64,
    /// Between paragraphs.
    gap: f64,
    is_bold: bool,
    is_slanted: bool,
    colour: Colour,
    /// Of paragraphs that do not say it themselves.
    align: Align,
}

impl Manner {
    const TEXT: Self =
        Self { size: 11.0, leading: 16.0, gap: 8.0, is_bold: false, is_slanted: false, colour: Colour::INK, align: Align::Usual };
    const CELL: Self = Self { size: 9.5, leading: 13.5, gap: 5.0, ..Self::TEXT };
    const NOTE: Self = Self { size: 8.8, leading: 12.4, gap: 3.0, ..Self::TEXT };

    fn look(&self, style: Style, slot: Option<Slot>) -> Look {
        /// Letters of code are wider and taller than others of their size.
        const CODE: f64 = 0.89;
        const SMALL: f64 = 0.66;
        let role = Role {
            is_bold: self.is_bold || style.has(Style::BOLD),
            is_slanted: self.is_slanted != style.has(Style::ITALIC),
            is_code: style.has(Style::CODE),
        };
        let mut size = self.size * if role.is_code { CODE } else { 1.0 };
        let mut rise = 0.0;
        if style.has(Style::RAISED | Style::LOWERED) {
            rise = self.size * if style.has(Style::RAISED) { 0.35 } else { -0.15 };
            size *= SMALL;
        }
        Look { role, size, rise, colour: self.colour, style, slot, link: None }
    }

    /// An empty line.
    fn slab(&self) -> Slab {
        /// How far letters reach above and below their line differs by this part of their size.
        const LIFT: f64 = 0.225;
        Slab { height: self.leading, base: self.leading / 2.0 + self.size * LIFT, ..Slab::default() }
    }
}

/// A strip of the page that no other page takes a part of, unless it is one of a table.
#[derive(Clone, Default)]
struct Slab {
    height: f64,
    /// From its top to the line that its first letters stand on.
    base: f64,
    /// Room around it, which it shares with its neighbours and does not need at the edge of a page.
    above: f64,
    below: f64,
    /// Whether the next one has to stand on the same page.
    is_tied: bool,
    begins_page: bool,
    parts: Vec<Part>,
    bands: Vec<Band>,
    /// The numbers of the notes that stand at the foot of its page.
    notes: Vec<usize>,
    rows: Option<Box<Rows>>,
}

/// A stripe beside or behind strips that belong together.
#[derive(Clone, Copy)]
struct Band {
    left: f64,
    width: f64,
    colour: Colour,
    /// Whether it began in the strip above.
    goes_on: bool,
}

#[derive(Clone)]
struct Part {
    /// From the left edge of the paper.
    x: f64,
    /// Down from the top of its strip, and once it stands on a page, from the top of that.
    y: f64,
    slot: Option<Slot>,
    what: Paint,
}

impl Part {
    fn new(x: f64, y: f64, slot: Option<Slot>, what: Paint) -> Self {
        Self { x, y, slot, what }
    }
}

#[derive(Clone)]
enum Paint {
    Letters(Run),
    Fill {
        width: f64,
        height: f64,
        colour: Colour,
    },
    Picture {
        picture: usize,
        width: f64,
        height: f64,
    },
    Link {
        width: f64,
        height: f64,
        target: Rc<str>,
    },
    /// A place that links lead to.
    Place(Rc<str>),
    /// A line of the table of contents.
    Heading {
        level: u8,
        title: Rc<str>,
    },
}

/// Letters of one font on one line.
#[derive(Clone)]
struct Run {
    face: u8,
    size: f64,
    colour: Colour,
    /// The numbers of the glyphs, and what is added to their widths.
    signs: Vec<(u16, f32)>,
}

struct Setter<'a> {
    document: &'a Document,
    cast: Cast,
    tree: Tree,
    pictures: Pictures,
    /// The notes in the order of their marks.
    notes: Vec<usize>,
    /// Whether the document runs from right to left.
    is_turned: bool,
    has_ligatures: bool,
}

/// Where the note stands, counted from 0, and where its mark does.
fn name_of_note(number: usize) -> String {
    format!("\u{0}note{number}")
}

fn name_of_mark(number: usize) -> Rc<str> {
    format!("\u{0}mark{number}").into()
}

fn short(number: f64) -> String {
    ((number * 100.0).round() / 100.0 + 0.0).to_string()
}

fn read(input: &Path, from: Kind, progress: Progress) -> Result<Document> {
    if mail::is(from) {
        let document = mail::document(input, from, progress)?;
        return if document.blocks.is_empty() { Err(Error::Lacks("text")) } else { Ok(document) };
    }
    let bytes = fs::read(input)?;
    let folder = input.parent().unwrap_or(Path::new(""));
    let find = |address: &str| Picture::of_address(address).or_else(|| Picture::beside(folder, address));
    let mut losses = Vec::new();
    let mut document = match from {
        Kind::Html => page::read(&html::text_of(&bytes), &find),
        Kind::Md => markdown::read(&text_of(&bytes, &mut losses), &find),
        Kind::Docx => docx::read(bytes)?,
        Kind::Odt => odt::read(bytes)?,
        Kind::Epub => epub::read(bytes)?,
        Kind::Mobi => kindle::read(&bytes)?,
        Kind::Rtf => rtf::read(&bytes)?,
        _ => txt::read(&text_of(&bytes, &mut losses)),
    };
    losses.append(&mut document.losses);
    document.losses = losses;
    if document.blocks.is_empty() { Err(Error::Lacks("text")) } else { Ok(document) }
}

/// Sets a document and says what the pages lack.
pub fn write(input: &Path, from: Kind, output: &Path, name: &str, progress: Progress) -> Result<Vec<String>> {
    let mut document = read(input, from, progress)?;
    tell_missing_pictures(&mut document);
    let losses = set(&document, name, output, progress)?;
    losses.into_iter().for_each(|loss| document.lose(&loss));
    Ok(document.losses)
}

fn tell_missing_pictures(document: &mut Document) {
    let addresses: Vec<Rc<str>> = document
        .all_blocks()
        .flat_map(Block::words)
        .filter_map(|piece| match &piece.what {
            What::Picture(shown) => Some(&shown.source),
            _ => None,
        })
        .filter_map(|source| if let Source::Address(address) = source { Some(address.clone()) } else { None })
        .collect();
    let is_far = |address: &Rc<str>| address.contains("://") || address.starts_with("//");
    if addresses.iter().any(is_far) {
        document.lose(FAR);
    }
    if !addresses.iter().all(is_far) {
        document.lose(MISSING);
    }
}

fn set(document: &Document, name: &str, output: &Path, progress: Progress) -> Result<Vec<String>> {
    let is_done = |share: f32| if progress(share).is_break() { Err(Error::Stopped) } else { Ok(()) };
    let mut writer = Writer::new(BufWriter::new(File::create(output)?))?;
    let pictures = Pictures::read(document, output, &mut writer, &|share| progress(share * 0.5))?;
    let mut losses = pictures.losses.clone();
    let letters = letters_of(document);
    let cast = Cast::new(&letters, &document.language);
    if cast.is_empty() {
        return Err(Error::MissingPart("a font"));
    }
    if cast.lacks {
        losses.push(LACKING.to_owned());
    }
    is_done(0.6)?;
    let mut setter = Setter {
        has_ligatures: has_ligatures(&document.language, &letters),
        is_turned: is_mostly_turned(&document.blocks),
        document,
        cast,
        tree: Tree::new(),
        pictures,
        notes: Vec::new(),
    };
    let mut slabs: Vec<Slab> = Vec::new();
    let ends = document.chapters.iter().copied().chain([document.blocks.len()]);
    let mut from = 0;
    for to in ends {
        let mut chapter = setter.blocks(&document.blocks[from..to], &Manner::TEXT, TEXT, 0, Tree::ROOT);
        chapter.first_mut().into_iter().for_each(|slab| slab.begins_page = true);
        chapter.last_mut().into_iter().for_each(|slab| slab.is_tied = false);
        slabs.append(&mut chapter);
        from = to;
    }
    let mut notes = Vec::new();
    while let Some(note) = setter.notes.get(notes.len()) {
        notes.push(setter.note_at_foot(notes.len(), *note));
    }
    is_done(0.8)?;
    let pages = pages::placed(slabs, notes);
    is_done(0.9)?;
    let title = document.name().unwrap_or_else(|| name.to_owned());
    ink::write(writer, setter, pages, &title)?;
    Ok(losses)
}

/// Every letter that has to be drawn, with its role.
fn letters_of(document: &Document) -> HashSet<(Role, char)> {
    let mut letters = HashSet::new();
    let plain = Manner::TEXT;
    let mut roles: HashMap<Role, HashSet<char>> = HashMap::new();
    let marks = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ -.•–▪☐☑[]";
    roles.entry(plain.look(Style::default(), None).role).or_default().extend(marks.chars());
    let mut add = |style: Style, (is_bold, is_slanted): (bool, bool), text: &str| {
        let role = Manner { is_bold, is_slanted, ..plain }.look(style, None).role;
        roles.entry(role).or_default().extend(text.chars().map(|letter| if letter == '\u{A0}' { ' ' } else { letter }));
        if text.contains(['\u{AD}', '\u{2010}', '\u{2011}']) {
            roles.entry(role).or_default().insert('-');
        }
        let mirrored = text.chars().filter_map(turns::mirrored);
        roles.entry(role).or_default().extend(mirrored);
    };
    let heads = heads_of(document);
    for block in document.all_blocks() {
        let is_title = matches!(block, Block::Table(_));
        let is_bold = !is_title && (matches!(block, Block::Heading { .. }) || heads.contains(&std::ptr::from_ref(block)));
        if let Block::Code { text, .. } = block {
            add(Style::CODE, (false, false), &format!(" ↳{text}"));
        }
        for piece in block.words() {
            let words = match &piece.what {
                What::Text(text) => text.as_str(),
                What::Note(_) => "0123456789",
                What::Picture(shown) => shown.words.as_str(),
                _ => continue,
            };
            add(piece.style, (is_bold, is_title), " []");
            add(piece.style, (is_bold, is_title), words);
        }
    }
    for (role, some) in roles {
        letters.extend(some.into_iter().filter(|letter| !letter.is_control()).map(|letter| (role, letter)));
    }
    letters
}

/// The blocks in cells that name columns, which are set bold.
fn heads_of(document: &Document) -> HashSet<*const Block> {
    let mut heads = HashSet::new();
    for block in document.all_blocks() {
        if let Block::Table(table) = block {
            for field in table.rows.iter().take(table.heads).flatten() {
                super::each(&field.blocks, &mut |block| {
                    heads.insert(std::ptr::from_ref(block));
                });
            }
        }
    }
    heads
}

/// Where i with and without a dot are two letters, f and i must stay apart.
fn has_ligatures(language: &str, letters: &HashSet<(Role, char)>) -> bool {
    let language = language.to_ascii_lowercase();
    let is_turkic = ["tr", "az", "crh", "tt", "kk", "gag"].contains(&language.split(['-', '_']).next().unwrap_or_default());
    !is_turkic && !letters.iter().any(|(_, letter)| matches!(letter, 'ı' | 'İ'))
}
