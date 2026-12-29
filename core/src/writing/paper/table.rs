//! Sets tables: columns as wide as their words need, rows that pages can cut, and lines only where they help to read.

use std::rc::Rc;

use super::super::{Align, Block, Field, Piece, Place, Source, Table, What, columns, grid, plain};
use super::line::Text;
use super::tree::Node;
use super::{Area, Colour, Manner, Paint, Part, Setter, Slab, TEXT};

/// Room above and below what is in a cell, and between columns.
const HIGH: f64 = 4.0;
const BETWEEN: f64 = 14.0;
/// A column with less has no room for words.
const NARROWEST: f64 = 24.0;
/// How near a wide table may come to the edge of the paper.
const MARGIN: f64 = 42.0;

/// The rows that joined cells hold together: most often it is one.
#[derive(Clone, Default)]
pub struct Rows {
    heights: Vec<f64>,
    cells: Vec<Cell>,
    /// Lines below each row.
    lines: Vec<Vec<Line>>,
    /// A line above all of them.
    top: Option<Line>,
    /// What stands above the rows again on every page.
    pub heads: Option<Rc<Vec<Slab>>>,
}

#[derive(Clone)]
struct Cell {
    row: usize,
    down: usize,
    slabs: Vec<Slab>,
}

#[derive(Clone, Copy)]
struct Line {
    left: f64,
    width: f64,
    thick: f64,
    colour: Colour,
}

/// The room between two strips.
pub fn gap(before: &Slab, next: &Slab) -> f64 {
    before.below.max(next.above)
}

fn tall(slabs: &[Slab]) -> f64 {
    slabs.iter().map(|slab| slab.height).sum::<f64>() + slabs.windows(2).map(|pair| gap(&pair[0], &pair[1])).sum::<f64>()
}

impl Rows {
    /// Makes every row as high as its cells need.
    fn settle(&mut self) {
        self.heights.fill(0.0);
        let mut cells: Vec<&Cell> = self.cells.iter().collect();
        cells.sort_by_key(|cell| cell.down);
        for cell in cells {
            let end = (cell.row + cell.down).min(self.heights.len());
            let rows = &mut self.heights[cell.row.min(end)..end];
            let missing = tall(&cell.slabs) + HIGH * 2.0 - rows.iter().sum::<f64>();
            if let Some(last) = rows.last_mut().filter(|_| missing > 0.0) {
                *last += missing;
            }
        }
    }

    pub fn height(&self) -> f64 {
        self.heights.iter().sum()
    }

    /// As a strip of the page like another one.
    pub fn strip(self, like: &Slab) -> Slab {
        Slab { height: self.height(), rows: Some(Box::new(self)), ..like.clone() }
    }

    fn top_of(&self, row: usize) -> f64 {
        self.heights[..row].iter().sum()
    }

    /// Where each row begins, and where the last one ends.
    fn tops(&self) -> Vec<f64> {
        let sums = self.heights.iter().scan(0.0, |sum, height| {
            *sum += height;
            Some(*sum)
        });
        std::iter::once(0.0).chain(sums).collect()
    }

    /// The strips of each cell with their places below the top.
    pub fn cells(&self) -> Vec<Vec<(&Slab, f64)>> {
        let tops = self.tops();
        let mut cells: Vec<&Cell> = self.cells.iter().collect();
        cells.sort_by_key(|cell| cell.row);
        let mut out = Vec::with_capacity(cells.len());
        for cell in cells {
            let mut y = tops[cell.row] + HIGH;
            let mut last: Option<&Slab> = None;
            let mut places = Vec::with_capacity(cell.slabs.len());
            for slab in &cell.slabs {
                y += last.map_or(0.0, |last| gap(last, slab));
                places.push((slab, y));
                y += slab.height;
                last = Some(slab);
            }
            out.push(places);
        }
        out
    }

    pub fn lines(&self) -> Vec<Part> {
        let part = |line: &Line, y: f64| {
            let what = Paint::Fill { width: line.width, height: line.thick, colour: line.colour };
            Part::new(line.left, y - line.thick / 2.0, None, what)
        };
        let mut parts: Vec<Part> = self.top.iter().map(|line| part(line, 0.0)).collect();
        for (lines, y) in self.lines.iter().zip(self.tops().into_iter().skip(1)) {
            parts.extend(lines.iter().map(|line| part(line, y)));
        }
        parts
    }

    /// Cuts the rows so that the first part is no higher than `room`. Rows that are not too high stay whole. None if nothing
    /// of them fits; `is_forced` puts something into the first part in any case.
    pub fn cut(&self, room: f64, tallest: f64, is_forced: bool) -> Option<(Self, Self)> {
        let mut end = 0.0;
        let row = self.heights.iter().position(|height| {
            end += height;
            end > room
        })?;
        let is_whole = self.heights[row] <= tallest;
        if is_whole && row > 0 {
            return Some(self.parted(row, self.top_of(row), true, false).0);
        }
        if is_whole && !is_forced {
            return None;
        }
        let (parts, is_even) = self.parted(row, room, false, is_forced);
        match row {
            _ if is_even || is_forced => Some(parts),
            0 => None,
            _ => Some(self.parted(row, self.top_of(row), true, false).0),
        }
    }

    /// The parts above and below `y`, which lies in this row or at its top. Tells whether every cell got something into the
    /// first part.
    fn parted(&self, row: usize, y: f64, is_between: bool, is_forced: bool) -> ((Self, Self), bool) {
        let (mut first, mut rest) = (self.clone(), self.clone());
        (first.cells, rest.cells) = (Vec::new(), Vec::new());
        let mut is_even = true;
        let mut end = 0.0_f64;
        for cell in &self.cells {
            let below = |cell: &Cell, slabs: Vec<Slab>| {
                let top = cell.row.max(row);
                Cell { row: top - row, down: cell.row + cell.down - top, slabs }
            };
            if cell.row + cell.down <= row {
                first.cells.push(cell.clone());
            } else if cell.row > row || cell.row == row && is_between {
                rest.cells.push(below(cell, cell.slabs.clone()));
            } else {
                let top = self.top_of(cell.row) + HIGH;
                let (taken, left) = split(&cell.slabs, y - top - HIGH, is_forced);
                is_even &= !taken.is_empty() || cell.slabs.is_empty();
                end = end.max(top + tall(&taken) + HIGH);
                let down = row + usize::from(!is_between) - cell.row;
                rest.cells.push(below(cell, left));
                first.cells.push(Cell { row: cell.row, down, slabs: taken });
            }
        }
        // What ended in the row that is cut needs no room below.
        let is_over =
            !is_between && rest.cells.iter().filter(|cell| cell.row == 0 && cell.down == 1).all(|cell| cell.slabs.is_empty());
        let begin = row + usize::from(is_over);
        if is_over {
            rest.cells.retain_mut(|cell| {
                let is_there = cell.row + cell.down > 1;
                cell.down -= usize::from(cell.row == 0);
                cell.row = cell.row.saturating_sub(1);
                is_there
            });
        }
        first.heights.truncate(row + usize::from(!is_between));
        first.lines.truncate(first.heights.len());
        if !is_between {
            let top = self.top_of(row);
            first.heights[row] = (end - top).max(0.0);
            if !is_over {
                first.lines[row].clear();
            }
        }
        rest.top = None;
        rest.heights.drain(..begin);
        rest.lines.drain(..begin);
        rest.settle();
        ((first, rest), is_even)
    }

    pub fn is_empty(&self) -> bool {
        self.heights.is_empty()
    }
}

/// As many strips as fit, and the others.
fn split(slabs: &[Slab], room: f64, is_forced: bool) -> (Vec<Slab>, Vec<Slab>) {
    let (mut count, mut y, mut above) = (0, 0.0, 0.0);
    while let Some(next) = slabs.get(count) {
        above = if count > 0 { gap(&slabs[count - 1], next) } else { 0.0 };
        if y + above + next.height > room {
            break;
        }
        y += above + next.height;
        count += 1;
    }
    let Some(next) = slabs.get(count) else { return (slabs.to_vec(), Vec::new()) };
    let cut = |rows: &Rows| rows.cut(room - y - above, 0.0, is_forced && count == 0);
    if let Some((first, rest)) = next.rows.as_deref().and_then(cut) {
        let mut taken = slabs[..count].to_vec();
        taken.push(Slab { is_tied: false, ..first.strip(next) });
        let rest = (!rest.is_empty()).then(|| rest.strip(next));
        return (taken, rest.into_iter().chain(slabs[count + 1..].iter().cloned()).collect());
    }
    let mut end = count;
    while end > 0 && slabs[end - 1].is_tied {
        end -= 1;
    }
    if end == 0 && is_forced {
        end = count.max(1);
    }
    (slabs[..end].to_vec(), slabs[end..].to_vec())
}

impl Setter<'_> {
    /// How wide the words are at least and at most.
    fn widths_of(&self, words: &[Piece], manner: &Manner) -> (f64, f64) {
        /// Pictures get smaller where they have to.
        const PICTURE: f64 = 60.0;
        let (mut least, mut most) = (0.0_f64, 0.0_f64);
        for line in words.split(|piece| piece.what == What::Break) {
            let mut text = Text::default();
            let mut pictures = 0.0;
            for piece in line {
                let look = manner.look(piece.style, None);
                match &piece.what {
                    What::Text(words) => text.add(words.chars(), &look),
                    What::Note(note) => text.add(note.to_string().chars(), &look),
                    What::Picture(shown) => {
                        let size = if let Source::Inside(at) = shown.source { self.size_of(at, shown, TEXT) } else { None };
                        match size {
                            Some((width, _)) => {
                                least = least.max(width.min(PICTURE));
                                pictures += width;
                            }
                            None => text.add(format!("[{}]", shown.words).chars(), &look),
                        }
                    }
                    _ => {}
                }
            }
            let (word, all) = self.widths(&text);
            least = least.max(word);
            most = most.max(all + pictures);
        }
        (least, most.max(least))
    }

    fn widths_of_blocks(&self, blocks: &[Block], manner: &Manner) -> (f64, f64) {
        const SET_IN: f64 = 24.0;
        let (mut least, mut most) = (0.0_f64, 0.0_f64);
        for block in blocks {
            let (one, other) = match block {
                Block::Heading { words, .. } | Block::Paragraph { words, .. } => self.widths_of(words, manner),
                Block::Table(table) => {
                    let widths = self.columns_of(&grid(table), table.heads, manner);
                    let room = BETWEEN * widths.len().saturating_sub(1) as f64;
                    let sum = widths.iter().fold((0.0, 0.0), |sum, width| (sum.0 + width.0, sum.1 + width.1));
                    (sum.0 + room, sum.1 + room)
                }
                Block::Code { text, .. } => {
                    let longest = text.lines().map(|line| line.chars().count()).max().unwrap_or(0);
                    (NARROWEST * 3.0, longest as f64 * manner.size * 0.47 + SET_IN)
                }
                Block::Rule => (0.0, 0.0),
                Block::List(_) | Block::Quote(_) => {
                    let inside = block.children().into_iter().map(|inner| self.widths_of_blocks(inner, manner));
                    let widest = inside.fold((0.0_f64, 0.0_f64), |all, one| (all.0.max(one.0), all.1.max(one.1)));
                    (widest.0 + SET_IN, widest.1 + SET_IN)
                }
            };
            (least, most) = (least.max(one), most.max(other));
        }
        (least, most)
    }

    /// The widths of each column, at least and at most.
    fn columns_of(&self, rows: &[Vec<Place>], heads: usize, manner: &Manner) -> Vec<(f64, f64)> {
        let count = rows.iter().map(Vec::len).max().unwrap_or(0);
        let mut widths = vec![(0.0_f64, 0.0_f64); count];
        let mut joined = Vec::new();
        for (number, row) in rows.iter().enumerate() {
            let manner = &Manner { is_bold: manner.is_bold || number < heads, ..*manner };
            for (at, place) in row.iter().enumerate() {
                if let Place::Cell(field, (across, _)) = place {
                    let width = self.widths_of_blocks(&field.blocks, manner);
                    if *across == 1 {
                        widths[at] = (widths[at].0.max(width.0), widths[at].1.max(width.1));
                    } else {
                        joined.push((at, *across, width));
                    }
                }
            }
        }
        for (at, across, width) in joined {
            let part = &mut widths[at..(at + across).min(count)];
            let room = BETWEEN * part.len().saturating_sub(1) as f64;
            let share = 1.0 / part.len().max(1) as f64;
            let sum = part.iter().fold((room, room), |sum, width| (sum.0 + width.0, sum.1 + width.1));
            for column in part {
                column.0 += (width.0 - sum.0).max(0.0) * share;
                column.1 = (column.1 + (width.1 - sum.1).max(0.0) * share).max(column.0);
            }
        }
        widths
    }

    pub fn table(&mut self, table: &Table, outer: &Manner, area: Area, depth: usize, node: Node) -> Vec<Slab> {
        /// Tables in tables beyond this leave no room for words.
        const DEEPEST: usize = 8;
        let is_inner = outer.size < Manner::TEXT.size;
        if depth > DEEPEST || area.width() < NARROWEST * 3.0 {
            return self.unrolled(table, outer, area, depth, node);
        }
        let manner = Manner { gap: Manner::CELL.gap, ..if is_inner { *outer } else { Manner::CELL } };
        let whole = grid(table);
        let count = whole.iter().map(Vec::len).max().unwrap_or(0);
        // Beyond the text on both sides, as far as the paper lets it.
        let most = if is_inner || depth > 0 { area.width() } else { super::PAPER.0 - MARGIN * 2.0 };
        let fitting = ((most + BETWEEN) / (NARROWEST + BETWEEN)).max(1.0) as usize;
        let mut slabs = Vec::new();
        let node = self.tree.node(node, "Table");
        if !table.title.is_empty() {
            let caption = self.tree.node(node, "Caption");
            let title = Manner { is_bold: false, is_slanted: true, ..manner };
            let mut title = self.paragraph(&table.title, Align::Usual, &title, area, caption);
            title.iter_mut().for_each(|slab| slab.is_tied = true);
            if let Some(last) = title.last_mut() {
                last.below = 4.0;
            }
            slabs.extend(title);
        }
        for from in (0..count).step_by(fitting) {
            let mut part = self.part(&columns(&whole, from, fitting), table.heads, &manner, (area, most), depth, node);
            if from > 0
                && let Some(first) = part.first_mut()
            {
                first.above = outer.gap;
            }
            slabs.extend(part);
        }
        if let Some(first) = slabs.first_mut() {
            first.above = outer.gap + 4.0;
        }
        if let Some(last) = slabs.last_mut() {
            last.below = outer.gap + 6.0;
        }
        slabs
    }

    /// The cells one after another.
    fn unrolled(&mut self, table: &Table, manner: &Manner, area: Area, depth: usize, node: Node) -> Vec<Slab> {
        let fields: Vec<&Field> = table.rows.iter().flatten().collect();
        let mut slabs = self.paragraph(&table.title, Align::Usual, manner, area, node);
        if table.title.is_empty() {
            slabs.clear();
        }
        slabs.extend(fields.into_iter().flat_map(|field| self.blocks(&field.blocks, manner, area, depth + 1, node)));
        slabs
    }

    fn part(
        &mut self,
        rows: &[Vec<Place>],
        heads: usize,
        manner: &Manner,
        (area, most): (Area, f64),
        depth: usize,
        node: Node,
    ) -> Vec<Slab> {
        const SMALLEST: f64 = 0.76;
        let is_turned =
            rows.iter().flatten().find_map(|place| super::blocks::way(&place.field()?.blocks)).unwrap_or(self.is_turned);
        let mut manner = *manner;
        let mut wanted = self.columns_of(rows, heads, &manner);
        let room = BETWEEN * wanted.len().saturating_sub(1) as f64;
        let least = |wanted: &[(f64, f64)]| wanted.iter().map(|width| width.0).sum::<f64>() + room;
        let mut width = area.width();
        if least(&wanted) > width {
            width = least(&wanted).min(most);
        }
        if least(&wanted) > width {
            let share = ((width - room) / (least(&wanted) - room)).clamp(SMALLEST, 1.0);
            manner = Manner { size: manner.size * share, leading: manner.leading * share, ..manner };
            wanted = self.columns_of(rows, heads, &manner);
        }
        let widths = shared(&wanted, width - room);
        let whole = widths.iter().sum::<f64>() + room;
        let start = if whole > area.width() { area.left - (whole - area.width()) / 2.0 } else { area.left };
        let place = |at: usize, across: usize| {
            let end = (at + across).min(widths.len());
            let from = widths[..at].iter().sum::<f64>() + BETWEEN * at as f64;
            let width = widths[at..end].iter().sum::<f64>() + BETWEEN * (end - at).saturating_sub(1) as f64;
            let left = if is_turned { start.max(area.right - whole) + whole - from - width } else { start + from };
            Area { left, right: left + width }
        };
        let numbers: Vec<bool> = (0..widths.len()).map(|at| has_numbers(rows, heads, at)).collect();

        let head_part = (heads > 0).then(|| self.tree.node(node, "THead"));
        let body_part = self.tree.node(node, "TBody");
        let mut slabs: Vec<Slab> = Vec::new();
        let mut group = Rows::default();
        let mut open = 0;
        for (row, places) in rows.iter().enumerate() {
            let is_head = row < heads;
            let node = self.tree.node(head_part.filter(|_| is_head).unwrap_or(body_part), "TR");
            self.tree.keep(node);
            let start_of_group = row - group.heights.len();
            for (at, there) in places.iter().enumerate() {
                let Place::Cell(field, (across, down)) = there else { continue };
                let cell = self.tree.node(node, if is_head { "TH" } else { "TD" });
                self.tree.keep(cell);
                self.tree.say(cell, &about(is_head, *across, *down));
                let align = match field.align {
                    Align::Usual if numbers[at] && *across == 1 => Align::Right,
                    align => align,
                };
                let manner = Manner { is_bold: manner.is_bold || is_head, align, ..manner };
                let slabs = self.blocks(&field.blocks, &manner, place(at, *across), depth + 1, cell);
                group.cells.push(Cell { row: row - start_of_group, down: (*down).min(rows.len() - row), slabs });
                open = open.max(row + down);
            }
            group.heights.push(0.0);
            let is_last = row + 1 == rows.len();
            group.lines.push(lines_below(rows, row, is_head && (row + 1 == heads), is_last, &place, whole));
            if row == 0 {
                let edge = place(0, widths.len());
                group.top = Some(Line { left: edge.left, width: whole, thick: 0.9, colour: Colour::INK });
            }
            if open <= row + 1 || is_last {
                let mut rows = std::mem::take(&mut group);
                rows.settle();
                slabs.push(rows.strip(&Slab { is_tied: is_head, ..Slab::default() }));
            }
        }
        if heads > 0 && heads < rows.len() {
            let (above, below): (Vec<Slab>, Vec<Slab>) = slabs.into_iter().partition(|slab| slab.is_tied);
            let again = Rc::new(above.iter().map(Slab::for_the_eye).collect::<Vec<_>>());
            slabs = above;
            slabs.extend(below.into_iter().map(|mut slab| {
                slab.rows.iter_mut().for_each(|rows| rows.heads = Some(again.clone()));
                slab
            }));
        } else {
            slabs.iter_mut().for_each(|slab| slab.is_tied = false);
        }
        slabs
    }
}

impl Slab {
    /// The same strip once more, which readers of the text do not meet again.
    fn for_the_eye(&self) -> Self {
        let mut slab = self.clone();
        slab.notes.clear();
        slab.parts.retain(|part| matches!(part.what, Paint::Letters(_) | Paint::Fill { .. } | Paint::Picture { .. }));
        slab.parts.iter_mut().for_each(|part| part.slot = None);
        for cell in slab.rows.iter_mut().flat_map(|rows| &mut rows.cells) {
            cell.slabs = cell.slabs.iter().map(Self::for_the_eye).collect();
        }
        slab
    }
}

/// What a program that reads aloud has to know of a cell.
fn about(is_head: bool, across: usize, down: usize) -> String {
    let mut out = String::new();
    if is_head {
        out += "/Scope/Column";
    }
    if across > 1 {
        out += &format!("/ColSpan {across}");
    }
    if down > 1 {
        out += &format!("/RowSpan {down}");
    }
    if out.is_empty() { out } else { format!("/A<</O/Table{out}>>") }
}

/// Short columns get what they want; the long ones share what is left.
fn shared(wanted: &[(f64, f64)], width: f64) -> Vec<f64> {
    let most: f64 = wanted.iter().map(|width| width.1).sum();
    if most <= width {
        return wanted.iter().map(|width| width.1).collect();
    }
    let least: f64 = wanted.iter().map(|width| width.0).sum();
    if least >= width {
        // Words have to be cut. No column gets lost over it.
        let floor = (width / wanted.len().max(1) as f64).min(NARROWEST);
        let over: f64 = wanted.iter().map(|width| (width.0 - floor).max(0.0)).sum();
        let left = width - floor * wanted.len() as f64;
        return wanted.iter().map(|width| floor + (width.0 - floor).max(0.0) / over.max(1.0) * left).collect();
    }
    // The widest that a column gets which wants more.
    let (mut low, mut high) = (0.0, width);
    let at = |share: f64| wanted.iter().map(|width| width.1.min(share).max(width.0)).collect::<Vec<_>>();
    for _ in 0..50 {
        let middle = f64::midpoint(low, high);
        if at(middle).iter().sum::<f64>() > width { high = middle } else { low = middle }
    }
    at(low)
}

/// Whether the column holds numbers and nothing else.
fn has_numbers(rows: &[Vec<Place>], heads: usize, at: usize) -> bool {
    const FEWEST: usize = 2;
    let mut count = 0;
    for place in rows.iter().skip(heads).filter_map(|row| row.get(at)) {
        let Place::Cell(field, (across, _)) = place else { continue };
        let text = match &field.blocks[..] {
            [] => continue,
            [Block::Paragraph { words, .. }] => plain(words),
            _ => return false,
        };
        let text = text.trim();
        let is_number = text.contains(|letter: char| letter.is_ascii_digit())
            && text.chars().all(|letter| letter.is_ascii_digit() || " .,+-−%€$£₺\u{A0}\u{202F}".contains(letter));
        if *across == 1 && !text.is_empty() {
            if !is_number {
                return false;
            }
            count += 1;
        }
    }
    count >= FEWEST
}

/// Lines under a row, but not through cells that go on in the next one.
fn lines_below(
    rows: &[Vec<Place>],
    row: usize,
    is_under_heads: bool,
    is_last: bool,
    place: &dyn Fn(usize, usize) -> Area,
    whole: f64,
) -> Vec<Line> {
    let count = rows.iter().map(Vec::len).max().unwrap_or(0);
    if is_last {
        return vec![Line { left: place(0, count).left, width: whole, thick: 0.9, colour: Colour::INK }];
    }
    let (thick, colour) = if is_under_heads { (0.6, Colour::INK) } else { (0.4, Colour::HAIR) };
    let mut lines: Vec<Line> = Vec::new();
    let mut at = 0;
    let mut start = None;
    while at <= count {
        let across = match rows[row + 1].get(at) {
            Some(Place::Below(across)) => Some(*across),
            _ => None,
        };
        if at == count || across.is_some() {
            if let Some(from) = start.take() {
                let area = place(from, at - from);
                lines.push(Line { left: area.left, width: area.width(), thick, colour });
            }
        } else {
            start.get_or_insert(at);
        }
        at += across.unwrap_or(1);
    }
    lines
}
