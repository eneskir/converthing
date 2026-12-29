//! How much closer or wider the maker of a font sets two letters side by side.

use super::{long, short};

/// Where the parts of a table begin that speak of pairs. Those of one list stand together: the first that knows a pair counts.
#[derive(Default)]
pub struct Pairs(Vec<Vec<usize>>);

const PAIRS: usize = 2;
const ELSEWHERE: usize = 9;

impl Pairs {
    pub fn read(table: &[u8]) -> Self {
        Self(lists(table).unwrap_or_default())
    }

    /// In units of the font.
    pub fn between(&self, table: &[u8], left: usize, right: usize) -> i32 {
        self.0.iter().filter_map(|parts| parts.iter().find_map(|at| value(table.get(*at..)?, left, right))).sum()
    }
}

fn lists(table: &[u8]) -> Option<Vec<Vec<usize>>> {
    let (features, all) = (short(table, 6)?, short(table, 8)?);
    let mut wanted = Vec::new();
    for at in (0..short(table, features)?).map(|index| features + 2 + index * 6) {
        if table.get(at..at + 4)? == b"kern" {
            let feature = features + short(table, at + 4)?;
            wanted.extend((0..short(table, feature + 2)?).filter_map(|index| short(table, feature + 4 + index * 2)));
        }
    }
    wanted.sort_unstable();
    wanted.dedup();
    let parts = |list: usize| {
        let list = all + short(table, all + 2 + list * 2)?;
        let kind = short(table, list)?;
        let parts = (0..short(table, list + 4)?).filter_map(|index| Some(list + short(table, list + 6 + index * 2)?));
        Some(parts.filter_map(|part| of_pairs(table, kind, part)).collect())
    };
    Some(wanted.into_iter().filter_map(parts).collect())
}

fn of_pairs(table: &[u8], kind: usize, part: usize) -> Option<usize> {
    match kind {
        PAIRS => Some(part),
        ELSEWHERE if short(table, part + 2)? == PAIRS => part.checked_add(long(table, part + 4)?),
        _ => None,
    }
}

/// What the part adds to the width of the left letter. None if it does not know the pair.
fn value(part: &[u8], left: usize, right: usize) -> Option<i32> {
    const WIDTH: usize = 4;
    let row = place_in(part.get(short(part, 2)?..)?, left)?;
    let (first, second) = (short(part, 4)?, short(part, 6)?);
    let size = |form: usize| form.count_ones() as usize * 2;
    let whole = size(first) + size(second);
    // Only what stands before the width moves it along.
    let width = |at: usize| {
        if first & WIDTH == 0 { Some(0) } else { Some(i32::from(short(part, at + size(first & (WIDTH - 1)))? as u16 as i16)) }
    };
    if short(part, 0)? == 1 {
        let set = short(part, 10 + row * 2)?;
        let at = |index: usize| set + 2 + index * (2 + whole);
        let index = search(short(part, set)?, |index| Some(short(part, at(index))?.cmp(&right)))?;
        return width(at(index) + 2);
    }
    let class = |field: usize, glyph: usize| Some(class_of(part.get(short(part, field)?..)?, glyph).unwrap_or(0));
    let (above, across) = (class(8, left)?, class(10, right)?);
    let columns = short(part, 14)?;
    (above < short(part, 12)? && across < columns).then(|| width(16 + (above * columns + across) * whole))?
}

fn search(count: usize, compare: impl Fn(usize) -> Option<std::cmp::Ordering>) -> Option<usize> {
    let (mut low, mut high) = (0, count);
    while low < high {
        let middle = (low + high) / 2;
        match compare(middle)? {
            std::cmp::Ordering::Equal => return Some(middle),
            std::cmp::Ordering::Less => low = middle + 1,
            std::cmp::Ordering::Greater => high = middle,
        }
    }
    None
}

/// The range that holds the glyph: its first glyph and the number that goes with it.
fn range(list: &[u8], glyph: usize) -> Option<(usize, usize)> {
    let at = |index: usize| 4 + index * 6;
    let index = search(short(list, 2)?, |index| {
        let (first, last) = (short(list, at(index))?, short(list, at(index) + 2)?);
        Some(if last < glyph {
            std::cmp::Ordering::Less
        } else if first > glyph {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        })
    })?;
    Some((short(list, at(index))?, short(list, at(index) + 4)?))
}

fn place_in(list: &[u8], glyph: usize) -> Option<usize> {
    if short(list, 0)? == 1 {
        return search(short(list, 2)?, |index| Some(short(list, 4 + index * 2)?.cmp(&glyph)));
    }
    let (first, number) = range(list, glyph)?;
    Some(number + glyph - first)
}

fn class_of(list: &[u8], glyph: usize) -> Option<usize> {
    if short(list, 0)? == 1 {
        let index = glyph.checked_sub(short(list, 2)?).filter(|index| short(list, 4).is_some_and(|count| *index < count))?;
        return short(list, 6 + index * 2);
    }
    Some(range(list, glyph)?.1)
}
