//! Lines become paragraphs, headings, items of lists and code.

use super::row::{Known, Row, Sign, has_left, is_ended, sewn, signed};
use crate::pdf::Area;
use crate::writing::Words;

/// How the text of the whole document looks for the most part.
#[derive(Clone, Copy, Debug)]
pub struct Looks {
    pub size: f64,
    /// From line to line, in sizes of the letters.
    pub pitch: f64,
    /// Whether it is written as on a typewriter, so that such letters mean nothing.
    pub is_even: bool,
    pub is_bold: bool,
    /// How much larger the letters of a heading are at least.
    pub larger: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Usual,
    Heading,
    Item(Sign),
    Code,
}

/// Lines that belong together.
#[derive(Clone, Debug)]
pub struct Text {
    pub kind: Kind,
    pub rows: Vec<Row>,
    /// The rows before which the line ends on purpose.
    pub breaks: Vec<usize>,
    /// Where the first line stands, with its sign. What is read from the right counts from there, below nothing.
    pub start: f64,
    /// Whether its last line goes on as far as it can.
    pub is_full: bool,
    /// Whether there is more room after it than between lines.
    pub is_loose: bool,
    /// The sign of the item that comes next.
    pub next: Option<Sign>,
}

impl Text {
    pub fn area(&self) -> Area {
        self.rows.iter().map(|row| row.area).reduce(Area::with).unwrap_or_default()
    }

    pub fn plain(&self) -> String {
        self.rows.iter().map(Row::plain).collect::<Vec<_>>().join(" ")
    }

    pub fn words(&self, known: &Known) -> Words {
        sewn(&self.rows, if self.kind == Kind::Heading { &[] } else { &self.breaks }, known)
    }

    /// The lines of code, set in as they stand on the page.
    pub fn code(&self) -> String {
        /// The width of a letter in sizes, when the line itself does not tell.
        const USUAL: f64 = 0.6;
        let left = self.rows.iter().map(|row| row.area.left).fold(f64::MAX, f64::min);
        let letters = |row: &Row| row.words.iter().map(|word| word.text.chars().count()).max().unwrap_or(0);
        let longest = self.rows.iter().flat_map(|row| &row.words).max_by_key(|word| word.text.chars().count());
        let wide = longest.map_or(USUAL, |word| word.area.width() / word.text.chars().count().max(1) as f64);
        let mut out = String::new();
        for (at, row) in self.rows.iter().enumerate() {
            if at > 0 {
                out.push('\n');
                // Lines with nothing on them are only seen as room.
                let step = (row.base - self.rows[at - 1].base) / row.size;
                let usual = self.pitch();
                let empty = if usual > 0.0 { (step / usual).round() as usize } else { 1 };
                out.extend(std::iter::repeat_n('\n', empty.saturating_sub(1).min(3)));
            }
            if letters(row) == 0 {
                continue;
            }
            let start = out.chars().count();
            for word in &row.words {
                let place = ((word.area.left - left) / wide).round().max(0.0) as usize;
                let have = out.chars().count() - start;
                out.extend(std::iter::repeat_n(' ', place.saturating_sub(have)));
                out += &word.text;
            }
        }
        out
    }

    fn pitch(&self) -> f64 {
        self.rows.windows(2).map(|pair| (pair[1].base - pair[0].base) / pair[1].size).filter(|step| *step > 0.0).fold(
            0.0,
            |least, step| {
                if least == 0.0 { step } else { f64::min(least, step) }
            },
        )
    }
}

/// How far from the side where the writing begins.
fn start(row: &Row, room: Area) -> f64 {
    if is_left(row) { room.right - row.area.right } else { row.area.left - room.left }
}

/// Where a line begins, further in being more.
fn side(row: &Row) -> f64 {
    if is_left(row) { -row.area.right } else { row.area.left }
}

fn is_left(row: &Row) -> bool {
    row.words.iter().any(|word| has_left(&word.text))
}

fn is_centred(row: &Row, room: Area) -> bool {
    let (left, right) = (row.area.left - room.left, room.right - row.area.right);
    left > row.size && (left - right).abs() < 0.6 * row.size
}

/// Whether the next word would still have found room on this line.
fn is_short(row: &Row, next: &Row, room: Area) -> bool {
    const SPACE: f64 = 0.25;
    const NEARLY: f64 = 0.1;
    let free =
        if is_centred(row, room) { room.width() - row.area.width() } else { room.width() - start(row, room) - row.area.width() };
    free > next.first().1 + (SPACE + NEARLY) * row.size
}

/// The paragraphs of a column.
pub fn texts(rows: Vec<Row>, room: Option<Area>, looks: &Looks) -> Vec<Text> {
    let Some(room) = room.or_else(|| rows.iter().map(|row| row.area).reduce(Area::with)) else { return Vec::new() };
    let signs = signs(&rows, room);
    let is_code = |row: &Row| row.is_even && !looks.is_even;
    let mut runs: Vec<Vec<usize>> = Vec::new();
    for at in 0..rows.len() {
        let row = &rows[at];
        let is_new = match runs.last() {
            None => true,
            Some(run) => {
                let before = &rows[at - 1];
                let is_apart = row.base - before.base > (looks.pitch + 0.3) * before.size.max(row.size) || row.base < before.base;
                let is_other = (row.size - before.size).abs() > 0.08 * before.size.max(row.size);
                let is_short = is_short(before, row, room);
                let is_centred = is_centred(row, room) && is_centred(before, room);
                let (one, own) = (start(before, room), start(row, room));
                let step = 0.8 * row.size;
                // The first line of a paragraph is set in, or all lines but the first are.
                let next = rows.get(at + 1).filter(|next| next.base - row.base < (looks.pitch + 0.3) * row.size);
                let is_set_in = own > one + step
                    && signs[run[0]].is_none()
                    && next.map_or(is_short || is_ended(&before.plain()), |next| start(next, room) < own - 0.5 * row.size);
                let is_set_out = own < one - step && run.len() > 1;
                if is_code(before) && is_code(row) {
                    row.base - before.base > 3.5 * looks.pitch * row.size
                } else {
                    is_apart
                        || is_other
                        || signs[at].is_some()
                        || led(&before.plain()).is_some()
                        || is_code(before) != is_code(row) && is_short
                        || before.is_bold != row.is_bold && is_short
                        || !is_centred && (is_set_in || is_set_out)
                }
            }
        };
        if is_new { runs.push(vec![at]) } else { runs.last_mut().into_iter().for_each(|run| run.push(at)) }
    }
    let mut out = Vec::new();
    for (place, run) in runs.iter().enumerate() {
        let next = runs.get(place + 1).map(|next| &rows[next[0]]);
        let last = &rows[run[run.len() - 1]];
        let is_loose = next.is_none_or(|next| next.base - last.base > (looks.pitch + 0.3) * last.size.max(next.size));
        let before = out.len();
        split(run, &rows, &signs, room, looks, &mut out);
        let (count, is_full) = (out.len(), !next.is_some_and(|next| is_short(last, next, room)) && ends(last, room));
        for (at, text) in out[before..].iter_mut().enumerate() {
            text.is_loose = before + at + 1 == count && is_loose;
            text.next = runs.get(place + 1).and_then(|next| signs[next[0]].as_ref()).map(|(sign, _)| *sign);
            text.is_full = before + at + 1 == count && is_full;
        }
    }
    out
}

/// Whether a line reaches the end of its column, more or less.
fn ends(row: &Row, room: Area) -> bool {
    const WORD: f64 = 6.0;
    room.width() - start(row, room) - row.area.width() < WORD * row.size && room.width() > 2.0 * WORD * row.size
}

/// The signs before lines, as far as they are items of a list.
fn signs(rows: &[Row], room: Area) -> Vec<Option<(Sign, Row)>> {
    let mut found: Vec<Option<(Sign, Row)>> = rows.iter().map(signed).collect();
    let is_like = |one: usize, other: usize, step: i64| {
        let (Some((a, _)), Some((b, _))) = (&found[one], &found[other]) else { return false };
        let near = (start(&rows[one], room) - start(&rows[other], room)).abs() < 1.2 * rows[one].size;
        a.marker == b.marker && i64::from(b.number) == i64::from(a.number) + step && near
    };
    let is_item = |at: usize| {
        let Some((sign, _)) = &found[at] else { return false };
        sign.is_certain
            || (0..at).rev().any(|other| is_like(at, other, -1))
            || (at + 1..rows.len()).any(|other| is_like(at, other, 1))
    };
    let are_items: Vec<bool> = (0..rows.len()).map(is_item).collect();
    for (sign, is_item) in found.iter_mut().zip(are_items) {
        sign.take_if(|_| !is_item);
    }
    found
}

/// Parts lines that stand close together where one of them ends early.
fn split(run: &[usize], rows: &[Row], signs: &[Option<(Sign, Row)>], room: Area, looks: &Looks, out: &mut Vec<Text>) {
    let first = &rows[run[0]];
    let own: Vec<Row> = run.iter().map(|&at| rows[at].clone()).collect();
    let text = |kind: Kind, rows: Vec<Row>, breaks: Vec<usize>| {
        let start = rows.first().map_or(0.0, side);
        Text { kind, rows, breaks, start, is_full: false, is_loose: false, next: None }
    };
    if own.iter().all(|row| row.is_even) && !looks.is_even && (own.len() > 1 || start(first, room) > first.size) {
        return out.push(text(Kind::Code, own, Vec::new()));
    }
    let has_sign = signs[run[0]].is_some();
    if is_heading(&own, looks) && !(has_sign && first.size < looks.larger * looks.size && is_beside_item(run, rows, signs, looks))
    {
        return out.push(text(Kind::Heading, own, Vec::new()));
    }
    // Set in on both sides, its lines end before those of the column do.
    let area = own.iter().map(|row| row.area).reduce(Area::with).unwrap_or(room);
    let is_even_filled = own.len() > 2 && !own.windows(2).any(|pair| is_short(&pair[0], &pair[1], area));
    let short = |at: usize| !is_even_filled && is_short(&own[at - 1], &own[at], room);
    let mut parts = vec![(0, Vec::new())];
    for at in 1..own.len() {
        if !short(at) {
            continue;
        }
        let is_new = !has_sign && is_ended(&own[at - 1].plain());
        if is_new {
            parts.push((at, Vec::new()));
        } else if let Some((begin, breaks)) = parts.last_mut() {
            breaks.push(at - *begin);
        }
    }
    let ends: Vec<usize> = parts.iter().skip(1).map(|part| part.0).chain([own.len()]).collect();
    for ((begin, breaks), end) in parts.into_iter().zip(ends) {
        let mut lines = own[begin..end].to_vec();
        let mut made = text(Kind::Usual, Vec::new(), breaks);
        made.start = side(&lines[0]);
        if let Some((sign, rest)) = signs[run[0]].as_ref().filter(|_| begin == 0) {
            made.kind = Kind::Item(*sign);
            lines[0] = rest.clone();
        }
        out.push(Text { rows: lines, ..made });
    }
}

/// Whether the item before or after it stands as close as lines do.
fn is_beside_item(run: &[usize], rows: &[Row], signs: &[Option<(Sign, Row)>], looks: &Looks) -> bool {
    let is_near = |one: usize, other: usize| {
        let (one, other) = (&rows[one], &rows[other]);
        (one.base - other.base).abs() < (looks.pitch + 0.3) * one.size
    };
    let (first, end) = (run[0], run[run.len() - 1] + 1);
    first > 0 && signs[first - 1].is_some() && is_near(first, first - 1)
        || end < rows.len() && signs[end].is_some() && is_near(end - 1, end)
}

/// What a line of a table of contents names, without the dots and the number that lead to its page.
pub fn led(line: &str) -> Option<&str> {
    const FEWEST: usize = 4;
    let is_leader = |sign: char| matches!(sign, '.' | '…' | '·' | '_') || sign.is_whitespace();
    let line = line.trim_end();
    let rest = line.trim_end_matches(|sign: char| sign.is_ascii_digit() || "ivxlc".contains(sign));
    let own = rest.trim_end_matches(is_leader);
    let dots: usize =
        rest[own.len()..].chars().map(|sign| if sign == '…' { 3 } else { usize::from(!sign.is_whitespace()) }).sum();
    (dots >= FEWEST && rest.len() < line.len() && !own.is_empty()).then_some(own)
}

pub fn is_heading(rows: &[Row], looks: &Looks) -> bool {
    const LONGEST: usize = 200;
    const MOST: usize = 4;
    let text = rows.iter().map(Row::plain).collect::<Vec<_>>().join(" ");
    let (count, letters) = (text.chars().count(), text.chars().filter(|sign| sign.is_alphabetic()).count());
    if letters < 2 || count > LONGEST || rows.len() > MOST {
        return false;
    }
    let is_sentence = text.ends_with(['.', ',', ';', ':', '。']);
    if rows.iter().all(|row| row.size >= looks.larger * looks.size) {
        return !(is_sentence && count > LONGEST / 3);
    }
    let is_strong = rows.iter().all(|row| row.is_bold && row.size > 0.95 * looks.size);
    is_strong && !looks.is_bold && !is_sentence && rows.len() < 3 && count <= LONGEST / 2
}

/// The lines of one paragraph before which the line ends on purpose. `end` is how far they could go, if that is known.
pub fn breaks(rows: &[Row], end: Option<f64>) -> Vec<usize> {
    let mut out = Vec::new();
    let mut first = 0;
    for next in 1..=rows.len() {
        // The next line of another column or page stands higher.
        if next < rows.len() && rows[next].base > rows[next - 1].base {
            continue;
        }
        let part = &rows[first..next];
        if let Some(mut room) = part.iter().map(|row| row.area).reduce(Area::with) {
            room.right = end.map_or(room.right, |end| end.max(room.right));
            out.extend((1..part.len()).filter(|&at| is_short(&part[at - 1], &part[at], room)).map(|at| first + at));
        }
        first = next;
    }
    out
}
