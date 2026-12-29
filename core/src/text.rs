//! The text of documents and pictures, as a plain file or laid over the pages it was read from.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;

use crate::document::Loss;
use crate::error::{Error, Result};
use crate::kind::Kind;
use crate::layout::{self, Piece};
use crate::look::{Looks, level, upright};
use crate::matrix::Matrix;
use crate::media::{self, Progress};
use crate::page::{Paper, Size};
use crate::pdf::{self, Area, Book, Source, Unseen, Written};
use crate::qr;
use crate::reader::{Grey, LONGEST, Reader, Text, turned_back};
use crate::vector::Point;

pub const READ: &str = "read from a picture, so letters may be wrong";
pub const FOREIGN: &str = "Windows has no reader for its language here, so many letters may be wrong";

pub fn can(from: Kind, to: Kind) -> bool {
    to == Kind::Txt && (is_document(from) || media::is_picture(from))
}

fn is_document(kind: Kind) -> bool {
    matches!(kind, Kind::Pdf | Kind::Ai)
}

/// Writes the text of all pages. What the file says as text is taken from it; the rest is read from the pages as pictures.
pub fn write(input: &Path, from: Kind, output: &Path, language: Option<&str>, progress: Progress) -> Result<Vec<Loss>> {
    let mut pages = Vec::new();
    let mut unread = Vec::new();
    if is_document(from) {
        let source = Source::open(fs::read(input)?)?;
        if source.is_excuse() {
            return Err(Error::NoDrawing);
        }
        for number in 0..source.count() {
            let written = pdf::written(&source, number)?;
            if is_a_picture(&written) {
                unread.push(number);
            }
            pages.push(written.ways.into_iter().map(layout::text).collect::<Vec<_>>().join("\n"));
        }
    } else {
        pages = vec![String::new(); media::sheets(input, from)?];
        unread.extend(0..pages.len());
    }
    let mut found = Found::default();
    for (number, Read { text, .. }) in read_with(input, from, &unread, (false, language), progress)? {
        found.add(&text);
        if !text.lines.is_empty() {
            pages[number] = layout::text(text.lines.into_iter().flatten().collect());
        }
    }
    found.empty = pages.iter().filter(|page| page.is_empty()).count();
    pages.retain(|page| !page.is_empty());
    let mut losses = found.losses();
    if pages.is_empty() {
        pages = if media::is_picture(from) {
            qr::in_picture(input, from).unwrap_or_default()
        } else {
            drawn_codes(input, from, &unread)?
        };
        if pages.is_empty() {
            return Err(Error::Lacks("text"));
        }
        losses =
            vec![Loss { layer: String::new(), what: "no text was found in the picture, so this is what its code says".into() }];
    }
    // As Windows ends its lines.
    fs::write(output, pages.join("\n").replace('\n', "\r\n"))?;
    Ok(losses)
}

/// What the codes on these pages of a document say.
fn drawn_codes(input: &Path, from: Kind, pages: &[usize]) -> Result<Vec<String>> {
    /// Whoever has more pages without a single letter has no label with a code.
    const MOST: usize = 50;
    let mut open = Opened { leaves: media::Leaves::of(input, from), paper: None };
    let mut texts = Vec::new();
    for page in pages.iter().take(MOST) {
        texts.extend(qr::said(&picture(input, from, &mut open, *page)?));
    }
    Ok(texts)
}

/// Writes a PDF that looks the same and whose text can be found and copied. Pages that say their text already stay as they
/// are.
pub fn make_searchable(input: &Path, output: &Path, language: Option<&str>, progress: Progress) -> Result<Vec<Loss>> {
    match add_text(input, output, language, progress)? {
        (true, losses) => Ok(losses),
        (false, losses) if losses.is_empty() => Err(Error::Searchable),
        (false, _) => Err(Error::Lacks("text")),
    }
}

/// The same for a file that may have nothing to read. Then nothing is written, and the first of the two is false.
pub fn add_text(input: &Path, output: &Path, language: Option<&str>, progress: Progress) -> Result<(bool, Vec<Loss>)> {
    const READING: f32 = 0.95;
    let source = Source::open(fs::read(input)?)?;
    if source.is_signed() {
        return Err(Error::Signed);
    }
    let mut unread = Vec::new();
    for number in 0..source.count() {
        if is_a_picture(&pdf::written(&source, number)?) {
            unread.push(number);
        }
    }
    let (mut words, mut found) = (HashMap::new(), Found::default());
    let reading = |done: f32| progress(done * READING);
    for (number, Read { text, width, height, .. }) in read_with(input, Kind::Pdf, &unread, (false, language), &reading)? {
        found.add(&text);
        if !text.lines.is_empty() {
            let to_part = Matrix([1.0 / width as f64, 0.0, 0.0, 1.0 / height as f64, 0.0, 0.0]);
            let to_page = text.to_picture(width, height).then(to_part).then(pdf::drawn_to_page(&source, number)?);
            words.insert(number, text.lines.iter().flat_map(|line| unseen(line, to_page)).collect::<Vec<_>>());
        }
    }
    if words.is_empty() {
        return Ok((false, found.losses()));
    }
    let mut book = Book::new(BufWriter::new(File::create(output)?), source.count())?;
    let mut lost = book.take_with_text(&source, &words, &|done| progress(READING + (1.0 - READING) * done))?;
    lost.extend(book.finish()?);
    let losses = lost.into_iter().map(|what| Loss { layer: String::new(), what });
    Ok((true, losses.chain(found.losses()).collect()))
}

/// The words of a line, and the room between them as words of their own. All are as high as the line, so that it is marked
/// as one.
fn unseen(line: &[Piece], to_page: Matrix) -> Vec<Unseen> {
    let top = line.iter().map(|word| word.top).fold(f64::MAX, f64::min);
    let bottom = line.iter().map(|word| word.bottom).fold(f64::MIN, f64::max);
    let place = |text: &str, left: f64, right: f64| {
        let [corner, along, up] = [(left, bottom), (right, bottom), (left, top)].map(|(x, y)| to_page.apply(x, y));
        let from_corner = |to: Point| (to.x - corner.x, to.y - corner.y);
        Unseen { text: text.to_owned(), corner: (corner.x, corner.y), along: from_corner(along), up: from_corner(up) }
    };
    let mut words = Vec::new();
    for (at, word) in line.iter().enumerate() {
        words.push(place(word.text.trim_end(), word.left, word.right));
        if let Some(next) = line.get(at + 1).filter(|next| word.text.ends_with(' ') && next.left > word.right) {
            words.push(place(" ", word.right, next.left));
        }
    }
    words
}

/// A page that was read as a picture: its lines, how wide and high it is once it stands upright, and by how much its lines lean.
pub struct Scan {
    pub page: usize,
    pub lines: Vec<Vec<Piece>>,
    pub width: f64,
    pub height: f64,
    pub looks: Looks,
    /// The language it was read in.
    pub language: String,
    /// Leads from its dots to the page as it is seen, 1 wide and 1 high from the upper left corner on.
    pub to_page: Matrix,
}

/// Reads these pages of a document as pictures, and tells what there is to say about that.
pub fn scans(input: &Path, pages: &[usize], language: Option<&str>, progress: Progress) -> Result<(Vec<Scan>, Vec<String>)> {
    let (mut found, mut out) = (Found::default(), Vec::new());
    for (page, read) in read_with(input, Kind::Pdf, pages, (true, language), progress)? {
        let to_page = read.to_page();
        let Read { text, width, height, looks, language, .. } = read;
        found.add(&text);
        let (width, height) = if text.turns % 2 == 1 { (height, width) } else { (width, height) };
        out.push(Scan { page, lines: text.lines, width: width as f64, height: height as f64, looks, language, to_page });
    }
    Ok((out, found.losses().into_iter().map(|loss| loss.what).collect()))
}

/// A word that was read, and where it is.
pub struct Placed {
    pub text: String,
    /// In dots of the picture once it stands upright, whose longer side has `wide` of them.
    pub area: Area,
    pub wide: f64,
    /// Its corners on the page as it is seen, 1 wide and 1 high from the upper left corner on.
    pub corners: [(f64, f64); 4],
}

/// Reads these pages as pictures and tells where each word is, line by line.
pub fn places(input: &Path, from: Kind, pages: &[usize], progress: Progress) -> Result<Vec<(usize, Vec<Vec<Placed>>)>> {
    let read = read(input, from, pages, progress)?;
    let placed = |read: Read| {
        let to_page = read.to_page();
        let Read { text, width, height, .. } = read;
        let word = |word: Piece| {
            // What was read has no room around its ink.
            let near = 0.12 * (word.bottom - word.top);
            let area = Area { left: word.left, top: word.top, right: word.right, bottom: word.bottom };
            let own = area.grown(near);
            let corners = [(own.left, own.top), (own.right, own.top), (own.left, own.bottom), (own.right, own.bottom)];
            let corners = corners.map(|(x, y)| to_page.apply(x, y)).map(|at| (at.x, at.y));
            Placed { text: word.text.trim().to_owned(), area, wide: width.max(height) as f64, corners }
        };
        text.lines.into_iter().map(|line| line.into_iter().map(word).collect()).collect()
    };
    Ok(read.into_iter().map(|(page, read)| (page, placed(read))).collect())
}

/// Whether what can be read on a page is in its pictures or curves.
pub fn is_a_picture(page: &Written) -> bool {
    /// A scan can bear a number or a stamp that is text.
    const STAMP: usize = 100;
    let letters = page.seen + page.unseen;
    let is_scan = page.pictures > 0.5 && page.unseen == 0 && page.seen < STAMP;
    letters == 0 || is_scan || page.unknown * 3 > letters
}

/// What was read on a page, and the dots of the picture it was read from.
struct Read {
    text: Text,
    width: usize,
    height: usize,
    /// Empty unless they are wanted.
    looks: Looks,
    /// By how much the picture leaned that the places are in, where that was set level before.
    lean: f64,
    language: String,
}

impl Read {
    fn to_page(&self) -> Matrix {
        let (width, height) = (self.width as f64, self.height as f64);
        let lean = if self.lean == 0.0 { self.text.lean } else { self.lean };
        turned_back(self.text.turns, lean, (width, height)).then(Matrix([1.0 / width, 0.0, 0.0, 1.0 / height, 0.0, 0.0]))
    }
}

fn read(input: &Path, from: Kind, pages: &[usize], progress: Progress) -> Result<Vec<(usize, Read)>> {
    read_with(input, from, pages, (false, None), progress)
}

/// Reads these pages as pictures, several at a time.
fn read_with(
    input: &Path,
    from: Kind,
    pages: &[usize],
    (has_looks, language): (bool, Option<&str>),
    progress: Progress,
) -> Result<Vec<(usize, Read)>> {
    /// Each needs room for a whole page in dots.
    const MOST: usize = 4;
    let hands = thread::available_parallelism().map_or(1, |all| all.get() / 2).clamp(1, MOST).min(pages.len());
    let next = AtomicUsize::new(0);
    let work = |tell: mpsc::Sender<Result<(usize, Read)>>| {
        let (mut reader, mut open) = (None, Opened { leaves: media::Leaves::of(input, from), paper: None });
        while let Some(&page) = pages.get(next.fetch_add(1, Ordering::Relaxed)) {
            let picture = picture(input, from, &mut open, page);
            let read = picture.and_then(|mut picture| {
                // The dots of a code look like letters here and there.
                qr::hide(&mut picture);
                let reader = opened(&mut reader, || Ok(Reader::new()?.told(language)))?;
                let mut text = reader.read(&picture)?;
                let mut lean = 0.0;
                let looks = if has_looks && !text.lines.is_empty() {
                    let level = level(&picture, &text);
                    let new = level.as_ref().map(|(level, _)| reader.read_level(level, &text)).transpose()?.flatten();
                    let upright = match (level, new) {
                        (Some((level, own)), Some(new)) => {
                            (text, lean) = (new, own);
                            level
                        }
                        _ => upright(&picture, &text),
                    };
                    Looks::of(&upright, &text, &reader.again(&upright)?)
                } else {
                    Looks::default()
                };
                let language = reader.language().to_owned();
                Ok((page, Read { text, width: picture.width, height: picture.height, looks, lean, language }))
            });
            if tell.send(read).is_err() {
                break;
            }
        }
    };
    thread::scope(|scope| {
        let (tell, told) = mpsc::channel();
        for tell in std::iter::repeat_n(tell, hands) {
            scope.spawn(|| work(tell));
        }
        let mut all = Vec::new();
        loop {
            // Leaving drops `told`, and that ends the work.
            if progress(all.len() as f32 / pages.len().max(1) as f32).is_break() {
                return Err(Error::Stopped);
            }
            match told.recv() {
                Ok(read) => all.push(read?),
                Err(_) if all.len() == pages.len() => break,
                Err(_) => return Err(Error::Broken),
            }
        }
        all.sort_by_key(|(page, _)| *page);
        Ok(all)
    })
}

/// What pages are read from, so that it is opened once for all of them.
struct Opened<'a> {
    leaves: media::Leaves<'a>,
    /// The document as Windows opened it, once it had to.
    paper: Option<Paper>,
}

fn picture(input: &Path, from: Kind, open: &mut Opened, page: usize) -> Result<Grey> {
    /// Small print needs it; more shows nothing new.
    const FINE: u32 = 300;
    if !is_document(from) {
        return open.leaves.grey(page, LONGEST);
    }
    let page = u32::try_from(page).map_err(|_| Error::Lacks("page of that number"))?;
    let paper = opened(&mut open.paper, || Paper::open(input))?;
    Ok(paper.grey(page, Size::Within { longest: LONGEST as u32, dots_an_inch: FINE })?.0)
}

fn opened<T>(known: &mut Option<T>, open: impl FnOnce() -> Result<T>) -> Result<&mut T> {
    match known {
        Some(known) => Ok(known),
        none => Ok(none.insert(open()?)),
    }
}

/// What there is to say about the pages that were read.
#[derive(Default)]
struct Found {
    has_read: bool,
    is_foreign: bool,
    empty: usize,
}

impl Found {
    fn add(&mut self, text: &Text) {
        let is_empty = text.lines.is_empty();
        self.has_read |= !is_empty;
        self.empty += usize::from(is_empty);
        self.is_foreign |= text.is_foreign;
    }

    fn losses(&self) -> Vec<Loss> {
        let found_none = match self.empty {
            0 => None,
            1 => Some("no text was found on 1 page".to_owned()),
            many => Some(format!("no text was found on {many} pages")),
        };
        let read = self.has_read.then(|| READ.to_owned());
        let foreign = self.is_foreign.then(|| FOREIGN.to_owned());
        let losses = [foreign.or(read), found_none].into_iter().flatten();
        losses.map(|what| Loss { layer: String::new(), what }).collect()
    }
}
