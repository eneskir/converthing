//! Reads the sheets of an Excel workbook: what its cells hold, and how they are shown.

use std::collections::HashMap;
use std::rc::Rc;

use super::super::paint::{self, Paint, Theme};
use super::super::pieces::{COLUMNS, DIGIT, ROWS, take_note};
use super::super::{Area, Book, Case, Cell, Look, Sheet, Source, check_size, guess, look};
use crate::error::{Error, Result, damaged};
use crate::media::Progress;
use crate::parts::{Parts, Tie};
use crate::writing::Align;
use crate::xml::{Element, Event, Reader, Tag, local};

/// Days between the beginnings of the two calendars that Excel has.
const FROM_1904: f64 = 1462.0;
/// Of a column that says nothing, in digits.
const USUAL_WIDTH: f64 = 9.14;
/// Excel takes no wider column.
const WIDEST: f64 = 255.0;
/// Excel knows no day after the year 9999.
const LAST_DAY: f64 = 2_958_466.0;

pub fn read(bytes: Vec<u8>, progress: Progress) -> Result<Book> {
    let parts = Parts::open(bytes)?;
    let main = parts.main("xl/workbook.xml")?;
    let workbook = parts.element(&main)?;
    let ties = parts.ties(&main)?;
    let part_of =
        |kind: &str| ties.iter().find(|tie| tie.kind == kind).map(|tie| tie.target.as_str()).filter(|name| parts.has(name));
    let mut book = Book::new(Source::Counted);
    book.is_painted = true;
    if let Some(note) = parts.note() {
        take_note(&mut book, &note);
    }
    let mut found = Found::default();
    let mut texts = Vec::new();
    if let Some(name) = part_of("sharedStrings") {
        let text = parts.text(name)?;
        // Words of a text that look unlike the others.
        found.has_frames = text.contains("rPr>");
        texts = strings(&text)?;
    }
    let theme = part_of("theme").and_then(|name| parts.element(name).ok()).map(|theme| Theme::read(&theme)).unwrap_or_default();
    let styles = part_of("styles")
        .map(|name| parts.element(name))
        .transpose()?
        .map(|styles| Styles::of(&styles, &theme, &mut book))
        .unwrap_or_default();
    let is_ours = parts.text("docProps/app.xml").is_ok_and(|about| about.contains(">Converthing<"));
    let is_later = workbook.child("workbookPr").and_then(|told| told.get("date1904")).is_some_and(is_yes);
    let sheets: Vec<_> = workbook.child("sheets").map(|sheets| sheets.children().collect()).unwrap_or_default();
    for (number, told) in sheets.iter().enumerate() {
        let tie = told
            .attributes
            .iter()
            .find(|(name, _)| local(name) == "id")
            .and_then(|(_, id)| ties.iter().find(|tie| tie.id == *id));
        let Some(tie) = tie.filter(|tie| parts.has(&tie.target)) else { return damaged("a sheet is missing") };
        if tie.kind != "worksheet" {
            found.has_pictures = true;
            continue;
        }
        let share = |done: f32| (number as f32 + done) / sheets.len() as f32;
        let reading = Reading {
            strings: &texts,
            styles: &styles,
            shift: if is_later { FROM_1904 } else { 0.0 },
            ties: parts.ties(&tie.target)?,
            // Excel counts anew when it saves, and says that it did.
            is_remembered: (book.dialect.is_some() || book.nested.is_some()) && is_ours,
        };
        let mut sheet = reading.sheet(&parts.text(&tie.target)?, &mut book, &mut found, &|done| progress(share(done)))?;
        sheet.name = told.get("name").unwrap_or_default().to_owned();
        sheet.is_hidden = told.get("state").is_some_and(|state| state != "visible");
        found.has_hidden |= sheet.is_hidden && !sheet.is_empty() || sheet.has_hidden;
        found.has_pictures |= reading.ties.iter().any(|tie| tie.kind == "drawing");
        found.has_comments |= reading.ties.iter().any(|tie| tie.kind == "comments");
        // Tables have colours of their own, by the name of a style.
        let mut tables = reading.ties.iter().filter(|tie| tie.kind == "table");
        found.has_frames |= tables.any(|tie| parts.text(&tie.target).is_ok_and(|table| table.contains("<tableStyleInfo name=")));
        book.sheets.push(sheet);
    }
    found.has_macros = ties.iter().any(|tie| tie.kind == "vbaProject");
    found.tell(&mut book);
    Ok(book)
}

fn is_yes(value: impl AsRef<str>) -> bool {
    matches!(value.as_ref(), "1" | "true" | "on")
}

/// What there is to say of a workbook.
#[derive(Default)]
struct Found {
    formulas: usize,
    /// Formulas that no program has counted yet.
    uncounted: usize,
    has_pictures: bool,
    has_comments: bool,
    has_macros: bool,
    has_hidden: bool,
    has_colours: bool,
    has_frames: bool,
}

impl Found {
    fn tell(&self, book: &mut Book) {
        for (is_there, what) in [
            (self.formulas > self.uncounted, "formulas are in it as their last values"),
            (self.uncounted > 0, "formulas that no program has counted yet are in it as text"),
            (self.has_pictures, "pictures and charts are not in it"),
            (self.has_comments, "the comments are not in it"),
            (self.has_macros, "the macros are not in it"),
            (self.has_hidden, "what was hidden in the workbook is in it like the rest"),
        ] {
            if is_there {
                book.lose(what);
            }
        }
        (book.has_colours, book.has_frames) = (self.has_colours, self.has_frames);
    }
}

/// The texts that cells share.
fn strings(text: &str) -> Result<Vec<Rc<str>>> {
    let mut reader = Reader::new(text);
    let mut all = Vec::new();
    while let Some(event) = reader.turn()? {
        if let Event::Begin(tag) = event
            && tag.local() == "si"
        {
            all.push(words(&mut reader)?.into());
        }
    }
    Ok(all)
}

/// The text of the element that has just begun, without the readings of East Asian signs above it.
fn words(reader: &mut Reader) -> Result<String> {
    let (depth, mut text) = (reader.depth(), String::new());
    while let Some(event) = reader.turn()? {
        match event {
            Event::Begin(tag) if tag.local() == "t" => text += &reader.text()?,
            Event::Begin(tag) if tag.local() == "rPh" => reader.skip()?,
            Event::End(_) if reader.depth() < depth => break,
            _ => {}
        }
    }
    Ok(unescaped(text))
}

/// Excel writes signs that XML does not know as `_x0007_`.
fn unescaped(text: String) -> String {
    if !text.contains("_x") {
        return text;
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(at) = rest.find("_x") {
        out += &rest[..at];
        let sign = rest.get(at + 2..at + 7).and_then(|code| code.strip_suffix('_'));
        match sign.and_then(|code| char::from_u32(u32::from_str_radix(code, 16).ok()?)) {
            Some(sign) => {
                out.push(sign);
                rest = &rest[at + 7..];
            }
            None => {
                out += "_x";
                rest = &rest[at + 2..];
            }
        }
    }
    out + rest
}

/// What a format says of its cells.
#[derive(Clone, Copy, Default)]
struct Format {
    look: Look,
    is_moment: bool,
    paint: u16,
    is_bold: bool,
    has_colours: bool,
    /// Whether it has lines, or letters unlike those of most cells.
    has_frames: bool,
}

#[derive(Default)]
struct Styles(Vec<Format>);

/// What is told of letters, and their name and size.
fn letters_of(font: &Element, theme: &Theme) -> (Paint, [Option<String>; 2]) {
    let has =
        |name: &str| font.child(name).is_some_and(|mark| mark.get("val").is_none_or(|value| is_yes(value) || value == "single"));
    let paint = Paint {
        is_bold: has("b"),
        is_italic: has("i"),
        is_underlined: font.child("u").is_some_and(|line| line.get("val") != Some("none")),
        is_struck: has("strike"),
        ink: font.child("color").and_then(|colour| theme.colour(colour)).filter(|&ink| ink != paint::BLACK),
        ..Paint::default()
    };
    (paint, ["name", "sz"].map(|name| font.value(name).map(str::to_owned)))
}

/// The colour of a cell, and whether it has more than one.
fn ground_of(fill: &Element, theme: &Theme) -> (Option<paint::Colour>, bool) {
    let Some(pattern) = fill.child("patternFill") else { return (None, fill.child("gradientFill").is_some()) };
    match pattern.get("patternType").unwrap_or("none") {
        "none" => (None, false),
        "solid" => (pattern.child("fgColor").and_then(|colour| theme.colour(colour)), false),
        _ => (None, true),
    }
}

fn side_of(format: &Element) -> Align {
    match format.child("alignment").and_then(|about| about.get("horizontal")).unwrap_or_default() {
        "left" => Align::Left,
        "center" | "centerContinuous" => Align::Middle,
        "right" => Align::Right,
        "justify" | "distributed" => Align::Both,
        _ => Align::Usual,
    }
}

impl Styles {
    fn of(styles: &Element, theme: &Theme, book: &mut Book) -> Self {
        let listed = |name: &str| styles.child(name).map(|list| list.children().collect::<Vec<_>>()).unwrap_or_default();
        let number = |element: &Element, name: &str| element.get(name).and_then(|value| value.parse::<usize>().ok()).unwrap_or(0);
        let own: Vec<_> = listed("numFmts")
            .iter()
            .map(|own| (number(own, "numFmtId"), own.get("formatCode").unwrap_or_default().to_owned()))
            .collect();
        let fonts: Vec<_> = listed("fonts").iter().map(|font| letters_of(font, theme)).collect();
        // The second one is the grey dots that every workbook has.
        let grounds: Vec<_> = listed("fills")
            .iter()
            .enumerate()
            .map(|(at, fill)| if at < 2 { (None, false) } else { ground_of(fill, theme) })
            .collect();
        let lines: Vec<bool> = listed("borders")
            .iter()
            .map(|border| border.children().any(|line| line.get("style").is_some_and(|how| how != "none")))
            .collect();
        let mut known = Self::default();
        for format in listed("cellXfs") {
            let id = number(format, "numFmtId");
            let code = own.iter().find(|(number, _)| *number == id).map_or_else(|| built_in(id), |(_, code)| code.as_str());
            let code = match code {
                general if general.eq_ignore_ascii_case("general") => "",
                // The long day and the time as the computer shows them.
                day if day.starts_with("[$-F800]") => "yyyy-mm-dd",
                time if time.starts_with("[$-F400]") => "hh:mm:ss",
                code => code,
            };
            let (letters, kind) = fonts.get(number(format, "fontId")).cloned().unwrap_or_default();
            let (ground, is_mixed) = grounds.get(number(format, "fillId")).copied().unwrap_or_default();
            let paint = Paint { ground, side: side_of(format), ..letters };
            let has_lines = lines.get(number(format, "borderId")).copied().unwrap_or(false);
            known.0.push(Format {
                look: book.look(code),
                is_moment: look::is_moment(code),
                paint: book.painted(paint),
                is_bold: paint.is_bold,
                has_colours: paint.ink.is_some() || ground.is_some(),
                has_frames: has_lines || is_mixed || fonts.first().is_some_and(|(_, usual)| *usual != kind),
            });
        }
        known
    }
}

/// The codes that a workbook only names by a number. Those that every computer shows in its own way are shown the
/// international one.
fn built_in(id: usize) -> &'static str {
    match id {
        1 => "0",
        2 => "0.00",
        3 | 37 | 38 | 41 | 42 => "#,##0",
        4 | 39 | 40 | 43 | 44 => "#,##0.00",
        5 | 6 => "#,##0",
        7 | 8 => "#,##0.00",
        9 => "0%",
        10 => "0.00%",
        11 => "0.00E+00",
        12 => "# ?/?",
        13 => "# ??/??",
        14 | 27..=31 | 34..=36 | 50..=54 | 57 | 58 => "yyyy-mm-dd",
        15 => "d-mmm-yy",
        16 => "d-mmm",
        17 => "mmm-yy",
        18 => "h:mm AM/PM",
        19 => "h:mm:ss AM/PM",
        20 | 32 | 55 => "h:mm",
        21 | 33 | 56 => "h:mm:ss",
        22 => "yyyy-mm-dd hh:mm",
        45 => "mm:ss",
        46 => "[h]:mm:ss",
        47 => "mm:ss.0",
        48 => "##0.0E+0",
        49 => "@",
        _ => "",
    }
}

struct Reading<'a> {
    strings: &'a [Rc<str>],
    styles: &'a Styles,
    shift: f64,
    ties: Vec<Tie>,
    /// Whether the values are still those of the plain file that the workbook was made of.
    is_remembered: bool,
}

/// `BC12` as a row and a column from 0; either can be missing.
fn place(name: &str) -> (Option<usize>, Option<usize>) {
    let letters = name.trim_start_matches('$');
    let split = letters.find(|sign: char| !sign.is_ascii_alphabetic()).unwrap_or(letters.len());
    let column = letters[..split]
        .bytes()
        .take(4)
        .fold(0, |number, letter| number * 26 + usize::from(letter.to_ascii_uppercase() - b'A') + 1);
    let row = letters[split..].trim_start_matches('$').parse::<usize>().ok();
    (row.and_then(|row| row.checked_sub(1)).filter(|&row| row < ROWS), column.checked_sub(1).filter(|&column| column < COLUMNS))
}

fn area(name: &str) -> Option<Area> {
    let (from, to) = name.split_once(':').unwrap_or((name, name));
    let ((top, left), (bottom, right)) = (place(from), place(to));
    let area = Area { top: top?, left: left?, bottom: bottom?, right: right? };
    (area.top <= area.bottom && area.left <= area.right).then_some(area)
}

impl Reading<'_> {
    fn sheet(&self, text: &str, book: &mut Book, found: &mut Found, progress: Progress) -> Result<Sheet> {
        const PAUSE: usize = 10_000;
        let mut reader = Reader::new(text);
        let mut sheet = Sheet::default();
        let outside: HashMap<_, _> =
            self.ties.iter().rev().filter(|tie| tie.is_outside).map(|tie| (tie.id.as_str(), &tie.target)).collect();
        let (mut row, mut column) = (0, 0);
        let (mut is_frozen, mut bold, mut count, mut held) = (false, Vec::new(), 0, book.count());
        // What is painted takes less room than a cell, and has a limit of its own.
        let (mut painted, mut usual_width) = (0, 0.0);
        while let Some(event) = reader.turn()? {
            let Event::Begin(tag) = event else { continue };
            match tag.local() {
                "row" => {
                    row = tag.get("r").and_then(|number| place(&number).0).unwrap_or(sheet.rows.len());
                    column = 0;
                    if row >= ROWS {
                        return damaged("a sheet has more rows than it can");
                    }
                    sheet.has_hidden |= tag.get("hidden").is_some_and(is_yes);
                    if sheet.rows.len() <= row {
                        sheet.rows.resize_with(row + 1, Vec::new);
                    }
                }
                "c" => {
                    column = tag.get("r").and_then(|name| place(&name).1).unwrap_or(column);
                    let format = self.format(tag);
                    let cell = self.cell(tag, format, &mut reader, book, found)?;
                    if sheet.rows.is_empty() || column >= COLUMNS {
                        return damaged("a cell stands outside of the sheet");
                    }
                    if format.paint > 0 {
                        painted += column + 1;
                        check_size(painted)?;
                        sheet.set_paint(row, column, format.paint);
                    }
                    if !cell.is_empty() {
                        if row == 0 {
                            bold.push(format.is_bold);
                        }
                        found.has_colours |= format.has_colours;
                        found.has_frames |= format.has_frames;
                        let cells = &mut sheet.rows[row];
                        if cells.len() <= column {
                            held += column + 1 - cells.len();
                            check_size(held)?;
                            cells.resize(column + 1, Cell::Empty);
                        }
                        cells[column] = cell;
                    }
                    column += 1;
                    count += 1;
                    if count % PAUSE == 0 && progress(reader.done()).is_break() {
                        return Err(Error::Stopped);
                    }
                }
                "pane" => {
                    is_frozen = tag.get("ySplit").as_deref() == Some("1")
                        && tag.get("state").is_some_and(|state| state.starts_with("frozen"))
                }
                "sheetFormatPr" => {
                    usual_width = tag.get("defaultColWidth").and_then(|width| width.parse().ok()).unwrap_or(USUAL_WIDTH);
                }
                "col" => {
                    let is_hidden = tag.get("hidden").is_some_and(is_yes);
                    sheet.has_hidden |= is_hidden;
                    let number = |name: &str| tag.get(name).and_then(|number| number.parse::<usize>().ok()).unwrap_or(0);
                    let width = tag.get("width").and_then(|width| width.parse::<f64>().ok()).unwrap_or(0.0);
                    let width = if is_hidden || !(0.0..=WIDEST).contains(&width) { 0.0 } else { (width * DIGIT) as f32 };
                    let (first, last) = (number("min").max(1), number("max").min(COLUMNS));
                    if first <= last {
                        sheet.widths.resize(sheet.widths.len().max(first - 1), (usual_width * DIGIT) as f32);
                        sheet.widths.truncate(first - 1);
                        sheet.widths.resize(last, width);
                    }
                }
                "conditionalFormatting" => found.has_frames = true,
                "mergeCell" => sheet.joined.extend(tag.get("ref").and_then(|name| area(&name))),
                "hyperlink" => {
                    let target = tag.get("id").and_then(|id| outside.get(id.as_ref()));
                    if let (Some(area), Some(target)) = (tag.get("ref").and_then(|name| area(&name)), target) {
                        sheet.links.insert((area.top, area.left), (*target).clone());
                    }
                }
                _ => {}
            }
        }
        if !sheet.widths.is_empty() {
            sheet.widths.resize(sheet.width().max(sheet.widths.len()), (usual_width * DIGIT) as f32);
        }
        book.unpaint_links(&mut sheet);
        let is_bold = !bold.is_empty() && bold.iter().all(|&is_bold| is_bold);
        sheet.has_header = sheet.rows.len() > 1
            && (is_frozen || is_bold || self.ties.iter().any(|tie| tie.kind == "table") || guess::has_names(&sheet.rows));
        Ok(sheet)
    }

    fn format(&self, tag: Tag) -> Format {
        let number = tag.get("s").and_then(|number| number.parse::<usize>().ok()).unwrap_or(0);
        self.styles.0.get(number).copied().unwrap_or_default()
    }

    fn cell(&self, tag: Tag, format: Format, reader: &mut Reader, book: &mut Book, found: &mut Found) -> Result<Cell> {
        let depth = reader.depth();
        let (mut value, mut formula, mut text) = (None, None, None);
        while let Some(event) = reader.turn()? {
            match event {
                Event::Begin(tag) => match tag.local() {
                    "v" => value = Some(reader.text()?),
                    "f" => formula = Some(reader.text()?),
                    "is" => text = Some(words(reader)?),
                    _ => reader.skip()?,
                },
                Event::End(_) if reader.depth() < depth => break,
                _ => {}
            }
        }
        found.formulas += usize::from(formula.is_some());
        let Format { look, is_moment, .. } = format;
        let kind = tag.get("t").unwrap_or_default();
        let is_text = |value: &str| self.is_remembered && ["true", "false", "True", "False"].contains(&value);
        // Some programs leave an empty place for a value that they did not count.
        let value = value.filter(|value| formula.is_none() || kind == "str" || !value.trim().is_empty());
        let Some(value) = value else {
            if let Some(formula) = formula.filter(|_| text.is_none()) {
                found.uncounted += 1;
                return Ok(if formula.is_empty() { Cell::Empty } else { Cell::Text(format!("={formula}").into()) });
            }
            return Ok(text.map_or(Cell::Empty, |text| Cell::Text(text.into())));
        };
        Ok(match &*kind {
            "s" => match value.trim().parse::<usize>().ok().and_then(|at| self.strings.get(at)) {
                Some(text) if is_text(text) => guess::truth(text).unwrap_or_default(),
                Some(text) => Cell::Text(text.clone()),
                None => return damaged("a text of the workbook is missing"),
            },
            "b" => Cell::Truth(is_yes(value.trim()), Case::Large),
            "str" => Cell::Text(unescaped(value).into()),
            "e" | "inlineStr" => Cell::Text(value.into()),
            "d" => guess::moment(value.trim(), book).unwrap_or_else(|| Cell::Text(value.into())),
            _ => match value.trim().parse::<f64>().ok().filter(|number| number.is_finite()) {
                _ if value.trim().is_empty() => Cell::Empty,
                Some(number) if is_moment && (0.0..LAST_DAY - self.shift).contains(&number) => {
                    // A time alone has no day that could be another one.
                    Cell::Moment(if number < 1.0 { number } else { number + self.shift }, look)
                }
                Some(_) if self.is_remembered => Cell::Number(value.trim().into(), look),
                Some(number) => Cell::Number(self.digits(number).into(), look),
                None => Cell::Text(value.into()),
            },
        })
    }

    /// Excel shows fifteen digits; what stands behind them comes from counting with ones and zeros.
    fn digits(&self, number: f64) -> String {
        look::digits(format!("{number:.14e}").parse().unwrap_or(number))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_read_by_their_names() {
        assert_eq!(place("A1"), (Some(0), Some(0)));
        assert_eq!(place("XFD1048576"), (Some(1_048_575), Some(16_383)));
        assert_eq!(place("XFE1").1, None);
        assert_eq!(place("ZZZZZZZZZZ99999999999999999999"), (None, None));
        assert_eq!(place("$B$2"), (Some(1), Some(1)));
        assert_eq!(place(""), (None, None));
        assert_eq!(area("B2:C3"), Some(Area { top: 1, left: 1, bottom: 2, right: 2 }));
        assert_eq!(area("C3:B2"), None);
    }

    #[test]
    fn signs_that_xml_does_not_know_come_back() {
        assert_eq!(unescaped("a_x000D_b_x005F_x0041_ _xyz_ _x".into()), "a\rb_x0041_ _xyz_ _x");
    }
}
