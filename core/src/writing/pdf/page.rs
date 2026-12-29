//! What stands on a page, in the order in which it is read, when the file itself does not tell it.

use super::figure;
use super::row::{self, Known, Row, signed};
use super::table::{self, Placed};
use super::text::{Looks, Text, texts};
use crate::pdf::{Area, Sheet, Word};

#[derive(Clone, Debug)]
pub enum Thing {
    Text(Text),
    Table(Placed),
    /// The number of a picture of the page.
    Picture(usize),
    /// A drawing, and the names in it.
    Figure(String),
    /// What stands beside a bar.
    Quote(Vec<Spot>),
    /// A line across.
    Rule,
}

/// A thing, where it stands, and whether it is the first of a column.
#[derive(Clone, Debug)]
pub struct Spot {
    pub thing: Thing,
    pub area: Area,
    pub is_first: bool,
}

impl Spot {
    fn of(thing: Thing, area: Area) -> Self {
        Self { thing, area, is_first: false }
    }
}

pub fn things(sheet: &Sheet, mut words: Vec<Word>, pictures: &[usize], looks: &Looks, known: &Known) -> Vec<Spot> {
    let turn = turn_of(&words);
    let (own, turned): (Vec<Word>, Vec<Word>) = words.drain(..).partition(|word| word.turn == turn);
    let mut words = own;
    let mut objects = Vec::new();
    let dots = if turn == 0 { dots(sheet, &words) } else { Vec::new() };
    words.extend(dots);
    // Lines and pictures of a page that is read from its side stand the other way.
    if turn == 0 {
        for grid in table::grids(sheet) {
            let within: Vec<Word> = words.iter().filter(|word| grid.area.holds(word.area)).cloned().collect();
            if let Some(found) = grid.table(&within, looks, known) {
                words.retain(|word| !grid.area.holds(word.area));
                objects.push(Spot::of(Thing::Table(found), grid.area));
            }
        }
        for (area, within) in table::ruled(sheet) {
            if objects.iter().any(|object: &Spot| object.area.touches(area)) || area.height() > 0.9 * sheet.height {
                continue;
            }
            let inside: Vec<Word> = words.iter().filter(|word| area.holds(word.area)).cloned().collect();
            let rows = lines(&inside);
            let heads = within.map_or(0, |line| rows.iter().filter(|row| row.base < line).count());
            if let Some(found) = table::lined_up(&rows, heads.min(1), true, looks, known) {
                words.retain(|word| !area.holds(word.area));
                objects.push(Spot::of(Thing::Table(found), area));
            }
        }
        let taken: Vec<Area> = objects.iter().map(|object| object.area).collect();
        let bars = bars(sheet, &taken, looks);
        words = quoted(words, &bars, &mut objects, looks, known);
        for area in figure::areas(sheet, &words, &taken) {
            let (within, rest): (Vec<Word>, Vec<Word>) = words.into_iter().partition(|word| area.holds(word.area));
            words = rest;
            let names = lines(&within).iter().map(Row::plain).collect::<Vec<_>>().join(" ");
            objects.push(Spot::of(Thing::Figure(names), area));
        }
        objects.extend(rules(sheet, &words, &objects, looks));
    }
    let is_free = |at: &&usize| {
        let area = sheet.pictures[**at].area;
        !objects.iter().any(|object| matches!(object.thing, Thing::Figure(_)) && object.area.holds(area))
    };
    let pictures: Vec<usize> = pictures.iter().filter(is_free).copied().collect();
    objects.extend(pictures.into_iter().map(|at| Spot::of(Thing::Picture(at), sheet.pictures[at].area)));
    let mut out = Vec::new();
    flow(words, objects, looks, known, &mut out);
    let mut turns: Vec<i32> = Vec::new();
    turned.iter().for_each(|word| {
        if !turns.contains(&word.turn) {
            turns.push(word.turn)
        }
    });
    for turn in turns {
        let own: Vec<Word> = turned.iter().filter(|word| word.turn == turn).cloned().collect();
        flow(own, Vec::new(), looks, known, &mut out);
    }
    out
}

/// Bars that stand alone, from the left to the right.
fn bars(sheet: &Sheet, taken: &[Area], looks: &Looks) -> Vec<Area> {
    const WIDEST: f64 = 6.0;
    let is_outside = |area: &&Area| !taken.iter().any(|table| table.grown(1.0).holds(**area));
    let all = || sheet.lines.iter().chain(&sheet.boxes).filter(is_outside);
    let is_bar = |area: &&Area| {
        let is_alone =
            !all().any(|other| other != *area && other.width() > WIDEST && other.height() < WIDEST && other.touches(**area));
        area.width() < WIDEST && area.height() > looks.size && is_alone
    };
    let mut bars: Vec<Area> = Vec::new();
    for bar in all().filter(is_bar) {
        // The bar of a long quotation can be painted line by line, or once for every paragraph.
        let is_same = |known: &&mut Area| {
            let gap = (known.top - bar.bottom).max(bar.top - known.bottom);
            (known.left - bar.left).abs() < 1.0 && gap < 1.5 * looks.size
        };
        match bars.iter_mut().find(is_same) {
            Some(known) => *known = known.with(*bar),
            None => bars.push(*bar),
        }
    }
    bars.sort_by(|one, other| one.left.total_cmp(&other.left));
    bars
}

/// Takes the words beside each bar away as a quotation, and gives back the others.
fn quoted(mut words: Vec<Word>, bars: &[Area], objects: &mut Vec<Spot>, looks: &Looks, known: &Known) -> Vec<Word> {
    const NEAR: f64 = 3.0;
    for (at, bar) in bars.iter().enumerate() {
        let is_level = |word: &Word| (bar.top - 1.0..bar.bottom + 1.0).contains(&((word.area.top + word.area.bottom) / 2.0));
        // Between two texts it parts columns.
        if words.iter().any(|word| is_level(word) && word.area.left < bar.right) {
            continue;
        }
        let (within, rest): (Vec<Word>, Vec<Word>) = words.into_iter().partition(is_level);
        words = rest;
        let left = within.iter().map(|word| word.area.left).fold(f64::MAX, f64::min);
        if within.is_empty() || left - bar.right > NEAR * looks.size {
            words.extend(within);
            continue;
        }
        let area = within.iter().map(|word| word.area).fold(*bar, Area::with);
        let mut inner = Vec::new();
        let within = quoted(within, &bars[at + 1..], &mut inner, looks, known);
        let mut own = Vec::new();
        flow(within, inner, looks, known, &mut own);
        objects.push(Spot::of(Thing::Quote(own), area));
    }
    words
}

/// The signs of lists that are drawn instead of written.
fn dots(sheet: &Sheet, words: &[Word]) -> Vec<Word> {
    const MOST: usize = 2000;
    if sheet.drawn.len() + sheet.boxes.len() > MOST {
        return Vec::new();
    }
    let sign = |area: &Area| {
        let is_square = (area.width() - area.height()).abs() < 0.2 * area.width() && area.width() > 1.0;
        let middle = (area.top + area.bottom) / 2.0;
        let is_level = |word: &&Word| (word.area.top..word.base + 0.1 * word.size).contains(&middle);
        let next = words.iter().filter(is_level).filter(|word| word.area.left >= area.right);
        let next = next.min_by(|one, other| one.area.left.total_cmp(&other.area.left))?;
        let is_near = next.area.left - area.right < 2.5 * next.size && area.width() < 0.7 * next.size;
        let is_first = !words
            .iter()
            .filter(is_level)
            .any(|word| word.area.left < area.left && word.area.right > area.left - 3.0 * word.size);
        let area = Area { left: area.left, right: area.right, ..next.area };
        let plain = Word {
            is_bold: false,
            is_italic: false,
            is_even: false,
            is_struck: false,
            is_under: false,
            link: None,
            ..next.clone()
        };
        (is_square && is_near && is_first).then(|| Word { text: "•".into(), area, has_space: true, ..plain })
    };
    sheet.drawn.iter().chain(&sheet.boxes).filter_map(sign).collect()
}

/// The way most letters of a page stand.
fn turn_of(words: &[Word]) -> i32 {
    let mut counts: Vec<(i32, usize)> = Vec::new();
    for word in words {
        let letters = word.text.chars().count();
        match counts.iter_mut().find(|(turn, _)| *turn == word.turn) {
            Some((_, count)) => *count += letters,
            None => counts.push((word.turn, letters)),
        }
    }
    counts.into_iter().max_by_key(|(_, count)| *count).map_or(0, |(turn, _)| turn)
}

/// The lines of an area from its top to its bottom, whatever columns are in it.
pub fn lines(words: &[Word]) -> Vec<Row> {
    let mut rows: Vec<Row> = row::blocks(words).into_iter().flatten().collect();
    if rows.windows(2).any(|pair| pair[1].base < pair[0].base) {
        rows.sort_by(|one, other| one.base.total_cmp(&other.base));
        let mut joined: Vec<Row> = Vec::new();
        for row in rows {
            match joined.last_mut() {
                Some(last) if (last.base - row.base).abs() < 0.3 * row.size => last.join(row),
                _ => joined.push(row),
            }
        }
        rows = joined;
    }
    rows
}

/// Lines across the text that part it, and neither underline it nor belong to anything else.
fn rules(sheet: &Sheet, words: &[Word], objects: &[Spot], looks: &Looks) -> Vec<Spot> {
    let Some(text) = words.iter().map(|word| word.area).reduce(Area::with) else { return Vec::new() };
    let is_rule = |line: &&Area| {
        let is_long = line.width() > 0.8 * text.width() && line.height() < 0.3 * looks.size;
        let around = Area { top: line.top - 0.9 * looks.size, bottom: line.bottom + 0.9 * looks.size, ..**line };
        let is_within = line.top > text.top && line.bottom < text.bottom;
        is_long
            && is_within
            && !words.iter().any(|word| around.touches(word.area))
            && !objects.iter().any(|object| object.area.touches(around))
            && !sheet.lines.iter().any(|other| other != *line && around.touches(*other))
            && !sheet.boxes.iter().any(|area| area.touches(**line) && area.height() < 0.9 * sheet.height)
    };
    sheet.lines.iter().filter(is_rule).map(|line| Spot::of(Thing::Rule, *line)).collect()
}

fn flow(words: Vec<Word>, mut objects: Vec<Spot>, looks: &Looks, known: &Known, out: &mut Vec<Spot>) {
    /// Of the width of all there is: what is wider parts the columns over it from those below.
    const WIDE: f64 = 0.55;
    let middle = |area: Area| (area.top + area.bottom) / 2.0;
    let all = words.iter().map(|word| word.area).chain(objects.iter().map(|object| object.area)).reduce(Area::with);
    let Some(all) = all else { return };
    let parts = |object: &Spot| {
        let inner = Area { left: all.left, right: all.right, top: object.area.top + 1.0, bottom: object.area.bottom - 1.0 };
        object.area.width() > WIDE * all.width()
            && !words.iter().any(|word| (inner.top..=inner.bottom).contains(&middle(word.area)))
            && !objects
                .iter()
                .any(|other| other.area != object.area && other.area.top < inner.bottom && other.area.bottom > inner.top)
    };
    if let Some(at) = objects.iter().position(parts) {
        let object = objects.swap_remove(at);
        let line = middle(object.area);
        let (above, below): (Vec<Word>, Vec<Word>) = words.into_iter().partition(|word| middle(word.area) < line);
        let (over, under): (Vec<Spot>, Vec<Spot>) = objects.into_iter().partition(|object| middle(object.area) < line);
        flow(above, over, looks, known, out);
        out.push(object);
        return flow(below, under, looks, known, out);
    }
    let mut own: Vec<Spot> = Vec::new();
    for rows in row::blocks(&words) {
        let before = own.len();
        column(rows, looks, known, &mut own);
        if let Some(first) = own.get_mut(before) {
            first.is_first = true;
        }
    }
    objects.sort_by(|one, other| one.area.top.total_cmp(&other.area.top));
    for object in objects {
        let is_beside = |spot: &Spot| spot.area.left < object.area.right && object.area.left < spot.area.right;
        let after = own.iter().rposition(|spot| is_beside(spot) && middle(spot.area) <= middle(object.area));
        let before = own.iter().position(|spot| is_beside(spot) && middle(spot.area) > middle(object.area));
        // Beside a text it belongs to what begins at its height.
        let level = own.iter().position(|spot| spot.area.top >= object.area.top - looks.size);
        // Over another column it is not the next after what stands above it.
        let is_next_column = after.zip(before).is_some_and(|(after, before)| {
            before > after + 1 && own[before].area.top - object.area.bottom < object.area.top - own[after].area.bottom
        });
        let after = after.map(|at| at + 1).filter(|_| !is_next_column);
        let at = after.or(before).or(level).unwrap_or(own.len());
        let is_first = is_next_column && std::mem::take(&mut own[at].is_first);
        own.insert(at, Spot { is_first, ..object });
    }
    out.append(&mut own);
}

/// The tables and paragraphs of a column.
fn column(rows: Vec<Row>, looks: &Looks, known: &Known, out: &mut Vec<Spot>) {
    const APART: f64 = 3.5;
    let has_parts = |row: &Row| {
        let count = row.cells.len();
        count > 2 || count == 2 && !signed(row).is_some_and(|(sign, _)| sign.is_certain || row.cells.get(1) == Some(&1))
    };
    let mut open: Vec<Row> = Vec::new();
    let close = |open: &mut Vec<Row>, out: &mut Vec<Spot>| {
        for text in texts(std::mem::take(open), None, looks) {
            let area = text.area();
            out.push(Spot::of(Thing::Text(text), area));
        }
    };
    let mut at = 0;
    while at < rows.len() {
        let mut end = at;
        let mut last = at;
        // Lines that only go on with a cell stand between those of a table.
        while has_parts(&rows[at]) && end < rows.len() && last + 3 > end {
            if end > at && rows[end].base - rows[end - 1].base > APART * rows[end].size {
                break;
            }
            if has_parts(&rows[end]) {
                last = end;
            }
            end += 1;
        }
        let found = if has_parts(&rows[at]) { table::lined_up(&rows[at..=last], 0, false, looks, known) } else { None };
        match found {
            Some(found) => {
                close(&mut open, out);
                let area = found.area;
                out.push(Spot::of(Thing::Table(found), area));
                at = last + 1;
            }
            None => {
                open.push(rows[at].clone());
                at += 1;
            }
        }
    }
    close(&mut open, out);
}
