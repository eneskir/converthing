//! Lines of letters on a page, and how they become words of a text again.

use std::collections::{HashMap, HashSet};

use super::super::{Marker, Piece, Style, What, Words, is_wide, joined};
use crate::layout;
use crate::pdf::order::{Way, way_of};
use crate::pdf::{Area, Word};

/// In parts of the size: letters further apart are two words.
const SPACE: f64 = 0.15;

/// Letters on one line of one column, in the order in which they are read.
#[derive(Clone, Debug, Default)]
pub struct Row {
    pub words: Vec<Word>,
    /// Where each part begins that stands apart from the one before it.
    pub cells: Vec<usize>,
    pub area: Area,
    /// Of most of its letters.
    pub size: f64,
    pub base: f64,
    pub is_bold: bool,
    pub is_even: bool,
}

pub fn has_left(text: &str) -> bool {
    text.chars().any(|sign| way_of(sign) == Some(Way::ToLeft))
}

/// The number that most letters have.
pub fn most_common(numbers: impl Iterator<Item = (f64, usize)>, step: f64) -> Option<f64> {
    let mut counts: HashMap<i64, usize> = HashMap::new();
    for (number, count) in numbers {
        *counts.entry((number / step).round() as i64).or_default() += count;
    }
    let most = counts.into_iter().max_by_key(|&(number, count)| (count, std::cmp::Reverse(number)))?;
    Some(most.0 as f64 * step)
}

impl Row {
    pub fn of(words: Vec<Word>, cells: Vec<usize>) -> Self {
        let area = words.iter().map(|word| word.area).reduce(Area::with).unwrap_or_default();
        let size = most_common(words.iter().map(|word| (word.size, word.text.chars().count())), 0.05).unwrap_or(1.0).max(0.05);
        let is_main = |word: &&Word| (word.size - size).abs() < 0.1 * size;
        let base = words.iter().find(is_main).map_or(area.bottom, |word| word.base);
        let all = |is: fn(&Word) -> bool| {
            let mut told = words.iter().filter(|word| !matches!(word.text.as_str(), "•" | "·")).peekable();
            told.peek().is_some() && told.all(is)
        };
        Self { is_bold: all(|word| word.is_bold), is_even: all(|word| word.is_even), area, size, base, cells, words }
    }

    /// Whether there is room before the word at this place.
    pub fn has_space(&self, at: usize) -> bool {
        const LARGE: f64 = 1.8;
        let Some((before, word)) = at.checked_sub(1).and_then(|before| self.words.get(before)).zip(self.words.get(at)) else {
            return false;
        };
        // The first letter of a chapter can be as high as some lines.
        if before.size > LARGE * word.size && before.text.chars().count() == 1 {
            return false;
        }
        let gap = (word.area.left - before.area.right).max(before.area.left - word.area.right);
        before.has_space || self.cells.contains(&at) || gap > SPACE * before.size.min(word.size)
    }

    pub fn plain(&self) -> String {
        let mut out = String::new();
        for (at, word) in self.words.iter().enumerate() {
            if self.has_space(at) {
                out.push(' ');
            }
            out += &layout::usual(&word.text);
        }
        out
    }

    /// The letters up to the first room, and how wide they are.
    pub fn first(&self) -> (String, f64) {
        let count = (1..self.words.len()).find(|&at| self.has_space(at)).unwrap_or(self.words.len());
        let text: String = self.words[..count].iter().map(|word| layout::usual(&word.text)).collect();
        let width = self.words[..count].iter().map(|word| word.area).reduce(Area::with).map_or(0.0, Area::width);
        // Some lines are kept as a whole.
        match text.trim().split_once(' ') {
            Some((first, _)) => (first.to_owned(), width * first.chars().count() as f64 / text.chars().count() as f64),
            None => (text, width),
        }
    }

    /// Without this many letters at its beginning, and the room after them.
    fn behind(&self, mut count: usize) -> Self {
        let mut row = self.clone();
        while count > 0 && !row.words.is_empty() {
            let have = row.words[0].text.chars().count();
            if have <= count {
                count -= have;
                row = row.without(1);
            } else {
                let word = &mut row.words[0];
                let rest: String = word.text.chars().skip(count).collect();
                word.area.left += word.area.width() * count as f64 / have as f64;
                word.text = rest.trim_start().to_owned();
                count = 0;
            }
        }
        row
    }

    /// Takes what stands beside it.
    pub fn join(&mut self, other: Self) {
        let is_left = self.area.left <= other.area.left;
        let (first, second) = if is_left { (std::mem::take(self), other) } else { (other, std::mem::take(self)) };
        let count = first.words.len();
        let cells = first.cells.into_iter().chain(second.cells.iter().map(|cell| cell + count)).collect();
        *self = Self::of(first.words.into_iter().chain(second.words).collect(), cells);
    }

    pub fn cell(&self, at: usize) -> Self {
        let end = self.cells.get(at + 1).copied().unwrap_or(self.words.len());
        Self::of(self.words[self.cells[at]..end].to_vec(), vec![0])
    }

    /// Without its first pieces.
    pub fn without(mut self, count: usize) -> Self {
        self.words.drain(..count);
        let mut cells: Vec<usize> = self.cells.iter().filter_map(|cell| cell.checked_sub(count)).collect();
        if cells.first() != Some(&0) {
            cells.insert(0, 0);
        }
        Self::of(self.words, cells)
    }

    fn style(&self, word: &Word) -> Style {
        const SMALL: f64 = 0.88;
        const LIFTED: f64 = 0.15;
        let mut style = Style::default();
        style.set(Style::BOLD, word.is_bold);
        style.set(Style::ITALIC, word.is_italic);
        style.set(Style::CODE, word.is_even);
        style.set(Style::STRUCK, word.is_struck);
        style.set(Style::UNDER, word.is_under);
        if word.size < SMALL * self.size {
            style.set(Style::RAISED, word.base < self.base - LIFTED * self.size);
            style.set(Style::LOWERED, word.base > self.base + LIFTED * self.size / 2.0);
        }
        style
    }

    pub fn raised(&self) -> impl Iterator<Item = usize> {
        self.words.iter().enumerate().filter(|(_, word)| self.style(word).has(Style::RAISED)).map(|(at, _)| at)
    }
}

/// The rows of some words, column after column.
pub fn blocks(words: &[Word]) -> Vec<Vec<Row>> {
    let pieces = words.iter().enumerate().map(|(at, word)| {
        let Area { left, top, right, bottom } = word.area;
        let mut text = word.text.clone();
        if word.has_space {
            text.push(' ');
        }
        layout::Piece { text, left, top, right, bottom, of: vec![at] }
    });
    let row = |mut row: layout::Row| {
        if layout::runs_left(&row) {
            row.reverse();
        }
        let (mut own, mut cells) = (Vec::new(), Vec::new());
        for piece in row {
            cells.push(own.len());
            let mut inner: Vec<Word> = piece.of.iter().map(|&at| words[at].clone()).collect();
            if inner.iter().all(|word| has_left(&word.text) || !word.text.contains(char::is_alphanumeric))
                && has_left(&piece.text)
            {
                inner.sort_by(|one, other| other.area.right.total_cmp(&one.area.right));
                own.append(&mut inner);
            } else if has_left(&piece.text) {
                // Letters of both ways are in order only as a whole.
                let area = Area { left: piece.left, top: piece.top, right: piece.right, bottom: piece.bottom };
                let all = |is: fn(&Word) -> bool| inner.iter().all(is);
                let (is_bold, is_italic) = (all(|word| word.is_bold), all(|word| word.is_italic));
                let first = inner.into_iter().next().unwrap_or_default();
                own.push(Word { text: piece.text.trim().to_owned(), area, is_bold, is_italic, ..first });
            } else {
                own.append(&mut inner);
            }
        }
        Row::of(own, cells)
    };
    layout::blocks(pieces.collect()).into_iter().map(|rows| rows.into_iter().map(row).collect()).collect()
}

/// The rows of words that stand in the order in which they are read.
pub fn in_order(words: &[Word]) -> Vec<Row> {
    if words.iter().any(|word| has_left(&word.text)) {
        return blocks(words).into_iter().flatten().collect();
    }
    let mut rows: Vec<Vec<Word>> = Vec::new();
    for word in words {
        let is_beside = |last: &Word| {
            let common = last.area.bottom.min(word.area.bottom) - last.area.top.max(word.area.top);
            common > 0.4 * last.area.height().min(word.area.height()) && word.area.left > last.area.left - last.size
        };
        match rows.last_mut() {
            Some(row) if row.last().is_some_and(is_beside) => {
                // Bold letters are often painted twice, a hair apart.
                let is_twice = |last: &Word| last.text == word.text && (last.area.left - word.area.left).abs() < 0.2 * last.size;
                if !row.last().is_some_and(is_twice) {
                    row.push(word.clone());
                }
            }
            _ => rows.push(vec![word.clone()]),
        }
    }
    rows.into_iter().map(|row| Row::of(row, vec![0])).collect()
}

/// The words that a text uses, for lines that end in the middle of one.
#[derive(Default)]
pub struct Known {
    words: HashSet<String>,
    /// Whether every line ends where it does on the page.
    keeps_lines: bool,
}

impl Known {
    pub fn of(keeps_lines: bool) -> Self {
        Self { keeps_lines, ..Self::default() }
    }

    pub fn add(&mut self, word: &str) {
        let word = layout::usual(word);
        // What ends so is only a part of a word.
        let own = word.trim_matches(|sign: char| !sign.is_alphanumeric());
        if !own.is_empty() && !word.ends_with('-') {
            self.words.insert(own.to_lowercase());
        }
    }

    /// Whether the line at the end of `line` only stands there because the line ends.
    fn is_cut(&self, line: &str, next: &str) -> Option<bool> {
        let before = line.strip_suffix(['-', '\u{ad}', '\u{2010}'])?;
        let is_word = before.ends_with(char::is_alphabetic) && next.starts_with(char::is_lowercase);
        if !is_word {
            return Some(false);
        }
        let clean = |text: &str| text.trim_matches(|sign: char| !sign.is_alphanumeric()).to_lowercase();
        let (one, other) = (clean(before.split(' ').next_back()?), clean(next.split(' ').next()?));
        Some(self.words.contains(&format!("{one}{other}")) || !self.words.contains(&format!("{one}-{other}")))
    }
}

/// The words of some rows as one text. `breaks` has the numbers of the rows before which the line ends on purpose.
pub fn sewn(rows: &[Row], breaks: &[usize], known: &Known) -> Words {
    let mut out = Words::new();
    let mut last: Option<(Style, Option<std::rc::Rc<str>>)> = None;
    for (at, row) in rows.iter().enumerate() {
        let mut has_space = false;
        if at > 0 {
            if breaks.contains(&at) || known.keeps_lines {
                out.push(Piece { what: What::Break, style: Style::default(), link: None });
            } else {
                let (before, next) = (rows[at - 1].plain(), row.plain());
                // A soft one is only there because the line ends.
                let is_soft = rows[at - 1].words.last().is_some_and(|word| word.text.ends_with('\u{ad}'));
                match known.is_cut(&before, &next) {
                    Some(is_cut) if is_cut || is_soft => {
                        if let Some(Piece { what: What::Text(text), .. }) = out.last_mut() {
                            text.pop();
                        }
                    }
                    Some(_) => {}
                    None => has_space = !(before.ends_with(is_wide) && next.starts_with(is_wide)),
                }
            }
        }
        for (place, word) in row.words.iter().enumerate() {
            let style = row.style(word);
            if has_space || row.has_space(place) {
                let common = last.as_ref().map_or((Style::default(), None), |(before, link)| {
                    let mut common = Style::default();
                    Style::ALL.into_iter().filter(|&one| before.has(one) && style.has(one)).for_each(|one| common.set(one, true));
                    (common, link.clone().filter(|link| word.link.as_ref() == Some(link)))
                });
                out.push(Piece { what: What::Text(" ".into()), style: common.0, link: common.1 });
            }
            has_space = false;
            match word.note {
                Some(note) => out.push(Piece { what: What::Note(note), style: Style::default(), link: None }),
                None => {
                    let text = layout::usual(&word.text);
                    out.push(Piece { what: What::Text(text), style, link: word.link.clone() });
                }
            }
            last = Some((style, word.link.clone()));
        }
    }
    joined(out)
}

/// What stands before the item of a list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sign {
    pub marker: Marker,
    pub number: u32,
    pub is_done: Option<bool>,
    /// Whether it can be nothing else.
    pub is_certain: bool,
}

/// The sign of an item at the beginning of a row, and the row without it.
pub fn signed(row: &Row) -> Option<(Sign, Row)> {
    const DOTS: &str = "•‣◦⁃∙●○■□▪▫◆◇►▶▸➢➤➔❖✓✔✦★·";
    let (first, _) = row.first();
    let sign = first.chars().next()?;
    let dot = |is_done: Option<bool>, is_certain: bool| Sign { marker: Marker::Dot, number: 1, is_done, is_certain };
    let is_alone = first.chars().count() == 1;
    let is_done = match sign {
        '☐' => Some(false),
        '☑' | '☒' => Some(true),
        _ => None,
    };
    // Fonts of signs have theirs where no letters are.
    let is_own = matches!(sign, '\u{f000}'..='\u{f0ff}');
    if is_done.is_some() || is_own || DOTS.contains(sign) {
        return Some((dot(is_done, true), row.behind(1))).filter(|(_, rest)| !rest.words.is_empty());
    }
    let rest = row.behind(first.chars().count());
    let next = rest.words.first()?;
    if is_alone && matches!(sign, '-' | '–' | '−' | '*' | '+') || first == "o" && row.words[0].is_even != next.is_even {
        return Some((dot(None, true), rest));
    }
    let number = first.strip_prefix('(').unwrap_or(&first).strip_suffix(['.', ')'])?;
    let (marker, number) = counted(number)?;
    Some((Sign { marker, number, is_done: None, is_certain: false }, rest))
}

fn counted(text: &str) -> Option<(Marker, u32)> {
    const LONGEST: usize = 3;
    if text.chars().all(|sign| sign.is_ascii_digit()) && (1..=LONGEST).contains(&text.len()) {
        return Some((Marker::Number, text.parse().ok()?));
    }
    let is_large = text.chars().all(|sign| sign.is_ascii_uppercase());
    if !is_large && !text.chars().all(|sign| sign.is_ascii_lowercase()) {
        return None;
    }
    let small = text.to_ascii_lowercase();
    let single = small.bytes().next().filter(|_| small.len() == 1);
    match single {
        // Alone it is more often the first of the Roman numbers than the ninth letter.
        Some(letter) if letter != b'i' => {
            let marker = if is_large { Marker::LargeLetter } else { Marker::SmallLetter };
            Some((marker, u32::from(letter - b'a') + 1))
        }
        _ => {
            const MOST: u32 = 50;
            let marker = if is_large { Marker::LargeRoman } else { Marker::SmallRoman };
            (1..=MOST).find(|&number| Marker::SmallRoman.shown(number) == small).map(|number| (marker, number))
        }
    }
}

/// Whether a text ends as a sentence does.
pub fn is_ended(text: &str) -> bool {
    text.trim_end_matches(['"', '”', '’', '»', ')', ']', '\'']).ends_with(['.', '!', '?', ':', ';', '…', '。', '！', '？', '؟'])
}
