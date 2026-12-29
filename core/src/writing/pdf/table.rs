//! Tables, from the lines around their cells or from columns that line up.

use super::super::lines::settle_heads;
use super::row::{self, Known, Row, has_left, signed};
use super::text::{Kind, Looks, texts};
use super::{put, stacked_of};
use crate::pdf::{Area, Sheet, Word};
use crate::writing::{Align, Block, Field, Piece, Style, Table, What};

/// Lines this close are one line.
const NEAR: f64 = 2.5;

#[derive(Clone, Copy, Debug)]
struct Cell {
    area: Area,
    row: usize,
    across: usize,
    down: usize,
}

/// Lines that part an area into cells.
#[derive(Debug)]
pub struct Grid {
    pub area: Area,
    cells: Vec<Cell>,
    rows: usize,
    /// How many rows have a ground of their own, or are cut off by the only line within.
    heads: usize,
}

/// A table and where it stands, with the left sides of its columns.
#[derive(Clone, Debug)]
pub struct Placed {
    pub area: Area,
    pub table: Table,
    pub columns: usize,
}

fn is_across(line: &Area) -> bool {
    line.width() > line.height()
}

/// Places that are nearly the same become one.
fn settled(mut places: Vec<f64>) -> Vec<f64> {
    places.sort_by(f64::total_cmp);
    let mut out: Vec<(f64, usize)> = Vec::new();
    for place in places {
        match out.last_mut() {
            Some((sum, count)) if place - *sum / *count as f64 <= NEAR => {
                *sum += place;
                *count += 1;
            }
            _ => out.push((place, 1)),
        }
    }
    out.into_iter().map(|(sum, count)| sum / count as f64).collect()
}

/// The lines that touch each other.
fn groups(lines: &[Area]) -> Vec<Vec<Area>> {
    /// More lines are a drawing.
    const MOST: usize = 4000;
    if lines.len() > MOST {
        return Vec::new();
    }
    let mut open: Vec<usize> = (0..lines.len()).collect();
    let mut out = Vec::new();
    while let Some(first) = open.pop() {
        let mut group = vec![first];
        let mut at = 0;
        while let Some(&one) = group.get(at) {
            let reach = lines[one].grown(NEAR / 2.0);
            open.retain(|&other| {
                let touches = reach.touches(lines[other].grown(NEAR / 2.0));
                if touches {
                    group.push(other);
                }
                !touches
            });
            at += 1;
        }
        out.push(group.into_iter().map(|at| lines[at]).collect());
    }
    out
}

pub fn grids(sheet: &Sheet) -> Vec<Grid> {
    let sides = |area: &Area| {
        let Area { left, top, right, bottom } = *area;
        [
            Area { bottom: top, ..*area },
            Area { top: bottom, ..*area },
            Area { right: left, ..*area },
            Area { left: right, ..*area },
        ]
    };
    let is_page = |area: &&Area| area.width() > 0.95 * sheet.width && area.height() > 0.9 * sheet.height;
    let boxes: Vec<Area> = sheet.boxes.iter().filter(|area| !is_page(area)).copied().collect();
    let mut found: Vec<Grid> = groups(&sheet.lines).into_iter().filter_map(|lines| grid(&lines, &boxes)).collect();
    // Where no lines are, the edges of coloured cells tell the same.
    let is_free = |area: &Area| !found.iter().any(|grid| grid.area.grown(NEAR).holds(*area));
    let free: Vec<Area> = boxes.iter().copied().filter(is_free).collect();
    let lines: Vec<Area> = sheet.lines.iter().copied().filter(is_free).chain(free.iter().flat_map(sides)).collect();
    let more: Vec<Grid> = groups(&lines).into_iter().filter_map(|lines| grid(&lines, &boxes)).collect();
    found.extend(more);
    // A frame around a table is not a table.
    let areas: Vec<Area> = found.iter().map(|grid| grid.area).collect();
    found.retain(|grid| grid.cells.len() > 1 || !areas.iter().any(|area| *area != grid.area && grid.area.holds(*area)));
    found
}

fn grid(lines: &[Area], boxes: &[Area]) -> Option<Grid> {
    /// More columns or rows are squared paper.
    const MOST: usize = 400;
    let (across, upright): (Vec<Area>, Vec<Area>) = lines.iter().partition(|line| is_across(line));
    let middle = |line: &Area| ((line.left + line.right) / 2.0, (line.top + line.bottom) / 2.0);
    let tops = settled(across.iter().map(|line| middle(line).1).collect());
    let mut lefts: Vec<f64> = upright.iter().map(|line| middle(line).0).collect();
    // Some tables have no lines at their sides.
    lefts.extend([across.iter().map(|line| line.left).reduce(f64::min)?, across.iter().map(|line| line.right).reduce(f64::max)?]);
    let lefts = settled(lefts);
    let (columns, rows) = (lefts.len().checked_sub(1)?, tops.len().checked_sub(1)?);
    if columns == 0 || rows == 0 || columns * rows < 2 || columns > MOST || rows > MOST {
        return None;
    }
    // Whether lines at `at` cover most of the way from one place to the next.
    let is_drawn = |lines: &[Area], at: f64, from: f64, to: f64, is_level: bool| {
        let covered = lines.iter().filter_map(|line| {
            let (place, begin, end) =
                if is_level { (middle(line).1, line.left, line.right) } else { (middle(line).0, line.top, line.bottom) };
            ((place - at).abs() <= NEAR).then(|| (begin.max(from), end.min(to))).filter(|(begin, end)| end > begin)
        });
        let mut parts: Vec<(f64, f64)> = covered.collect();
        parts.sort_by(|one, other| one.0.total_cmp(&other.0));
        let (mut sum, mut last) = (0.0, from);
        for (begin, end) in parts {
            sum += (end - begin.max(last)).max(0.0);
            last = last.max(end);
        }
        sum > 0.6 * (to - from)
    };
    let mut taken = vec![vec![false; columns]; rows];
    let mut cells = Vec::new();
    for row in 0..rows {
        for column in 0..columns {
            if taken[row][column] {
                continue;
            }
            let mut across_count = 1;
            while column + across_count < columns
                && !taken[row][column + across_count]
                && !is_drawn(&upright, lefts[column + across_count], tops[row], tops[row + 1], false)
            {
                across_count += 1;
            }
            let end = column + across_count;
            let mut down = 1;
            while row + down < rows
                && (column..end).all(|at| !is_drawn(&across, tops[row + down], lefts[at], lefts[at + 1], true))
                && (column + 1..end).all(|at| !is_drawn(&upright, lefts[at], tops[row + down], tops[row + down + 1], false))
                && taken[row + down][column..end].iter().all(|taken| !taken)
            {
                down += 1;
            }
            taken[row..row + down].iter_mut().for_each(|row| row[column..end].fill(true));
            let area = Area { left: lefts[column], top: tops[row], right: lefts[end], bottom: tops[row + down] };
            cells.push((Cell { area, row, across: across_count, down }, column));
        }
    }
    // Columns in which no cell begins, and such rows, are only the ends of some lines.
    let starts = |of: &dyn Fn(&(Cell, usize)) -> usize, count: usize| {
        let mut is_used = vec![false; count + 1];
        cells.iter().for_each(|cell| is_used[of(cell)] = true);
        let mut sum = 0;
        let mut before = vec![0; count + 1];
        for at in 0..=count {
            before[at] = sum;
            sum += usize::from(is_used[at] && at < count);
        }
        before
    };
    let (of_column, of_row) = (starts(&|cell| cell.1, columns), starts(&|cell| cell.0.row, rows));
    let count = *of_row.last()?;
    let cells: Vec<Cell> = cells
        .iter()
        .map(|&(cell, column)| {
            let across = of_column[column + cell.across] - of_column[column];
            let row = of_row[cell.row];
            Cell { row, across: across.max(1), down: (of_row[cell.row + cell.down] - row).max(1), ..cell }
        })
        .collect();
    let area = Area { left: lefts[0], top: tops[0], right: lefts[columns], bottom: tops[rows] };
    let rows = count;
    let has_ground = |row: usize| {
        let mut own = cells.iter().filter(|cell| cell.row == row).peekable();
        own.peek().is_some()
            && own.all(|cell| boxes.iter().any(|ground| ground.grown(1.0).holds(cell.area) && ground.bottom < area.bottom - NEAR))
    };
    let heads = usize::from(rows > 1 && has_ground(0) && !has_ground(1));
    Some(Grid { area, cells, rows, heads })
}

impl Grid {
    /// The table, or nothing when it is only a frame around a text.
    pub fn table(&self, words: &[Word], looks: &Looks, known: &Known) -> Option<Placed> {
        let mut texts: Vec<Vec<Word>> = vec![Vec::new(); self.cells.len()];
        for word in words {
            if let Some(at) = self.cells.iter().position(|cell| cell.area.holds(word.area)) {
                texts[at].push(word.clone());
            }
        }
        let filled = texts.iter().filter(|words| !words.is_empty()).count();
        let columns = self.cells.iter().filter(|cell| cell.row == 0).map(|cell| cell.across).sum();
        // One column with lines between its parts is a list of boxes or a text with rules.
        if filled < 2 || columns < 2 || filled * 4 < self.cells.len() {
            return None;
        }
        let mut table = Table { rows: vec![Vec::new(); self.rows], heads: self.heads, ..Table::default() };
        let mut places: Vec<Vec<Option<Area>>> = vec![Vec::new(); self.rows];
        for (cell, words) in self.cells.iter().zip(&texts) {
            let rows: Vec<Row> = row::blocks(words).into_iter().flatten().collect();
            places[cell.row].push(rows.iter().map(|row| row.area).reduce(Area::with));
            let blocks = blocks(rows, Some(cell.area), looks, known);
            table.rows[cell.row].push(Field { blocks, across: cell.across, down: cell.down, ..Field::default() });
        }
        // Rows of a wider cell that have none of their own say nothing.
        let is_whole = table.rows.iter().all(|row| row.len() == columns);
        if is_whole {
            align(&mut table, &places, columns, looks.size);
        }
        settle(&mut table, is_whole);
        Some(Placed { area: self.area, table, columns })
    }
}

/// What a cell says.
fn blocks(rows: Vec<Row>, room: Option<Area>, looks: &Looks, known: &Known) -> Vec<Block> {
    // The text keeps as much room at the end of a cell as at its beginning.
    let left = rows.iter().map(|row| row.area.left).fold(f64::MAX, f64::min);
    let room = room.map(|room| {
        let edge = (left - room.left).clamp(0.0, 0.2 * room.width());
        Area { left: room.left + edge, right: room.right - edge, ..room }
    });
    let mut found = texts(rows, room, looks);
    for text in &mut found {
        if text.kind == Kind::Heading {
            text.kind = Kind::Usual;
        }
    }
    if found.iter().any(|text| matches!(text.kind, Kind::Item(_))) {
        return stacked_of(found, looks, known);
    }
    let mut words = Vec::new();
    for text in found {
        if !words.is_empty() {
            words.push(Piece { what: What::Break, style: Style::default(), link: None });
        }
        words.extend(text.words(known));
    }
    let mut out = Vec::new();
    put(&mut out, words);
    out
}

/// The side on which the texts of each column stand.
pub fn align(table: &mut Table, places: &[Vec<Option<Area>>], columns: usize, size: f64) {
    let near = 0.15 * size;
    let heads = table.heads.max(1).min(table.rows.len().saturating_sub(1));
    for column in 0..columns {
        let filled = places.iter().skip(heads).filter(|row| row.get(column).copied().flatten().is_some()).count();
        // One cell alone stands on every side; with the name of its column it may tell.
        let heads = if filled < 2 { 0 } else { heads };
        let own: Vec<Area> = places.iter().skip(heads).filter_map(|row| row.get(column).copied().flatten()).collect();
        let spread = |of: fn(&Area) -> f64| {
            let (least, most) = own.iter().map(of).fold((f64::MAX, f64::MIN), |(least, most), at| (least.min(at), most.max(at)));
            most - least
        };
        let side = if own.len() < 2 || spread(|area| area.left) <= near {
            Align::Usual
        } else if spread(|area| area.right) <= near {
            Align::Right
        } else if spread(|area| (area.left + area.right) / 2.0) <= near {
            Align::Middle
        } else {
            Align::Usual
        };
        table.rows.iter_mut().filter_map(|row| row.get_mut(column)).for_each(|field| field.align = side);
    }
}

fn text_of(field: &Field) -> String {
    field.blocks.iter().map(|block| crate::writing::plain(block.words())).collect::<Vec<_>>().join(" ")
}

pub fn is_number(text: &str) -> bool {
    let digits = text.chars().filter(char::is_ascii_digit).count();
    digits > 0 && digits * 2 >= text.chars().filter(|sign| !sign.is_whitespace()).count()
}

/// Finds the row that names the columns.
pub fn settle(table: &mut Table, is_whole: bool) {
    if is_whole {
        // A column with nothing in it is only room.
        let count = table.rows.iter().map(Vec::len).max().unwrap_or(0);
        let is_empty = |column: usize| table.rows.iter().filter_map(|row| row.get(column)).all(|field| field.blocks.is_empty());
        let empty: Vec<bool> = (0..count).map(is_empty).collect();
        if empty.iter().any(|is_empty| !is_empty) {
            for row in &mut table.rows {
                let mut own = empty.iter();
                row.retain(|_| own.next() != Some(&true));
            }
        }
    }
    if table.heads == 0 && is_whole && table.rows.len() > 1 {
        let names: Vec<String> = table.rows[0].iter().map(text_of).collect();
        // The upper left corner is often empty.
        let are_names = names.iter().skip(1).all(|name| !name.is_empty() && !is_number(name) && name.chars().count() < 60);
        table.heads = usize::from(are_names);
    }
    settle_heads(table);
    // What is read from the right has its first column there.
    if table.rows.iter().flatten().filter(|field| has_left(&text_of(field))).count() * 2 > table.rows.iter().flatten().count() {
        table.rows.iter_mut().for_each(|row| row.reverse());
    }
}

/// Puts the rest of a table that the end of a page has parted below its beginning.
pub fn go_on(table: &mut Table, mut rest: Table) {
    let is_again = table.heads > 0 && rest.rows.get(..table.heads) == table.rows.get(..table.heads);
    if is_again {
        rest.rows.drain(..table.heads);
    }
    let is_empty = |field: &Field| field.blocks.is_empty();
    // A row that is parted itself goes on without what names it.
    if let (Some(last), Some(next)) = (table.rows.last_mut(), rest.rows.first_mut())
        && last.len() == next.len()
        && next.first().is_some_and(is_empty)
        && last.first().is_some_and(|field| !is_empty(field))
        && next.iter().zip(last.iter()).all(|(next, last)| is_empty(next) || !is_empty(last))
    {
        for (last, next) in last.iter_mut().zip(next.iter_mut()) {
            match (&mut last.blocks[..], &mut next.blocks[..]) {
                ([Block::Paragraph { words, .. }], [Block::Paragraph { words: more, .. }]) => {
                    words.push(Piece { what: What::Break, style: Style::default(), link: None });
                    words.append(more);
                }
                _ => last.blocks.append(&mut next.blocks),
            }
        }
        rest.rows.remove(0);
    }
    table.rows.append(&mut rest.rows);
}

/// Where the parts of a line stand, without the sign of an item before them.
fn cells(row: &Row) -> Vec<Row> {
    let own = match signed(row) {
        Some((sign, rest)) if sign.is_certain && row.cells.len() > 1 => rest,
        _ => row.clone(),
    };
    (0..own.cells.len()).map(|at| own.cell(at)).collect()
}

/// The columns in which the parts of some lines stand.
fn columns_of(rows: &[Vec<Row>]) -> Option<Vec<(f64, f64)>> {
    let most = rows.iter().map(Vec::len).max().filter(|most| *most > 1)?;
    let mut parts: Vec<(f64, f64)> = Vec::new();
    // Lines with fewer parts can have some that reach over several columns.
    for full in (2..=most).rev() {
        let mut own: Vec<(f64, f64)> =
            rows.iter().filter(|row| row.len() >= full).flatten().map(|part| (part.area.left, part.area.right)).collect();
        own.sort_by(|one, other| one.0.total_cmp(&other.0));
        let mut joined: Vec<(f64, f64)> = Vec::new();
        for (left, right) in own {
            match joined.last_mut() {
                Some(last) if left < last.1 + 1.0 => last.1 = last.1.max(right),
                _ => joined.push((left, right)),
            }
        }
        if joined.len() < parts.len() || joined.len() < 2 {
            break;
        }
        parts = joined;
    }
    (parts.len() > 1).then_some(parts)
}

/// A table in lines whose parts stand below each other. `is_certain` when lines are drawn over and below it.
pub fn lined_up(rows: &[Row], heads: usize, is_certain: bool, looks: &Looks, known: &Known) -> Option<Placed> {
    let parts: Vec<Vec<Row>> = rows.iter().map(cells).collect();
    let columns = columns_of(&parts)?;
    let count = columns.len();
    let place = |part: &Row| {
        let covered: Vec<usize> =
            (0..count).filter(|&at| part.area.left < columns[at].1 + 0.5 && part.area.right > columns[at].0 - 0.5).collect();
        covered.first().zip(covered.last()).map(|(&first, &last)| (first, last))
    };
    let full = parts.iter().filter(|parts| parts.len() > 1).count();
    if full * 2 < parts.len() || !is_certain && (full < 3 && !(full == 2 && count > 2) || full * 3 < parts.len() * 2) {
        return None;
    }
    let steps: Vec<f64> = rows.windows(2).map(|pair| pair[1].base - pair[0].base).collect();
    let tight = 1.1 * looks.pitch * rows.iter().map(|row| row.size).fold(0.0, f64::max);
    let has_room = steps.iter().any(|step| *step > 1.15 * tight);
    // Per row of the table and column the lines there, and how many columns the first takes.
    let mut made: Vec<Vec<(Vec<Row>, usize)>> = Vec::new();
    for (at, parts) in parts.into_iter().enumerate() {
        let is_full = parts.len() == count;
        let goes_on = at > 0 && !is_full && has_room && steps[at - 1] <= tight;
        if !goes_on || made.is_empty() {
            made.push(vec![(Vec::new(), 1); count]);
        }
        let row = made.last_mut()?;
        for part in parts {
            let (first, last) = place(&part)?;
            row[first].1 = row[first].1.max(last - first + 1);
            row[first].0.push(part);
        }
    }
    if made.len() < 2 {
        return None;
    }
    let is_whole = made.iter().flatten().all(|(_, across)| *across == 1);
    let filled = made.iter().flatten().filter(|(rows, _)| !rows.is_empty()).count();
    if !is_certain && filled * 5 < made.len() * count * 3 {
        return None;
    }
    let places: Vec<Vec<Option<Area>>> =
        made.iter().map(|row| row.iter().map(|(rows, _)| rows.iter().map(|row| row.area).reduce(Area::with)).collect()).collect();
    let mut table = Table { heads, ..Table::default() };
    for row in made {
        let (mut fields, mut covered) = (Vec::new(), 0);
        for (rows, across) in row {
            if covered > 0 {
                covered -= 1;
                continue;
            }
            covered = across - 1;
            fields.push(Field { blocks: blocks(rows, None, looks, known), across, ..Field::default() });
        }
        table.rows.push(fields);
    }
    if is_whole {
        align(&mut table, &places, count, looks.size);
    }
    settle(&mut table, is_whole);
    let area = rows.iter().map(|row| row.area).reduce(Area::with)?;
    Some(Placed { area, table, columns: count })
}

/// Areas between lines of the same length that nothing joins, as tables in books have them, with where the first of the lines
/// within stands.
pub fn ruled(sheet: &Sheet) -> Vec<(Area, Option<f64>)> {
    const SHORTEST: f64 = 60.0;
    let mut lines: Vec<Area> = sheet.lines.iter().filter(|line| line.width() > SHORTEST && is_across(line)).copied().collect();
    lines.sort_by(|one, other| one.top.total_cmp(&other.top));
    let mut out = Vec::new();
    while !lines.is_empty() {
        let first = lines.remove(0);
        let is_like = |line: &Area| (line.left - first.left).abs() < NEAR && (line.right - first.right).abs() < NEAR;
        let (own, rest): (Vec<Area>, Vec<Area>) = lines.into_iter().partition(is_like);
        lines = rest;
        let own: Vec<Area> = own.into_iter().filter(|line| line.top - first.top > NEAR).collect();
        if let Some(last) = own.last() {
            let within = own.iter().map(|line| line.top).find(|_| own.len() > 1);
            out.push((Area { bottom: last.bottom, ..first }, within));
        }
    }
    out
}
