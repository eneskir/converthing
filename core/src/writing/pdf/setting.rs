//! How the pages of a PDF are set, for a document that is written anew from them.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use super::super::setting::{Edge, Head, PAGE, Setting};
use super::text::Looks;
use crate::pdf::{Area, Sheet, Word};

/// How the first heading of each level looks.
pub type Heads = [Option<Word>; 6];

fn most<K: Eq + Hash + Ord + Clone>(all: impl Iterator<Item = (K, usize)>) -> Option<K> {
    let mut counts: HashMap<K, usize> = HashMap::new();
    for (one, count) in all {
        *counts.entry(one).or_default() += count;
    }
    counts.into_iter().max_by(|(one, first), (other, second)| first.cmp(second).then_with(|| other.cmp(one))).map(|(one, _)| one)
}

/// Where the text of a page stands.
pub fn reach(sheet: &Sheet, outside: &HashSet<usize>) -> Option<Area> {
    let words = sheet.words.iter().enumerate().filter(|(at, word)| word.turn == 0 && !outside.contains(at));
    words.map(|(_, word)| word.area).reduce(Area::with)
}

/// The number that a word is, whatever signs stand around it.
fn number(text: &str) -> Option<i64> {
    let own = text.trim_matches(|sign: char| !sign.is_ascii_digit());
    let is_plain =
        text.chars().all(|sign| sign.is_ascii_digit() || sign.is_ascii_punctuation() || matches!(sign, '–' | '—' | '|'));
    own.parse().ok().filter(|_| is_plain && own.len() < 6)
}

/// How much more than its place the number of a page is.
fn shift(sheets: &[Sheet], outside: &[HashSet<usize>]) -> Option<i64> {
    let words = |at: usize| outside[at].iter().map(move |&word| &sheets[at].words[word]);
    let shifts = |at: usize| {
        let found: HashSet<i64> = words(at).filter_map(|word| number(&word.text)).map(|number| number - at as i64 - 1).collect();
        found.into_iter().map(|shift| (shift, 1))
    };
    let shift = most((0..sheets.len()).flat_map(shifts))?;
    let count = (0..sheets.len()).filter(|&at| shifts(at).any(|(own, _)| own == shift)).count();
    (shift >= -1 && (count > 1 || sheets.len() == 1 && shift == 0)).then_some(shift)
}

/// What runs over the text of most pages, or below it.
fn edge(sheets: &[Sheet], outside: &[HashSet<usize>], is_foot: bool, shift: Option<i64>, setting: &Setting) -> Edge {
    /// Between words of one part, by their size.
    const APART: f64 = 2.0;
    let [left, _, right, _] = setting.margins.map(|margin| margin as f64 / 20.0);
    let told = |at: usize| {
        let sheet = &sheets[at];
        let is_here = |word: &&Word| (word.area.top + word.area.bottom > sheet.height) == is_foot && word.turn == 0;
        let mut words: Vec<&Word> = outside[at].iter().map(|&word| &sheet.words[word]).filter(is_here).collect();
        words.sort_by(|one, other| one.base.total_cmp(&other.base));
        let rows = words.chunk_by(|one, next| next.base - one.base < 1.5);
        let line = |row: &[&Word]| {
            let mut row = row.to_vec();
            row.sort_by(|one, other| one.area.left.total_cmp(&other.area.left));
            let mut parts: [String; 3] = Default::default();
            for run in row.chunk_by(|one, next| next.area.left - one.area.right < APART * one.size) {
                let (from, to) = (run[0].area.left, run[run.len() - 1].area.right);
                let far = [from - left, (from + to - sheet.width) / 2.0, sheet.width - right - to].map(f64::abs);
                let place = (0..3).min_by(|&one, &other| far[one].total_cmp(&far[other])).unwrap_or(0);
                if !parts[place].is_empty() {
                    parts[place].push(' ');
                }
                for (word, next) in run.iter().zip(run[1..].iter().map(Some).chain([None])) {
                    let own = number(&word.text).filter(|&number| shift == Some(number - at as i64 - 1));
                    match own {
                        Some(number) => parts[place] += &word.text.replacen(&number.to_string(), &PAGE.to_string(), 1),
                        None => parts[place] += &word.text,
                    }
                    let has_room = |next: &&Word| word.has_space || next.area.left - word.area.right > 0.15 * word.size;
                    if next.is_some_and(has_room) && !parts[place].ends_with(' ') {
                        parts[place].push(' ');
                    }
                }
            }
            parts.map(|part| part.trim().to_owned())
        };
        rows.map(line).collect::<Vec<_>>()
    };
    let all: Vec<_> = (0..sheets.len()).map(told).collect();
    let Some(lines) = most(all.iter().filter(|lines| !lines.is_empty()).map(|lines| (lines.clone(), 1))) else {
        return Edge::default();
    };
    let count = all.iter().filter(|own| **own == lines).count();
    if count < 2 && sheets.len() > 1 {
        return Edge::default();
    }
    let of_one = |at: &usize| {
        let (sheet, words) = (&sheets[*at], outside[*at].iter().map(|&word| &sheets[*at].words[word]));
        let areas = words.map(|word| word.area).filter(|area| (area.top + area.bottom > sheet.height) == is_foot);
        areas.map(|area| if is_foot { sheet.height - area.bottom } else { area.top }).min_by(f64::total_cmp)
    };
    let one = (0..sheets.len()).find(|&at| all[at] == lines);
    let sizes = one.into_iter().flat_map(|at| outside[at].iter().map(move |&word| (half_points(sheets[at].words[word].size), 1)));
    Edge {
        size: most(sizes).unwrap_or(setting.size),
        far: one.as_ref().and_then(of_one).map_or(708, |far| twentieths(far).max(200)),
        is_italic: one.is_some_and(|at| {
            let mut words = outside[at].iter().map(|&word| &sheets[at].words[word]);
            !outside[at].is_empty() && words.all(|word| word.is_italic)
        }),
        is_on_first: all.first() == Some(&lines),
        lines,
    }
}

/// The name of a font as programs that write know it: those that stand in for the common ones get the names of these.
fn named(family: &str) -> String {
    const COMMON: [(&str, &[&str]); 3] = [
        ("Arial", &["ARIALMT", "HELVETICA", "NIMBUSSAN", "LIBERATIONSANS", "TEXGYREHEROS"]),
        (
            "Times New Roman",
            &["TIMES", "NIMBUSROM", "LIBERATIONSERIF", "TEXGYRETERMES", "CMR", "CMBX", "CMTI", "CMSL", "SFRM", "SFBX", "LMROMAN"],
        ),
        ("Courier New", &["COURIER", "NIMBUSMON", "LIBERATIONMONO", "CMTT", "SFTT", "LMMONO"]),
    ];
    let plain = family.replace([' ', '-'], "").to_uppercase();
    let known = COMMON.iter().find(|(_, names)| names.iter().any(|start| plain.starts_with(start)));
    known.map_or_else(|| family.trim().to_owned(), |(name, _)| (*name).to_owned())
}

fn half_points(size: f64) -> usize {
    (size * 2.0).round().max(2.0) as usize
}

fn twentieths(points: f64) -> usize {
    (points * 20.0).round().max(0.0) as usize
}

/// `outside` are the words of each page that do not belong to its text.
pub fn of(sheets: &[Sheet], outside: &[HashSet<usize>], looks: &Looks, heads: &Heads, is_guessed: bool) -> Setting {
    let mut setting = Setting::default();
    let letters = |word: &Word| word.text.chars().count();
    let is_body = |word: &&Word| !word.is_outside && word.turn == 0 && (word.size - looks.size).abs() < 0.05 * looks.size;
    let measures = |sheet: &Sheet| (twentieths(sheet.width), twentieths(sheet.height));
    let Some(page) = most(sheets.iter().map(|sheet| (measures(sheet), 1 + sheet.words.len()))) else { return setting };
    /// The widest page that Word knows.
    const LARGEST: usize = 31_680;
    if page.0.max(page.1) <= LARGEST && page.0.min(page.1) >= 1440 {
        setting.page = page;
    }
    /// Of the page.
    const WIDEST: f64 = 0.25;
    /// Nearer to its edge no printer comes.
    const NARROWEST: usize = 500;
    let reaches: Vec<[f64; 4]> = (0..sheets.len())
        .filter(|&at| measures(&sheets[at]) == page)
        .filter_map(|at| {
            let (sheet, all) = (&sheets[at], reach(&sheets[at], &outside[at])?);
            Some([all.left, all.top, sheet.width - all.right, sheet.height - all.bottom])
        })
        .collect();
    for side in 0..4 {
        // Few lines reach so far that they tell the margin, and none tells more than there is.
        let mut found = reaches.iter().map(|reach| reach[side]).collect::<Vec<_>>();
        found.sort_by(f64::total_cmp);
        let all = if side % 2 == 0 { setting.page.0 } else { setting.page.1 };
        let widest = (all as f64 * WIDEST) as usize;
        let own = found.get(found.len() / 6).map_or(setting.margins[side], |&found| twentieths(found));
        // Short lines and a text that ends early leave more free on the right and below.
        let other = if side < 2 { widest } else { setting.margins[side - 2] };
        setting.margins[side] = own.min(widest).min(other.max(NARROWEST)).max(NARROWEST);
    }
    let shift = shift(sheets, outside);
    setting.edges = [false, true].map(|is_foot| edge(sheets, outside, is_foot, shift, &setting));
    if setting.edges.iter().flat_map(|edge| edge.lines.iter().flatten()).any(|text| text.contains(PAGE)) {
        setting.first = (1 + shift.unwrap_or(0)).max(0) as usize;
    }
    if is_guessed {
        return setting;
    }
    let words = || sheets.iter().flat_map(|sheet| &sheet.words);
    let family = most(words().filter(is_body).filter(|word| !word.family.is_empty()).map(|word| (&word.family, letters(word))));
    if let Some(family) = family {
        setting.font = named(family);
    }
    let share = looks.size * 2.0 / setting.size as f64;
    setting.size = half_points(looks.size);
    // The pitch has a little more than the lines, so that it lets them through.
    setting.line = Some(twentieths((looks.pitch - super::MORE) * looks.size));
    setting.after = (setting.after as f64 * share).round() as usize;
    for (own, seen) in setting.heads.iter_mut().zip(heads) {
        own.before = (own.before as f64 * share).round() as usize;
        own.size = ((own.size as f64 * share).round() as usize).max(setting.size);
        if let Some(word) = seen {
            let colour = word.colour.map(|colour| colour.seen());
            *own = Head {
                font: Some(named(&word.family)).filter(|font| !font.is_empty() && *font != setting.font),
                size: half_points(word.size),
                before: own.before,
                is_bold: word.is_bold,
                is_italic: word.is_italic,
                colour: colour.filter(|parts| parts.iter().any(|&part| part > 40)),
            };
        }
    }
    setting
}
