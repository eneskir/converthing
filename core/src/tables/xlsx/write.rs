//! Writes an Excel workbook: every value as what it is, shown as it was, and wide enough to be read.

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{Seek, Write};
use std::rc::Rc;

use super::super::paint::{self, Colour, Paint};
use super::super::pieces::{self, COLUMNS, DIGIT, Piece, counted, hidden, is_like_a_number, is_truth, widths};
use super::super::{Area, Book, Cell, Look, is_right_to_left};
use crate::error::{Error, Result};
use crate::parts::{self, HEAD, TIES};
use crate::writing::Align;
use crate::xml::{escaped, is_allowed, quoted};
use crate::zip::{Packer, Writer};

const MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
/// Excel takes no longer text into a cell, counted in UTF-16.
const LONGEST: usize = 32_767;
const LONGEST_NAME: usize = 31;
/// Excel takes no more of them on a sheet.
const MOST_LINKS: usize = 65_530;

/// How a cell looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Style {
    look: Look,
    is_text: bool,
    font: Font,
    ground: Option<Colour>,
    side: Option<&'static str>,
    has_lines: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
struct Font {
    is_bold: bool,
    is_italic: bool,
    is_struck: bool,
    is_underlined: bool,
    ink: Option<Colour>,
}

impl Style {
    fn of(paint: Paint, is_link: bool) -> Self {
        let font = Font {
            is_bold: paint.is_bold,
            is_italic: paint.is_italic,
            is_struck: paint.is_struck,
            is_underlined: paint.is_underlined || is_link,
            ink: paint.ink.or(is_link.then_some(paint::LINK)),
        };
        let side = match paint.side {
            Align::Usual => None,
            Align::Left => Some("left"),
            Align::Middle => Some("center"),
            Align::Right => Some("right"),
            Align::Both => Some("justify"),
        };
        Self { font, ground: paint.ground, side, ..Self::default() }
    }
}

#[derive(Default)]
struct Shared {
    strings: HashMap<Rc<str>, usize>,
    in_order: Vec<Rc<str>>,
    /// How often they are used.
    uses: usize,
    styles: HashMap<Style, usize>,
    styles_in_order: Vec<Style>,
    is_cut: bool,
}

impl Shared {
    fn string(&mut self, text: &Rc<str>) -> usize {
        self.uses += 1;
        if let Some(&at) = self.strings.get(text) {
            return at;
        }
        self.in_order.push(text.clone());
        self.strings.insert(text.clone(), self.in_order.len() - 1);
        self.in_order.len() - 1
    }

    fn style(&mut self, style: Style) -> usize {
        *self.styles.entry(style).or_insert_with(|| {
            self.styles_in_order.push(style);
            self.styles_in_order.len() - 1
        })
    }
}

/// `name` is that of a sheet without one. Returns what did not fit.
pub fn write(book: &Book, name: &str, out: impl Write + Seek) -> Result<Vec<String>> {
    if book.sheets.iter().any(|sheet| sheet.width() > COLUMNS) {
        return Err(Error::Unsupported("tables of more than 16,384 columns".into()));
    }
    let pieces = pieces::pieces(book, name, LONGEST_NAME);
    let mut zip = Writer::new(out);
    zip.pack_all("[Content_Types].xml", content_types(pieces.len()).as_bytes())?;
    let properties = [
        (1, "officeDocument", "xl/workbook.xml"),
        (2, "core-properties", "docProps/core.xml"),
        (3, "extended-properties", "docProps/app.xml"),
    ];
    zip.pack_all(
        "_rels/.rels",
        parts::ties_of(properties.into_iter().chain([(4, "custom-properties", "docProps/custom.xml")])).as_bytes(),
    )?;
    zip.pack_all("docProps/core.xml", parts::core_properties(name, "", "").as_bytes())?;
    zip.pack_all("docProps/app.xml", parts::APP.as_bytes())?;
    zip.pack_all("docProps/custom.xml", parts::note_properties(&pieces::note(book)).as_bytes())?;
    zip.pack_all("xl/workbook.xml", workbook(&pieces).as_bytes())?;
    let names: Vec<_> = (1..=pieces.len()).map(|number| format!("worksheets/sheet{number}.xml")).collect();
    let sheets = names.iter().enumerate().map(|(at, name)| (at + 1, "worksheet", name.as_str()));
    let rest = [(names.len() + 1, "styles", "styles.xml"), (names.len() + 2, "sharedStrings", "sharedStrings.xml")];
    zip.pack_all("xl/_rels/workbook.xml.rels", parts::ties_of(sheets.chain(rest)).as_bytes())?;
    let mut shared = Shared::default();
    shared.style(Style::default());
    for (number, piece) in (1..).zip(&pieces) {
        let links = links(piece);
        zip.pack(&format!("xl/worksheets/sheet{number}.xml"), |out| {
            write_sheet(book, piece, &links, number == 1, &mut shared, out)
        })?;
        if !links.is_empty() {
            let ties = links.iter().enumerate().map(|(at, (_, target))| (at + 1, "hyperlink", *target));
            zip.pack_all(&format!("xl/worksheets/_rels/sheet{number}.xml.rels"), parts::ties_of(ties).as_bytes())?;
        }
    }
    zip.pack("xl/sharedStrings.xml", |out| write_strings(&shared, out))?;
    zip.pack_all("xl/styles.xml", styles(book, &shared).as_bytes())?;
    zip.finish()?;
    let mut losses = Vec::new();
    if pieces.len() > book.sheets.len() {
        losses.push("it has more rows than a sheet of Excel, so they go on in the next sheet".to_owned());
    }
    if shared.is_cut {
        losses.push("texts longer than a cell of Excel can hold are cut".to_owned());
    }
    Ok(losses)
}

fn content_types(sheets: usize) -> String {
    const OFFICE: &str = "application/vnd.openxmlformats-officedocument";
    let mut parts = vec![
        ("/xl/workbook.xml".to_owned(), format!("{OFFICE}.spreadsheetml.sheet.main+xml")),
        ("/xl/styles.xml".to_owned(), format!("{OFFICE}.spreadsheetml.styles+xml")),
        ("/xl/sharedStrings.xml".to_owned(), format!("{OFFICE}.spreadsheetml.sharedStrings+xml")),
        ("/docProps/core.xml".to_owned(), "application/vnd.openxmlformats-package.core-properties+xml".to_owned()),
        ("/docProps/app.xml".to_owned(), format!("{OFFICE}.extended-properties+xml")),
        ("/docProps/custom.xml".to_owned(), format!("{OFFICE}.custom-properties+xml")),
    ];
    parts.extend(
        (1..=sheets).map(|number| (format!("/xl/worksheets/sheet{number}.xml"), format!("{OFFICE}.spreadsheetml.worksheet+xml"))),
    );
    let parts: String =
        parts.iter().map(|(name, kind)| format!("<Override PartName=\"{name}\" ContentType=\"{kind}\"/>")).collect();
    format!(
        "{HEAD}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>{parts}</Types>"
    )
}

fn workbook(pieces: &[Piece]) -> String {
    let hidden = hidden(pieces);
    let first = hidden.iter().position(|is_hidden| !is_hidden).unwrap_or(0);
    let sheets: String = (1..).zip(pieces).zip(&hidden).fold(String::new(), |out, ((number, piece), &is_hidden)| {
        let state = if is_hidden { " state=\"hidden\"" } else { "" };
        format!("{out}<sheet name=\"{}\" sheetId=\"{number}\"{state} r:id=\"rId{number}\"/>", quoted(&piece.name))
    });
    format!(
        "{HEAD}<workbook xmlns=\"{MAIN}\" xmlns:r=\"{TIES}\"><bookViews><workbookView firstSheet=\"{first}\" activeTab=\"{first}\"/></bookViews>\
         <sheets>{sheets}</sheets></workbook>"
    )
}

/// The name of a column, such as `BC`.
fn column_name(mut column: usize) -> String {
    let mut name = Vec::new();
    loop {
        name.insert(0, b'A' + (column % 26) as u8);
        match (column / 26).checked_sub(1) {
            Some(rest) => column = rest,
            None => return name.into_iter().map(char::from).collect(),
        }
    }
}

fn area_name(area: Area) -> String {
    format!("{}{}:{}{}", column_name(area.left), area.top + 1, column_name(area.right), area.bottom + 1)
}

fn links<'a>(piece: &Piece<'a>) -> Vec<((usize, usize), &'a str)> {
    if piece.rows.start > 0 {
        return Vec::new();
    }
    let links = piece.sheet.links.iter().filter(|((row, _), _)| piece.rows.contains(row));
    links.take(MOST_LINKS).map(|(place, target)| (*place, target.as_str())).collect()
}

fn write_sheet<W: Write>(
    book: &Book,
    piece: &Piece,
    links: &[((usize, usize), &str)],
    is_first: bool,
    shared: &mut Shared,
    out: &mut Packer<'_, W>,
) -> Result<()> {
    let sheet = piece.sheet;
    let width = sheet.width().max(1);
    let count = (piece.rows.len() + usize::from(piece.repeats_names())).max(1);
    let whole = Area { top: 0, left: 0, bottom: count - 1, right: width - 1 };
    let whole = if (count, width) == (1, 1) { "A1".to_owned() } else { area_name(whole) };
    let direction = if is_right_to_left(sheet) { " rightToLeft=\"1\"" } else { "" };
    let selected = if is_first { " tabSelected=\"1\"" } else { "" };
    let pane = if piece.has_name_row() {
        "<pane ySplit=\"1\" topLeftCell=\"A2\" activePane=\"bottomLeft\" state=\"frozen\"/><selection pane=\"bottomLeft\" activeCell=\"A2\" sqref=\"A2\"/>"
    } else {
        ""
    };
    write!(
        out,
        "{HEAD}<worksheet xmlns=\"{MAIN}\" xmlns:r=\"{TIES}\"><dimension ref=\"{whole}\"/><sheetViews>\
         <sheetView{direction}{selected} workbookViewId=\"0\">{pane}</sheetView></sheetViews><sheetFormatPr defaultRowHeight=\"15\"/>"
    )?;
    let widths = widths(book, piece);
    if !widths.is_empty() {
        write!(out, "<cols>")?;
        for (number, width) in (1..).zip(widths) {
            write!(out, "<col min=\"{number}\" max=\"{number}\" width=\"{:.1}\" customWidth=\"1\"/>", width / DIGIT)?;
        }
        write!(out, "</cols>")?;
    }
    write!(out, "<sheetData>")?;
    let names: Vec<_> = (0..width).map(column_name).collect();
    let mut has_digits_as_text = false;
    for (at, row) in piece.numbered() {
        let cells = &sheet.rows[row];
        let length = sheet.length(row).min(width);
        if length == 0 {
            continue;
        }
        write!(out, "<row r=\"{}\">", at + 1)?;
        for (column, name) in names.iter().enumerate().take(length) {
            let cell = cells.get(column).unwrap_or(&Cell::Empty);
            let is_link = links.binary_search_by(|(place, _)| place.cmp(&(row, column))).is_ok();
            // The code for its number brings the colour that belongs to it.
            let ink = book.paints[usize::from(sheet.paint(row, column))].ink;
            let style = Style::of(Paint { ink, ..book.paint_of(sheet, row, column) }, is_link);
            has_digits_as_text |= write_cell(book, cell, style, &format!("{name}{}", at + 1), shared, out)?;
        }
        write!(out, "</row>")?;
    }
    write!(out, "</sheetData>")?;
    let joined: Vec<_> =
        sheet.joined.iter().filter(|area| piece.is_whole() && (area.top, area.left) != (area.bottom, area.right)).collect();
    if !joined.is_empty() {
        write!(out, "<mergeCells count=\"{}\">", joined.len())?;
        for area in joined {
            write!(out, "<mergeCell ref=\"{}\"/>", area_name(*area))?;
        }
        write!(out, "</mergeCells>")?;
    }
    if !links.is_empty() {
        write!(out, "<hyperlinks>")?;
        for (number, ((row, column), _)) in (1..).zip(links) {
            write!(out, "<hyperlink ref=\"{}{}\" r:id=\"rId{number}\"/>", names[*column], row + 1)?;
        }
        write!(out, "</hyperlinks>")?;
    }
    write!(out, "<pageMargins left=\"0.7\" right=\"0.7\" top=\"0.75\" bottom=\"0.75\" header=\"0.3\" footer=\"0.3\"/>")?;
    if has_digits_as_text {
        // Without this, Excel marks every such cell as a mistake.
        write!(out, "<ignoredErrors><ignoredError sqref=\"{whole}\" numberStoredAsText=\"1\"/></ignoredErrors>")?;
    }
    Ok(write!(out, "</worksheet>")?)
}

/// Tells whether the cell holds text that is made of digits.
fn write_cell<W: Write>(
    book: &Book,
    cell: &Cell,
    mut style: Style,
    place: &str,
    shared: &mut Shared,
    out: &mut Packer<'_, W>,
) -> Result<bool> {
    let mut number = |look: Look, value: String, shared: &mut Shared| -> Result<bool> {
        let style = shared.style(Style { look, ..style });
        write!(out, "<c r=\"{place}\" s=\"{style}\"><v>{value}</v></c>")?;
        Ok(false)
    };
    let text = match cell {
        Cell::Empty => {
            if style != Style::default() {
                write!(out, "<c r=\"{place}\" s=\"{}\"/>", shared.style(style))?;
            }
            return Ok(false);
        }
        Cell::Number(digits, look) => match counted(digits) {
            Some(value) => return number(*look, value, shared),
            None => digits.clone(),
        },
        Cell::Moment(value, look) => return number(*look, value.to_string(), shared),
        // Excel shows it in capital letters and in the language of the computer.
        Cell::Truth(is, _) if is_truth(book, cell) => {
            let style = shared.style(style);
            write!(out, "<c r=\"{place}\" s=\"{style}\" t=\"b\"><v>{}</v></c>", u8::from(*is))?;
            return Ok(false);
        }
        Cell::Truth(..) => cell.bare().into(),
        Cell::Text(text) => text.clone(),
    };
    let text = if text.len() > LONGEST && text.encode_utf16().count() > LONGEST {
        shared.is_cut = true;
        let mut left = LONGEST;
        text.chars()
            .take_while(|sign| left.checked_sub(sign.len_utf16()).inspect(|rest| left = *rest).is_some())
            .collect::<String>()
            .into()
    } else {
        text
    };
    let is_number = is_like_a_number(&text);
    // The code for text keeps a number text when somebody changes it.
    style.is_text = is_number;
    style.has_lines = text.contains('\n');
    let (style, string) = (shared.style(style), shared.string(&text));
    write!(out, "<c r=\"{place}\" s=\"{style}\" t=\"s\"><v>{string}</v></c>")?;
    Ok(is_number)
}

fn write_strings<W: Write>(shared: &Shared, out: &mut Packer<'_, W>) -> Result<()> {
    write!(out, "{HEAD}<sst xmlns=\"{MAIN}\" count=\"{}\" uniqueCount=\"{}\">", shared.uses, shared.in_order.len())?;
    for text in &shared.in_order {
        let is_edged = text.starts_with(char::is_whitespace)
            || text.ends_with(char::is_whitespace)
            || text.contains(['\n', '\t', '\r'])
            || text.contains("  ");
        let space = if is_edged { " xml:space=\"preserve\"" } else { "" };
        write!(out, "<si><t{space}>{}</t></si>", escaped(&with_odd_signs(text)))?;
    }
    Ok(write!(out, "</sst>")?)
}

/// Signs that XML does not know as Excel writes them, and texts that look like such a sign.
fn with_odd_signs(text: &str) -> Cow<'_, str> {
    let is_like_one = |rest: &str| {
        let rest = rest.as_bytes();
        rest.len() > 6 && rest[1] == b'x' && rest[6] == b'_' && rest[2..6].iter().all(u8::is_ascii_hexdigit)
    };
    if text.chars().all(|sign| is_allowed(sign) && sign != '\r') && !text.contains("_x") {
        return Cow::Borrowed(text);
    }
    let mut out = String::new();
    for (at, sign) in text.char_indices() {
        if !is_allowed(sign) || sign == '\r' {
            out += &format!("_x{:04X}_", u32::from(sign));
        } else {
            out += if sign == '_' && is_like_one(&text[at..]) { "_x005F" } else { "" };
            out.push(sign);
        }
    }
    Cow::Owned(out)
}

fn styles(book: &Book, shared: &Shared) -> String {
    /// The first number that a workbook may give to a code of its own.
    const FIRST: usize = 164;
    const TEXT: usize = 49;
    let mut codes: Vec<&str> =
        shared.styles_in_order.iter().map(|style| book.code(style.look)).filter(|code| !code.is_empty()).collect();
    codes.sort_unstable();
    codes.dedup();
    let id = |code: &str| match code {
        "" => 0,
        "0" => 1,
        "0.00" => 2,
        "#,##0" => 3,
        "#,##0.00" => 4,
        "0%" => 9,
        "0.00%" => 10,
        "0.00E+00" => 11,
        code => FIRST + codes.binary_search(&code).unwrap_or(0),
    };
    let own: Vec<_> = codes.iter().filter(|code| id(code) >= FIRST).collect();
    let mut out = format!("{HEAD}<styleSheet xmlns=\"{MAIN}\">");
    if !own.is_empty() {
        out += &format!("<numFmts count=\"{}\">", own.len());
        for code in &own {
            out += &format!("<numFmt numFmtId=\"{}\" formatCode=\"{}\"/>", id(code), quoted(code));
        }
        out += "</numFmts>";
    }
    let (mut fonts, mut grounds) = (vec![Font::default()], Vec::new());
    for style in &shared.styles_in_order {
        if !fonts.contains(&style.font) {
            fonts.push(style.font);
        }
        grounds.extend(style.ground.filter(|ground| !grounds.contains(ground)));
    }
    out += &format!("<fonts count=\"{}\">{}</fonts>", fonts.len(), fonts.iter().map(font).collect::<String>());
    out += &format!(
        "<fills count=\"{}\"><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill>",
        grounds.len() + 2
    );
    for ground in &grounds {
        out += &format!(
            "<fill><patternFill patternType=\"solid\"><fgColor rgb=\"{}\"/><bgColor indexed=\"64\"/></patternFill></fill>",
            opaque(*ground)
        );
    }
    out += "</fills><borders count=\"1\"><border><left/><right/><top/><bottom/><diagonal/></border></borders>\
         <cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>";
    out += &format!("<cellXfs count=\"{}\">", shared.styles_in_order.len());
    for style in &shared.styles_in_order {
        let format = if style.is_text { TEXT } else { id(book.code(style.look)) };
        let font = fonts.iter().position(|font| *font == style.font).unwrap_or(0);
        let fill = grounds.iter().position(|ground| Some(*ground) == style.ground).map_or(0, |at| at + 2);
        out += &format!("<xf numFmtId=\"{format}\" fontId=\"{font}\" fillId=\"{fill}\" borderId=\"0\" xfId=\"0\"");
        out += if format > 0 { " applyNumberFormat=\"1\"" } else { "" };
        out += if font > 0 { " applyFont=\"1\"" } else { "" };
        out += if fill > 0 { " applyFill=\"1\"" } else { "" };
        let side = style.side.map(|side| format!(" horizontal=\"{side}\"")).unwrap_or_default();
        let lines = if style.has_lines { " vertical=\"top\" wrapText=\"1\"" } else { "" };
        if side.is_empty() && lines.is_empty() {
            out += "/>";
        } else {
            out += &format!(" applyAlignment=\"1\"><alignment{side}{lines}/></xf>");
        }
    }
    out += "</cellXfs><cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles></styleSheet>";
    out
}

fn opaque([red, green, blue]: Colour) -> String {
    format!("FF{red:02X}{green:02X}{blue:02X}")
}

fn font(font: &Font) -> String {
    let mut out = "<font>".to_owned();
    for (is_there, mark) in
        [(font.is_bold, "<b/>"), (font.is_italic, "<i/>"), (font.is_struck, "<strike/>"), (font.is_underlined, "<u/>")]
    {
        out += if is_there { mark } else { "" };
    }
    out += "<sz val=\"11\"/>";
    if let Some(ink) = font.ink {
        out += &format!("<color rgb=\"{}\"/>", opaque(ink));
    }
    out + "<name val=\"Calibri\"/><family val=\"2\"/></font>"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_are_called_as_excel_calls_them() {
        assert_eq!([0, 25, 26, 701, 702, 16_383].map(column_name), ["A", "Z", "AA", "ZZ", "AAA", "XFD"]);
    }

    #[test]
    fn signs_that_xml_does_not_know_are_written_as_excel_does() {
        assert_eq!(with_odd_signs("a\u{7}\r\nb _x0041_ _x"), "a_x0007__x000D_\nb _x005F_x0041_ _x");
    }
}
