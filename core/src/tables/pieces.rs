//! What the writers of workbooks share: sheets that are cut where a program has no more room, their names, and widths.

use super::{Book, Cell, Sheet, folded, look, wide};
use crate::xml::is_allowed;

/// The most a sheet can have in any of the programs.
pub const ROWS: usize = 1 << 20;
pub const COLUMNS: usize = 1 << 14;

/// How wide a digit of the usual font is, in points.
pub const DIGIT: f64 = 5.25;

/// Part of a sheet that has room in one of a program's: its name, and the rows from one to another.
pub struct Piece<'a> {
    pub sheet: &'a Sheet,
    pub name: String,
    pub rows: std::ops::Range<usize>,
}

impl Piece<'_> {
    pub fn has_name_row(&self) -> bool {
        self.sheet.has_header && self.sheet.rows.len() > 1
    }

    /// Whether the names of the columns stand above rows that they did not stand above before.
    pub fn repeats_names(&self) -> bool {
        self.has_name_row() && self.rows.start > 0
    }

    pub fn is_whole(&self) -> bool {
        self.rows == (0..self.sheet.rows.len())
    }

    /// The rows with their numbers on the new sheet.
    pub fn numbered(&self) -> impl Iterator<Item = (usize, usize)> {
        let above = usize::from(self.repeats_names());
        let names = (0..above).map(|row| (row, 0));
        names.chain(self.rows.clone().enumerate().map(move |(at, row)| (at + above, row)))
    }
}

/// `name` is that of a sheet without one, and `longest` how many letters a name can have.
pub fn pieces<'a>(book: &'a Book, name: &str, longest: usize) -> Vec<Piece<'a>> {
    let mut taken = Vec::new();
    let mut pieces = Vec::new();
    for sheet in &book.sheets {
        let wanted = if sheet.name.is_empty() { name } else { &sheet.name };
        let mut from = 0;
        loop {
            let room = if from > 0 && sheet.has_header { ROWS - 1 } else { ROWS };
            let to = sheet.rows.len().min(from + room);
            pieces.push(Piece { sheet, name: sheet_name(wanted, longest, &mut taken), rows: from..to });
            if to == sheet.rows.len() {
                break;
            }
            from = to;
        }
    }
    pieces
}

/// For each piece whether it is hidden: a workbook has to show one sheet at least.
pub fn hidden(pieces: &[Piece]) -> Vec<bool> {
    let are_all = pieces.iter().all(|piece| piece.sheet.is_hidden);
    pieces.iter().map(|piece| piece.sheet.is_hidden && !are_all).collect()
}

/// A name that Excel and its relatives take, and that no other sheet has.
fn sheet_name(name: &str, longest: usize, taken: &mut Vec<String>) -> String {
    let kept: String = name
        .chars()
        .map(|sign| if "[]:*?/\\".contains(sign) || !is_allowed(sign) || sign.is_control() { ' ' } else { sign })
        .collect();
    let kept = kept.trim_matches([' ', '\'']);
    let kept = if kept.is_empty() || kept.eq_ignore_ascii_case("history") { "Sheet1" } else { kept };
    let fitted = |ending: &str| {
        let mut left = longest - ending.len();
        let begin: String =
            kept.chars().take_while(|sign| left.checked_sub(sign.len_utf16()).inspect(|rest| left = *rest).is_some()).collect();
        format!("{}{ending}", begin.trim_end())
    };
    let mut names = std::iter::once(fitted("")).chain((2..).map(|number| fitted(&format!(" ({number})"))));
    let free = names.find(|name| !taken.contains(&folded(name))).unwrap_or_default();
    taken.push(folded(&free));
    free
}

/// In points: as they were, or so wide that most of what is in them can be read.
pub fn widths(book: &Book, piece: &Piece) -> Vec<f64> {
    const SAMPLE: usize = 2000;
    const NARROWEST: usize = 7;
    const WIDEST: usize = 60;
    /// The room beside the letters.
    const EDGES: f64 = 1.7;
    let mut widths = vec![0; piece.sheet.width()];
    for (at, row) in piece.numbered().take(SAMPLE) {
        let is_name = at == 0 && piece.has_name_row();
        for (column, cell) in piece.sheet.rows[row].iter().enumerate().filter(|(_, cell)| !cell.is_empty()) {
            let width = book.shown(cell).lines().map(wide).max().unwrap_or(0);
            // Bold letters are a little wider.
            widths[column] = widths[column].max(if is_name { width + width / 10 } else { width });
        }
    }
    let known = piece.sheet.widths.iter().copied().chain(std::iter::repeat(0.0));
    let fitted = |width: usize| (width.clamp(NARROWEST, WIDEST) as f64 + EDGES) * DIGIT;
    widths.into_iter().zip(known).map(|(width, known)| if known > 0.0 { f64::from(known) } else { fitted(width) }).collect()
}

/// The number as programs count with it, or nothing when it has more digits than that.
pub fn counted(digits: &str) -> Option<String> {
    const MOST: usize = 15;
    let value: f64 = digits.parse().ok().filter(|value: &f64| value.is_finite())?;
    let mantissa = digits.split(['e', 'E']).next().unwrap_or(digits);
    let counting = mantissa.trim_start_matches(['-', '0', '.']).trim_end_matches('0').bytes().filter(u8::is_ascii_digit).count();
    let written = look::digits(value);
    // A power of ten can stand there as it is.
    let has_power = mantissa.len() < digits.len();
    (counting <= MOST || written == digits).then(|| if has_power { digits.to_owned() } else { written })
}

/// What the workbook was made of, for the way back.
pub fn note(book: &Book) -> String {
    match (&book.dialect, &book.nested) {
        (Some(dialect), _) => format!("csv {}", dialect.note()),
        (None, Some(nested)) => format!("values {nested}"),
        (None, None) => "table".to_owned(),
    }
}

pub fn take_note(book: &mut Book, note: &str) {
    book.dialect = note.strip_prefix("csv ").and_then(super::Dialect::of_note);
    book.nested = note.strip_prefix("values ").map(str::to_owned);
    book.marks = book.dialect.map_or(book.marks, |dialect| dialect.marks);
}

/// Whether a text could be taken for a number when somebody changes it.
pub fn is_like_a_number(text: &str) -> bool {
    text.trim().parse::<f64>().is_ok()
}

/// Whether the cell is written as something true or false, and not as the text that a plain file has for it.
pub fn is_truth(book: &Book, cell: &Cell) -> bool {
    matches!(cell, Cell::Truth(_, case) if book.source != super::Source::Written || *case == super::Case::Large)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheets_get_names_that_excel_takes() {
        let mut taken = Vec::new();
        let mut name = |name: &str| sheet_name(name, 31, &mut taken);
        assert_eq!(name("Satış 2024/03"), "Satış 2024 03");
        assert_eq!(name("SATIŞ 2024:03"), "SATIŞ 2024 03 (2)");
        assert_eq!(name("'"), "Sheet1");
        assert_eq!(name(&"x".repeat(40)), "x".repeat(31));
        assert_eq!(name(&"x".repeat(41)), format!("{} (2)", "x".repeat(27)));
    }

    #[test]
    fn a_number_that_excel_would_change_stays_text() {
        assert_eq!(counted("1234567890123456789"), None);
        assert_eq!(counted("0.30000000000000004").as_deref(), Some("0.30000000000000004"));
        assert_eq!(counted("-12.50").as_deref(), Some("-12.5"));
        assert_eq!(counted("1e999"), None);
        assert_eq!(counted("100000000000000000000").as_deref(), Some("100000000000000000000"));
    }
}
