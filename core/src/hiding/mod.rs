//! Blacks out names, addresses, numbers and words of the user's choice. The pages of the new PDF are pictures, so nothing of the
//! old file is in it but what can be seen, and it is looked at again before it gets its name.

mod find;

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use find::What;
use find::{Find, Line, Spot, Word};

use crate::bind::{self, Bound, Goal, Page};
use crate::error::{Error, Result, guarded};
use crate::kind::Kind;
use crate::layout::{self, Piece};
use crate::media::{self, Progress};
use crate::page::{Paper, Seen, Size};
use crate::pdf::{self, Area, Book, Sheet, Source};
use crate::place::Part;
use crate::text::{self, Placed};

/// A part of a page, in shares of its width and height from the upper left corner on.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub page: usize,
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

/// Something that was found, and the parts of pages that it takes.
#[derive(Clone, Debug, Serialize)]
pub struct Mark {
    pub what: What,
    pub text: String,
    pub places: Vec<Place>,
}

/// The words of all pages, so that they are read once and searched as often as somebody likes.
pub struct Reading {
    pages: Vec<Vec<Line>>,
    /// Where each word is on its page.
    seen: Vec<Vec<Vec<Place>>>,
}

/// Whether something can be blacked out in such a file.
pub fn can(kind: Kind) -> bool {
    bind::has_pages(kind)
}

/// The file as a PDF. A picture becomes one in a folder that goes away again.
struct Opened {
    path: PathBuf,
    _folder: Option<Part>,
}

impl Opened {
    fn of(input: &Path) -> Result<Self> {
        let kind = Kind::of(input)?.ok_or(Error::Unknown)?;
        if kind == Kind::Pdf {
            return Ok(Self { path: input.to_owned(), _folder: None });
        }
        if !can(kind) {
            return Err(Error::CannotBecome { from: kind, to: Kind::Pdf });
        }
        let folder = Part::folder(&std::env::temp_dir().join(format!("converthing-black-out-{}", std::process::id())))?;
        let path = folder.0.join("pages.pdf");
        let pages: Vec<_> =
            (0..bind::count(input)?).map(|number| Page { file: input.to_owned(), number, turns: 0, straighten: false }).collect();
        let goal = Goal { output: &path, overwrite: true, limit: None, searchable: false, about: None };
        bind::bind(&pages, goal, &|_| std::ops::ControlFlow::Continue(())).map_err(|(_, error)| error)?;
        Ok(Self { path, _folder: Some(folder) })
    }
}

impl Reading {
    /// Every page is read as a picture too: words can stand in its pictures, and text that nobody sees can lie elsewhere than
    /// what is seen.
    pub fn of(input: &Path, progress: Progress) -> Result<Self> {
        guarded(|| {
            let opened = Opened::of(input)?;
            let source = Source::open(fs::read(&opened.path)?)?;
            if source.is_excuse() {
                return Err(Error::NoDrawing);
            }
            let numbers: Vec<usize> = (0..source.count()).collect();
            let mut read: HashMap<usize, Vec<Vec<Placed>>> =
                text::places(&opened.path, Kind::Pdf, &numbers, progress)?.into_iter().collect();
            let mut reading = Self { pages: Vec::new(), seen: Vec::new() };
            for number in numbers {
                let sheet = Sheet::of(&source, number)?;
                let written = written(&sheet, number);
                let read =
                    read.remove(&number).unwrap_or_default().into_iter().map(|line| as_line(line, &sheet, number)).collect();
                let is_told = !text::is_a_picture(&sheet.written) && sheet.written.seen >= sheet.written.unseen;
                let (lines, seen) = if is_told { both(written, read) } else { both(read, written) }.into_iter().unzip();
                reading.pages.push(lines);
                reading.seen.push(seen);
            }
            Ok(reading)
        })
    }

    pub fn pages(&self) -> usize {
        self.pages.len()
    }

    /// What looks like it belongs to a person, and these words wherever they stand.
    pub fn marks(&self, wanted: &[String]) -> Vec<Mark> {
        find::find(&self.pages, wanted).into_iter().map(|found| self.mark(found)).collect()
    }

    /// These words alone, wherever they stand.
    pub fn words(&self, wanted: &[String]) -> Vec<Mark> {
        find::own(&self.pages, wanted).into_iter().map(|found| self.mark(found)).collect()
    }

    fn mark(&self, Find { what, spots }: Find) -> Mark {
        let words = |spot: &Spot| self.pages[spot.page][spot.line][spot.words.clone()].iter().map(|word| &word.text[..]);
        let text = spots.iter().flat_map(words).collect::<Vec<_>>().join(" ");
        let places = spots.iter().flat_map(|spot| run(&self.seen[spot.page][spot.line][spot.words.clone()])).collect();
        Mark { what, text, places }
    }
}

type Seated = (Line, Vec<Place>);

/// The words that the file tells, line by line.
fn written(sheet: &Sheet, page: usize) -> Vec<Seated> {
    /// Letters nearer to each other, in heights of them, are of one word.
    const NEAR: f64 = 0.12;
    let mut ways: HashMap<i32, Vec<Piece>> = HashMap::new();
    for (at, word) in sheet.words.iter().enumerate() {
        let Area { left, top, right, bottom } = word.area;
        ways.entry(word.turn).or_default().push(Piece { text: word.text.clone(), left, top, right, bottom, of: vec![at] });
    }
    let mut ways: Vec<_> = ways.into_iter().collect();
    ways.sort_by_key(|(turn, pieces)| (std::cmp::Reverse(pieces.len()), *turn));
    let mut lines = Vec::new();
    for (turn, pieces) in ways {
        for row in layout::blocks(pieces).into_iter().flatten() {
            let (mut line, mut is_open): (Line, bool) = (Vec::new(), false);
            for word in row.iter().flat_map(|piece| &piece.of).map(|&at| &sheet.words[at]) {
                let text = layout::usual(&word.text);
                match line.last_mut() {
                    Some(last) if is_open && word.area.left - last.area.right < NEAR * word.area.height() => {
                        last.text += text.trim();
                        last.area = last.area.with(word.area);
                    }
                    _ => line.push(Word { text: text.trim().to_owned(), area: word.area }),
                }
                is_open = !word.has_space && !text.ends_with(' ');
            }
            let seen = line.iter().map(|word| on_page(grown(word.area), turn, sheet, page)).collect();
            lines.push((line, seen));
        }
    }
    lines
}

/// Capitals with signs above them and the feet of letters reach further than the line says.
fn grown(area: Area) -> Area {
    let high = area.height();
    Area {
        left: area.left - 0.08 * high,
        top: area.top - 0.2 * high,
        right: area.right + 0.08 * high,
        bottom: area.bottom + 0.12 * high,
    }
}

/// Where an area is that was measured with the page turned until its line ran across.
fn on_page(area: Area, turn: i32, sheet: &Sheet, page: usize) -> Place {
    let (sin, cos) = f64::from(turn).to_radians().sin_cos();
    let corners = [(area.left, area.top), (area.right, area.top), (area.left, area.bottom), (area.right, area.bottom)];
    around(corners.map(|(x, y)| ((x * cos - y * sin) / sheet.width, (x * sin + y * cos) / sheet.height)), page)
}

fn around(corners: [(f64, f64); 4], page: usize) -> Place {
    let side =
        |of: fn(&(f64, f64)) -> f64, by: fn(f64, f64) -> f64, from: f64| corners.iter().map(of).fold(from, by).clamp(0.0, 1.0);
    let (left, right) = (side(|at| at.0, f64::min, 1.0), side(|at| at.0, f64::max, 0.0));
    let (top, bottom) = (side(|at| at.1, f64::min, 1.0), side(|at| at.1, f64::max, 0.0));
    Place { page, left, top, width: right - left, height: bottom - top }
}

/// Words that were read, as large as those that the file tells.
fn as_line(line: Vec<Placed>, sheet: &Sheet, page: usize) -> Seated {
    let line = line.into_iter().map(|Placed { text, area, wide, corners }| {
        let to_page = sheet.width.max(sheet.height) / wide;
        let area = Area {
            left: area.left * to_page,
            top: area.top * to_page,
            right: area.right * to_page,
            bottom: area.bottom * to_page,
        };
        (Word { text, area }, around(corners, page))
    });
    line.unzip()
}

/// The first lines, and of the others what stands where those say nothing.
fn both(mut first: Vec<Seated>, others: Vec<Seated>) -> Vec<Seated> {
    const COMMON: f64 = 0.3;
    let known: Vec<Place> = first.iter().flat_map(|(_, seen)| seen).copied().collect();
    for (line, seen) in others {
        let is_new = |place: &Place| {
            let own = place.width * place.height;
            !known.iter().any(|known| {
                let common = |from: f64, long: f64, other: f64, others: f64| (from + long).min(other + others) - from.max(other);
                let (across, down) = (
                    common(place.left, place.width, known.left, known.width),
                    common(place.top, place.height, known.top, known.height),
                );
                across > 0.0 && down > 0.0 && across * down > COMMON * own.min(known.width * known.height)
            })
        };
        let (line, seen): Seated = line.into_iter().zip(seen).filter(|(_, place)| is_new(place)).unzip();
        if !line.is_empty() {
            first.push((line, seen));
        }
    }
    first
}

/// Words beside each other without the room between them, which would tell how many they are. A line that leans stays in
/// parts, as one box around it would cover its neighbours.
fn run(words: &[Place]) -> Vec<Place> {
    let mut made: Vec<Place> = Vec::new();
    for word in words {
        let is_level = |last: &Place| {
            let is_beside = |far: f64, more: f64, high: f64| far.abs() < 0.35 * high && more.abs() < 0.6 * high;
            is_beside(last.top - word.top, last.height - word.height, word.height)
                || is_beside(last.left - word.left, last.width - word.width, word.width)
        };
        match made.last_mut().filter(|last| is_level(last)) {
            Some(last) => {
                let (right, bottom) =
                    ((last.left + last.width).max(word.left + word.width), (last.top + last.height).max(word.top + word.height));
                (last.left, last.top) = (last.left.min(word.left), last.top.min(word.top));
                (last.width, last.height) = (right - last.left, bottom - last.top);
            }
            None => made.push(*word),
        }
    }
    made
}

/// Makes a PDF of pictures of the pages, black in these places.
pub fn black_out(input: &Path, places: &[Place], output: &Path, overwrite: bool, progress: Progress) -> Result<Bound> {
    const FINE: Size = Size::Within { longest: 10_000, dots_an_inch: 300 };
    const DRAWN: f32 = 0.85;
    guarded(|| {
        if output.exists() && (!overwrite || bind::is_same(input, output)) {
            return Err(Error::OutputExists(output.display().to_string()));
        }
        output.parent().map_or(Ok(()), fs::create_dir_all)?;
        let opened = Opened::of(input)?;
        let source = Source::open(fs::read(&opened.path)?)?;
        // Says no when the file forbids that somebody takes something out of it.
        pdf::written(&source, 0)?;
        let paper = Paper::open(&opened.path)?;
        let count = source.count();
        if paper.pages() as usize != count || places.iter().any(|place| place.page >= count) {
            return Err(Error::Lacks("page of that number"));
        }
        let part = Part::of(output)?;
        let mut book = Book::new(BufWriter::new(File::create(&part.0)?), count)?;
        for page in 0..count {
            if progress(DRAWN * page as f32 / count as f32).is_break() {
                return Err(Error::Stopped);
            }
            let mut seen = paper.seen(page as u32, FINE)?;
            places.iter().filter(|place| place.page == page).for_each(|place| cover(&mut seen, place));
            media::put_seen(&mut book, page, seen)?;
        }
        book.finish()?;
        prove(&part.0, count, places, &|done| progress(DRAWN + (1.0 - DRAWN) * done))?;
        let bytes = part.length()?;
        part.finish(output, overwrite)?;
        Ok(Bound { output: output.to_owned(), bytes, losses: Vec::new() })
    })
}

/// The dots of a page that lie in a place, also those that lie in it with a part of them only.
fn dots(place: &Place, width: usize, height: usize) -> [std::ops::Range<usize>; 2] {
    let range = |from: f64, long: f64, all: usize| {
        let ends =
            [(from * all as f64).floor(), ((from + long) * all as f64).ceil()].map(|end| end.clamp(0.0, all as f64) as usize);
        ends[0]..ends[1]
    };
    [range(place.left, place.width, width), range(place.top, place.height, height)]
}

fn cover(seen: &mut Seen, place: &Place) {
    let [across, down] = dots(place, seen.width, seen.height);
    for row in down {
        seen.dots[row * seen.width..][across.clone()].fill([0; 3]);
    }
}

/// Opens the new file as anybody would: it has these pages, says no word, and is black where it has to be.
fn prove(path: &Path, count: usize, places: &[Place], progress: Progress) -> Result<()> {
    const DARK: u8 = 60;
    let source = Source::open(fs::read(path)?)?;
    let paper = Paper::open(path)?;
    if source.count() != count || paper.pages() as usize != count {
        return Err(Error::NotClean);
    }
    for page in 0..count {
        if progress(page as f32 / count as f32).is_break() {
            return Err(Error::Stopped);
        }
        let written = pdf::written(&source, page)?;
        if written.seen + written.unseen > 0 {
            return Err(Error::NotClean);
        }
        let mut here = places.iter().filter(|place| place.page == page).peekable();
        if here.peek().is_none() {
            continue;
        }
        let seen = paper.seen(page as u32, Size::Within { longest: 3000, dots_an_inch: 150 })?;
        let is_black = |place: &Place| {
            let [across, down] = dots(place, seen.width, seen.height);
            // At its edge a dot can be of both sides.
            let inner = |range: std::ops::Range<usize>| {
                if range.len() > 2 { range.start + 1..range.end - 1 } else { range.start..range.start }
            };
            inner(down)
                .all(|row| seen.dots[row * seen.width..][inner(across.clone())].iter().flatten().all(|&light| light < DARK))
        };
        if !here.all(is_black) {
            return Err(Error::NotClean);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(left: f64, top: f64, width: f64, height: f64) -> Place {
        Place { page: 0, left, top, width, height }
    }

    #[test]
    fn dots_at_the_edge_are_covered_too() {
        let mut seen = Seen { width: 10, height: 10, dots: vec![[255; 3]; 100], dots_an_inch: 72.0 };
        cover(&mut seen, &place(0.25, 0.41, 0.2, 0.18));
        let black: Vec<usize> = (0..100).filter(|&at| seen.dots[at] == [0; 3]).collect();
        assert_eq!(black, [42, 43, 44, 52, 53, 54]);
        cover(&mut seen, &place(0.9, 0.9, 0.5, 0.5));
        assert_eq!(seen.dots[99], [0; 3]);
    }

    #[test]
    fn words_of_a_level_line_become_one_box() {
        let level = [place(0.1, 0.1, 0.1, 0.02), place(0.22, 0.101, 0.1, 0.02)];
        assert_eq!(run(&level).len(), 1);
        let leaning = [place(0.1, 0.1, 0.1, 0.02), place(0.22, 0.12, 0.1, 0.02)];
        assert_eq!(run(&leaning).len(), 2);
        let upright = [place(0.1, 0.1, 0.02, 0.1), place(0.1, 0.22, 0.02, 0.1)];
        assert_eq!(run(&upright).len(), 1);
    }
}
