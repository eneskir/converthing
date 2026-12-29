//! Pages that were read as pictures: which font their letters are nearest to, how large and how heavy they are.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use super::row::most_common;
use crate::fonts::{Font, Shelf};
use crate::layout::Piece;
use crate::look::Look;
use crate::pdf::{ABOVE, Area, BELOW, Sheet, Word};
use crate::scanned::{self, Fix};
use crate::text::Scan;
use crate::vector::{Point, Segment};

/// The fonts that letters are mostly set in. Of two that are as wide, the first is taken.
const FAMILIES: [&str; 24] = [
    "Arial",
    "Times New Roman",
    "Calibri",
    "Cambria",
    "Georgia",
    "Verdana",
    "Tahoma",
    "Segoe UI",
    "Courier New",
    "Garamond",
    "Aptos",
    "Trebuchet MS",
    "Palatino Linotype",
    "Book Antiqua",
    "Bookman Old Style",
    "Century Schoolbook",
    "Century Gothic",
    "Franklin Gothic Book",
    "Candara",
    "Constantia",
    "Corbel",
    "Consolas",
    "Inter",
    "Open Sans",
];

/// How far the ink of a glyph reaches, and its width, all in parts of the size.
#[derive(Clone, Copy)]
struct Reach {
    left: f64,
    right: f64,
    top: f64,
    bottom: f64,
    width: f64,
    /// How much paper it covers.
    ink: f64,
}

/// A font, and what was already asked about its letters.
struct Measured {
    font: Font,
    known: RefCell<HashMap<char, Option<(u32, Reach)>>>,
}

impl Measured {
    fn new(font: Font) -> Self {
        Self { font, known: RefCell::default() }
    }

    fn reach(&self, letter: char) -> Option<(u32, Reach)> {
        const STEPS: usize = 6;
        *self.known.borrow_mut().entry(letter).or_insert_with(|| {
            let glyph = self.font.glyph(letter)?;
            let width = self.font.width(glyph);
            let mut reach = Reach { left: f64::MAX, right: f64::MIN, top: f64::MIN, bottom: f64::MAX, width, ink: 0.0 };
            let (mut first, mut last) = (Point { x: 0.0, y: 0.0 }, Point { x: 0.0, y: 0.0 });
            for segment in self.font.face().path(glyph)? {
                let points = match segment {
                    Segment::Move(to) | Segment::Line(to) => [to; 3],
                    Segment::Curve(one, other, to) => [one, other, to],
                    Segment::Close => continue,
                };
                if matches!(segment, Segment::Move(_)) {
                    reach.ink += last.x * first.y - first.x * last.y;
                    (first, last) = (points[2], points[2]);
                }
                let mut before = last;
                for step in 1..=STEPS {
                    let to = on_curve([last, points[0], points[1], points[2]], step as f64 / STEPS as f64);
                    reach.ink += before.x * to.y - to.x * before.y;
                    before = to;
                }
                last = points[2];
                for at in points {
                    reach.left = reach.left.min(at.x);
                    reach.right = reach.right.max(at.x);
                    reach.top = reach.top.max(at.y);
                    reach.bottom = reach.bottom.min(at.y);
                }
            }
            reach.ink += last.x * first.y - first.x * last.y;
            reach.ink = reach.ink.abs() / 2.0;
            (reach.left <= reach.right).then_some((glyph, reach))
        })
    }

    /// How wide the ink of a word is, in parts of its size.
    fn width(&self, text: &str) -> Option<f64> {
        let letters: Vec<_> = text.chars().map(|letter| self.reach(letter)).collect::<Option<_>>()?;
        let ((_, first), (_, last)) = (letters.first()?, letters.last()?);
        let between: f64 = letters.windows(2).map(|pair| self.font.between(pair[0].0, pair[1].0)).sum();
        let all: f64 = letters.iter().map(|(_, reach)| reach.width).sum();
        Some(all + between - first.left - (last.width - last.right)).filter(|width| *width > 0.0)
    }

    /// How much paper a word covers, in parts of the square of its size.
    fn ink(&self, text: &str) -> Option<f64> {
        text.chars().map(|letter| Some(self.reach(letter)?.1.ink)).sum::<Option<f64>>().filter(|ink| *ink > 0.0)
    }

    /// How far the ink of a word is from what it would be in this font and size, across and down, each as a share.
    fn far(&self, text: &str, area: Area, size: f64) -> Option<(f64, f64)> {
        let letters: Vec<_> = text.chars().map(|letter| self.reach(letter)).collect::<Option<_>>()?;
        let top = letters.iter().map(|(_, reach)| reach.top).fold(f64::MIN, f64::max);
        let bottom = letters.iter().map(|(_, reach)| reach.bottom).fold(f64::MAX, f64::min);
        let across = area.width() / (self.width(text)? * size) - 1.0;
        Some((across.abs(), (area.height() / ((top - bottom) * size) - 1.0).abs()))
    }

    /// How far the ink of a line reaches below where its letters stand, in parts of its size.
    fn below(&self, line: &[Piece]) -> f64 {
        let letters = line.iter().flat_map(|word| word.text.trim().chars());
        -letters.filter_map(|letter| self.reach(letter)).map(|(_, reach)| reach.bottom).fold(0.0, f64::min)
    }
}

/// The font that is as wide as the words of these pages.
struct Fitted {
    family: Rc<str>,
    usual: Measured,
    bold: Option<Measured>,
}

/// The sizes that its words of three letters and more tell, each with how many letters say so.
fn sizes<'a>(line: impl Iterator<Item = (&'a Piece, f64)>, font: &Measured) -> Vec<(f64, usize)> {
    const FEWEST: usize = 3;
    line.filter_map(|(word, width)| {
        let text = word.text.trim();
        let count = text.chars().count();
        (count >= FEWEST).then(|| font.width(text).map(|own| (width / own, count)))?
    })
    .collect()
}

/// The one in the middle, letters counted.
fn middle(sizes: &mut [(f64, usize)]) -> Option<f64> {
    sizes.sort_by(|one, other| one.0.total_cmp(&other.0));
    let half = sizes.iter().map(|(_, count)| count).sum::<usize>() / 2;
    let mut seen = 0;
    sizes
        .iter()
        .find(|(_, count)| {
            seen += count;
            seen > half
        })
        .map(|(size, _)| *size)
}

fn widths(scan: &Scan, line: usize) -> impl Iterator<Item = (&Piece, f64)> {
    let looks = scan.looks.words.get(line).map(Vec::as_slice).unwrap_or_default();
    scan.lines[line].iter().zip(looks).map(|(word, look)| (word, look.area.width()))
}

impl Fitted {
    /// None when too little is known, or no font is near.
    fn of(scans: &[Scan]) -> Option<Self> {
        /// So many letters tell enough.
        const ENOUGH: usize = 6000;
        const FEWEST: usize = 60;
        /// Of the width of a word. Edges of ink are seen to a dot or so.
        const FARTHEST: f64 = 0.035;
        let shelf = Shelf::new();
        let far = |font: &Measured| {
            let (mut far, mut all) = (0.0, 0);
            for scan in scans {
                for line in 0..scan.lines.len() {
                    let mut sizes = sizes(widths(scan, line), font);
                    if sizes.len() < 2 || all > ENOUGH {
                        continue;
                    }
                    let Some(size) = middle(&mut sizes) else { continue };
                    for (own, count) in sizes {
                        // One that was read wrong says nothing.
                        far += (own / size - 1.0).abs().min(0.12) * count as f64;
                        all += count;
                    }
                }
            }
            (all >= FEWEST).then(|| far / all as f64)
        };
        let found = FAMILIES.iter().filter_map(|family| {
            let usual = Measured::new(shelf.find(family, 400, 100.0, false)?);
            Some((far(&usual)?, *family, usual))
        });
        let (far, family, usual) = found.min_by(|one, other| one.0.total_cmp(&other.0))?;
        let bold = shelf.find(family, 700, 100.0, false).map(Measured::new);
        (far < FARTHEST).then(|| Self { family: family.into(), usual, bold })
    }

    /// What a word says, once its ink had a word in it: which of two readings is as wide, and whether a letter is large that
    /// looks the same when it is small.
    fn text(&self, read: &str, look: &Look, size: f64, is_bold: bool) -> String {
        const CLEARER: f64 = 0.02;
        /// Of its height: large and small letters are farther apart, and ink is seen better than this.
        const WRONG: f64 = 0.1;
        const RIGHT: f64 = 0.05;
        let font = self.font(is_bold);
        let far = |text: &str| font.far(text, look.area, size);
        let mut text = read.to_owned();
        if let Some(other) = &look.other
            && let (Some(own), Some(new)) = (far(&text), far(other))
            && new.0 + new.1 + CLEARER < own.0 + own.1
        {
            text.clone_from(other);
        }
        let mut letters = text.chars();
        let swapped = letters.next().filter(|first| "ckopsuvwxz".contains(first.to_ascii_lowercase())).map(|first| {
            let first = if first.is_ascii_lowercase() { first.to_ascii_uppercase() } else { first.to_ascii_lowercase() };
            format!("{first}{}", letters.as_str())
        });
        match (far(&text), swapped.as_deref().and_then(far)) {
            (Some(own), Some(new)) if own.1 > WRONG && new.1 < RIGHT => swapped.unwrap_or(text),
            _ => text,
        }
    }

    fn font(&self, is_bold: bool) -> &Measured {
        self.bold.as_ref().filter(|_| is_bold).unwrap_or(&self.usual)
    }

    /// How large a line is in the dots of its page.
    fn size(&self, scan: &Scan, line: usize, is_bold: bool) -> Option<f64> {
        middle(&mut sizes(widths(scan, line), self.font(is_bold)))
    }
}

/// How large a line is, by the height of its ink.
struct Tall {
    usual: f64,
}

impl Tall {
    fn of(scan: &Scan) -> Self {
        let lines = scan.lines.iter().map(|line| (reach(line).1 - reach(line).0, line.len()));
        Self { usual: most_common(lines, 2.0).unwrap_or(1.0) }
    }

    fn size(&self, line: &[Piece]) -> f64 {
        let (top, bottom) = reach(line);
        // Lines without long letters are not as high as others of their size.
        let is_usual = (0.72..1.25).contains(&((bottom - top) / self.usual));
        (if is_usual { self.usual } else { bottom - top }) / (ABOVE + BELOW)
    }
}

fn reach(line: &[Piece]) -> (f64, f64) {
    line.iter().fold((f64::MAX, f64::MIN), |(top, bottom), word| (top.min(word.top), bottom.max(word.bottom)))
}

/// How heavy the letters of pages are for the most part.
enum Weights {
    /// How many dots there are for each that the found font would have.
    Ink(f64),
    /// How wide strokes are beside the height of their line.
    Stem(f64),
    Unknown,
}

impl Weights {
    fn of(scans: &[Scan], fitted: Option<&Fitted>) -> Self {
        let mut own = Vec::new();
        for scan in scans {
            let tall = Tall::of(scan);
            for (line, looks) in scan.looks.words.iter().enumerate() {
                let words = scan.lines[line].iter().zip(looks);
                let count = |word: &Piece| word.text.trim().chars().count();
                match fitted {
                    Some(fitted) => {
                        let Some(size) = fitted.size(scan, line, false) else { continue };
                        let more = |(word, look): (&Piece, &Look)| Some((dots(&fitted.usual, word, look, size)?, count(word)));
                        own.extend(words.filter_map(more));
                    }
                    None => {
                        let size = tall.size(&scan.lines[line]);
                        own.extend(words.filter_map(|(word, look)| Some((look.stem? / size, count(word)))));
                    }
                }
            }
        }
        match (middle(&mut own), fitted) {
            (Some(usual), Some(_)) => Self::Ink(usual),
            (Some(usual), None) => Self::Stem(usual),
            (None, _) => Self::Unknown,
        }
    }

    /// Whether a line is heavy, and which of its words are.
    fn line(&self, fitted: Option<&Fitted>, scan: &Scan, line: usize) -> (bool, Vec<bool>) {
        /// Of what is usual, where the font is not known.
        const HEAVY: f64 = 1.25;
        /// How much nearer to the other weight a word must be than the rest of its line.
        const APART: f64 = 0.08;
        /// Fewer letters tell too little by themselves.
        const FEWEST: usize = 3;
        let words = &scan.lines[line];
        let looks = scan.looks.words.get(line).map(Vec::as_slice).unwrap_or_default();
        let count = |word: &Piece| word.text.trim().chars().count();
        let all_alike = |is_bold: bool| (is_bold, vec![is_bold; words.len()]);
        match (self, fitted) {
            (Self::Ink(usual), Some(fitted)) => {
                let Some(bold) = &fitted.bold else { return all_alike(false) };
                let sizes = (fitted.size(scan, line, false), fitted.size(scan, line, true));
                let (Some(light_size), Some(bold_size)) = sizes else { return all_alike(false) };
                // More than 0 is nearer to the heavy font than to the light one.
                let nearer = |word: &Piece, look: &Look, light: f64, heavy: f64| {
                    let light = dots(&fitted.usual, word, look, light)? / usual;
                    Some((light * (dots(bold, word, look, heavy)? / usual)).ln())
                };
                let all = words
                    .iter()
                    .zip(looks)
                    .filter_map(|(word, look)| Some((nearer(word, look, light_size, bold_size)?, count(word))));
                let (sum, letters) = all.fold((0.0, 0), |(sum, all), (own, count)| (sum + own * count as f64, all + count));
                let is_bold = letters >= FEWEST && sum > 0.0;
                let (size, least) = if is_bold { (bold_size, -APART) } else { (light_size, APART) };
                let own = |(at, word): (usize, &Piece)| {
                    let own = looks.get(at).filter(|_| count(word) >= FEWEST);
                    own.and_then(|look| nearer(word, look, size, size)).map_or(is_bold, |own| own > least)
                };
                (is_bold, words.iter().enumerate().map(own).collect())
            }
            (Self::Stem(usual), None) => {
                let size = Tall::of(scan).size(words);
                let is_heavy = |look: &Look| look.stem.is_some_and(|stem| stem / size > HEAVY * usual);
                let heavy = words.iter().zip(looks).filter(|(_, look)| is_heavy(look)).map(|(word, _)| count(word));
                all_alike(heavy.sum::<usize>() * 2 > words.iter().map(count).sum())
            }
            _ => all_alike(false),
        }
    }
}

/// The dots of a word for each that it would have in this font and size.
fn dots(font: &Measured, word: &Piece, look: &Look, size: f64) -> Option<f64> {
    Some(look.ink as f64 / (font.ink(word.text.trim())? * size * size)).filter(|dots| *dots > 0.0)
}

fn on_curve([from, one, other, to]: [Point; 4], part: f64) -> Point {
    let rest = 1.0 - part;
    let weights = [rest * rest * rest, 3.0 * rest * rest * part, 3.0 * rest * part * part, part * part * part];
    let along = |of: fn(Point) -> f64| [from, one, other, to].into_iter().zip(weights).map(|(at, weight)| of(at) * weight).sum();
    Point { x: along(|at| at.x), y: along(|at| at.y) }
}

/// How many points a dot of a scan is.
fn step(scan: &Scan, sheet: &Sheet) -> f64 {
    (sheet.width * sheet.height / (scan.width * scan.height)).sqrt()
}

/// Gives lines of almost one size the one that most letters near it have. A short line tells its own only roughly.
fn make_alike(scans: &[Scan], all: &mut [Vec<(f64, Vec<bool>)>]) {
    const NEAR: f64 = 0.045;
    /// The same for lines that together have fewer letters than this.
    const ROUGH: f64 = 0.09;
    const FEW: usize = 40;
    let letters = |line: &[Piece]| line.iter().map(|word| word.text.trim().chars().count()).sum::<usize>();
    let mut left: Vec<(f64, usize)> = Vec::new();
    for (scan, lines) in scans.iter().zip(all.iter()) {
        left.extend(scan.lines.iter().zip(lines).map(|(line, (size, _))| (*size, letters(line))));
    }
    let is_near = |one: f64, other: f64| (one / other - 1.0).abs() < NEAR;
    let mut sizes: Vec<(f64, f64)> = Vec::new();
    while !left.is_empty() {
        let around = |size: f64| left.iter().filter(|(other, _)| is_near(*other, size)).map(|(_, count)| count).sum::<usize>();
        let Some(most) = left.iter().map(|(size, _)| *size).max_by_key(|&size| around(size)) else { break };
        let mut near: Vec<_> = left.iter().copied().filter(|(size, _)| is_near(*size, most)).collect();
        left.retain(|(size, _)| !is_near(*size, most));
        let count: usize = near.iter().map(|(_, count)| count).sum();
        let own = middle(&mut near).unwrap_or(most);
        let far = |known: &(f64, f64)| (known.1 / own - 1.0).abs();
        let known = sizes.iter().copied().filter(|known| count < FEW && far(known) < ROUGH);
        let known = known.min_by(|one, other| far(one).total_cmp(&far(other)));
        sizes.push((most, known.map_or(own, |(_, common)| common)));
    }
    for (size, _) in all.iter_mut().flatten() {
        *size = sizes.iter().find(|(most, _)| is_near(*size, *most)).map_or(*size, |(_, common)| *common);
    }
}

/// What somebody sees of a page that was read. Its words are those that `put` made of the scan.
pub fn seen(sheet: &Sheet, scan: &Scan) -> scanned::Page {
    let places = scan.lines.iter().enumerate().flat_map(|(line, words)| (0..words.len()).map(move |word| (line, word)));
    let seen = |((line, word), own): ((usize, usize), &Word)| {
        let look = &scan.looks.words[line][word];
        let corners = [(look.area.left, look.area.top), (look.area.right, look.area.top), (look.area.left, look.area.bottom)];
        let last = (look.area.right, look.area.bottom);
        let corners = corners.into_iter().chain([last]).map(|(x, y)| scan.to_page.apply(x, y));
        let [mut left, mut top, mut right, mut bottom] = [1.0f64, 1.0, 0.0, 0.0];
        for at in corners {
            (left, top) = (left.min(at.x), top.min(at.y));
            (right, bottom) = (right.max(at.x), bottom.max(at.y));
        }
        scanned::Word {
            line,
            word,
            text: own.text.clone(),
            other: look.other.clone().filter(|_| look.is_doubtful(&own.text)),
            left: own.area.left,
            width: own.area.width(),
            base: own.base,
            size: own.size,
            is_bold: own.is_bold,
            place: [left, top, right - left, bottom - top],
        }
    };
    scanned::Page {
        page: scan.page,
        width: sheet.width,
        height: sheet.height,
        language: scan.language.clone(),
        family: sheet.words.first().map(|word| word.family.to_string()).unwrap_or_default(),
        words: places.zip(&sheet.words).map(seen).collect(),
        rules: sheet.lines.iter().map(|rule| [rule.left, rule.top, rule.width(), rule.height()]).collect(),
    }
}

/// Puts what was read from the pictures of pages in the place of those, or what somebody wrote instead. Tells whether the
/// font was found.
pub fn put(sheets: &mut [Sheet], scans: &[Scan], fixes: &[Fix]) -> bool {
    let fixes: HashMap<_, _> = fixes.iter().map(|fix| ((fix.page, fix.line, fix.word), &fix.text)).collect();
    let fitted = Fitted::of(scans);
    let weights = Weights::of(scans, fitted.as_ref());
    let family = fitted.as_ref().map(|fitted| fitted.family.clone()).unwrap_or_default();
    // In points, and which words are heavy.
    let lines = |scan: &Scan, sheet: &Sheet| {
        let (tall, step) = (Tall::of(scan), step(scan, sheet));
        let line = |line: usize| {
            let (is_bold, heavy) = weights.line(fitted.as_ref(), scan, line);
            let size = fitted.as_ref().and_then(|fitted| fitted.size(scan, line, is_bold));
            (size.unwrap_or_else(|| tall.size(&scan.lines[line])) * step, heavy)
        };
        (0..scan.lines.len()).map(line).collect::<Vec<_>>()
    };
    let mut all: Vec<_> = scans.iter().map(|scan| lines(scan, &sheets[scan.page])).collect();
    make_alike(scans, &mut all);
    for (scan, lines) in scans.iter().zip(&all).filter(|(scan, _)| !scan.lines.is_empty()) {
        let sheet = &mut sheets[scan.page];
        let step = step(scan, sheet);
        (sheet.width, sheet.height) = (scan.width * step, scan.height * step);
        let scaled = |area: &Area| Area {
            left: area.left * step,
            top: area.top * step,
            right: area.right * step,
            bottom: area.bottom * step,
        };
        sheet.words.clear();
        sheet.lines = scan.looks.rules.iter().map(scaled).collect();
        (sheet.boxes, sheet.drawn) = (Vec::new(), Vec::new());
        for (line, words) in scan.lines.iter().enumerate() {
            let (size, heavy) = &lines[line];
            let size = *size;
            let bottom = reach(words).1 * step;
            let base = bottom - fitted.as_ref().map_or(BELOW, |fitted| fitted.usual.below(words)) * size;
            for (place, word) in words.iter().enumerate() {
                let text = match (&fitted, scan.looks.words.get(line).and_then(|looks| looks.get(place))) {
                    (Some(fitted), Some(look)) => {
                        fitted.text(&look.with_marks(word.text.trim()), look, size / step, heavy[place])
                    }
                    (None, Some(look)) => look.with_marks(word.text.trim()),
                    _ => word.text.trim().to_owned(),
                };
                let text = match fixes.get(&(scan.page, line, place)) {
                    Some(own) if own.trim().is_empty() => continue,
                    Some(own) => own.trim().to_owned(),
                    None => text,
                };
                let area = Area {
                    left: word.left * step,
                    right: word.right * step,
                    top: base - ABOVE * size,
                    bottom: base + BELOW * size,
                };
                sheet.words.push(Word {
                    text,
                    area,
                    base,
                    size,
                    family: family.clone(),
                    is_bold: heavy[place],
                    has_space: word.text.ends_with(' '),
                    ..Word::default()
                });
            }
        }
    }
    fitted.is_some()
}
