//! Tables as plain text: values between commas, semicolons, tabs or bars. How a file writes them is found by looking at it.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use super::guess::{self, Field, Rules};
use super::look::Marks;
use super::{Book, Cell, Sheet, Source, check_size};
use crate::charset::{self, Charset};
use crate::error::{Result, damaged};

/// When a value stands between quotation marks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quotes {
    /// Where it could not be read without them.
    Few,
    /// Around everything that is no number.
    Words,
    All,
}

/// How a file writes its values. A workbook made of it remembers this, so that the way back gives the same file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dialect {
    pub separator: char,
    pub charset: Charset,
    pub has_mark: bool,
    pub line_end: &'static str,
    /// Whether the last line has an end as well.
    pub is_ended: bool,
    pub quotes: Quotes,
    pub marks: Marks,
    /// Whether the first line says which separator there is, as Excel reads it.
    pub is_told: bool,
    /// Whether room at the edges of a value stands there without quotation marks.
    pub has_bare_edges: bool,
}

const LINE_ENDS: [(&str, &str); 3] = [("crlf", "\r\n"), ("lf", "\n"), ("cr", "\r")];

impl Dialect {
    pub fn usual(separator: char, marks: Marks) -> Self {
        Self {
            separator,
            charset: Charset::Utf8,
            has_mark: false,
            line_end: "\r\n",
            is_ended: true,
            quotes: Quotes::Few,
            marks,
            is_told: false,
            has_bare_edges: false,
        }
    }

    /// The words by which a workbook remembers it.
    pub fn note(&self) -> String {
        let yes = |is: bool| if is { "yes" } else { "no" };
        let line_end = LINE_ENDS.iter().find(|(_, end)| *end == self.line_end).map_or("crlf", |(name, _)| name);
        format!(
            "separator={} letters={} mark={} lines={line_end} ended={} quotes={} decimal={} group={} told={} edges={}",
            u32::from(self.separator),
            self.charset.name(),
            yes(self.has_mark),
            yes(self.is_ended),
            match self.quotes {
                Quotes::Few => "few",
                Quotes::Words => "words",
                Quotes::All => "all",
            },
            u32::from(self.marks.decimal),
            u32::from(self.marks.group),
            yes(self.is_told),
            if self.has_bare_edges { "bare" } else { "quoted" },
        )
    }

    pub fn of_note(note: &str) -> Option<Self> {
        let words: HashMap<_, _> = note.split(' ').filter_map(|word| word.split_once('=')).collect();
        let is = |name: &str| words.get(name) == Some(&"yes");
        let sign = |name: &str| words.get(name).and_then(|number| char::from_u32(number.parse().ok()?));
        Some(Self {
            separator: sign("separator")?,
            charset: Charset::named(words.get("letters")?)?,
            has_mark: is("mark"),
            line_end: LINE_ENDS.iter().find(|(name, _)| Some(name) == words.get("lines"))?.1,
            is_ended: is("ended"),
            quotes: match *words.get("quotes")? {
                "all" => Quotes::All,
                "words" => Quotes::Words,
                _ => Quotes::Few,
            },
            marks: Marks { decimal: sign("decimal")?, group: sign("group")? },
            is_told: is("told"),
            has_bare_edges: words.get("edges") == Some(&"bare"),
        })
    }
}

/// Reads one value after the other. A quotation mark that is never closed is a sign like any other.
struct Fields<'a> {
    text: &'a str,
    at: usize,
    separator: char,
    /// Once a quotation mark was not closed, others are only looked for in their own line.
    is_loose: bool,
}

/// What stands behind a value.
#[derive(PartialEq)]
enum After {
    Field,
    Row,
    End,
}

impl<'a> Fields<'a> {
    fn new(text: &'a str, separator: char) -> Self {
        Self { text, at: 0, separator, is_loose: false }
    }

    fn turn(&mut self) -> (Field<'a>, After) {
        let rest = &self.text[self.at..];
        let begin = rest.trim_start_matches(' ');
        if begin.starts_with('"')
            && let Some((field, length)) = self.quoted(&begin[1..])
        {
            self.at += rest.len() - begin.len() + 1 + length;
            return (field, self.pass());
        }
        let length = rest.find([self.separator, '\n', '\r']).unwrap_or(rest.len());
        self.at += length;
        (Field { text: Cow::Borrowed(&rest[..length]), is_quoted: false }, self.pass())
    }

    /// The value behind an opening quotation mark, and how long it is with the closing one.
    fn quoted(&mut self, rest: &'a str) -> Option<(Field<'a>, usize)> {
        let rest = if self.is_loose { &rest[..rest.find(['\n', '\r']).unwrap_or(rest.len())] } else { rest };
        let (mut out, mut from, mut at) = (String::new(), 0, 0);
        loop {
            let Some(found) = rest[at..].find('"') else {
                self.is_loose = true;
                return None;
            };
            let mark = at + found;
            let after = &rest[mark + 1..];
            let is_end =
                after.trim_start_matches(' ').starts_with([self.separator, '\n', '\r']) || after.trim_matches(' ').is_empty();
            if after.starts_with('"') {
                out += &rest[from..=mark];
                (from, at) = (mark + 2, mark + 2);
            } else if !is_end && rest[from..mark].ends_with('\\') {
                out += &rest[from..mark - 1];
                (from, at) = (mark, mark + 1);
            } else if is_end {
                let text = if from == 0 { Cow::Borrowed(&rest[..mark]) } else { Cow::Owned(out + &rest[from..mark]) };
                return Some((Field { text, is_quoted: true }, mark + 1 + after.len() - after.trim_start_matches(' ').len()));
            } else {
                // A mark in the middle, as in `"Big" screen`: the value goes on, and it was never meant to be quoted.
                return None;
            }
        }
    }

    fn pass(&mut self) -> After {
        let rest = &self.text[self.at..];
        let Some(sign) = rest.chars().next() else { return After::End };
        self.at += if rest.starts_with("\r\n") { 2 } else { sign.len_utf8() };
        match sign {
            '\n' | '\r' if self.at == self.text.len() => After::End,
            '\n' | '\r' => After::Row,
            _ => After::Field,
        }
    }
}

fn rows(text: &str, separator: char) -> Vec<Vec<Field<'_>>> {
    let (mut fields, mut rows, mut row) = (Fields::new(text, separator), Vec::new(), Vec::new());
    if text.is_empty() {
        return rows;
    }
    loop {
        let (field, after) = fields.turn();
        row.push(field);
        if after != After::Field {
            if let [Field { text, is_quoted: false }] = &row[..]
                && text.is_empty()
            {
                row.clear();
            }
            let width = row.len();
            rows.push(std::mem::replace(&mut row, Vec::with_capacity(width)));
        }
        if after == After::End {
            return rows;
        }
    }
}

const SEPARATORS: [char; 4] = [',', ';', '\t', '|'];

/// The separator by which most rows have the same number of values.
fn separator_of(text: &str, is_tabbed: bool) -> char {
    const SAMPLE: usize = 1 << 16;
    const LEAST: f32 = 0.2;
    let mut end = text.len().min(SAMPLE);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let sample = if end < text.len() { &text[..text[..end].rfind('\n').unwrap_or(end)] } else { text };
    let fit = |separator: char| {
        let rows = rows(sample, separator);
        let mut counts = HashMap::new();
        rows.iter().filter(|row| !row.is_empty()).for_each(|row| *counts.entry(row.len()).or_insert(0) += 1);
        let filled: usize = counts.values().sum();
        let (width, count) = counts.into_iter().max_by_key(|&(width, count)| (count, width))?;
        if width < 2 {
            return None;
        }
        let fields = || rows.iter().flatten().filter(|field| !field.is_quoted);
        let is_split_wrong = |field: &&Field| {
            field.text.contains(|sign| SEPARATORS.contains(&sign) && sign != separator) && !guess::is_number(&field.text)
        };
        let wrong = fields().filter(is_split_wrong).count() as f32 / fields().count().max(1) as f32;
        let alike = count as f32 / filled as f32;
        let named = if is_tabbed && separator == '\t' { 1.5 } else { 1.0 };
        Some(alike * alike * (1.0 - wrong / 2.0) * named)
    };
    let best = SEPARATORS.iter().rev().filter_map(|&separator| Some((separator, fit(separator)?)));
    let best = best.max_by(|one, other| one.1.total_cmp(&other.1)).filter(|&(_, fit)| fit > LEAST);
    let usual = || if is_tabbed { '\t' } else { separator_of_most(sample).unwrap_or(',') };
    best.map_or_else(usual, |(separator, _)| separator)
}

/// For rows of every length: the separator that most of them have, or else one that none of them has.
fn separator_of_most(text: &str) -> Option<char> {
    let is_in_most = |separator: char| {
        let count = text.lines().filter(|line| line.contains(separator)).count();
        // Behind a comma in a sentence there is room.
        let (all, spaced) = (text.matches(separator).count(), text.matches(&format!("{separator} ")).count());
        count * 2 > text.lines().count() && spaced * 2 < all
    };
    let most = SEPARATORS.into_iter().find(|&separator| is_in_most(separator));
    most.or_else(|| SEPARATORS.into_iter().find(|&separator| !text.contains(separator)))
}

fn quotes_of(rows: &[Vec<Field>], separator: char) -> Quotes {
    let is_needless = |field: &&Field| !needs_quotes(&field.text, separator);
    let fields = || rows.iter().flatten().filter(|field| !field.text.is_empty()).filter(is_needless);
    let (mut quoted, mut plain_words, mut plain_numbers) = (0, 0, 0);
    for field in fields() {
        match (field.is_quoted, is_bare(&field.text)) {
            (true, _) => quoted += 1,
            (_, true) => plain_numbers += 1,
            _ => plain_words += 1,
        }
    }
    match () {
        () if quoted == 0 || plain_words > 0 => Quotes::Few,
        () if plain_numbers > 0 => Quotes::Words,
        () => Quotes::All,
    }
}

/// Whether programs that put words between quotation marks leave them away here.
fn is_bare(text: &str) -> bool {
    guess::is_number(text) || ["TRUE", "FALSE", "NA", "NULL"].contains(&text)
}

/// Whether the value would be read as another one without quotation marks.
fn needs_quotes(text: &str, separator: char) -> bool {
    holds_marks(text, separator) || has_edges(text)
}

fn holds_marks(text: &str, separator: char) -> bool {
    text.contains([separator, '"', '\n', '\r'])
}

fn has_edges(text: &str) -> bool {
    text.starts_with(' ') || text.ends_with(' ')
}

pub fn read(bytes: &[u8], is_tabbed: bool) -> Result<Book> {
    let letters = charset::read(bytes, None);
    let whole = letters.text.as_str();
    let first = whole.lines().next().unwrap_or_default();
    // Excel reads and writes such a line.
    let told = first.strip_prefix("sep=").and_then(|sign| sign.chars().next().filter(|_| sign.chars().count() == 1));
    let text = if told.is_some() { whole[first.len()..].trim_start_matches('\r').trim_start_matches('\n') } else { whole };
    if text.trim().is_empty() {
        return damaged("there is no value in it");
    }
    let separator = told.unwrap_or_else(|| separator_of(text, is_tabbed));
    let rows = rows(text, separator);
    let quotes = quotes_of(&rows, separator);
    let mut with_edges = rows.iter().flatten().filter(|field| has_edges(&field.text)).peekable();
    let has_bare_edges =
        with_edges.peek().is_some() && with_edges.all(|field| !field.is_quoted || holds_marks(&field.text, separator));
    // Marks around numbers alone say that these are names made of digits.
    let has_meaning = quotes != Quotes::All
        && rows.iter().flatten().all(|field| {
            !field.is_quoted
                || quotes == Quotes::Words
                || needs_quotes(&field.text, separator)
                || guess::is_like_a_value(&field.text)
        });
    let line_end = match text.find(['\n', '\r']) {
        Some(at) if text[at..].starts_with("\r\n") => "\r\n",
        Some(at) if text[at..].starts_with('\r') => "\r",
        _ if text.contains('\n') => "\n",
        _ => "\r\n",
    };
    let mut book = Book::new(Source::Written);
    let rules = Rules { separator: Some(separator), are_quotes_told: has_meaning, names: None };
    let guess::Guessed { rows, has_header, marks, is_unsure } = guess::typed(rows, rules, &mut book);
    book.marks = marks;
    book.dialect = Some(Dialect {
        separator,
        charset: letters.charset,
        has_mark: letters.has_mark,
        line_end,
        is_ended: text.ends_with(['\n', '\r']),
        quotes,
        marks,
        is_told: told.is_some(),
        has_bare_edges,
    });
    letters.losses().for_each(|what| book.lose(what));
    if is_unsure {
        book.lose(super::UNSURE_NUMBERS);
    }
    book.sheets.push(Sheet { rows, has_header, ..Sheet::default() });
    check_size(book.count())?;
    Ok(book)
}

/// The texts that would be taken for numbers or days without quotation marks, by row and column.
fn misread(book: &Book, sheet: &Sheet, separator: char) -> HashSet<(usize, usize)> {
    let is_doubtful = |cell: &Cell| matches!(cell, Cell::Text(text) if guess::is_like_a_value(text));
    if !sheet.rows.iter().flatten().any(is_doubtful) {
        return HashSet::new();
    }
    let rows = sheet.rows.iter().map(|row| row.iter().map(|cell| Field::plain(book.plain(cell))).collect()).collect();
    let rules = Rules { separator: Some(separator), are_quotes_told: false, names: None };
    let guessed = guess::typed(rows, rules, &mut Book::new(Source::Written));
    let is_header_lost = sheet.has_header && !guessed.has_header;
    let mut found = HashSet::new();
    for (row, (cells, others)) in sheet.rows.iter().zip(&guessed.rows).enumerate() {
        for (column, (cell, other)) in cells.iter().zip(others).enumerate() {
            let is_name = row == 0 && is_header_lost;
            if is_doubtful(cell) && (is_name || !matches!(other, Cell::Text(_))) {
                found.insert((row, column));
            }
        }
    }
    found
}

/// Writes one sheet of a book.
pub fn write(book: &Book, sheet: &Sheet, dialect: &Dialect) -> Vec<u8> {
    let Dialect { separator, line_end, .. } = *dialect;
    let misread = if dialect.quotes == Quotes::Few { misread(book, sheet, separator) } else { HashSet::new() };
    let mut out = String::new();
    if dialect.is_told {
        out += &format!("sep={separator}{line_end}");
    }
    let width = sheet.width();
    for (number, row) in sheet.rows.iter().enumerate() {
        if row.iter().all(Cell::is_empty) && width > 1 {
            out += line_end;
            continue;
        }
        for column in 0..width {
            if column > 0 {
                out.push(separator);
            }
            let cell = row.get(column).unwrap_or(&Cell::Empty);
            let text = book.plain(cell);
            let is_text = matches!(cell, Cell::Text(_));
            let is_quoted = match dialect.quotes {
                Quotes::Few => is_text && text.is_empty() || misread.contains(&(number, column)),
                Quotes::Words => is_text && !["NA", "NULL"].contains(&&*text),
                Quotes::All => true,
            };
            if is_quoted || holds_marks(&text, separator) || has_edges(&text) && !dialect.has_bare_edges {
                out.push('"');
                out += &text.replace('"', "\"\"");
                out.push('"');
            } else {
                out += &text;
            }
        }
        out += line_end;
    }
    if !dialect.is_ended {
        out.truncate(out.len() - line_end.len());
    }
    if dialect.has_mark {
        out.insert(0, '\u{FEFF}');
    }
    // A letter that came later may have no place among the older ones.
    dialect.charset.write(&out).unwrap_or_else(|| format!("\u{FEFF}{}", out.trim_start_matches('\u{FEFF}')).into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(text: &str) -> (Book, Vec<Vec<String>>) {
        let book = read(text.as_bytes(), false).unwrap();
        let rows = book.sheets[0].rows.iter().map(|row| row.iter().map(|cell| book.shown(cell).into_owned()).collect()).collect();
        (book, rows)
    }

    #[test]
    fn separators_are_found_by_looking() {
        for (text, separator, width) in [
            ("a,b,c\n1,2,3\n", ',', 3),
            ("ad;fiyat\nelma;1,50\narmut;2,75\n", ';', 2),
            ("a\tb\n1,5\t2\n", '\t', 2),
            ("a|b|c\n1|2|3\n", '|', 3),
            ("name,note\nx,\"a;b\"\ny,\"c;d\"\n", ',', 2),
            ("Report of the year\n\nname,count\na,1\nb,2\nc,3\nd,4\n", ',', 2),
            ("sep=;\r\na;b\r\n1;2\r\n", ';', 2),
            ("one\ntwo\nthree\n", ',', 1),
            ("It was late, and cold.\nNobody came.\nWell, one did, in the end.\n", ';', 1),
            ("a,b,c\n1\n2,3\n4,5,6,7\n8,9,1,2,3\n", ',', 5),
        ] {
            let (book, rows) = sheet(text);
            assert_eq!(book.dialect.unwrap().separator, separator, "{text}");
            assert_eq!(rows.iter().map(Vec::len).max(), Some(width), "{text}");
        }
    }

    #[test]
    fn values_between_marks_are_read_as_they_were_meant() {
        let text = "a,b\n\"x \"\"y\"\"\nz\",2\n\"Big\" screen,3\n\"5\\\" pipe\",4\n \"room\" ,5\n\"open,6\n";
        let (_, rows) = sheet(text);
        assert_eq!(rows[1], ["x \"y\"\nz", "2"]);
        assert_eq!(rows[2], ["\"Big\" screen", "3"]);
        assert_eq!(rows[3], ["5\" pipe", "4"]);
        assert_eq!(rows[4], ["room", "5"]);
        assert_eq!(rows[5], ["\"open", "6"]);
    }

    #[test]
    fn a_file_comes_back_as_it_was() {
        for text in [
            "a,b\r\n1,x\r\n",
            "a;b\n1,50;\"x;y\"\n2,00;\n",
            "\"a\",\"b\"\n\"1\",\"x\"\n",
            "\"a\",\"b\"\n1,\"x\"\n2,NA\n",
            "code,name\n00420,x\n12345,y\n",
            "code,name\n\"123\",x\n\"124\",\"\"\n",
            "a\tb\n1\t2",
            "sep=;\r\na;b\r\n1;2\r\n",
            "when,how much\n2024-03-05,\"1,234.50\"\n2024-03-06,7%\n\n",
            "\u{FEFF}ad,yer\nIşık,Şişli\n",
        ] {
            let (book, _) = sheet(text);
            let dialect = Dialect::of_note(&book.dialect.unwrap().note()).unwrap();
            assert_eq!(Some(dialect), book.dialect);
            assert_eq!(String::from_utf8(write(&book, &book.sheets[0], &dialect)).unwrap(), text);
        }
    }

    #[test]
    fn older_letters_come_back_too() {
        let turkish = Charset::named("windows-1254").unwrap();
        let bytes = turkish.write("Ad;Şehir\r\nIşık;İzmir\r\n").unwrap();
        let book = read(&bytes, false).unwrap();
        assert_eq!(write(&book, &book.sheets[0], &book.dialect.unwrap()), bytes);
    }

    #[test]
    fn nothing_in_it_is_no_table() {
        assert!(read(b"", false).is_err() && read(b" \r\n\n", false).is_err());
    }
}
