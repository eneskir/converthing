//! Writes a workbook of OpenDocument: every value as what it is, shown as it was, and wide enough to be read.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::io::{Seek, Write};

use super::super::paint::{self, Paint};
use super::super::pieces::{self, COLUMNS, Piece, ROWS, counted, hidden, is_like_a_number, is_truth, widths};
use super::super::{Area, Book, Cell, Look, is_right_to_left, look};
use super::format::{self, Sort};
use super::{OURS, days_of, moment_of};
use crate::error::{Error, Result};
use crate::writing::{Align, spaced};
use crate::xml::{Element, escaped, quoted};
use crate::zip::{Packer, Writer};

const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";
const TYPE: &str = "application/vnd.oasis.opendocument.spreadsheet";
const NAMES: &str = "xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" \
xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" \
xmlns:number=\"urn:oasis:names:tc:opendocument:xmlns:datastyle:1.0\" xmlns:fo=\"urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0\" \
xmlns:svg=\"urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" \
xmlns:config=\"urn:oasis:names:tc:opendocument:xmlns:config:1.0\" xmlns:ooo=\"http://openoffice.org/2004/office\" \
xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:meta=\"urn:oasis:names:tc:opendocument:xmlns:meta:1.0\" office:version=\"1.3\"";
/// Longer names are cut: no program shows them.
const LONGEST_NAME: usize = 200;

/// How a cell looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Style {
    look: Look,
    is_text: bool,
    paint: Paint,
    is_link: bool,
    has_lines: bool,
}

/// The styles that the cells of a book need, in the order in which these come.
#[derive(Default)]
struct Styles {
    numbers: HashMap<Style, usize>,
    in_order: Vec<Style>,
    /// What the numbers with a look are.
    sorts: HashMap<Look, Sort>,
}

impl Styles {
    fn of(book: &Book, pieces: &[Piece]) -> Self {
        let mut styles = Self::default();
        styles.numbers.insert(Style::default(), 0);
        for piece in pieces {
            for (_, row) in piece.numbered() {
                for column in 0..piece.sheet.length(row) {
                    let style = style_of(book, piece, row, column);
                    if !styles.numbers.contains_key(&style) {
                        styles.in_order.push(style);
                        styles.numbers.insert(style, styles.in_order.len());
                    }
                }
            }
        }
        styles
    }

    /// The attribute that names the style; cells without anything of their own have none.
    fn named(&self, style: &Style) -> String {
        match self.numbers.get(style) {
            Some(number) if *number > 0 => format!(" table:style-name=\"ce{number}\""),
            _ => String::new(),
        }
    }

    fn write(&mut self, book: &Book, out: &mut String) {
        let mut codes = String::new();
        let mut cells = String::new();
        let mut has_text = false;
        for (number, style) in (1..).zip(&self.in_order) {
            let mut data = String::new();
            if style.is_text {
                has_text = true;
                data = " style:data-style-name=\"NT\"".to_owned();
            } else if style.look != Look::default() {
                let name = format!("N{}", style.look.0);
                if !self.sorts.contains_key(&style.look)
                    && let Some((styles, sort)) = number_styles(book.code(style.look), &name)
                {
                    codes += &styles;
                    self.sorts.insert(style.look, sort);
                }
                if self.sorts.contains_key(&style.look) {
                    data = format!(" style:data-style-name=\"{name}\"");
                }
            }
            let _ = write!(
                cells,
                "<style:style style:name=\"ce{number}\" style:family=\"table-cell\" style:parent-style-name=\"Default\"{data}>{}</style:style>",
                painted(style)
            );
        }
        if has_text {
            codes += "<number:text-style style:name=\"NT\"><number:text-content/></number:text-style>";
        }
        *out += &codes;
        *out += &cells;
    }
}

/// The styles for a code. What they cannot say of it stands beside them, for the way back.
fn number_styles(code: &str, name: &str) -> Option<(String, Sort)> {
    let (styles, sort) = format::styles(code, name)?;
    let all = Element::read(&format!("<a>{styles}</a>")).ok()?;
    let all: HashMap<String, Element> =
        all.children().filter_map(|style| Some((style.get("name")?.to_owned(), style.clone()))).collect();
    if format::code_of(all.get(name)?, &all).as_deref() == Some(code) {
        return Some((styles, sort));
    }
    let own = format!("style:name=\"{name}\"");
    Some((styles.replace(&own, &format!("{own} style:display-name=\"{}\"", quoted(code))), sort))
}

fn painted(style: &Style) -> String {
    let Paint { is_bold, is_italic, is_underlined, is_struck, ground, side, .. } = style.paint;
    let mut out = String::new();
    let mut cell = String::new();
    if let Some(ground) = ground {
        let _ = write!(cell, " fo:background-color=\"{}\"", paint::written(ground));
    }
    if style.has_lines {
        cell += " fo:wrap-option=\"wrap\" style:vertical-align=\"top\"";
    }
    let side = match side {
        Align::Usual => None,
        Align::Left => Some("start"),
        Align::Middle => Some("center"),
        Align::Right => Some("end"),
        Align::Both => Some("justify"),
    };
    if side.is_some() {
        cell += " style:text-align-source=\"fix\"";
    }
    if !cell.is_empty() {
        let _ = write!(out, "<style:table-cell-properties{cell}/>");
    }
    if let Some(side) = side {
        let _ = write!(out, "<style:paragraph-properties fo:text-align=\"{side}\"/>");
    }
    let mut letters = String::new();
    if let Some(ink) = style.paint.told_ink().or(style.is_link.then_some(paint::LINK)) {
        let _ = write!(letters, " fo:color=\"{}\"", paint::written(ink));
    }
    for (is_there, says) in [
        (is_bold, " fo:font-weight=\"bold\""),
        (is_italic, " fo:font-style=\"italic\""),
        (
            is_underlined || style.is_link,
            " style:text-underline-style=\"solid\" style:text-underline-width=\"auto\" style:text-underline-color=\"font-color\"",
        ),
        (is_struck, " style:text-line-through-style=\"solid\" style:text-line-through-type=\"single\""),
    ] {
        letters += if is_there { says } else { "" };
    }
    if !letters.is_empty() {
        let _ = write!(out, "<style:text-properties{letters}/>");
    }
    out
}

fn style_of(book: &Book, piece: &Piece, row: usize, column: usize) -> Style {
    let sheet = piece.sheet;
    let cell = sheet.rows[row].get(column).unwrap_or(&Cell::Empty);
    // The style for its number brings the colour that belongs to it.
    let ink = book.paints[usize::from(sheet.paint(row, column))].ink;
    let text = text_of(book, cell);
    Style {
        look: if let (Cell::Number(_, look) | Cell::Moment(_, look), None) = (cell, &text) { *look } else { Look::default() },
        is_text: text.as_deref().is_some_and(is_like_a_number),
        paint: Paint { ink, ..book.paint_of(sheet, row, column) },
        is_link: has_link(piece, row, column),
        has_lines: text.is_some_and(|text| text.contains('\n')),
    }
}

fn has_link(piece: &Piece, row: usize, column: usize) -> bool {
    !piece.sheet.links.is_empty() && piece.sheet.links.contains_key(&(row, column))
}

/// What the cell says, if it is text: numbers with more digits than programs count with are text as well.
fn text_of<'a>(book: &Book, cell: &'a Cell) -> Option<Cow<'a, str>> {
    match cell {
        Cell::Text(text) => Some(Cow::Borrowed(text)),
        Cell::Number(digits, _) if counted(digits).is_none() => Some(Cow::Borrowed(digits)),
        Cell::Truth(..) if !is_truth(book, cell) => Some(cell.bare()),
        _ => None,
    }
}

/// `name` is that of a sheet without one. Returns what did not fit.
pub fn write(book: &Book, name: &str, out: impl Write + Seek) -> Result<Vec<String>> {
    if book.sheets.iter().any(|sheet| sheet.width() > COLUMNS) {
        return Err(Error::Unsupported("tables of more than 16,384 columns".into()));
    }
    let pieces = pieces::pieces(book, name, LONGEST_NAME);
    let hidden = hidden(&pieces);
    let mut zip = Writer::new(out);
    // Programs look for this at the very beginning, unpacked.
    zip.store("mimetype", TYPE.as_bytes())?;
    let mut styles = Styles::of(book, &pieces);
    let mut automatic = String::new();
    styles.write(book, &mut automatic);
    let columns: Vec<Vec<String>> = pieces.iter().map(|piece| lengths(&widths(book, piece))).collect();
    let mut all: Vec<&String> = columns.iter().flatten().collect();
    all.sort_unstable();
    all.dedup();
    for (number, width) in (1..).zip(&all) {
        let _ = write!(
            automatic,
            "<style:style style:name=\"co{number}\" style:family=\"table-column\"><style:table-column-properties style:column-width=\"{width}\"/></style:style>"
        );
    }
    let column = |width: &String| all.binary_search(&width).map_or(1, |at| at + 1);
    automatic += "<style:style style:name=\"ro1\" style:family=\"table-row\"><style:table-row-properties style:use-optimal-row-height=\"true\"/></style:style>";
    for (number, (piece, is_hidden)) in (1..).zip(pieces.iter().zip(&hidden)) {
        let mode = if is_right_to_left(piece.sheet) { "rl-tb" } else { "lr-tb" };
        let _ = write!(
            automatic,
            "<style:style style:name=\"ta{number}\" style:family=\"table\" style:master-page-name=\"Default\">\
             <style:table-properties table:display=\"{}\" style:writing-mode=\"{mode}\"/></style:style>",
            !is_hidden
        );
    }
    zip.pack("content.xml", |out| {
        write!(
            out,
            "{HEAD}<office:document-content {NAMES}><office:automatic-styles>{automatic}</office:automatic-styles><office:body><office:spreadsheet>"
        )?;
        let mut sheets = Sheets { book, styles: &styles, out };
        for (number, (piece, columns)) in (1..).zip(pieces.iter().zip(&columns)) {
            let widths: Vec<usize> = columns.iter().map(&column).collect();
            sheets.sheet(piece, number, &widths)?;
        }
        Ok(write!(sheets.out, "</office:spreadsheet></office:body></office:document-content>")?)
    })?;
    zip.pack_all("styles.xml", usual_styles().as_bytes())?;
    let about = format!(
        "{HEAD}<office:document-meta {NAMES}><office:meta><meta:generator>{OURS}</meta:generator><dc:title>{}</dc:title>\
         <meta:user-defined meta:name=\"{OURS}\" meta:value-type=\"string\">{}</meta:user-defined></office:meta></office:document-meta>",
        escaped(name),
        escaped(&pieces::note(book))
    );
    zip.pack_all("meta.xml", about.as_bytes())?;
    zip.pack_all("settings.xml", settings(&pieces, &hidden).as_bytes())?;
    let mut list = format!(
        "{HEAD}<manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\" manifest:version=\"1.3\">\
         <manifest:file-entry manifest:full-path=\"/\" manifest:version=\"1.3\" manifest:media-type=\"{TYPE}\"/>"
    );
    for name in ["content.xml", "styles.xml", "meta.xml", "settings.xml"] {
        let _ = write!(list, "<manifest:file-entry manifest:full-path=\"{name}\" manifest:media-type=\"text/xml\"/>");
    }
    zip.pack_all("META-INF/manifest.xml", (list + "</manifest:manifest>").as_bytes())?;
    zip.finish()?;
    let is_cut = pieces.len() > book.sheets.len();
    Ok(is_cut.then(|| "it has more rows than a sheet can hold, so they go on in the next sheet".to_owned()).into_iter().collect())
}

fn lengths(widths: &[f64]) -> Vec<String> {
    widths.iter().map(|width| format!("{:.4}in", width / 72.0)).collect()
}

fn usual_styles() -> String {
    format!(
        "{HEAD}<office:document-styles {NAMES}><office:font-face-decls><style:font-face style:name=\"Calibri\" svg:font-family=\"Calibri\"/></office:font-face-decls>\
         <office:styles><style:default-style style:family=\"table-cell\"><style:text-properties style:font-name=\"Calibri\" fo:font-size=\"11pt\"/></style:default-style>\
         <style:style style:name=\"Default\" style:family=\"table-cell\"/></office:styles>\
         <office:automatic-styles><style:page-layout style:name=\"Page\"><style:page-layout-properties fo:page-width=\"210mm\" fo:page-height=\"297mm\" \
         fo:margin-top=\"0.75in\" fo:margin-bottom=\"0.75in\" fo:margin-left=\"0.7in\" fo:margin-right=\"0.7in\"/></style:page-layout></office:automatic-styles>\
         <office:master-styles><style:master-page style:name=\"Default\" style:page-layout-name=\"Page\"/></office:master-styles></office:document-styles>"
    )
}

/// Which sheet is seen first, and the names of the columns that stay in sight.
fn settings(pieces: &[Piece], hidden: &[bool]) -> String {
    let item = |name: &str, kind: &str, value: &str| {
        format!("<config:config-item config:name=\"{name}\" config:type=\"{kind}\">{}</config:config-item>", escaped(value))
    };
    let first = pieces.iter().zip(hidden).find(|(_, is_hidden)| !**is_hidden).map_or("", |(piece, _)| &piece.name);
    let sheets: String = pieces
        .iter()
        .filter(|piece| piece.has_name_row())
        .map(|piece| {
            format!(
                "<config:config-item-map-entry config:name=\"{}\">{}{}{}{}{}</config:config-item-map-entry>",
                quoted(&piece.name),
                // 2 is a part that stays where it is, and the lower one is where somebody goes on.
                item("VerticalSplitMode", "short", "2"),
                item("VerticalSplitPosition", "int", "1"),
                item("ActiveSplitRange", "short", "2"),
                item("PositionTop", "int", "0"),
                item("PositionBottom", "int", "1"),
            )
        })
        .collect();
    let sheets = if sheets.is_empty() {
        sheets
    } else {
        format!("<config:config-item-map-named config:name=\"Tables\">{sheets}</config:config-item-map-named>")
    };
    format!(
        "{HEAD}<office:document-settings {NAMES}><office:settings><config:config-item-set config:name=\"ooo:view-settings\">\
         <config:config-item-map-indexed config:name=\"Views\"><config:config-item-map-entry>{}{sheets}{}</config:config-item-map-entry>\
         </config:config-item-map-indexed></config:config-item-set></office:settings></office:document-settings>",
        item("ViewId", "string", "view1"),
        item("ActiveTable", "string", first)
    )
}

/// The areas of a sheet that do not lie over each other, by the row and column they begin with.
fn areas(piece: &Piece) -> BTreeMap<(usize, usize), Area> {
    /// All rows of all areas together: more are made to keep programs busy.
    const MOST: usize = 20_000_000;
    let mut held = 0;
    let known = piece.sheet.joined.iter().filter(|area| piece.is_whole() && (area.top, area.left) != (area.bottom, area.right));
    let known = known.take_while(|area| {
        held += area.bottom - area.top + 1;
        held < MOST
    });
    known.map(|area| ((area.top, area.left), *area)).collect()
}

struct Sheets<'a, 'b, W: Write> {
    book: &'a Book,
    styles: &'a Styles,
    out: &'a mut Packer<'b, W>,
}

impl<W: Write> Sheets<'_, '_, W> {
    fn sheet(&mut self, piece: &Piece, number: usize, widths: &[usize]) -> Result<()> {
        write!(self.out, "<table:table table:name=\"{}\" table:style-name=\"ta{number}\">", quoted(&piece.name))?;
        let areas = areas(piece);
        let reach = areas.values().map(|area| area.right + 1).max().unwrap_or(0).max(1);
        for same in widths.chunk_by(|one, other| one == other) {
            write!(self.out, "<table:table-column table:style-name=\"co{}\"{}/>", same[0], times("columns", same.len()))?;
        }
        if reach > widths.len() {
            write!(self.out, "<table:table-column{}/>", times("columns", reach - widths.len()))?;
        }
        let mut active: Vec<Area> = Vec::new();
        let mut empty = 0;
        let mut count = 0;
        for (at, row) in piece.numbered() {
            let spans = spans(row, &areas, &mut active);
            count = at + 1;
            if spans.is_empty() && piece.sheet.length(row) == 0 {
                empty += 1;
                continue;
            }
            self.empty_rows(std::mem::take(&mut empty))?;
            let is_head = at == 0 && piece.has_name_row();
            write!(self.out, "{}", if is_head { "<table:table-header-rows>" } else { "" })?;
            self.row(piece, row, &spans)?;
            write!(self.out, "{}", if is_head { "</table:table-header-rows>" } else { "" })?;
        }
        // Areas can reach below the last row with a value.
        let last = areas.values().map(|area| area.bottom + 1).max().unwrap_or(0).min(ROWS);
        self.empty_rows(empty + usize::from(count == 0 && last == 0))?;
        for row in count..last {
            let spans = spans(row, &areas, &mut active);
            self.row(piece, row, &spans)?;
        }
        Ok(write!(self.out, "</table:table>")?)
    }

    fn empty_rows(&mut self, count: usize) -> Result<()> {
        if count > 0 {
            write!(
                self.out,
                "<table:table-row table:style-name=\"ro1\"{}><table:table-cell/></table:table-row>",
                times("rows", count)
            )?;
        }
        Ok(())
    }

    fn row(&mut self, piece: &Piece, row: usize, spans: &[(Area, bool)]) -> Result<()> {
        write!(self.out, "<table:table-row table:style-name=\"ro1\">")?;
        let length = if row < piece.sheet.rows.len() { piece.sheet.length(row) } else { 0 };
        let mut at = 0;
        for (area, is_begin) in spans {
            self.cells(piece, row, at..area.left)?;
            let across = area.right - area.left + 1;
            if *is_begin {
                let down = area.bottom - area.top + 1;
                let more = format!(" table:number-columns-spanned=\"{across}\" table:number-rows-spanned=\"{down}\"");
                self.cell(piece, row, area.left, &more)?;
            }
            let covered = across - usize::from(*is_begin);
            if covered > 0 {
                write!(self.out, "<table:covered-table-cell{}/>", times("columns", covered))?;
            }
            at = area.right + 1;
        }
        self.cells(piece, row, at..length.max(at))?;
        if at == 0 && length == 0 {
            write!(self.out, "<table:table-cell/>")?;
        }
        Ok(write!(self.out, "</table:table-row>")?)
    }

    /// Cells that belong to no area; empty ones that look the same are written once.
    fn cells(&mut self, piece: &Piece, row: usize, columns: std::ops::Range<usize>) -> Result<()> {
        let sheet = piece.sheet;
        let cells = sheet.rows.get(row).map_or(&[][..], Vec::as_slice);
        let is_empty = |column: usize| cells.get(column).is_none_or(Cell::is_empty) && !has_link(piece, row, column);
        let mut at = columns.start;
        while at < columns.end {
            if !is_empty(at) {
                self.cell(piece, row, at, "")?;
                at += 1;
                continue;
            }
            let paint = sheet.paint(row, at);
            let end =
                (at + 1..columns.end).find(|&next| !is_empty(next) || sheet.paint(row, next) != paint).unwrap_or(columns.end);
            self.cell(piece, row, at, &times("columns", end - at))?;
            at = end;
        }
        Ok(())
    }

    /// `more` are the attributes that its place gives the cell.
    fn cell(&mut self, piece: &Piece, row: usize, column: usize, more: &str) -> Result<()> {
        let book = self.book;
        let is_there = row < piece.sheet.rows.len();
        let cell = piece.sheet.rows.get(row).and_then(|cells| cells.get(column)).unwrap_or(&Cell::Empty);
        let style = if is_there { style_of(book, piece, row, column) } else { Style::default() };
        write!(self.out, "<table:table-cell{}{more}", self.styles.named(&style))?;
        if cell.is_empty() {
            return Ok(write!(self.out, "/>")?);
        }
        let sort = self.styles.sorts.get(&style.look).unwrap_or(&Sort::Number);
        let shown = match (text_of(book, cell), cell) {
            (Some(text), _) => {
                write!(self.out, " office:value-type=\"string\"")?;
                if matches!(cell, Cell::Truth(..)) {
                    write!(self.out, " office:string-value=\"{text}\"")?;
                }
                text
            }
            (None, cell) => {
                write!(self.out, "{}", value(cell, sort))?;
                book.shown(cell)
            }
        };
        if shown.is_empty() {
            return Ok(write!(self.out, "/>")?);
        }
        write!(self.out, ">")?;
        let link = if style.is_link { piece.sheet.links.get(&(row, column)) } else { None };
        for line in shown.split('\n') {
            let line = spaced(line);
            match link {
                Some(address) => {
                    write!(
                        self.out,
                        "<text:p><text:a xlink:type=\"simple\" xlink:href=\"{}\">{line}</text:a></text:p>",
                        quoted(address)
                    )?;
                }
                None => write!(self.out, "<text:p>{line}</text:p>")?,
            }
        }
        Ok(write!(self.out, "</table:table-cell>")?)
    }
}

/// How often something stands there, where that is more than once.
fn times(what: &str, count: usize) -> String {
    if count > 1 { format!(" table:number-{what}-repeated=\"{count}\"") } else { String::new() }
}

/// The areas that this row has a part of, from left to right, and whether they begin in it.
fn spans(row: usize, areas: &BTreeMap<(usize, usize), Area>, active: &mut Vec<Area>) -> Vec<(Area, bool)> {
    active.retain(|area| area.bottom >= row);
    let mut spans: Vec<(Area, bool)> = active.iter().map(|area| (*area, false)).collect();
    for area in areas.range((row, 0)..(row + 1, 0)).map(|(_, area)| *area) {
        if spans.iter().all(|(other, _)| area.right < other.left || area.left > other.right) {
            spans.push((area, true));
            active.push(area);
        }
    }
    spans.sort_unstable_by_key(|(area, _)| area.left);
    spans
}

/// The attributes that tell the value of a number, a moment, or what is true or false.
fn value(cell: &Cell, sort: &Sort) -> String {
    match cell {
        Cell::Number(digits, _) => match sort {
            Sort::Percent => format!(" office:value-type=\"percentage\" office:value=\"{digits}\""),
            Sort::Money(name) => {
                let name = name.as_ref().map(|name| format!(" office:currency=\"{name}\"")).unwrap_or_default();
                format!(" office:value-type=\"currency\"{name} office:value=\"{digits}\"")
            }
            _ => format!(" office:value-type=\"float\" office:value=\"{digits}\""),
        },
        Cell::Moment(value, _) if (0.0..1.0).contains(value) || *sort == Sort::Elapsed && *value >= 0.0 => {
            format!(" office:value-type=\"time\" office:time-value=\"{}\"", time(*value))
        }
        // Only Excel has a 29 February 1900.
        Cell::Moment(value, _) if !(1.0..60.0).contains(value) && *value < 61.0 => {
            format!(" office:value-type=\"float\" office:value=\"{value}\"")
        }
        Cell::Moment(value, _) => format!(" office:value-type=\"date\" office:date-value=\"{}\"", date(*value)),
        Cell::Truth(is, _) => format!(" office:value-type=\"boolean\" office:boolean-value=\"{is}\""),
        Cell::Empty | Cell::Text(_) => String::new(),
    }
}

/// How many digits behind the seconds are tried, until the text means the very same moment.
const FINER: [usize; 4] = [0, 3, 6, 9];

/// The shortest text that means the very same moment, or the finest one.
fn exact(value: f64, read: fn(&str) -> Option<f64>, written: impl Fn(usize) -> String) -> String {
    let texts = FINER.map(written);
    texts.iter().find(|text| read(text) == Some(value)).unwrap_or(&texts[FINER.len() - 1]).clone()
}

fn date(value: f64) -> String {
    let day = look::iso(value.floor());
    let rest = value - value.floor();
    if rest == 0.0 {
        return day;
    }
    exact(value, moment_of, |places| format!("{day}T{}", clock(rest * 86_400.0, places, [":", ":", ""])))
}

fn time(value: f64) -> String {
    exact(value, days_of, |places| format!("PT{}", clock(value * 86_400.0, places, ["H", "M", "S"])))
}

/// Hours, minutes and seconds, with what stands behind each of them.
fn clock(seconds: f64, places: usize, behind: [&str; 3]) -> String {
    let scale = 10_f64.powi(places as i32);
    let all = (seconds * scale).round() as u64;
    let (whole, part) = (all / scale as u64, all % scale as u64);
    let part = if places > 0 { format!(".{part:0places$}") } else { String::new() };
    format!("{:02}{}{:02}{}{:02}{part}{}", whole / 3600, behind[0], whole / 60 % 60, behind[1], whole % 60, behind[2])
}
