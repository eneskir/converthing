//! What is written in a PDF, as a document: from what the file says about its parts, or else from how its pages look.

mod figure;
mod page;
mod row;
mod scan;
mod setting;
mod table;
mod tagged;
mod text;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use super::lines::{CONTENTS, Line, Mark, stacked};
use super::slides::EDGES;
use super::{Align, Block, Document, Marker, Picture, Piece, Style, What, Words, trimmed};
use crate::error::{Error, Result};
use crate::hands::beside;
use crate::kind::Kind;
use crate::media::Progress;
use crate::media::png;
use crate::pdf::{self, Area, Sheet, Source, Taken, Word};
use crate::scanned::{self, Wish};
use crate::text::{self as text_of, Scan};
use figure::Painted;
use page::{Spot, Thing};
use row::{Known, Row, Sign, most_common};
use text::{Kind as Of, Looks, Text};

/// How much more than from one line to the next still belongs to one paragraph, as a share of the size.
const MORE: f64 = 0.04;
const INNER: &str = "links to other places of the file are plain text in it";
/// How many dots of a screen are a point.
const DOTS: f64 = 96.0 / 72.0;
const UNSEEN: &str = "pictures that could not be read are not in it";

pub fn read(input: &Path, progress: Progress) -> Result<Document> {
    read_as(input, &Wish::default(), progress)
}

pub fn read_as(input: &Path, wish: &Wish, progress: Progress) -> Result<Document> {
    let source = Source::open(fs::read(input)?)?;
    made(input, &source, usize::MAX, wish, progress)
}

/// Reads at most so many pages.
pub fn from_source(input: &Path, source: &Source, most: usize, progress: Progress) -> Result<Document> {
    made(input, source, most, &Wish::default(), progress)
}

/// What was read on the pages that are pictures, for somebody who looks it over. No page when there is none.
pub fn seen(input: &Path, language: Option<&str>, progress: Progress) -> Result<Vec<scanned::Page>> {
    let source = Source::open(fs::read(input)?)?;
    let wish = Wish { language: language.map(str::to_owned), ..Wish::default() };
    let Pages { sheets, scans, .. } = Pages::of(input, &source, usize::MAX, &wish, progress)?;
    Ok(scans.iter().map(|scan| scan::seen(&sheets[scan.page], scan)).collect())
}

/// The pages with their words, whether the file has these or they were read.
struct Pages {
    sheets: Vec<Sheet>,
    scans: Vec<Scan>,
    unread: Vec<usize>,
    losses: Vec<String>,
    /// Whether the font of the scans was found.
    is_fitted: bool,
}

impl Pages {
    fn of(input: &Path, source: &Source, most: usize, wish: &Wish, progress: Progress) -> Result<Self> {
        if source.is_excuse() {
            return Err(Error::NoDrawing);
        }
        let count = source.count().min(most);
        let mut sheets = Vec::with_capacity(count);
        for number in 0..count {
            sheets.push(Sheet::of(source, number)?);
            if progress(number as f32 / count as f32).is_break() {
                return Err(Error::Stopped);
            }
        }
        let unread: Vec<usize> = (0..count).filter(|&number| text_of::is_a_picture(&sheets[number].written)).collect();
        let (mut losses, mut scans, mut is_fitted) = (Vec::new(), Vec::new(), true);
        if !unread.is_empty() {
            (scans, losses) = text_of::scans(input, &unread, wish.language.as_deref(), progress)?;
            is_fitted = scan::put(&mut sheets, &scans, &wish.fixes);
        }
        Ok(Self { sheets, scans, unread, losses, is_fitted })
    }
}

fn made(input: &Path, source: &Source, most: usize, wish: &Wish, progress: Progress) -> Result<Document> {
    let Pages { sheets, unread, losses, is_fitted, .. } = Pages::of(input, source, most, wish, progress)?;
    let count = sheets.len();
    if sheets.iter().all(|sheet| sheet.words.is_empty()) {
        return Err(Error::Lacks("text"));
    }
    let is_guessed = unread.len() * 2 > count && !is_fitted;
    let mut known = Known::of(wish.keeps_lines && !unread.is_empty());
    sheets.iter().flat_map(|sheet| &sheet.words).for_each(|word| known.add(&word.text));
    let mut looks = looks(&sheets);
    if is_guessed {
        // How high letters are is only guessed.
        looks.larger = 1.3;
    }
    let mut document = Document { losses, ..Document::default() };
    [document.title, document.author, document.language] = pdf::about(source);
    if sheets.iter().any(|sheet| sheet.has_inner_links) {
        document.lose(INNER);
    }
    let mut maker = Maker {
        source,
        sheets: &sheets,
        looks,
        known,
        document,
        pictures: HashMap::new(),
        shadows: HashSet::new(),
        input,
        painted: Painted::default(),
        heads: setting::Heads::default(),
        outside: vec![HashSet::new(); sheets.len()],
        even: (0, 0),
    };
    // The parts of a whole document may lie on pages that were not read.
    if !unread.is_empty() || count < source.count() || !tagged::read(&mut maker) {
        maker.read_pages();
    }
    let mut document = maker.document;
    document.setting = setting::of(&sheets, &maker.outside, &maker.looks, &maker.heads, is_guessed);
    let (even, all) = maker.even;
    if all > 5 && even * 10 > all * 8 {
        justify(&mut document.blocks);
    }
    take_last_notes(&mut document);
    settle_notes(&mut document);
    document.settle();
    pack(&mut document.pictures);
    Ok(document)
}

/// Makes the pictures small, several beside each other.
fn pack(pictures: &mut [Picture]) {
    let made =
        beside(
            pictures.len(),
            |at| if pictures[at].kind == Kind::Png { png::pack(&pictures[at].bytes, false, None) } else { None },
        );
    for (picture, made) in pictures.iter_mut().zip(made) {
        picture.bytes = made.unwrap_or_else(|| std::mem::take(&mut picture.bytes));
    }
}

/// How most of the text looks.
fn looks(sheets: &[Sheet]) -> Looks {
    /// So many pages tell enough.
    const ENOUGH: usize = 24;
    const LARGER: f64 = 1.13;
    let words = || sheets.iter().flat_map(|sheet| &sheet.words).filter(|word| !word.is_outside);
    let letters = |word: &Word| word.text.chars().count();
    let all: usize = words().map(letters).sum();
    let is_most = |is: fn(&Word) -> bool| words().filter(|word| is(word)).map(letters).sum::<usize>() * 2 > all;
    let size = most_common(words().map(|word| (word.size, letters(word))), 0.1).unwrap_or(1.0).max(0.1);
    let mut steps = Vec::new();
    for sheet in sheets.iter().filter(|sheet| !sheet.words.is_empty()).take(ENOUGH) {
        for rows in row::blocks(&sheet.words) {
            let is_body = |row: &row::Row| (row.size - size).abs() < 0.05 * size;
            let pairs = rows.windows(2).filter(|pair| pair.iter().all(is_body));
            steps.extend(pairs.map(|pair| (pair[1].base - pair[0].base) / size).filter(|step| (0.9..2.6).contains(step)));
        }
    }
    // Room between paragraphs is as common as that between lines where these are short, but never smaller.
    let mut counts: Vec<(f64, usize)> = Vec::new();
    steps.sort_by(f64::total_cmp);
    for step in &steps {
        match counts.last_mut() {
            Some((first, count)) if step - *first < 0.08 => *count += 1,
            _ => counts.push((*step, 1)),
        }
    }
    let pitch = counts.iter().find(|(_, count)| *count * 5 >= steps.len()).map_or(1.25, |(first, _)| first + MORE);
    Looks { size, pitch, is_even: is_most(|word| word.is_even), is_bold: is_most(|word| word.is_bold), larger: LARGER }
}

struct Maker<'a> {
    source: &'a Source,
    sheets: &'a [Sheet],
    looks: Looks,
    known: Known,
    document: Document,
    /// The pictures of the document by page and number.
    pictures: HashMap<(usize, usize), Option<usize>>,
    shadows: HashSet<(usize, usize)>,
    input: &'a Path,
    painted: Painted,
    heads: setting::Heads,
    /// The words of each page that run over and below its text.
    outside: Vec<HashSet<usize>>,
    /// How many lines end below the one before, among those where another line goes on.
    even: (usize, usize),
}

/// Which level the headings of each look have.
#[derive(Default)]
struct Levels {
    sizes: Vec<f64>,
    /// The least numbers before a heading of each size, as two for 2.1.
    least: Vec<Option<usize>>,
}

impl Levels {
    const NEAR: f64 = 0.04;

    fn of(texts: &[&Text], looks: &Looks) -> Self {
        let mut sizes: Vec<f64> =
            texts.iter().filter(|text| text.kind == Of::Heading).map(|text| Self::size(text, looks)).collect();
        sizes.sort_by(|one, other| other.total_cmp(one));
        sizes.dedup_by(|next, last| *last - *next < Self::NEAR * *last);
        let mut levels = Self { least: vec![None; sizes.len()], sizes };
        for text in texts.iter().filter(|text| text.kind == Of::Heading) {
            if let (at, Some(depth)) = (levels.place(text, looks), depth(text))
                && let Some(least) = levels.least.get_mut(at)
            {
                *least = Some(least.map_or(depth, |known| known.min(depth)));
            }
        }
        levels
    }

    /// Headings that are only heavier are all of one level.
    fn size(text: &Text, looks: &Looks) -> f64 {
        let size = text.rows.first().map_or(looks.size, |row| row.size);
        if size < looks.larger * looks.size { looks.size } else { size }
    }

    fn place(&self, text: &Text, looks: &Looks) -> usize {
        let size = Self::size(text, looks);
        self.sizes.iter().position(|known| size > known - Self::NEAR * known * 1.5).unwrap_or(self.sizes.len().saturating_sub(1))
    }

    fn level(&self, text: &Text, looks: &Looks) -> u8 {
        let at = self.place(text, looks);
        let least = self.least.get(at).copied().flatten();
        let deeper = depth(text).zip(least).map_or(0, |(own, least)| own - least);
        (at + 1 + deeper).min(6) as u8
    }
}

/// The numbers before a heading.
fn numbered(text: &Text) -> Option<Vec<u32>> {
    if let Of::Item(Sign { marker: Marker::Number, number, .. }) = text.kind {
        let is_title = text.plain().chars().next().is_some_and(|sign| sign.is_alphabetic() && !sign.is_lowercase());
        return is_title.then(|| vec![number]);
    }
    let plain = text.plain();
    let (first, rest) = plain.trim_start().split_once(' ')?;
    let numbers: Option<Vec<u32>> = first.trim_end_matches('.').split('.').map(|part| part.parse().ok()).collect();
    let is_title = rest.trim_start().chars().next().is_some_and(|sign| sign.is_alphabetic() && !sign.is_lowercase());
    numbers.filter(|numbers| is_title && numbers.len() < 5 && numbers.iter().all(|number| *number < 100))
}

fn depth(text: &Text) -> Option<usize> {
    numbered(text).map(|numbers| numbers.len())
}

/// Takes the table of contents away when its headings are in the text as well: pages have no numbers any more.
/// Otherwise its names stay, as a list.
fn take_contents(spots: &mut Vec<(usize, Spot)>) -> bool {
    const FEWEST: usize = 3;
    const HEADS: [&str; 13] = [
        "contents",
        "tableofcontents",
        "içindekiler",
        "inhalt",
        "inhaltsverzeichnis",
        "sommaire",
        "tabledesmatières",
        "índice",
        "contenido",
        "tabladecontenido",
        "sumário",
        "目录",
        "目錄",
    ];
    let is_leader = |sign: char| matches!(sign, '.' | '…' | '·' | '_') || sign.is_whitespace();
    let name = |row: &Row| text::led(&row.plain()).map(str::to_owned);
    let letters = |text: &str| text.chars().filter(|sign| sign.is_alphabetic()).flat_map(char::to_lowercase).collect::<String>();
    let is_entry = |spot: &(usize, Spot)| {
        let Thing::Text(text) = &spot.1.thing else { return false };
        text.rows.iter().all(|row| name(row).is_some())
            || text.rows.len() < 4 && text.rows.last().is_some_and(|row| name(row).is_some())
    };
    let are_entries: Vec<bool> = spots.iter().map(is_entry).collect();
    if are_entries.iter().filter(|is_entry| **is_entry).count() < FEWEST {
        return false;
    }
    let mut others = HashSet::new();
    let mut names = Vec::new();
    for ((_, spot), is_entry) in spots.iter().zip(&are_entries) {
        let Thing::Text(text) = &spot.thing else { continue };
        if !is_entry {
            others.insert(letters(&text.plain()));
            continue;
        }
        let mut open = String::new();
        for row in &text.rows {
            match name(row) {
                Some(own) => names.push(std::mem::take(&mut open) + &letters(&own)),
                None => open += &letters(&row.plain()),
            }
        }
    }
    let known = names.iter().filter(|name| others.contains(*name)).count();
    if known * 5 >= names.len() * 3 {
        let mut at = 0;
        let is_head = |at: usize| {
            let is_before = are_entries.get(at + 1).is_some_and(|is_entry| *is_entry);
            is_before && matches!(&spots[at].1.thing, Thing::Text(text) if HEADS.contains(&letters(&text.plain()).as_str()))
        };
        let are_heads: Vec<bool> = (0..spots.len()).map(is_head).collect();
        spots.retain(|_| {
            at += 1;
            !are_entries[at - 1] && !are_heads[at - 1]
        });
        return true;
    }
    for ((_, spot), _) in spots.iter_mut().zip(are_entries).filter(|(_, is_entry)| *is_entry) {
        let Thing::Text(text) = &mut spot.thing else { continue };
        for row in &mut text.rows {
            if name(row).is_none() {
                continue;
            }
            row.words.pop_if(|word| word.text.chars().all(|sign| sign.is_ascii_alphanumeric()));
            while let Some(word) = row.words.last_mut() {
                let own = word
                    .text
                    .trim_end_matches(|sign: char| is_leader(sign) || sign.is_ascii_digit() && word.text.contains("..."));
                let count = own.len();
                word.text.truncate(count);
                if count > 0 {
                    break;
                }
                row.words.pop();
            }
        }
        if !matches!(text.kind, Of::Item(_)) {
            text.kind = Of::Item(Sign { marker: Marker::Dot, number: 1, is_done: None, is_certain: true });
        }
    }
    false
}

/// Looks at all headings together: what only is a little larger is none where the others are heavy,
/// and numbers that count through the text are before headings, even where a picture does not tell how heavy they are.
fn settle_headings(spots: &mut [(usize, Spot)], looks: &Looks) {
    const LARGE: f64 = 1.3;
    const LONGEST: usize = 100;
    const FEWEST: u32 = 3;
    fn text(spot: &mut (usize, Spot)) -> Option<&mut Text> {
        if let Thing::Text(text) = &mut spot.1.thing { Some(text) } else { None }
    }
    let is_bold = |text: &Text| text.rows.iter().all(|row| row.is_bold);
    let headings: Vec<bool> =
        spots.iter_mut().filter_map(text).filter(|text| text.kind == Of::Heading).map(|text| is_bold(text)).collect();
    let bold = headings.iter().filter(|is_bold| **is_bold).count();
    if bold > 1 && bold * 2 >= headings.len() {
        for text in spots.iter_mut().filter_map(text).filter(|text| text.kind == Of::Heading && !is_bold(text)) {
            if text.rows.iter().all(|row| row.size < LARGE * looks.size) && numbered(text).is_none() {
                text.kind = Of::Usual;
            }
        }
    }
    let (mut last, mut has_text, mut found) = (0, true, Vec::new());
    for (at, spot) in spots.iter_mut().enumerate() {
        let Some(text) = text(spot) else { continue };
        let is_short =
            text.rows.len() < 3 && text.plain().chars().count() <= LONGEST && !text.plain().ends_with(['.', ',', ';', ':']);
        let numbers = numbered(text).filter(|_| is_short && text.kind != Of::Code);
        match numbers.as_deref() {
            Some([number]) if *number == last + 1 && has_text => {
                (last, has_text) = (*number, false);
                found.push(at);
            }
            Some([number, _, ..]) if *number == last && last > 0 => found.push(at),
            _ => has_text |= text.rows.len() > 1 && text.kind == Of::Usual,
        }
    }
    if last >= FEWEST {
        for at in found {
            let Some(text) = text(&mut spots[at]) else { continue };
            // Alone between paragraphs it was no item of a list.
            if let (Of::Item(sign), Some(first)) = (text.kind, text.rows[0].words.first().cloned()) {
                let area = Area { left: text.start.min(first.area.left), right: first.area.left, ..first.area };
                text.rows[0].words.insert(0, Word { text: format!("{}.", sign.number), area, has_space: true, ..first });
            }
            text.kind = Of::Heading;
        }
    }
}

impl Maker<'_> {
    /// The number of a picture in the document, once it is there.
    fn picture(&mut self, page: usize, at: usize) -> Option<usize> {
        if let Some(known) = self.pictures.get(&(page, at)) {
            return *known;
        }
        let shown = &self.sheets[page].pictures[at];
        let own = pdf::taken(self.source, shown);
        if matches!(own, Taken::Shadow) {
            self.shadows.insert((page, at));
            return None;
        }
        // One that is turned, cut or in a form of its own is taken as the page shows it.
        let mut painted = || self.painted.cut(self.input, page, &self.sheets[page], shown.area);
        let found = match own {
            Taken::Picture(bytes) if shown.is_plain => Some(bytes),
            Taken::Picture(bytes) => painted().or(Some(bytes)),
            _ => painted(),
        };
        let number = found.and_then(|bytes| self.place(bytes));
        self.pictures.insert((page, at), number);
        number
    }

    fn place(&mut self, bytes: Vec<u8>) -> Option<usize> {
        let picture = Picture::of(bytes)?;
        let known = self.document.pictures.iter().position(|known| known.bytes == picture.bytes);
        Some(known.unwrap_or_else(|| {
            self.document.pictures.push(picture);
            self.document.pictures.len() - 1
        }))
    }

    fn shown(&mut self, page: usize, at: usize, words: &str) -> Option<Piece> {
        let number = self.picture(page, at);
        let area = self.sheets[page].pictures[at].area;
        if self.shadows.contains(&(page, at)) { None } else { self.piece(number, area, words) }
    }

    /// A drawing on a page.
    fn drawn(&mut self, page: usize, area: Area, words: &str) -> Option<Piece> {
        let number = self.painted.cut(self.input, page, &self.sheets[page], area).and_then(|bytes| self.place(bytes));
        self.piece(number, area, words)
    }

    /// It is as wide as on its page.
    fn piece(&mut self, number: Option<usize>, area: Area, words: &str) -> Option<Piece> {
        let Some(number) = number else {
            self.document.lose(UNSEEN);
            return None;
        };
        let shown = super::Shown {
            source: super::Source::Inside(number),
            words: words.to_owned(),
            size: (Some(area.width() * DOTS), None),
        };
        Some(Piece { what: What::Picture(shown), style: Style::default(), link: None })
    }

    fn read_pages(&mut self) {
        let (heads, pictures) = (self.heads(), self.repeated());
        if heads.iter().any(|heads| !heads.is_empty()) {
            self.document.lose(EDGES);
        }
        self.outside.clone_from(&heads);
        let mut spots: Vec<(usize, Spot)> = Vec::new();
        for (number, sheet) in self.sheets.iter().enumerate() {
            let is_kept = |(at, word): (usize, &Word)| (!heads[number].contains(&at)).then(|| word.clone());
            let words: Vec<Word> = sheet.words.iter().enumerate().filter_map(is_kept).collect();
            let letters: usize = words.iter().map(|word| word.text.chars().count()).sum();
            let is_kept = |&at: &usize| {
                /// Smaller ones are dots and signs.
                const SMALLEST: f64 = 14.0;
                /// What lies under a whole page is its ground.
                const GROUND: f64 = 0.75;
                let area = sheet.pictures[at].area;
                let is_ground = area.width() * area.height() > GROUND * sheet.width * sheet.height && letters > 40;
                area.width() > SMALLEST && area.height() > SMALLEST && !is_ground && !pictures.contains(&(number, at))
            };
            let own: Vec<usize> = (0..sheet.pictures.len()).filter(is_kept).collect();
            let mut things = page::things(sheet, words, &own, &self.looks, &self.known);
            self.take_notes(&mut things);
            spots.extend(things.into_iter().map(|spot| (number, spot)));
        }
        let spots = self.joined(spots);
        self.put(spots);
    }

    /// The words of each page that stand in the same place on others too: what runs over and below the text.
    fn heads(&self) -> Vec<HashSet<usize>> {
        /// Of the height of a page.
        const EDGE: f64 = 0.14;
        const MOST: usize = 4;
        type Key = (bool, i64, String);
        let mut found: Vec<Vec<(Key, Vec<usize>)>> = Vec::new();
        let mut counts: HashMap<Key, usize> = HashMap::new();
        let mut numbers: HashMap<Key, HashSet<String>> = HashMap::new();
        for sheet in self.sheets {
            let mut lines: Vec<(f64, Vec<usize>)> = Vec::new();
            for (at, word) in sheet.words.iter().enumerate().filter(|(_, word)| word.turn == 0) {
                // The words of a scan do not all stand on the same height.
                match lines.iter_mut().find(|(base, _)| (base - word.base).abs() < f64::max(1.5, 0.35 * word.size)) {
                    Some((_, words)) => words.push(at),
                    None => lines.push((word.base, vec![at])),
                }
            }
            lines.sort_by(|one, other| one.0.total_cmp(&other.0));
            let mut own = Vec::new();
            let ends = [lines.iter().take(MOST).collect::<Vec<_>>(), lines.iter().rev().take(MOST).collect()];
            for (is_foot, lines) in [false, true].into_iter().zip(ends) {
                for (base, words) in lines {
                    let place = base / sheet.height;
                    let is_large = words.iter().any(|&at| sheet.words[at].size > 1.35 * self.looks.size);
                    if is_large || is_foot && place < 1.0 - EDGE || !is_foot && place > EDGE {
                        break;
                    }
                    let (step, text) = ((base / 4.0).round() as i64, without_numbers(sheet, words).to_lowercase());
                    let near = [step, step - 1, step + 1].map(|step| (is_foot, step, text.clone()));
                    let key = near.iter().find(|key| counts.contains_key(*key)).unwrap_or(&near[0]).clone();
                    let own_numbers =
                        words.iter().flat_map(|&at| sheet.words[at].text.chars()).filter(|sign| sign.is_numeric()).collect();
                    numbers.entry(key.clone()).or_default().insert(own_numbers);
                    *counts.entry(key.clone()).or_default() += 1;
                    own.push((key, words.clone()));
                }
            }
            found.push(own);
        }
        let pages = self.sheets.len();
        let is_common = |key: &Key| counts[key] > 1 && (counts[key] > 2 || counts[key] * 2 >= pages);
        let mut out = Vec::new();
        for (number, own) in found.into_iter().enumerate() {
            let mut words = HashSet::new();
            for is_foot in [false, true] {
                // Only what lies outside of all the rest runs through the pages.
                let lines = own.iter().filter(|((of_foot, ..), _)| *of_foot == is_foot).take_while(|(key, _)| is_common(key));
                for (key, at) in lines {
                    // The head of a letter is worth to be in it once, but not one that counts the pages.
                    if number > 0 || is_foot || !key.2.contains(char::is_alphabetic) || numbers[key].len() > 1 {
                        words.extend(at);
                    }
                }
            }
            out.push(words);
        }
        out
    }

    /// Pictures that stand in the same place on most pages, but for the first time.
    fn repeated(&self) -> HashSet<(usize, usize)> {
        let mut places: HashMap<[i64; 4], Vec<(usize, usize)>> = HashMap::new();
        for (number, sheet) in self.sheets.iter().enumerate() {
            for (at, picture) in sheet.pictures.iter().enumerate() {
                let pdf::Area { left, top, right, bottom } = picture.area;
                places.entry([left, top, right, bottom].map(|side| side.round() as i64)).or_default().push((number, at));
            }
        }
        let is_common = |spots: &Vec<(usize, usize)>| spots.len() > 2 || spots.len() == 2 && self.sheets.len() < 4;
        places.into_values().filter(is_common).flat_map(|spots| spots.into_iter().skip(1)).collect()
    }

    /// Takes the notes at the foot of a page away, and leads the numbers in its text to them.
    fn take_notes(&mut self, spots: &mut Vec<Spot>) {
        const SMALLER: f64 = 0.95;
        let label = |text: &Text| {
            let row = text.rows.first()?;
            let is_small = row.size < SMALLER * self.looks.size;
            let first = row.words.first()?;
            let name = first.text.trim_end_matches(['.', ')']);
            let is_name = !name.is_empty()
                && name.chars().count() < 4
                && name.chars().all(|sign| sign.is_ascii_digit() || "*†‡§¶".contains(sign));
            (is_small && is_name && row.words.len() > 1).then(|| name.to_owned())
        };
        // Items of a list lost their numbers already.
        let names: Vec<Option<String>> = spots
            .iter()
            .map(|spot| match &spot.thing {
                Thing::Text(Text { kind: Of::Item(sign), rows, .. })
                    if rows.first().is_some_and(|row| row.size < SMALLER * self.looks.size) =>
                {
                    Some(sign.number.to_string())
                }
                Thing::Text(text) => label(text),
                _ => None,
            })
            .collect();
        let Some(first) = names.iter().position(Option::is_some) else { return };
        let mut taken = Vec::new();
        for (at, name) in names.iter().enumerate().skip(first) {
            let Some(name) = name else { continue };
            let refers = spots[..first].iter_mut().find_map(|spot| {
                let Thing::Text(text) = &mut spot.thing else { return None };
                text.rows.iter_mut().find_map(|row| {
                    let found = row.raised().find(|&at| row.words[at].text == *name && row.words[at].note.is_none())?;
                    row.words.get_mut(found)
                })
            });
            if let Some(word) = refers {
                word.note = Some(self.document.notes.len());
                // Some lead to the same note again.
                for text in spots[..first]
                    .iter_mut()
                    .filter_map(|spot| if let Thing::Text(text) = &mut spot.thing { Some(text) } else { None })
                {
                    for row in &mut text.rows {
                        for at in row.raised().collect::<Vec<_>>() {
                            if row.words[at].text == *name && row.words[at].note.is_none() {
                                row.words[at].note = Some(self.document.notes.len());
                            }
                        }
                    }
                }
                taken.push(at);
                self.document.notes.push(Vec::new());
                let mut own = Vec::new();
                for (place, spot) in spots.iter().enumerate().skip(at) {
                    let Thing::Text(text) = &spot.thing else { break };
                    if place > at && (names[place].is_some() || text.rows[0].size > SMALLER * self.looks.size) {
                        break;
                    }
                    let mut text = text.clone();
                    if place == at && !matches!(text.kind, Of::Item(_)) {
                        text.rows[0] = text.rows[0].clone().without(1);
                    }
                    if place > at {
                        taken.push(place);
                    }
                    text.kind = Of::Usual;
                    put(&mut own, text.words(&self.known));
                }
                if let Some(last) = self.document.notes.last_mut() {
                    *last = own;
                }
            }
        }
        let mut at = 0;
        spots.retain(|_| {
            at += 1;
            !taken.contains(&(at - 1))
        });
    }

    /// Joins what only the end of a column or a page has parted.
    fn joined(&self, spots: Vec<(usize, Spot)>) -> Vec<(usize, Spot)> {
        let mut out: Vec<(usize, Spot)> = Vec::new();
        for (number, mut spot) in spots {
            // Pictures and tables often stand at the top of a page, in the middle of a paragraph.
            let mut before = out.len();
            while before > 0 && matches!(out[before - 1].1.thing, Thing::Picture(_) | Thing::Figure(_)) {
                before -= 1;
            }
            let last = before.checked_sub(1).and_then(|at| out.get_mut(at));
            match (&mut spot.thing, last) {
                // What stands below it on the same page is a note, and does not go on with it.
                (Thing::Text(text), Some((page, Spot { thing: Thing::Text(last), area, .. })))
                    if spot.is_first && (*page < number || spot.area.top < area.bottom) =>
                {
                    // A number at the top goes on with the list before it.
                    if let (Of::Item(before), Some((sign, rest))) = (last.kind, row::signed(&text.rows[0]))
                        && text.kind == Of::Usual
                        && sign.marker == before.marker
                        && sign.number == before.number + 1
                    {
                        text.kind = Of::Item(sign);
                        text.rows[0] = rest;
                    }
                    let is_like = (text.rows[0].size - last.rows[0].size).abs() < 0.08 * last.rows[0].size;
                    let is_open = last.is_full && !row::is_ended(&last.plain());
                    let goes_on = text.kind == Of::Usual && matches!(last.kind, Of::Usual | Of::Item(_)) && is_like && is_open;
                    if goes_on || text.kind == Of::Code && last.kind == Of::Code {
                        let count = last.rows.len();
                        last.breaks.extend(text.breaks.iter().map(|at| at + count));
                        last.rows.append(&mut text.rows);
                        (last.is_full, last.is_loose) = (text.is_full, text.is_loose);
                        (*page, *area) = (number, spot.area);
                        continue;
                    }
                }
                (Thing::Table(table), Some((page, Spot { thing: Thing::Table(last), .. })))
                    if *page < number && table.columns == last.columns && (table.area.left - last.area.left).abs() < 6.0 =>
                {
                    table::go_on(&mut last.table, std::mem::take(&mut table.table));
                    *page = number;
                    continue;
                }
                _ => {}
            }
            out.push((number, spot));
        }
        out
    }

    fn put(&mut self, mut spots: Vec<(usize, Spot)>) {
        if take_contents(&mut spots) {
            self.document.lose(CONTENTS);
        }
        settle_headings(&mut spots, &self.looks);
        let texts: Vec<&Text> =
            spots.iter().filter_map(|(_, spot)| if let Thing::Text(text) = &spot.thing { Some(text) } else { None }).collect();
        let levels = Levels::of(&texts, &self.looks);
        for text in texts.iter().filter(|text| matches!(text.kind, Of::Usual | Of::Item(_))) {
            see_even(&mut self.even, &text.rows);
        }
        for text in texts.iter().filter(|text| text.kind == Of::Heading) {
            let head = &mut self.heads[usize::from(levels.level(text, &self.looks)) - 1];
            *head = head.take().or_else(|| text.rows.first()?.words.first().cloned());
        }
        self.document.blocks = self.stacked(spots, &levels);
    }

    /// Where lines stand between the edges of the text of their page, each with its size. Only what has nothing beside it tells.
    fn align(&self, page: usize, lines: impl Iterator<Item = (Area, f64)> + Clone) -> Align {
        const NEAR: f64 = 0.6;
        const MOST: usize = 6;
        let sheet = &self.sheets[page];
        let Some(reach) = setting::reach(sheet, &self.outside[page]) else { return Align::Usual };
        let is_beside = |line: Area, size: f64| {
            sheet.words.iter().any(|word| {
                let is_level = word.area.top + 0.3 * size < line.bottom && word.area.bottom - 0.3 * size > line.top;
                is_level && word.turn == 0 && (word.area.right < line.left - 1.0 || word.area.left > line.right + 1.0)
            })
        };
        let middle = |area: Area| (area.left + area.right) / 2.0;
        let is_middle = |(line, size): (Area, f64)| {
            let is_near = |place: f64| (middle(line) - place).abs() < NEAR * size;
            line.left - reach.left > 2.0 * size && (is_near(middle(reach)) || is_near(sheet.width / 2.0))
        };
        let is_right = |(line, size): (Area, f64)| {
            (reach.right - line.right).abs() < NEAR * size && line.left - reach.left > 0.35 * reach.width()
        };
        if lines.clone().count() > MOST || lines.clone().any(|(line, size)| is_beside(line, size)) {
            Align::Usual
        } else if lines.clone().all(is_middle) {
            Align::Middle
        } else if lines.clone().all(is_right) {
            Align::Right
        } else {
            Align::Usual
        }
    }

    fn stacked(&mut self, spots: Vec<(usize, Spot)>, levels: &Levels) -> Vec<Block> {
        let mut lines = Vec::new();
        let mut depths = Depths::default();
        for (number, spot) in spots {
            match spot.thing {
                Thing::Text(text) => {
                    let align = self.align(number, text.rows.iter().map(|row| (row.area, row.size)));
                    let is_turned = text.rows.iter().flat_map(|row| &row.words).any(|word| row::has_left(&word.text));
                    let mut line = depths.line(&text, levels, &self.looks, &self.known);
                    if let (Some(line), false) = (&mut line, is_turned) {
                        set_align(&mut line.block, align);
                    }
                    lines.extend(line);
                }
                Thing::Table(found) => lines.push(depths.within(Block::Table(found.table), spot.area.left)),
                Thing::Picture(at) => {
                    if let Some(piece) = self.shown(number, at, "") {
                        let align = self.align(number, [(spot.area, self.looks.size)].into_iter());
                        lines.push(depths.within(Block::Paragraph { words: vec![piece], align }, spot.area.left));
                    }
                }
                Thing::Figure(names) => {
                    if let Some(piece) = self.drawn(number, spot.area, &names) {
                        let align = self.align(number, [(spot.area, self.looks.size)].into_iter());
                        lines.push(depths.within(Block::Paragraph { words: vec![piece], align }, spot.area.left));
                    }
                }
                Thing::Quote(inner) => {
                    let inner = self.stacked(inner.into_iter().map(|spot| (number, spot)).collect(), levels);
                    lines.push(depths.within(Block::Quote(inner), spot.area.left));
                }
                Thing::Rule => lines.push(Line::of(Block::Rule)),
            }
        }
        stacked(lines)
    }
}

/// Counts how many lines of a paragraph end where the next one does. The last one ends anywhere.
fn see_even((even, all): &mut (usize, usize), rows: &[Row]) {
    const NEAR: f64 = 0.12;
    for lines in rows.windows(3).filter(|lines| lines.windows(2).all(|pair| pair[0].base < pair[1].base)) {
        *all += 1;
        *even += usize::from((lines[0].area.right - lines[1].area.right).abs() < NEAR * lines[0].size);
    }
}

/// Gives all paragraphs outside of tables even edges.
fn justify(blocks: &mut [Block]) {
    for block in blocks {
        match block {
            Block::Paragraph { align: align @ Align::Usual, .. } => *align = Align::Both,
            Block::List(list) => list.items.iter_mut().for_each(|item| justify(&mut item.blocks)),
            Block::Quote(inner) => justify(inner),
            _ => {}
        }
    }
}

fn set_align(block: &mut Block, own: Align) {
    if let Block::Heading { align, .. } | Block::Paragraph { align, .. } = block {
        *align = own;
    }
}

/// The text of some words with every number as one sign.
fn without_numbers(sheet: &Sheet, words: &[usize]) -> String {
    let mut own: Vec<&Word> = words.iter().map(|&at| &sheet.words[at]).collect();
    own.sort_by(|one, other| one.area.left.total_cmp(&other.area.left));
    let mut out = String::new();
    for word in own {
        for sign in word.text.chars() {
            match sign {
                _ if !sign.is_numeric() => out.push(sign),
                _ if out.ends_with('#') => {}
                _ => out.push('#'),
            }
        }
        out.push(' ');
    }
    out
}

/// Notes that nothing leads to become the last paragraphs, so that nothing is lost.
fn settle_notes(document: &mut Document) {
    let mut wanted: Vec<usize> = Vec::new();
    let notes_of = |piece: &Piece| if let What::Note(number) = piece.what { Some(number) } else { None };
    for number in document.all_blocks().flat_map(Block::words).filter_map(notes_of) {
        if !wanted.contains(&number) {
            wanted.push(number);
        }
    }
    let mut all: Vec<Vec<Block>> = std::mem::take(&mut document.notes);
    document.notes = wanted.iter().map(|&number| std::mem::take(&mut all[number])).collect();
    document.blocks.extend(all.into_iter().flatten());
    document.change_words(&mut |words| {
        for piece in words {
            if let Some(number) = notes_of(piece).and_then(|number| wanted.iter().position(|known| *known == number)) {
                piece.what = What::Note(number);
            }
        }
    });
}

/// Web pages have their notes at the end, as a list whose numbers stand raised in the text.
fn take_last_notes(document: &mut Document) {
    let (first, notes): (u32, Vec<Vec<Block>>) = match document.blocks.last_mut() {
        Some(Block::List(list)) if list.marker == Marker::Number => {
            (list.first, list.items.iter().map(|item| item.blocks.clone()).collect())
        }
        Some(Block::Paragraph { words, .. }) => {
            let Some(Piece { what: What::Text(text), .. }) = words.first() else { return };
            let Some(rest) = text.strip_prefix("1. ").map(str::to_owned) else { return };
            let mut words = words.clone();
            words[0].what = What::Text(rest);
            (1, vec![vec![Block::paragraph(words)]])
        }
        _ => return,
    };
    let count = notes.len();
    let number = |piece: &Piece| {
        let What::Text(text) = &piece.what else { return None };
        let number = text.trim().trim_matches(['[', ']']).parse::<usize>().ok()?;
        (piece.style.has(Style::RAISED) && (1..=count).contains(&number)).then_some(number)
    };
    let told: HashSet<usize> = document.all_blocks().flat_map(Block::words).filter_map(number).collect();
    if first != 1 || told.len() != count {
        return;
    }
    document.blocks.pop();
    if matches!(document.blocks.last(), Some(Block::Rule)) {
        document.blocks.pop();
    }
    let before = document.notes.len();
    document.notes.extend(notes);
    document.change_words(&mut |words| {
        for piece in words {
            if let Some(number) = number(piece) {
                *piece = Piece { what: What::Note(before + number - 1), style: Style::default(), link: None };
            }
        }
    });
}

/// How far the lists that are open are set in.
#[derive(Default)]
struct Depths {
    open: Vec<f64>,
    /// Whether there is room after the last item, and whether there was none between those before it.
    is_loose: bool,
    is_tight: bool,
    last: Option<Sign>,
}

impl Depths {
    const STEP: i32 = 720;

    fn indent(&self) -> i32 {
        self.open.len() as i32 * Self::STEP
    }

    fn line(&mut self, text: &Text, levels: &Levels, looks: &Looks, known: &Known) -> Option<Line> {
        let near = 0.6 * looks.size;
        let line = match text.kind {
            Of::Heading => {
                self.open.clear();
                let mut words = trimmed(text.words(known));
                words.iter_mut().for_each(|piece| piece.style.set(Style::BOLD, false));
                Line::of(Block::Heading { level: levels.level(text, looks), words: trimmed(words), align: Align::Usual })
            }
            Of::Item(sign) => {
                let goes_on = |last: Sign, next: Sign| {
                    last.marker == next.marker && (next.marker == Marker::Dot || last.number < next.number)
                };
                let is_next = text.next.is_some_and(|next| goes_on(sign, next));
                self.is_tight = self.last.is_some_and(|last| goes_on(last, sign)) && !self.is_loose;
                (self.is_loose, self.last) = (text.is_loose, Some(sign));
                while self.open.last().is_some_and(|start| *start > text.start + near) {
                    self.open.pop();
                }
                if self.open.last().is_none_or(|start| *start < text.start - near) {
                    self.open.push(text.start);
                }
                let mark =
                    Mark { list: 0, level: self.open.len() - 1, marker: sign.marker, number: sign.number, is_done: sign.is_done };
                let block = Block::paragraph(trimmed(text.words(known)));
                Line { mark: Some(mark), indent: self.indent(), is_loose: text.is_loose && is_next, ..Line::of(block) }
            }
            Of::Code => self.within(Block::Code { language: String::new(), text: text.code() }, text.start),
            Of::Usual => self.within(Block::paragraph(trimmed(text.words(known))), text.start),
        };
        let is_empty = matches!(line.block, Block::Paragraph { .. } | Block::Heading { .. }) && line.block.words().is_empty();
        (!is_empty || line.mark.is_some()).then_some(line)
    }

    /// What is set in further than the sign of an item goes on with it.
    fn within(&mut self, block: Block, start: f64) -> Line {
        // More room than between its items ends a list.
        if self.is_tight && self.is_loose {
            self.open.clear();
        }
        if self.open.is_empty() {
            self.last = None;
        }
        while self.open.last().is_some_and(|item| start < item + 3.0) {
            self.open.pop();
        }
        Line { indent: self.indent(), ..Line::of(block) }
    }
}

/// The blocks of texts that stand by themselves, such as in a cell.
fn stacked_of(texts: Vec<Text>, looks: &Looks, known: &Known) -> Vec<Block> {
    let mut depths = Depths::default();
    stacked(texts.iter().filter_map(|text| depths.line(text, &Levels::default(), looks, known)).collect())
}

fn put(out: &mut Vec<Block>, words: Words) {
    let words = trimmed(words);
    if !words.is_empty() {
        out.push(Block::paragraph(words));
    }
}
