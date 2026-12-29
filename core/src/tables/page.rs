//! Tables in web pages and Markdown texts.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

use super::guess::{self, Field, Rules};
use super::look::Marks;
use super::paint::{in_css, written};
use super::{Area, Book, Cell, Sheet, Source, csv::Dialect, is_right_to_left};
use crate::error::Result;
use crate::html;
use crate::kind::Kind;
use crate::media::Progress;
use crate::text;
use crate::writing::{self, Align, Block, Document, Place, Table, barred, piped, plain, web};
use crate::xml::{escaped, quoted};

const AROUND: &str = "the text around the tables is not in it";
/// How the plain file was written that became the page, for the way back.
const NOTE: &str = "<meta name=\"converthing\" content=\"";

/// A sheet is as wide as it needs, its names stay in sight, and numbers stand below each other.
const SHEET: &str = "\
body { max-width: none; }
thead th { position: sticky; top: 0; background: Canvas; text-align: start; }
td.number { text-align: right; font-variant-numeric: tabular-nums; }
";

/// The colours are those of white paper, whatever the reader likes.
const ON_PAPER: &str = ":root { color-scheme: light; }\n";

/// The tables of a page, each with the name that stands above it.
#[derive(Default)]
struct Found<'a> {
    tables: Vec<(String, &'a Table)>,
    /// The last heading, until a table has it.
    heading: String,
    has_others: bool,
}

impl<'a> Found<'a> {
    fn look(&mut self, blocks: &'a [Block]) {
        for block in blocks {
            match block {
                Block::Heading { words, .. } => {
                    self.has_others |= !self.heading.is_empty();
                    self.heading = plain(words);
                }
                Block::Table(table) => {
                    let title = plain(&table.title);
                    let name = if title.is_empty() { std::mem::take(&mut self.heading) } else { title };
                    self.tables.push((name.split_whitespace().collect::<Vec<_>>().join(" "), table));
                }
                Block::Rule => {}
                Block::Paragraph { .. } | Block::Code { .. } => self.has_others = true,
                Block::Quote(_) | Block::List(_) => {
                    self.has_others |= matches!(block, Block::List(_));
                    block.children().into_iter().for_each(|inner| self.look(inner));
                }
            }
        }
    }
}

/// The tables of a document, each a sheet that is named after the heading over it.
fn take(document: &Document, is_plain: bool, book: &mut Book) {
    let mut found = Found::default();
    found.look(&document.blocks);
    if found.has_others || !found.heading.is_empty() {
        book.lose(AROUND);
    }
    for (name, table) in found.tables {
        let (sheet, marks) = sheet_of(name, table, is_plain, book);
        settle_marks(book, sheet, marks);
    }
}

pub fn read_pdf(input: &Path, progress: Progress) -> Result<Book> {
    let mut book = Book::new(Source::Written);
    let document = writing::read_pdf(input, progress)?;
    take(&document, true, &mut book);
    // What stands around the tables is told already.
    let is_of_letters = |loss: &&String| [text::READ, text::FOREIGN].contains(&loss.as_str());
    book.losses.extend(document.losses.iter().filter(is_of_letters).cloned());
    Ok(book)
}

pub fn read(bytes: &[u8], kind: Kind) -> Result<Book> {
    let mut book = Book::new(Source::Written);
    let text = if kind == Kind::Md { writing::text_of(bytes, &mut book.losses) } else { html::text_of(bytes) };
    let document = if kind == Kind::Md { writing::read_markdown(&text, &|_| None) } else { writing::read_page(&text, &|_| None) };
    take(&document, kind == Kind::Md, &mut book);
    let note = text.split_once(NOTE).and_then(|(_, rest)| rest.split_once('"'));
    if let Some(dialect) = note.and_then(|(note, _)| Dialect::of_note(&html::decoded(note, true))) {
        book.marks = dialect.marks;
        book.dialect = Some(dialect);
        // It is as good as a workbook now: what its cells are is known, and the plain file comes back as it was.
        book.source = Source::Counted;
    }
    Ok(book)
}

/// Whether the page or text has a table. Only a small one is read for it; in others the signs of a table are looked for, and
/// where that would take long there may be one.
pub fn may_have_table(path: &Path, kind: Kind) -> io::Result<bool> {
    const SMALL: usize = 1 << 18;
    const FARTHEST: u64 = 4 << 20;
    let mut bytes = Vec::new();
    File::open(path)?.take(FARTHEST + 1).read_to_end(&mut bytes)?;
    let has_end = bytes.len() as u64 <= FARTHEST;
    // Where a letter is two bytes, one of them is zero in all signs that make a table.
    let signs: Vec<u8> = bytes.iter().filter(|&&byte| byte != 0).map(u8::to_ascii_lowercase).collect();
    let is_signed = signs.windows(6).any(|part| part == b"<table")
        || kind == Kind::Md && writing::may_have_table(&String::from_utf8_lossy(&signs));
    Ok(if is_signed && bytes.len() <= SMALL {
        read(&bytes, kind).is_ok_and(|book| book.sheets.iter().any(|sheet| !sheet.is_empty()))
    } else {
        is_signed || !has_end
    })
}

/// Whether a number looks different with other signs: by its format, or by its own digits where it has none.
fn has_signs(cell: &Cell, book: &Book) -> bool {
    matches!(cell, Cell::Number(digits, look) if digits.contains('.') || book.code(*look).contains(['.', ',']))
}

fn needs_marks(sheet: &Sheet, book: &Book) -> bool {
    sheet.rows.iter().flatten().any(|cell| has_signs(cell, book))
}

/// All sheets of a book write their numbers with the same signs. Where others stand in one, these numbers stay text.
fn settle_marks(book: &mut Book, mut sheet: Sheet, marks: Marks) {
    if marks != book.marks && needs_marks(&sheet, book) {
        if book.sheets.iter().any(|sheet| needs_marks(sheet, book)) {
            let own = std::mem::replace(&mut book.marks, marks);
            for cell in sheet.rows.iter_mut().flatten() {
                if has_signs(cell, book) {
                    let shown = book.shown(cell).into_owned();
                    *cell = Cell::Text(shown.into());
                }
            }
            book.marks = own;
            book.lose(super::UNSURE_NUMBERS);
        } else {
            book.marks = marks;
        }
    }
    book.sheets.push(sheet);
}

/// The table with a place for every cell, and the signs of its numbers.
fn sheet_of(name: String, table: &Table, is_markdown: bool, book: &mut Book) -> (Sheet, Marks) {
    let mut sheet = Sheet { name, ..Sheet::default() };
    let mut rows = Vec::with_capacity(table.rows.len());
    for (top, places) in writing::grid(table).into_iter().enumerate() {
        let mut row = Vec::with_capacity(places.len());
        for (left, place) in places.into_iter().enumerate() {
            let Place::Cell(field, (across, down)) = place else {
                row.push(String::new());
                continue;
            };
            row.push(text_of(&field.blocks, is_markdown));
            if across * down > 1 {
                sheet.joined.push(Area { top, left, bottom: top + down - 1, right: left + across - 1 });
            }
            if let Some(address) = address_of(&field.blocks) {
                sheet.links.insert((top, left), address);
            }
        }
        rows.push(row);
    }
    // Markdown has no table without names, and leaves them empty instead.
    let has_empty_names = table.heads == 1 && rows.len() > 1 && rows[0].iter().all(String::is_empty);
    if has_empty_names && sheet.joined.is_empty() {
        rows.remove(0);
        sheet.links = std::mem::take(&mut sheet.links).into_iter().map(|((row, column), to)| ((row - 1, column), to)).collect();
    }
    let names = if has_empty_names { Some(0) } else { Some(table.heads).filter(|&heads| heads > 0) };
    let rows = rows.into_iter().map(|row| row.into_iter().map(Field::plain).collect()).collect();
    let guessed = guess::typed(rows, Rules { separator: None, are_quotes_told: false, names }, book);
    if guessed.is_unsure {
        book.lose(super::UNSURE_NUMBERS);
    }
    sheet.rows = guessed.rows;
    sheet.has_header = guessed.has_header && table.heads < 2;
    (sheet, guessed.marks)
}

/// What a cell says, a line for each of its paragraphs.
fn text_of(blocks: &[Block], is_markdown: bool) -> String {
    let mut lines = Vec::new();
    // Room at the edges is only still there where the page says that it counts. In pages, the room that does not break is
    // often only there to keep words apart from the lines.
    let is_room = |sign: char| matches!(sign, ' ' | '\t') || is_markdown && sign == '\u{A0}';
    let is_kept = |text: &str| text.starts_with(is_room) || text.ends_with(is_room);
    let mut is_any_kept = false;
    writing::each(blocks, &mut |block| match block {
        Block::Heading { words, .. } | Block::Paragraph { words, .. } => {
            let text = plain(words);
            is_any_kept |= is_kept(&text);
            lines.push(if is_kept(&text) { text } else { text.trim().to_owned() });
        }
        Block::Code { text, .. } => lines.push(text.clone()),
        _ => {}
    });
    let text = lines.join("\n").replace('\u{A0}', " ");
    if is_any_kept { text } else { text.trim().to_owned() }
}

/// Where the whole cell leads to.
fn address_of(blocks: &[Block]) -> Option<String> {
    let [Block::Paragraph { words, .. }] = blocks else { return None };
    let link = words.first()?.link.as_ref()?;
    let is_all = words.iter().all(|piece| piece.link.as_ref() == Some(link));
    (is_all && (link.contains("://") || link.starts_with("mailto:"))).then(|| link.to_string())
}

/// Whether its sheets need their names in a file that has them all.
fn has_names(book: &Book) -> bool {
    book.sheets.len() > 1 || book.has_names_around
}

fn is_number(cell: &Cell) -> bool {
    matches!(cell, Cell::Number(..))
}

pub fn write_html(book: &Book, name: &str, out: &mut impl Write) -> Result<()> {
    let mut note = String::new();
    if let Some(dialect) = &book.dialect {
        note = format!("{NOTE}{}\">\n", quoted(&dialect.note()));
    }
    let document = Document { title: name.to_owned(), ..Document::default() };
    let mut looks = SHEET.to_owned();
    if book.has_colours {
        looks += ON_PAPER;
    }
    for (number, paint) in book.paints.iter().enumerate().skip(1) {
        looks += &format!("td.p{number}, th.p{number} {{{} }}\n", in_css(paint));
    }
    if book.is_painted {
        looks += "th.plain { font-weight: normal; }\n";
    }
    out.write_all(web::begin(&document, name, false, &note, &looks).as_bytes())?;
    for sheet in &book.sheets {
        if has_names(book) && !sheet.name.is_empty() {
            writeln!(out, "<h2>{}</h2>", escaped(&sheet.name))?;
        }
        write_table(book, sheet, out)?;
    }
    Ok(out.write_all(web::END.as_bytes())?)
}

fn write_table(book: &Book, sheet: &Sheet, out: &mut impl Write) -> Result<()> {
    let width = sheet.width();
    let areas: HashMap<_, _> = sheet.joined.iter().map(|area| ((area.top, area.left), area)).collect();
    // Which columns of the rows below belong to a cell above, and up to which row.
    let mut covered = vec![0; width];
    writeln!(out, "<table{}>", if is_right_to_left(sheet) { " dir=\"rtl\"" } else { "" })?;
    if sheet.widths.iter().take(width).any(|&width| width > 0.0) {
        write!(out, "<colgroup>")?;
        for column in 0..width {
            match sheet.widths.get(column).filter(|&&width| width > 0.0) {
                Some(width) => write!(out, "<col style=\"width: {width:.0}pt\">")?,
                None => write!(out, "<col>")?,
            }
        }
        writeln!(out, "</colgroup>")?;
    }
    for (top, row) in sheet.rows.iter().enumerate() {
        let is_head = sheet.has_header && top == 0;
        if top == 0 {
            writeln!(out, "{}", if is_head { "<thead>" } else { "<tbody>" })?;
        }
        write!(out, "<tr>")?;
        let mut left = 0;
        while left < width {
            if covered[left] > top {
                left += 1;
                continue;
            }
            let cell = row.get(left).unwrap_or(&Cell::Empty);
            let name = if is_head { "th" } else { "td" };
            write!(out, "<{name}")?;
            let mut across = 1;
            if let Some(area) = areas.get(&(top, left)) {
                across = area.right.min(width - 1) + 1 - left;
                covered[left..left + across].fill(area.bottom + 1);
                for (word, count) in [("colspan", across), ("rowspan", area.bottom + 1 - top)] {
                    if count > 1 {
                        write!(out, " {word}=\"{count}\"")?;
                    }
                }
            }
            let text = book.shown(cell);
            let is_edged =
                matches!(cell, Cell::Text(_)) && (text.contains("  ") || text.contains('\t') || text.trim_matches(' ') != text);
            let number = sheet.paint(top, left);
            let paint = book.paints[usize::from(number)];
            let mut looks = Vec::new();
            if is_number(cell) {
                looks.push("number".to_owned());
            }
            if is_head && book.is_painted && !paint.is_bold {
                looks.push("plain".to_owned());
            }
            if number > 0 {
                looks.push(format!("p{number}"));
            }
            if !looks.is_empty() {
                write!(out, " class=\"{}\"", looks.join(" "))?;
            }
            let own_ink = book.paint_of(sheet, top, left).ink.filter(|_| is_number(cell)).filter(|&ink| Some(ink) != paint.ink);
            let own =
                [own_ink.map(|ink| format!("color: {}", written(ink))), is_edged.then(|| "white-space: pre-wrap".to_owned())];
            let own: Vec<_> = own.into_iter().flatten().collect();
            if !own.is_empty() {
                write!(out, " style=\"{}\"", own.join("; "))?;
            }
            let text = escaped(&text).replace('\n', "<br>");
            write!(out, ">")?;
            match sheet.links.get(&(top, left)) {
                Some(address) => write!(out, "<a href=\"{}\">{text}</a>", quoted(address))?,
                None => out.write_all(text.as_bytes())?,
            }
            write!(out, "</{name}>")?;
            left += across;
        }
        writeln!(out, "</tr>")?;
        if is_head {
            writeln!(out, "</thead>\n<tbody>")?;
        }
    }
    Ok(writeln!(out, "</tbody>\n</table>")?)
}

pub fn write_markdown(book: &Book, out: &mut impl Write) -> Result<()> {
    for (number, sheet) in book.sheets.iter().enumerate() {
        if number > 0 {
            writeln!(out)?;
        }
        if has_names(book) && !sheet.name.is_empty() {
            writeln!(out, "## {}\n", barred(&sheet.name))?;
        }
        let cell = |row: usize, column: usize, cell: &Cell| {
            let text = barred(&book.shown(cell));
            let link = sheet.links.get(&(row, column)).filter(|address| !address.contains(['<', '>', '\n', '|', ' ', '(', ')']));
            link.map_or(text.clone(), |address| format!("[{text}]({address})"))
        };
        let row = |(at, row): (usize, &Vec<Cell>)| row.iter().enumerate().map(|(column, one)| cell(at, column, one)).collect();
        let mut rows: Vec<Vec<String>> = sheet.rows.iter().enumerate().map(row).collect();
        if !sheet.has_header {
            rows.insert(0, Vec::new());
        }
        let below = &sheet.rows[usize::from(sheet.has_header)..];
        let align = |at: usize| {
            let mut cells = below.iter().filter_map(|row| row.get(at)).filter(|cell| !cell.is_empty()).peekable();
            if cells.peek().is_some() && cells.all(is_number) { Align::Right } else { Align::Usual }
        };
        let aligns: Vec<Align> = (0..sheet.width()).map(align).collect();
        writeln!(out, "{}", piped(&rows, &aligns))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tables::csv;

    fn rows(book: &Book, at: usize) -> Vec<Vec<String>> {
        book.sheets[at].rows.iter().map(|row| row.iter().map(|cell| book.shown(cell).into_owned()).collect()).collect()
    }

    fn rows_of(book: &Book) -> Vec<Vec<String>> {
        rows(book, 0)
    }

    #[test]
    fn tables_go_to_pages_and_back() {
        let text =
            "Ad;Fiyat;Kod;Not\r\nIşık & <b>;1.234,50;00420;\"iki\nsatır\"\r\nŞule |x|;7,00;06100;*a* _b_\r\n北京;0,50;00001;\r\n";
        let book = csv::read(text.as_bytes(), false).unwrap();
        for kind in [Kind::Html, Kind::Md] {
            let mut out = Vec::new();
            if kind == Kind::Html {
                write_html(&book, "a", &mut out).unwrap();
            } else {
                write_markdown(&book, &mut out).unwrap();
            }
            let back = read(&out, kind).unwrap();
            assert_eq!(rows(&back, 0), rows(&book, 0), "{}", String::from_utf8(out).unwrap());
            assert!(back.sheets[0].has_header && back.losses.is_empty(), "{:?}", back.losses);
            assert!(matches!(&back.sheets[0].rows[1][1], Cell::Number(digits, _) if **digits == *"1234.50"));
            if let Some(dialect) = &back.dialect {
                assert_eq!(String::from_utf8(csv::write(&back, &back.sheets[0], dialect)).unwrap(), text);
            }
        }
    }

    #[test]
    fn room_in_cells_goes_there_and_back() {
        let text = "a;b\r\n  x ;\ty\tz\r\np  q;\" one\n two \"\r\n";
        let book = csv::read(text.as_bytes(), false).unwrap();
        for kind in [Kind::Html, Kind::Md] {
            let mut out = Vec::new();
            if kind == Kind::Html {
                write_html(&book, "a", &mut out).unwrap();
            } else {
                write_markdown(&book, &mut out).unwrap();
            }
            assert_eq!(rows_of(&read(&out, kind).unwrap()), rows_of(&book), "{}", String::from_utf8(out).unwrap());
        }
        // What only keeps the words of a page apart from its lines is no part of them.
        let page = "<table><tr><td>&nbsp;a&nbsp;<td> b <tr><td>&nbsp;<td>c</table>";
        assert_eq!(rows_of(&read(page.as_bytes(), Kind::Html).unwrap()), [["a", "b"], ["", "c"]]);
    }

    #[test]
    fn a_page_shows_the_colours_of_the_cells() {
        use crate::tables::paint::Paint;
        let mut book = Book::new(crate::tables::Source::Counted);
        (book.is_painted, book.has_colours) = (true, true);
        let red = book.look("0;[Red]-0");
        let strong =
            book.painted(Paint { is_bold: true, ground: Some([255, 230, 153]), side: Align::Middle, ..Paint::default() });
        let text = |text: &str| Cell::Text(text.into());
        let rows = vec![vec![text("a"), text("b")], vec![text(" x\ty "), Cell::Number("-5".into(), red)]];
        let mut sheet = Sheet { rows, has_header: true, widths: vec![100.0], ..Sheet::default() };
        sheet.set_paint(0, 0, strong);
        book.sheets.push(sheet);
        let mut out = Vec::new();
        write_html(&book, "a", &mut out).unwrap();
        let page = String::from_utf8(out).unwrap();
        for part in [
            "td.p1, th.p1 { font-weight: bold; color: #000000; background: #ffe699; text-align: center; }",
            "<colgroup><col style=\"width: 100pt\"><col></colgroup>",
            "<th class=\"p1\">a</th><th class=\"plain\">b</th>",
            "<td style=\"white-space: pre-wrap\"> x\ty </td><td class=\"number\" style=\"color: #ff0000\">",
            "color-scheme: light",
        ] {
            assert!(page.contains(part), "{part}\n{page}");
        }
        assert_eq!(rows_of(&read(page.as_bytes(), Kind::Html).unwrap())[1][0], " x\ty ");
    }

    #[test]
    fn cells_that_reach_over_others_keep_their_place() {
        let page = "<h1>Yaz</h1><p>x</p><table><tr><th colspan=2>a<th rowspan=2>b<tr><th>c<th>d<tr><td rowspan=9>1<td>2<td>3<tr><td><a href='https://a.b'>4</a><td>5</table>\
                    <table><caption>Kış</caption><tr><td>1,5<td>x<tr><td>2,5<td>y</table><table><tr><td>1.5<td>x<tr><td>2.5<td>y</table>";
        let book = read(page.as_bytes(), Kind::Html).unwrap();
        assert_eq!(rows(&book, 0), [["a", "", "b"], ["c", "d", ""], ["1", "2", "3"], ["", "4", "5"]]);
        assert_eq!(book.sheets[0].joined.len(), 3);
        assert_eq!(book.sheets[0].links[&(3, 1)], "https://a.b");
        assert_eq!([&book.sheets[0].name, &book.sheets[1].name], ["Yaz", "Kış"]);
        let firsts = [&book.sheets[1].rows[0][0], &book.sheets[2].rows[0][0]];
        assert!(matches!(firsts, [Cell::Number(..), Cell::Text(_)]), "{firsts:?}");
        assert_eq!(rows(&book, 2), [["1.5", "x"], ["2.5", "y"]]);
        assert_eq!(book.losses, [AROUND, crate::tables::UNSURE_NUMBERS]);
    }

    #[test]
    fn a_table_is_only_promised_where_there_is_one() {
        let folder = std::env::temp_dir().join(format!("converthing-tables-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("a");
        let has = |kind: Kind, bytes: &[u8]| {
            std::fs::write(&path, bytes).unwrap();
            may_have_table(&path, kind).unwrap()
        };
        let page = "<h1>Yaz</h1><TABLE border=1><tr><td>1<td>2</table>";
        let in_pairs: Vec<u8> = [0xFEFF].into_iter().chain(page.encode_utf16()).flat_map(u16::to_le_bytes).collect();
        assert!(has(Kind::Html, page.as_bytes()) && has(Kind::Html, &in_pairs));
        assert!(has(Kind::Html, format!("{}{page}", "<p>x</p>".repeat(100_000)).as_bytes()));
        assert!(has(Kind::Html, "<p>x</p>".repeat(600_000).as_bytes()), "nobody knows what comes later");
        assert!(!has(Kind::Html, "<p>x</p>".repeat(100_000).as_bytes()));
        for page in [
            "<p>a table</p>",
            "",
            "<!-- <table> -->",
            "<script>'<table><tr><td>1<td>2'</script>",
            "<table></table>",
            "<table><tr><td> <td> </table>",
        ] {
            assert!(!has(Kind::Html, page.as_bytes()), "{page}");
        }
        for text in [
            "| a | b |\n|---|---|\n| 1 | 2 |",
            "a | b\n-|-\n1 | 2",
            "> | a |\n> |---|\n> | 1 |",
            "- x\n\n  | a |\n  | - |\n  | 1 |",
            page,
        ] {
            assert!(has(Kind::Md, text.as_bytes()), "{text}");
        }
        for text in ["# a\n\nb\n---\n\n- c", "a | b\n\n---\n", "```\n| a |\n|---|\n| 1 |\n```", "`|`\n---"] {
            assert!(!has(Kind::Md, text.as_bytes()), "{text}");
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn hostile_tables_do_no_harm() {
        for page in [
            "<table><tr><td rowspan=65534 colspan=1000>".repeat(3000),
            "<table><tr><td colspan=1000>a<td rowspan=0>b<tr><td>".to_owned(),
            "<tr><td>".repeat(20_000),
            format!("<table>{}", "<tr><td colspan=1000 rowspan=1000>".repeat(3000)),
        ] {
            let _ = read(page.as_bytes(), Kind::Html);
        }
        assert!(read(b"<p>x", Kind::Html).unwrap().sheets.is_empty());
    }
}
