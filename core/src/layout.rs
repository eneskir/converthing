//! Puts pieces of text that stand somewhere on a page in the order in which they are read.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use crate::pdf::order;

/// Letters close together on one line, and the box they fill. Down is more.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Piece {
    pub text: String,
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    /// The numbers of the pieces it was joined from, for whoever knows more about each.
    #[serde(skip)]
    pub of: Vec<usize>,
}

/// In heights of the letters.
const SPACE: f64 = 0.15;
/// Letters further apart do not belong to one sentence, but to two columns or the cells of a table.
const APART: f64 = 1.0;

impl Piece {
    fn height(&self) -> f64 {
        self.bottom - self.top
    }

    fn width(&self) -> f64 {
        self.right - self.left
    }

    fn is_beside(&self, other: &Self) -> bool {
        let common = self.bottom.min(other.bottom) - self.top.max(other.top);
        common > 0.5 * self.height().min(other.height())
    }

    /// Bold letters and shadows are often one word painted twice, a hair apart.
    fn is_same(&self, other: &Self) -> bool {
        let near = 0.2 * self.height();
        self.text == other.text && (self.left - other.left).abs() < near && (self.top - other.top).abs() < near
    }

    fn take(&mut self, next: Self) {
        let gap = (next.left - self.right) / self.height().max(next.height());
        // The pieces stand from left to right, also those that are read the other way.
        let (mut seen, beside) = (order::turned(&self.text), order::turned(&next.text));
        if gap > SPACE && !seen.ends_with(char::is_whitespace) && !beside.starts_with(char::is_whitespace) {
            seen.push(' ');
        }
        self.text = order::turned(&(seen + &beside));
        self.top = self.top.min(next.top);
        self.right = self.right.max(next.right);
        self.bottom = self.bottom.max(next.bottom);
        self.of.extend(next.of);
    }
}

/// Pieces beside each other, from left to right.
pub type Row = Vec<Piece>;

/// The text of a page, its lines as on the page. An empty line parts what stands apart, a tab the cells of a table.
pub fn text(pieces: Vec<Piece>) -> String {
    blocks(pieces).iter().map(|rows| told(rows)).collect::<Vec<_>>().join("\n")
}

/// The rows of a page, column after column.
pub fn blocks(pieces: Vec<Piece>) -> Vec<Vec<Row>> {
    let pieces = pieces.into_iter().map(|piece| Piece { text: usual(&piece.text), ..piece });
    let rows = rows(pieces.filter(|piece| !piece.text.trim().is_empty() && piece.height() > 0.0).collect());
    let rows = rows.into_iter().map(joined).collect::<Vec<_>>();
    let mut blocks = Vec::new();
    arrange(rows, &mut blocks);
    blocks
}

/// With the signs that people type. Fonts have others that look the same, and a search finds nothing in them.
pub fn usual(text: &str) -> String {
    let mut made = String::with_capacity(text.len());
    for sign in text.chars() {
        match sign {
            '\u{a0}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\t' => made.push(' '),
            // Painted, it is a hyphen at the end of a line.
            '\u{ad}' | '\u{2010}' | '\u{2011}' => made.push('-'),
            // The Greek question mark, whose letter shape is the semicolon.
            '\u{37e}' => made.push(';'),
            'ﬀ' => made += "ff",
            'ﬁ' => made += "fi",
            'ﬂ' => made += "fl",
            'ﬃ' => made += "ffi",
            'ﬄ' => made += "ffl",
            _ if sign.is_control() => {}
            _ => made.push(sign),
        }
    }
    made
}

fn by(place: impl Fn(&Piece) -> f64) -> impl Fn(&Piece, &Piece) -> Ordering {
    move |one, other| place(one).total_cmp(&place(other))
}

fn rows(mut pieces: Vec<Piece>) -> Vec<Row> {
    pieces.sort_by(by(|piece| piece.top + piece.bottom));
    let mut rows: Vec<Row> = Vec::new();
    for piece in pieces {
        // Of the rows that are open, the one it stands most level with; text of other sizes can lie between.
        match rows.iter_mut().rev().take(4).find(|row| row[0].is_beside(&piece)) {
            Some(row) if row.iter().any(|known| known.is_same(&piece)) => {}
            Some(row) => row.push(piece),
            None => rows.push(vec![piece]),
        }
    }
    rows.iter_mut().for_each(|row| row.sort_by(by(|piece| piece.left)));
    rows
}

fn joined(row: Row) -> Row {
    let mut made: Row = Vec::new();
    for piece in row {
        match made.last_mut() {
            Some(last) if piece.left - last.right < APART * last.height().max(piece.height()) => last.take(piece),
            _ => made.push(piece),
        }
    }
    made
}

pub fn runs_left(row: &[Piece]) -> bool {
    row.is_empty() || order::runs_left(&row.iter().map(|piece| &piece.text[..]).collect::<String>())
}

fn middle(mut numbers: Vec<f64>) -> f64 {
    numbers.sort_by(f64::total_cmp);
    numbers.get(numbers.len() / 2).copied().unwrap_or(0.0)
}

fn height(rows: &[Row]) -> f64 {
    middle(rows.iter().flatten().map(Piece::height).collect())
}

/// Where text runs in columns: its rows, and where the second column begins.
struct Columns {
    first: usize,
    end: usize,
    at: f64,
}

/// Splits rows until none of them runs through two columns.
fn arrange(rows: Vec<Row>, blocks: &mut Vec<Vec<Row>>) {
    if rows.is_empty() {
        return;
    }
    let Some(Columns { first, end, at }) = columns(&rows) else { return blocks.push(rows) };
    let mut rows = rows;
    let below = rows.split_off(end);
    let beside = rows.split_off(first);
    arrange(rows, blocks);
    let parts: (Vec<Row>, Vec<Row>) =
        beside.into_iter().map(|row| row.into_iter().partition::<Row, _>(|piece| piece.left < at)).unzip();
    let mut parts = [parts.0, parts.1];
    if parts.iter().flatten().all(|row| runs_left(row)) {
        parts.reverse();
    }
    for part in parts {
        arrange(part.into_iter().filter(|row| !row.is_empty()).collect(), blocks);
    }
    arrange(below, blocks);
}

fn columns(rows: &[Row]) -> Option<Columns> {
    /// More pieces are a map or a plan, which has no order.
    const MOST: usize = 5000;
    let mut starts: Vec<_> =
        rows.iter().filter(|row| row.len() > 1).flat_map(|row| row[1..].iter().map(|piece| piece.left)).collect();
    if starts.is_empty() || rows.len() + starts.len() > MOST {
        return None;
    }
    let height = height(rows);
    starts.sort_by(f64::total_cmp);
    starts.dedup_by(|next, last| *next - *last < height * 0.5);
    let mut best: Option<Columns> = None;
    for at in starts {
        // The first letters of a column are not exactly below each other.
        let gap = (at - height * APART * 0.9, at - height * 0.1);
        let is_free = |row: &Row| row.iter().all(|piece| piece.right <= gap.0.max(piece.left) || piece.left >= gap.1);
        let mut first = 0;
        while first < rows.len() {
            let end = first + rows[first..].iter().take_while(|row| is_free(row)).count();
            let is_longer = best.as_ref().is_none_or(|best| end - first > best.end - best.first);
            if is_longer && let Some((first, end)) = prose(&rows[first..end], gap.1, height).map(|(a, b)| (first + a, first + b))
            {
                best = Some(Columns { first, end, at: gap.1 });
            }
            first = end + 1;
        }
    }
    best
}

/// Whether both sides hold sentences and not the cells of a table, which are read across. Gives the rows from the first to
/// the last that has something on the second side.
fn prose(rows: &[Row], at: f64, height: f64) -> Option<(usize, usize)> {
    const FEWEST: usize = 3;
    /// In heights of the letters: a heading has less room before it.
    const FAR: f64 = 2.5;
    /// In heights of the letters: about four words.
    const LEAST: f64 = 9.0;
    let is_second = |piece: &&Piece| piece.left >= at;
    let first = rows.iter().position(|row| row.iter().any(|piece| is_second(&piece)))?;
    let end = rows.iter().rposition(|row| row.iter().any(|piece| is_second(&piece)))? + 1;
    let is_wide = |of_second: bool| {
        let widths: Vec<_> =
            rows[first..end].iter().flatten().filter(|piece| is_second(piece) == of_second).map(Piece::width).collect();
        widths.len() >= FEWEST && middle(widths) > LEAST * height
    };
    if !(is_wide(false) && is_wide(true)) {
        return None;
    }
    if rows.iter().all(|row| runs_left(row)) {
        return Some((first, end));
    }
    // One column can begin higher than the other, or go on below its end.
    let reach =
        |row: &Row| row.iter().fold((f64::MAX, f64::MIN), |(top, bottom), piece| (top.min(piece.top), bottom.max(piece.bottom)));
    let goes_on = |pair: &&[Row]| reach(&pair[1]).0 - reach(&pair[0]).1 < FAR * height;
    Some((0, end + rows[end - 1..].windows(2).take_while(goes_on).count()))
}

fn told(rows: &[Row]) -> String {
    /// Lines this much further apart than the others of the block begin a new paragraph.
    const WIDER: f64 = 0.45;
    let reach = |row: &Row| {
        (
            row.iter().map(|piece| piece.top).fold(f64::MAX, f64::min),
            row.iter().map(|piece| piece.bottom).fold(f64::MIN, f64::max),
        )
    };
    let gaps: Vec<_> = rows.windows(2).map(|pair| reach(&pair[1]).0 - reach(&pair[0]).1).collect();
    let height = height(rows);
    let usual = middle(gaps.clone()).min(height);
    let mut text = String::new();
    for (place, row) in rows.iter().enumerate() {
        if place > 0 && gaps[place - 1] > usual + WIDER * height {
            text.push('\n');
        }
        let mut cells: Vec<_> = row.iter().map(|piece| piece.text.trim()).collect();
        if runs_left(row) {
            cells.reverse();
        }
        text += &cells.join("\t");
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Letters 10 high and 5 wide.
    fn piece(left: f64, top: f64, text: &str) -> Piece {
        Piece {
            text: text.into(),
            left,
            top,
            right: left + text.chars().count() as f64 * 5.0,
            bottom: top + 10.0,
            of: Vec::new(),
        }
    }

    #[test]
    fn words_become_lines_and_lines_paragraphs() {
        let words = vec![
            piece(35.0, 0.0, "came"),
            piece(0.0, 1.0, "Nobody"),
            piece(0.0, 14.0, "any"),
            piece(15.5, 14.0, "where."),
            piece(0.0, 50.0, "So"),
            piece(12.0, 50.0, "be it."),
            piece(0.0, 64.0, "Truly."),
        ];
        assert_eq!(text(words), "Nobody came\nanywhere.\n\nSo be it.\nTruly.\n");
    }

    #[test]
    fn columns_are_read_one_after_the_other() {
        let mut pieces = vec![piece(100.0, 0.0, "A title across both of the columns below")];
        for line in 0..4 {
            let top = 30.0 + f64::from(line) * 14.0;
            pieces.push(piece(0.0, top, &format!("left {line} with enough words")));
            pieces.push(piece(180.0, top + 1.0, &format!("right {line} with enough words")));
        }
        pieces.push(piece(0.0, 120.0, "And a last line that runs across the whole page again"));
        let lines: Vec<_> = ["left", "right"]
            .iter()
            .flat_map(|side| (0..4).map(move |line| format!("{side} {line} with enough words")))
            .collect();
        let want = [
            "A title across both of the columns below\n".to_owned(),
            lines[..4].join("\n") + "\n",
            lines[4..].join("\n") + "\n",
            "And a last line that runs across the whole page again\n".to_owned(),
        ];
        assert_eq!(text(pieces), want.join("\n"));
    }

    #[test]
    fn the_cells_of_a_table_stay_in_their_rows() {
        let rows =
            [["Article", "Pieces", "Price"], ["Chair, oak", "12", "1,240.00"], ["Lamp", "4", "96.50"], ["Shelf", "7", "310.75"]];
        let pieces = rows.iter().enumerate().flat_map(|(row, cells)| {
            cells.iter().enumerate().map(move |(column, cell)| piece(column as f64 * 200.0, row as f64 * 15.0, cell))
        });
        assert_eq!(text(pieces.collect()), rows.map(|row| row.join("\t") + "\n").concat());
    }

    #[test]
    fn what_is_read_from_right_to_left_keeps_its_order() {
        let mut pieces =
            vec![piece(0.0, 0.0, "עולם"), piece(23.0, 0.0, "שלום"), piece(100.0, 14.0, "כיסא"), piece(0.0, 14.0, "12.5")];
        assert_eq!(text(pieces.clone()), "שלום עולם\nכיסא\t12.5\n");
        pieces.truncate(2);
        pieces.insert(1, piece(46.0, 0.0, "say"));
        assert_eq!(text(pieces), "say שלום עולם\n");
        let mut columns = Vec::new();
        for line in 0..4 {
            let top = f64::from(line) * 14.0;
            columns.push(piece(0.0, top, &format!("טור שמאלי שורה מספר {line} כאן")));
            columns.push(piece(180.0, top, &format!("טור ימני שורה מספר {line} כאן")));
        }
        let lines = |side: &str| (0..4).map(|line| format!("טור {side} שורה מספר {line} כאן\n")).collect::<String>();
        assert_eq!(text(columns), format!("{}\n{}", lines("ימני"), lines("שמאלי")));
    }

    #[test]
    fn signs_become_those_that_people_type() {
        assert_eq!(usual("a\u{a0}ﬁne\u{ad}\u{0} oﬃce"), "a fine- office");
    }

    #[test]
    fn a_word_painted_twice_is_one() {
        assert_eq!(
            text(vec![piece(0.0, 0.0, "Bold"), piece(23.0, 0.0, "it is"), piece(0.4, 0.1, "Bold"), piece(23.4, 0.1, "it is")]),
            "Bold it is\n"
        );
    }
}
