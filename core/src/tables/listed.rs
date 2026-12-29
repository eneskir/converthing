//! Lists of letters, days and people as tables, and tables as such lists.

use std::fs::{self, File};
use std::io::Read;
use std::ops::ControlFlow;
use std::path::Path;

use super::{Book, Cell, Look, Sheet, Source, Tables, csv, is_plain, look};
use crate::error::{Error, Result};
use crate::kind::Kind;
use crate::mail::{self, List, Value};
use crate::maps::{self, Field};
use crate::media::Progress;
use crate::parts;

pub fn read(input: &Path, from: Kind, progress: Progress) -> Result<Book> {
    let (lists, losses) = mail::lists(input, from, progress)?;
    let mut book = Book::new(Source::Counted);
    book.losses = losses;
    let looks = [book.look("yyyy-mm-dd"), book.look("yyyy-mm-dd hh:mm"), book.look("hh:mm")];
    let cell = |value: Value| match value {
        Value::Nothing => Cell::Empty,
        Value::Words(text) => Cell::Text(text.into()),
        Value::Day(day) => Cell::Moment(day, looks[usize::from(day.fract() != 0.0)]),
        Value::Time(time) => Cell::Moment(time, looks[2]),
    };
    for list in lists {
        let names = list.columns.iter().map(|name| Cell::Text(name.as_str().into())).collect();
        let rows = list.rows.into_iter().map(|row| row.into_iter().map(cell).collect());
        let rows = std::iter::once(names).chain(rows).collect();
        book.sheets.push(Sheet { name: list.name, rows, has_header: true, ..Sheet::default() });
    }
    if book.sheets.iter().all(|sheet| sheet.rows.len() < 2) { Err(Error::Lacks("table")) } else { Ok(book) }
}

/// The sheets of a table as lists, each with the names in its first row that says something.
pub fn lists_of(input: &Path, from: Kind) -> Result<(Vec<List>, Vec<String>)> {
    let book = Tables::read(parts::whole(input)?, from, &|_| ControlFlow::Continue(()))?;
    let lists = book.sheets.iter().filter(|sheet| !sheet.is_empty()).map(|sheet| list_of(sheet, &book)).collect();
    Ok((lists, book.losses.clone()))
}

fn list_of(sheet: &Sheet, book: &Book) -> List {
    let value = |cell: &Cell| match cell {
        Cell::Empty => Value::Nothing,
        Cell::Moment(moment, look) if look::is_moment(book.code(*look)) || book.code(*look).is_empty() => {
            if (0.0..1.0).contains(moment) { Value::Time(*moment) } else { Value::Day(*moment) }
        }
        other => Value::Words(book.shown(other).into_owned()),
    };
    let first = sheet.rows.iter().position(|row| row.iter().any(|cell| !cell.is_empty())).unwrap_or(0);
    let mut rows = sheet.rows[first..].iter();
    let columns = rows.next().map(|row| row.iter().map(|cell| book.shown(cell).into_owned()).collect()).unwrap_or_default();
    List { name: sheet.name.clone(), columns, rows: rows.map(|row| row.iter().map(value).collect()).collect() }
}

/// The rows of one sheet, as text.
type Rows = Vec<Vec<String>>;

/// All sheets that say something, as text with all digits of the numbers. Each begins with the names of its columns.
pub fn exact_rows(input: &Path, from: Kind) -> Result<(Vec<Rows>, Vec<String>)> {
    let book = Tables::read(parts::whole(input)?, from, &|_| ControlFlow::Continue(()))?;
    let text = |cell: &Cell| match cell {
        Cell::Number(digits, _) => digits.to_string(),
        Cell::Moment(moment, _) => Value::Day(*moment).text(),
        other => book.shown(other).into_owned(),
    };
    let rows = |sheet: &Sheet| {
        let is_said = |row: &&Vec<Cell>| row.iter().any(|cell| !cell.is_empty());
        sheet.rows.iter().filter(is_said).map(|row| row.iter().map(text).collect()).collect()
    };
    Ok((book.sheets.iter().filter(|sheet| !sheet.is_empty()).map(rows).collect(), book.losses.clone()))
}

/// The places and the ways of a map.
pub fn read_map(input: &Path, from: Kind) -> Result<Book> {
    let mut map = maps::read(input, from)?;
    let mut book = Book::new(Source::Counted);
    let cell = |field: Field| match field {
        Field::Nothing => Cell::Empty,
        Field::Words(text) => Cell::Text(text.into()),
        Field::Number(digits) => Cell::Number(digits.into(), Look::default()),
    };
    for grid in maps::grids(&mut map) {
        let names = grid.columns.into_iter().map(|name| Cell::Text(name.into())).collect();
        let rows = std::iter::once(names).chain(grid.rows.into_iter().map(|row| row.into_iter().map(cell).collect())).collect();
        book.sheets.push(Sheet { name: grid.name.to_owned(), rows, has_header: true, ..Sheet::default() });
    }
    book.losses = map.losses.iter().map(|&what| what.to_owned()).collect();
    Ok(book)
}

/// Only the names, by a short look.
pub fn names_of(input: &Path, from: Kind) -> Result<Vec<Vec<String>>> {
    const START: u64 = 1 << 16;
    const LARGEST: u64 = 4 << 20;
    let book = if is_plain(from) {
        let mut start = Vec::new();
        File::open(input)?.take(START).read_to_end(&mut start)?;
        if start.len() as u64 == START {
            // Without the line that was cut.
            let end = start.iter().rposition(|&byte| byte == b'\n').unwrap_or(start.len());
            start.truncate(end);
        }
        csv::read(&start, from == Kind::Tsv)?
    } else if fs::metadata(input)?.len() > LARGEST {
        return Ok(Vec::new());
    } else {
        Tables::read(parts::whole(input)?, from, &|_| ControlFlow::Continue(()))?
    };
    Ok(book.sheets.iter().filter(|sheet| !sheet.is_empty()).map(|sheet| list_of(sheet, &book).columns).collect())
}
