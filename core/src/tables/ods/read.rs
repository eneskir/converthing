//! Reads the sheets, row by row: large ones would take too much memory as a whole.

use std::collections::HashMap;
use std::rc::Rc;

use super::super::paint::{self, Paint};
use super::super::pieces::{COLUMNS, ROWS, take_note};
use super::super::{Area, Book, Case, Cell, Look, Sheet, Source, check_size, guess, look};
use super::{OURS, days_of, format, moment_of};
use crate::error::{Error, Result, damaged};
use crate::media::Progress;
use crate::parts::Parts;
use crate::writing::Align;
use crate::xml::{Element, Event, Node, Reader, Tag, local};

/// Rows between two looks at whether somebody wants to stop.
const PAUSE: usize = 5_000;

pub fn read(bytes: Vec<u8>, progress: Progress) -> Result<Book> {
    let parts = Parts::open(bytes)?;
    refuse_locked(&parts)?;
    if !parts.has("content.xml") {
        return damaged("content.xml is missing");
    }
    let mut book = Book::new(Source::Counted);
    book.is_painted = true;
    let about = if parts.has("meta.xml") { parts.element("meta.xml").unwrap_or_default() } else { Element::default() };
    let note = about.child("meta").and_then(|about| {
        about.children().find(|told| told.is("user-defined") && told.get("name") == Some(OURS)).map(Element::text)
    });
    if let Some(note) = note {
        take_note(&mut book, &note);
    }
    let mut styles = Styles::default();
    if parts.has("styles.xml") {
        let all = parts.element("styles.xml")?;
        all.children().filter(|child| child.local().ends_with("styles")).for_each(|group| styles.take(group));
    }
    // Another program that saves the file names itself there.
    let is_ours = about.find("generator").is_some_and(|name| name.text() == OURS);
    let mut reading = Reading { styles, known: HashMap::new(), is_ours, found: Found::default(), held: 0, painted: 0 };
    let text = parts.text("content.xml")?;
    drop(parts);
    let mut reader = Reader::new(&text);
    while let Some(event) = reader.turn()? {
        let Event::Begin(tag) = event else { continue };
        match tag.local() {
            "document-content" | "body" | "spreadsheet" => {}
            name if name.ends_with("styles") => reading.styles.take(&whole(tag, &mut reader)?),
            "table" => {
                let sheet = reading.sheet(tag, &mut reader, &mut book, progress)?;
                book.sheets.push(sheet);
            }
            _ => reader.skip()?,
        }
    }
    reading.found.tell(&mut book);
    Ok(book)
}

/// Parts that are locked by a password are said to be so in the list of all parts.
pub fn refuse_locked(parts: &Parts) -> Result<()> {
    let list = parts.element("META-INF/manifest.xml").ok();
    if list.is_some_and(|list| list.find("encryption-data").is_some()) {
        return Err(Error::Unsupported("documents with a password".into()));
    }
    Ok(())
}

/// The element that has just begun, with everything in it.
fn whole(tag: Tag, reader: &mut Reader) -> Result<Element> {
    let depth = reader.depth();
    let mut open = vec![Element::of(tag)];
    while let Some(event) = reader.turn()? {
        match event {
            Event::Begin(tag) => open.push(Element::of(tag)),
            Event::Text(text) => {
                if let Some(parent) = open.last_mut() {
                    match parent.nodes.last_mut() {
                        Some(Node::Text(before)) => *before += &text,
                        _ => parent.nodes.push(Node::Text(text.into_owned())),
                    }
                }
            }
            Event::End(_) if reader.depth() < depth => break,
            Event::End(_) => {
                if let Some(done) = open.pop()
                    && let Some(parent) = open.last_mut()
                {
                    parent.nodes.push(Node::Element(done));
                }
            }
            Event::Comment(_) | Event::Instruction(_) => {}
        }
    }
    Ok(open.swap_remove(0))
}

/// What there is to say of a file.
#[derive(Default)]
struct Found {
    has_formulas: bool,
    has_pictures: bool,
    has_comments: bool,
    has_hidden: bool,
    has_colours: bool,
    has_frames: bool,
}

impl Found {
    fn tell(&self, book: &mut Book) {
        for (is_there, what) in [
            (self.has_formulas, "formulas are in it as their last values"),
            (self.has_pictures, "pictures and charts are not in it"),
            (self.has_comments, "the comments are not in it"),
            (self.has_hidden, "what was hidden in the workbook is in it like the rest"),
        ] {
            if is_there {
                book.lose(what);
            }
        }
        (book.has_colours, book.has_frames) = (self.has_colours, self.has_frames);
    }
}

/// The styles of the file by their names; those of the sheets come after the ones that all documents share.
#[derive(Default)]
struct Styles {
    cells: HashMap<String, Element>,
    tables: HashMap<String, Element>,
    columns: HashMap<String, Element>,
    numbers: HashMap<String, Element>,
    /// What every cell has before any other style.
    usual: Option<Element>,
}

impl Styles {
    fn take(&mut self, group: &Element) {
        for style in group.children() {
            let list = match (style.local(), style.get("family")) {
                ("default-style", Some("table-cell")) => {
                    self.usual = Some(style.clone());
                    continue;
                }
                ("style", Some("table-cell")) => &mut self.cells,
                ("style", Some("table")) => &mut self.tables,
                ("style", Some("table-column")) => &mut self.columns,
                (name, _) if name.ends_with("-style") => &mut self.numbers,
                _ => continue,
            };
            if let Some(name) = style.get("name") {
                list.insert(name.to_owned(), style.clone());
            }
        }
    }

    /// The style and those it is made of, the last of them first.
    fn chain(&self, name: &str) -> Vec<&Element> {
        /// A style can name itself as the one it is made of.
        const DEEPEST: usize = 30;
        let mut chain = Vec::new();
        let mut next = self.cells.get(name);
        while let Some(style) = next.filter(|_| chain.len() < DEEPEST) {
            chain.push(style);
            next = style.get("parent-style-name").and_then(|name| self.cells.get(name));
        }
        chain.extend(&self.usual);
        chain.reverse();
        chain
    }

    /// The name and size of the letters that most cells have.
    fn letters(&self, name: &str) -> Vec<String> {
        let mut letters = vec![String::new(); 2];
        for about in self.chain(name).iter().filter_map(|style| style.child("text-properties")) {
            for (told, place) in
                [about.get("font-name").or(about.get("font-family")), about.get("font-size")].iter().zip(&mut letters)
            {
                if let Some(told) = told {
                    *place = (*told).to_owned();
                }
            }
        }
        letters
    }
}

/// What a style says of its cells.
#[derive(Clone, Copy, Default)]
struct Known {
    look: Look,
    is_moment: bool,
    paint: u16,
    has_colours: bool,
    has_frames: bool,
}

fn paint_of(chain: &[&Element]) -> (Paint, bool) {
    let (mut paint, mut has_lines, mut is_side_told) = (Paint::default(), false, true);
    for style in chain {
        if let Some(about) = style.child("table-cell-properties") {
            if let Some(ground) = about.get("background-color") {
                paint.ground = paint::read(ground);
            }
            if let Some(source) = about.get("text-align-source") {
                is_side_told = source != "value-type";
            }
            let borders = || about.attributes.iter().filter(|(name, _)| name.contains(":border") && !name.contains("width"));
            if borders().next().is_some() {
                has_lines = borders().any(|(_, border)| !border.is_empty() && border != "none");
            }
        }
        if let Some(about) = style.child("text-properties") {
            let is_on = |name: &str, off: &str| about.get(name).map(|told| told != off);
            let is_bold =
                about.get("font-weight").map(|weight| weight == "bold" || weight.parse::<u32>().is_ok_and(|weight| weight > 500));
            paint.is_bold = is_bold.unwrap_or(paint.is_bold);
            paint.is_italic = is_on("font-style", "normal").unwrap_or(paint.is_italic);
            paint.is_underlined = is_on("text-underline-style", "none").unwrap_or(paint.is_underlined);
            paint.is_struck = is_on("text-line-through-style", "none").unwrap_or(paint.is_struck);
            if let Some(ink) = about.get("color") {
                paint.ink = paint::read(ink).filter(|&ink| ink != paint::BLACK);
            }
            if about.get("use-window-font-color") == Some("true") {
                paint.ink = None;
            }
        }
        if let Some(side) = style.child("paragraph-properties").and_then(|about| about.get("text-align")) {
            paint.side = match side {
                "start" | "left" => Align::Left,
                "center" => Align::Middle,
                "end" | "right" => Align::Right,
                "justify" => Align::Both,
                _ => Align::Usual,
            };
        }
    }
    paint.side = if is_side_told { paint.side } else { Align::Usual };
    (paint, has_lines)
}

struct Reading {
    styles: Styles,
    known: HashMap<String, Known>,
    /// Whether the file is still as we wrote it.
    is_ours: bool,
    found: Found,
    /// How many cells there are so far, and how many of them have a paint.
    held: usize,
    painted: usize,
}

fn count_of(element: &Element, name: &str) -> usize {
    element.get(name).and_then(|count| count.parse().ok()).unwrap_or(1).max(1)
}

/// A length such as `2.258cm` in points.
fn points(length: &str) -> Option<f32> {
    let split = length.find(|sign: char| sign.is_ascii_alphabetic())?;
    let factor = match &length[split..] {
        "pt" => 1.0,
        "in" => 72.0,
        "cm" => 72.0 / 2.54,
        "mm" => 72.0 / 25.4,
        "pc" => 12.0,
        "px" => 0.75,
        _ => return None,
    };
    length[..split].parse::<f32>().ok().map(|length| length * factor).filter(|length| (0.0..10_000.0).contains(length))
}

/// A row: what is in it, and how its cells look.
#[derive(Clone, Default)]
struct Row {
    cells: Vec<Cell>,
    paints: Vec<u16>,
}

/// Rows without a value that wait for one with a value below them.
#[derive(Default)]
struct Waiting {
    count: usize,
    painted: Vec<(usize, Vec<u16>)>,
}

impl Reading {
    fn known(&mut self, name: &str, book: &mut Book) -> Known {
        if let Some(known) = self.known.get(name) {
            return *known;
        }
        let chain = self.styles.chain(name);
        let (paint, has_lines) = paint_of(&chain);
        let number =
            chain.iter().rev().find_map(|style| style.get("data-style-name")).and_then(|name| self.styles.numbers.get(name));
        // Our own files say what the code was, where the style cannot say all of it.
        let told = number.and_then(|number| number.get("display-name")).filter(|_| self.is_ours).map(str::to_owned);
        let code = told.or_else(|| format::code_of(number?, &self.styles.numbers)).unwrap_or_default();
        let has_rules = chain.iter().any(|style| style.child("map").is_some());
        let known = Known {
            look: book.look(&code),
            is_moment: look::is_moment(&code),
            paint: book.painted(paint),
            has_colours: paint.ink.is_some() || paint.ground.is_some(),
            has_frames: has_lines || has_rules || self.styles.letters(name) != self.styles.letters("Default"),
        };
        self.known.insert(name.to_owned(), known);
        known
    }

    fn sheet(&mut self, tag: Tag, reader: &mut Reader, book: &mut Book, progress: Progress) -> Result<Sheet> {
        let depth = reader.depth();
        let mut sheet = Sheet { name: tag.get("name").unwrap_or_default().into_owned(), ..Sheet::default() };
        let about = tag
            .get("style-name")
            .and_then(|name| self.styles.tables.get(&*name))
            .and_then(|style| style.child("table-properties"));
        sheet.is_hidden = about.and_then(|about| about.get("display")) == Some("false");
        // Cells without a style of their own have that of their column.
        let mut columns: Vec<Option<Rc<str>>> = Vec::new();
        let mut waiting = Waiting::default();
        let (mut heads, mut count) = (0, 0);
        while let Some(event) = reader.turn()? {
            let tag = match event {
                Event::Begin(tag) => tag,
                Event::End(_) if reader.depth() < depth => break,
                Event::End(name) => {
                    heads -= usize::from(local(name) == "table-header-rows");
                    continue;
                }
                _ => continue,
            };
            match tag.local() {
                "table-column" => self.column(&whole(tag, reader)?, &mut columns, &mut sheet),
                "table-row" => {
                    let row = whole(tag, reader)?;
                    self.take_row(&row, heads > 0, &columns, &mut waiting, &mut sheet, book)?;
                    count += 1;
                    if count % PAUSE == 0 && progress(reader.done()).is_break() {
                        return Err(Error::Stopped);
                    }
                }
                "table-header-rows" => heads += 1,
                "table-columns" | "table-header-columns" | "table-column-group" | "table-row-group" | "table-rows" => {}
                "shapes" => {
                    self.found.has_pictures = true;
                    reader.skip()?;
                }
                "conditional-formats" => {
                    self.found.has_frames = true;
                    reader.skip()?;
                }
                _ => reader.skip()?,
            }
        }
        book.unpaint_links(&mut sheet);
        sheet.has_header = sheet.rows.len() > 1 && (sheet.has_header || !self.is_ours && guess::has_names(&sheet.rows));
        self.found.has_hidden |= sheet.has_hidden || sheet.is_hidden && !sheet.is_empty();
        Ok(sheet)
    }

    fn column(&self, column: &Element, columns: &mut Vec<Option<Rc<str>>>, sheet: &mut Sheet) {
        let is_hidden = column.get("visibility").is_some_and(|how| how != "visible");
        sheet.has_hidden |= is_hidden;
        let count = count_of(column, "number-columns-repeated").min(COLUMNS.saturating_sub(columns.len()));
        columns.extend(std::iter::repeat_n(column.get("default-cell-style-name").map(Rc::from), count));
        let style = column.get("style-name").and_then(|name| self.styles.columns.get(name));
        let width = style.and_then(|style| style.child("table-column-properties")).and_then(|about| about.get("column-width"));
        let width = width.and_then(points).filter(|_| !is_hidden).unwrap_or(0.0);
        sheet.widths.extend(std::iter::repeat_n(width, count));
    }

    fn take_row(
        &mut self,
        row: &Element,
        is_head: bool,
        columns: &[Option<Rc<str>>],
        waiting: &mut Waiting,
        sheet: &mut Sheet,
        book: &mut Book,
    ) -> Result<()> {
        let times = count_of(row, "number-rows-repeated");
        sheet.has_hidden |= row.get("visibility").is_some_and(|how| how != "visible");
        let top = sheet.rows.len().saturating_add(waiting.count);
        let Row { cells, paints } = self.row(row, top, columns, sheet, book)?;
        // Programs fill the sheet to its end with empty rows.
        if cells.is_empty() {
            if !paints.is_empty() && waiting.count < ROWS {
                waiting.painted.push((waiting.count, paints));
            }
            waiting.count = waiting.count.saturating_add(times);
            return Ok(());
        }
        if top.saturating_add(times) > ROWS {
            return damaged("a sheet has more rows than it can");
        }
        sheet.has_header |= is_head && top == 0;
        self.held += waiting.count + (cells.len() + 1).saturating_mul(times);
        check_size(self.held)?;
        let begin = sheet.rows.len();
        for (at, paints) in std::mem::take(&mut waiting.painted) {
            self.paint(sheet, begin + at, paints)?;
        }
        waiting.count = 0;
        sheet.rows.resize_with(top, Vec::new);
        sheet.rows.extend(std::iter::repeat_n(cells, times));
        if !paints.is_empty() {
            for at in top..top + times {
                self.paint(sheet, at, paints.clone())?;
            }
        }
        Ok(())
    }

    fn paint(&mut self, sheet: &mut Sheet, row: usize, paints: Vec<u16>) -> Result<()> {
        self.painted += paints.len();
        check_size(self.painted)?;
        sheet.paints.resize_with(sheet.paints.len().max(row + 1), Vec::new);
        sheet.paints[row] = paints;
        Ok(())
    }

    fn row(&mut self, row: &Element, top: usize, columns: &[Option<Rc<str>>], sheet: &mut Sheet, book: &mut Book) -> Result<Row> {
        /// Programs paint empty cells up to the end of the sheet.
        const FARTHEST: usize = 256;
        let mut out = Row::default();
        let mut at = 0;
        for cell in row.children().filter(|cell| cell.is("table-cell") || cell.is("covered-table-cell")) {
            let times = count_of(cell, "number-columns-repeated");
            let own = cell.get("style-name").or(row.get("default-cell-style-name"));
            let own = own.or(columns.get(at).and_then(Option::as_deref));
            let known = own.map(|name| self.known(name, book)).unwrap_or_default();
            let value = if cell.is("table-cell") { self.cell(cell, known, book) } else { Cell::Empty };
            let (across, down) = (count_of(cell, "number-columns-spanned"), count_of(cell, "number-rows-spanned"));
            if across.max(down) > 1 && at.saturating_add(across) <= COLUMNS && top.saturating_add(down) <= ROWS {
                sheet.joined.push(Area { top, left: at, bottom: top + down - 1, right: at + across - 1 });
            }
            let link = cell.find("a").and_then(|link| link.get("href"));
            if let Some(address) = link.filter(|address| !address.starts_with('#')) {
                sheet.links.insert((top, at), address.to_owned());
            }
            let is_empty = value.is_empty();
            if !is_empty {
                if at.saturating_add(times) > COLUMNS {
                    return damaged("a cell stands outside of the sheet");
                }
                out.cells.resize(at, Cell::Empty);
                out.cells.extend(std::iter::repeat_n(value, times));
                self.found.has_colours |= known.has_colours;
                self.found.has_frames |= known.has_frames;
            }
            if known.paint > 0 && at < COLUMNS {
                out.paints.resize(at, 0);
                out.paints.extend(std::iter::repeat_n(known.paint, if is_empty { times.min(FARTHEST) } else { times }));
            }
            at = at.saturating_add(times);
        }
        Ok(out)
    }

    fn cell(&mut self, cell: &Element, known: Known, book: &mut Book) -> Cell {
        self.found.has_formulas |= cell.get("formula").is_some();
        self.found.has_comments |= cell.child("annotation").is_some();
        self.found.has_pictures |= cell.children().any(|child| child.is("frame"));
        let look = known.look;
        let or = |own: &str, book: &mut Book| if look == Look::default() { book.look(own) } else { look };
        match cell.get("value-type").unwrap_or_default() {
            "float" | "percentage" | "currency" => {
                let Some(digits) = cell.get("value").filter(|value| value.parse::<f64>().is_ok_and(f64::is_finite)) else {
                    return text_of(cell);
                };
                match digits.parse::<f64>() {
                    // The day that only Excel knows stands there as its number.
                    Ok(value) if known.is_moment && self.is_ours && value >= 0.0 => Cell::Moment(value, look),
                    _ if self.is_ours => Cell::Number(digits.into(), look),
                    _ => Cell::Number(digits_of(digits).into(), look),
                }
            }
            "boolean" => cell.get("boolean-value").map_or(Cell::Empty, |value| Cell::Truth(value == "true", Case::Large)),
            "date" => match cell.get("date-value").and_then(|text| Some((text, moment_of(text)?))) {
                Some((text, value)) => {
                    let own = if text.contains('T') { "yyyy-mm-dd\\Thh:mm:ss" } else { "yyyy-mm-dd" };
                    Cell::Moment(value, or(own, book))
                }
                None => text_of(cell),
            },
            "time" => match cell.get("time-value").and_then(days_of) {
                Some(value) => Cell::Moment(value, or("hh:mm:ss", book)),
                None => text_of(cell),
            },
            "string" => match cell.get("string-value") {
                Some(told) if self.is_ours => guess::truth(told).unwrap_or_default(),
                Some(told) if cell.child("p").is_none() => Cell::Text(told.into()),
                _ if self.is_ours && cell.child("p").is_none() => Cell::Text("".into()),
                _ => text_of(cell),
            },
            _ => text_of(cell),
        }
    }
}

/// Programs show fifteen digits; what stands behind them comes from counting with ones and zeros. Without an exponent, as the
/// other readers have them.
fn digits_of(text: &str) -> String {
    let count = text.bytes().filter(u8::is_ascii_digit).count();
    match text.parse::<f64>() {
        Ok(number) if count > 15 || text.contains(['e', 'E']) => look::digits(format!("{number:.14e}").parse().unwrap_or(number)),
        _ => text.to_owned(),
    }
}

fn text_of(cell: &Element) -> Cell {
    let lines: Vec<String> = cell.children().filter(|child| child.is("p") || child.is("h")).map(line_of).collect();
    let text = lines.join("\n");
    if text.is_empty() { Cell::Empty } else { Cell::Text(text.into()) }
}

/// The text of a paragraph: room is written once, and more of it as an element that counts it.
fn line_of(element: &Element) -> String {
    let mut out = String::new();
    // Room at the beginning is not seen.
    collect(element, &mut out, &mut true);
    out
}

fn collect(element: &Element, out: &mut String, is_after_room: &mut bool) {
    const MOST: usize = 10_000;
    for node in &element.nodes {
        match node {
            Node::Text(text) => {
                for sign in text.chars() {
                    if !matches!(sign, ' ' | '\t' | '\n') {
                        out.push(sign);
                        *is_after_room = false;
                    } else if !*is_after_room {
                        out.push(' ');
                        *is_after_room = true;
                    }
                }
            }
            Node::Element(child) => match child.local() {
                "s" => {
                    out.extend(std::iter::repeat_n(' ', count_of(child, "c").min(MOST)));
                    *is_after_room = true;
                }
                "tab" => {
                    out.push('\t');
                    *is_after_room = true;
                }
                "line-break" => {
                    out.push('\n');
                    *is_after_room = true;
                }
                "annotation" | "note" => {}
                _ => collect(child, out, is_after_room),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::ops::ControlFlow;

    use super::*;
    use crate::zip::Writer;

    fn book(styles: &str, tables: &str) -> Book {
        let mut zip = Writer::new(Cursor::new(Vec::new()));
        let content = format!(
            "<office:document-content xmlns:office='o' xmlns:table='t' xmlns:text='x' xmlns:number='n' xmlns:style='s'><office:automatic-styles>{styles}\
             </office:automatic-styles><office:body><office:spreadsheet>{tables}</office:spreadsheet></office:body></office:document-content>"
        );
        zip.pack_all("content.xml", content.as_bytes()).unwrap();
        read(zip.finish().unwrap().into_inner(), &|_| ControlFlow::Continue(())).unwrap()
    }

    #[test]
    fn values_come_as_they_are_shown() {
        let styles = "<number:date-style style:name='N1'><number:day number:style='long'/><number:text>.</number:text><number:month number:style='long'/>\
             <number:text>.</number:text><number:year number:style='long'/></number:date-style>\
             <number:number-style style:name='N2'><number:number number:decimal-places='2' number:min-integer-digits='1' number:grouping='true'/></number:number-style>\
             <style:style style:name='c1' style:family='table-cell' style:data-style-name='N1'/>\
             <style:style style:name='c2' style:family='table-cell' style:data-style-name='N2'/>";
        let cell = |kind: &str, more: &str, text: &str| {
            format!("<table:table-cell office:value-type='{kind}' {more}><text:p>{text}</text:p></table:table-cell>")
        };
        let rows = [
            cell("string", "", "Işık"),
            cell("string", "", "00420"),
            cell("float", "table:style-name='c2' office:value='1234.5'", "1.234,50"),
            cell("date", "table:style-name='c1' office:date-value='2024-03-05'", "05.03.2024"),
            cell("boolean", "office:boolean-value='true'", "DOĞRU"),
            cell("string", "table:number-columns-repeated='2'", " 北<text:s text:c='2'/>\n京"),
            cell("float", "office:value='0.30000000000000004'", "0,3"),
        ]
        .concat();
        let table = format!(
            "<table:table table:name='Yaz'><table:table-column/><table:table-row table:number-rows-repeated='2'>{rows}</table:table-row>\
             <table:table-row table:number-rows-repeated='1048574'><table:table-cell table:number-columns-repeated='16384'/></table:table-row></table:table>"
        );
        let book = book(styles, &table);
        let sheet = &book.sheets[0];
        let shown: Vec<_> = sheet.rows[1].iter().map(|cell| book.shown(cell).into_owned()).collect();
        assert_eq!(shown, ["Işık", "00420", "1,234.50", "05.03.2024", "TRUE", "北  京", "北  京", "0.3"]);
        assert_eq!((sheet.name.as_str(), sheet.rows.len()), ("Yaz", 2));
        assert!(book.losses.is_empty());
    }

    #[test]
    fn joined_cells_and_far_ones_keep_their_place() {
        let book = book(
            "",
            "<table:table table:name='a'><table:table-row table:number-rows-repeated='3'><table:table-cell/></table:table-row><table:table-row>\
             <table:table-cell table:number-columns-spanned='2' table:number-rows-spanned='1' office:value-type='float' office:value='7'/>\
             <table:covered-table-cell/><table:table-cell office:value-type='time' office:time-value='PT12H00M00S'/></table:table-row></table:table>",
        );
        let sheet = &book.sheets[0];
        assert_eq!(sheet.joined, [Area { top: 3, left: 0, bottom: 3, right: 1 }]);
        assert_eq!(book.shown(&sheet.rows[3][2]), "12:00:00");
        assert_eq!(sheet.rows.len(), 4);
    }

    #[test]
    fn looks_come_from_the_style_and_those_it_is_made_of() {
        let style = |name: &str, more: &str, inner: &str| {
            format!("<style:style style:name='{name}' style:family='table-cell' {more}>{inner}</style:style>")
        };
        let styles = [
            style("Default", "", "<style:text-properties fo:font-size='10pt'/>"),
            style("a", "style:parent-style-name='Default'", "<style:table-cell-properties fo:background-color='#ffee00'/><style:text-properties fo:color='#ff0000' fo:font-weight='bold'/>"),
            style("b", "style:parent-style-name='a'", "<style:table-cell-properties fo:background-color='transparent'/><style:paragraph-properties fo:text-align='end'/>"),
            style("c", "style:parent-style-name='c'", "<style:table-cell-properties fo:border='0.75pt solid #000000'/>"),
            "<style:style style:name='w' style:family='table-column'><style:table-column-properties style:column-width='2.54cm'/></style:style>".to_owned(),
        ]
        .concat();
        let cell = |style: &str| {
            format!(
                "<table:table-cell table:style-name='{style}' office:value-type='string'><text:p>x</text:p></table:table-cell>"
            )
        };
        let row = |inner: String| format!("<table:table-row>{inner}</table:table-row>");
        let table = |inner: String| {
            format!(
                "<table:table table:name='a'><table:table-column table:style-name='w' table:default-cell-style-name='a' table:number-columns-repeated='16384'/>{inner}</table:table>"
            )
        };
        let bare = "<table:table-cell office:value-type='string'><text:p>x</text:p></table:table-cell>";
        let some = book(
            &styles,
            &table(row(cell("b") + bare + "<table:table-cell table:number-columns-repeated='16382'/>") + &row(cell("b"))),
        );
        let sheet = &some.sheets[0];
        let paint = |column: usize| some.paints[usize::from(sheet.paint(0, column))];
        assert_eq!(paint(0), Paint { is_bold: true, ink: Some([255, 0, 0]), side: Align::Right, ..Paint::default() });
        assert_eq!(paint(1).ground, Some([255, 238, 0]));
        assert_eq!((sheet.widths[0].round(), some.has_colours, some.has_frames), (72.0, true, false));
        assert!(book(&styles, &table(row(cell("c")))).has_frames);
    }

    #[test]
    fn a_small_file_that_wants_much_room_is_refused() {
        let row = "<table:table-row table:number-rows-repeated='1000000'><table:table-cell table:number-columns-repeated='16384' \
             office:value-type='float' office:value='1'/></table:table-row>";
        let mut zip = Writer::new(Cursor::new(Vec::new()));
        let content = format!(
            "<o:document-content xmlns:o='o' xmlns:table='t' xmlns:office='o'><o:body><o:spreadsheet><table:table>{row}</table:table></o:spreadsheet></o:body></o:document-content>"
        );
        zip.pack_all("content.xml", content.as_bytes()).unwrap();
        assert!(read(zip.finish().unwrap().into_inner(), &|_| ControlFlow::Continue(())).is_err());
    }
}
