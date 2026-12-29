//! Plain texts. What a writer meant by the ends of lines and by signs is seen from the whole text.

use std::cell::RefCell;

use super::{Block, Document, Item, List, Marker, Piece, Place, Source, Style, Table, What, Words, grid, is_wide, plain};
use crate::tables::wide;

const LOOKS: &str = "bold, colours and other looks of the text are not in it";
const PICTURES: &str = "its pictures are not in it, only their descriptions";

/// Words that name the parts of a book, before or behind a number.
const PARTS: [&str; 30] = [
    "chapter",
    "part",
    "book",
    "section",
    "act",
    "bölüm",
    "kısım",
    "kitap",
    "perde",
    "kapitel",
    "teil",
    "buch",
    "abschnitt",
    "chapitre",
    "partie",
    "livre",
    "capítulo",
    "parte",
    "libro",
    "capitolo",
    "livro",
    "hoofdstuk",
    "deel",
    "rozdział",
    "kapitola",
    "глава",
    "часть",
    "книга",
    "розділ",
    "الفصل",
];

/// How the lines of a text end.
#[derive(Clone, Copy, PartialEq)]
enum Lines {
    /// At a width: a paragraph goes on in the next line.
    Wrapped,
    /// Where a paragraph ends.
    Whole,
    /// Where the writer wanted it.
    Meant,
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

fn indent(line: &str) -> usize {
    line.chars().take_while(|sign| sign.is_whitespace()).map(|sign| if sign == '\t' { 8 } else { 1 }).sum()
}

/// Whether the first word of the next line had no room in this one is what tells a wrapped text from others.
fn lines_of(chunks: &[&[&str]]) -> Lines {
    const NARROWEST: usize = 40;
    const WIDEST: usize = 130;
    let all = || chunks.iter().flat_map(|chunk| chunk.iter());
    let longest = all().map(|line| wide(line.trim_end())).max().unwrap_or(0);
    let pairs = || chunks.iter().flat_map(|chunk| chunk.windows(2)).filter(|pair| item_of(pair[1]).is_none());
    let is_full = |pair: &&[&str]| {
        let next = pair[1].split_whitespace().next().unwrap_or_default();
        wide(pair[0].trim_end()) + 1 + wide(next) > longest
    };
    let (count, full) = (pairs().count(), pairs().filter(is_full).count());
    if (NARROWEST..=WIDEST).contains(&longest) && full >= 2 && full * 10 >= count * 7 {
        Lines::Wrapped
    } else if longest > WIDEST {
        Lines::Whole
    } else {
        Lines::Meant
    }
}

/// The sign or number that a line of a list begins with, and what stands behind it.
fn item_of(line: &str) -> Option<(Option<u32>, &str)> {
    let line = line.trim_start();
    if let Some(rest) = ["• ", "- ", "* ", "– ", "▪ ", "◦ ", "·\t", "•\t", "-\t"].iter().find_map(|sign| line.strip_prefix(sign))
    {
        return Some((None, rest.trim()));
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let rest = line[digits..].strip_prefix(['.', ')'])?;
    let number = line[..digits].parse().ok().filter(|_| digits < 4)?;
    rest.starts_with([' ', '\t']).then(|| (Some(number), rest.trim()))
}

/// Whether a line that stands alone names a part of a book.
fn is_part(line: &str) -> bool {
    const LONGEST: usize = 80;
    let line = line.trim();
    if line.len() > LONGEST {
        return false;
    }
    let lower = line.to_lowercase();
    let words: Vec<&str> = lower.split_whitespace().collect();
    let is_number = |word: &str| {
        let word = word.trim_end_matches([':', '.', '-', ',']);
        !word.is_empty() && (word.bytes().all(|sign| sign.is_ascii_digit()) || word.bytes().all(|sign| b"ivxlc".contains(&sign)))
    };
    let is_name = |word: &str| PARTS.contains(&word.trim_end_matches([':', '.']));
    let is_named = match &words[..] {
        [first, second, ..] if is_name(first) => is_number(second),
        [first, second, ..] if is_name(second) => is_number(first),
        _ => false,
    };
    let is_eastern = line.starts_with('第') && line.chars().take(8).any(|sign| "章回节節部卷話话".contains(sign));
    is_named || is_eastern
}

pub fn read(text: &str) -> Document {
    let mut document = Document::default();
    let text = text.replace('\u{C}', "\n\n");
    let lines: Vec<&str> = text.split('\n').collect();
    let chunks: Vec<&[&str]> = lines.split(|line| is_blank(line)).filter(|chunk| !chunk.is_empty()).collect();
    let kind = lines_of(&chunks);
    for chunk in chunks {
        chunk_of(chunk, kind, &mut document.blocks);
    }
    document
}

fn chunk_of(chunk: &[&str], kind: Lines, out: &mut Vec<Block>) {
    let words = |text: String| vec![Piece::text(text, Style::default())];
    if let [line] = chunk
        && is_part(line)
    {
        out.push(Block::Heading { level: 1, words: words(line.trim().to_owned()), align: Default::default() });
    } else if let Some(list) = list_of(chunk) {
        out.push(Block::List(list));
    } else if is_drawn(chunk) {
        let least = chunk.iter().map(|line| line.len() - line.trim_start_matches(' ').len()).min().unwrap_or(0);
        let text = chunk.iter().map(|line| line[least..].trim_end()).collect::<Vec<_>>().join("\n");
        out.push(Block::Code { language: String::new(), text });
    } else {
        for lines in paragraphs(chunk, kind) {
            let mut line = Words::new();
            for (number, text) in lines.iter().enumerate() {
                if number > 0 {
                    line.push(Piece { what: What::Break, style: Style::default(), link: None });
                }
                line.extend(linked(text.trim()));
            }
            out.push(Block::paragraph(line));
        }
    }
}

/// The lines that each paragraph of a chunk has in the end.
fn paragraphs(chunk: &[&str], kind: Lines) -> Vec<Vec<String>> {
    match kind {
        Lines::Whole => chunk.iter().map(|line| vec![line.trim().to_owned()]).collect(),
        Lines::Meant => vec![chunk.iter().map(|line| line.trim_end().to_owned()).collect()],
        Lines::Wrapped => {
            let mut all: Vec<String> = Vec::new();
            let usual = chunk.iter().map(|line| indent(line)).min().unwrap_or(0);
            for line in chunk {
                match all.last_mut() {
                    // A line that is set in begins a paragraph.
                    Some(last) if indent(line) <= usual => join(last, line.trim()),
                    _ => all.push(line.trim().to_owned()),
                }
            }
            all.into_iter().map(|line| vec![line]).collect()
        }
    }
}

/// Sets a line behind another one, with room between them where the writing has that.
pub fn join(before: &mut String, line: &str) {
    let are_wide = before.chars().next_back().is_some_and(is_wide) && line.chars().next().is_some_and(is_wide);
    if !are_wide && !before.is_empty() {
        before.push(' ');
    }
    *before += line;
}

fn list_of(chunk: &[&str]) -> Option<List> {
    let (first, _) = item_of(chunk[0])?;
    let base = indent(chunk[0]);
    let mut items: Vec<(Option<u32>, String)> = Vec::new();
    for line in chunk {
        match item_of(line).filter(|(number, _)| number.is_some() == first.is_some() && indent(line) == base) {
            Some((number, text)) => items.push((number, text.to_owned())),
            None if indent(line) > base => join(&mut items.last_mut()?.1, line.trim()),
            None => return None,
        }
    }
    let is_counted = items.windows(2).all(|pair| pair[0].0.zip(pair[1].0).is_none_or(|(one, next)| next == one + 1));
    // One line with a dash is a line of a talk, and one with a number can be anything.
    if items.len() < 2 || !is_counted {
        return None;
    }
    let item = |(_, text): (Option<u32>, String)| Item { is_done: None, blocks: vec![Block::paragraph(linked(&text))] };
    let marker = if first.is_some() { Marker::Number } else { Marker::Dot };
    Some(List { marker, first: first.unwrap_or(1), is_tight: true, items: items.into_iter().map(item).collect() })
}

/// Whether the lines are a table or a drawing, which only letters of one width show right.
fn is_drawn(chunk: &[&str]) -> bool {
    let has_gap = |line: &&&str| {
        let line = line.trim();
        line.contains("   ") || line.contains('\t') || line.contains("+--") || line.contains('│') || line.contains("──")
    };
    chunk.len() > 1 && chunk.iter().filter(has_gap).count() * 3 >= chunk.len() * 2
}

/// The text with its addresses as links.
fn linked(text: &str) -> Words {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("http://").into_iter().chain(rest.find("https://")).min() {
        let length = rest[at..].find(|sign: char| sign.is_whitespace() || "<>\"“”«»".contains(sign)).unwrap_or(rest.len() - at);
        let mut address = rest[at..at + length].trim_end_matches(['.', ',', ';', ':', '!', '?', '\'']);
        if address.ends_with(')') && !address.contains('(') {
            address = &address[..address.len() - 1];
        }
        out.push(Piece::text(&rest[..at], Style::default()));
        let link = (address.len() > "https://".len()).then(|| address.into());
        out.push(Piece { link, ..Piece::text(address, Style::default()) });
        rest = &rest[at + address.len()..];
    }
    out.push(Piece::text(rest, Style::default()));
    super::joined(out)
}

struct Writer<'a> {
    document: &'a Document,
    notes: RefCell<Vec<usize>>,
    losses: RefCell<Vec<&'static str>>,
}

pub fn write(document: &Document) -> (String, Vec<&'static str>) {
    let writer = Writer { document, notes: RefCell::default(), losses: RefCell::default() };
    let mut out = writer.blocks(&document.blocks, false);
    let mut at = 0;
    while let Some(note) = writer.notes.borrow().get(at).copied() {
        out += if at == 0 { "\n\n----\n\n" } else { "\n" };
        at += 1;
        let text = writer.blocks(document.notes.get(note).map_or(&[], Vec::as_slice), false);
        out += &set_in(&format!("[{at}] {text}"), "    ", false);
    }
    out.push('\n');
    (out, writer.losses.into_inner())
}

fn set_in(text: &str, room: &str, is_first: bool) -> String {
    let line = |(number, line): (usize, &str)| {
        if line.is_empty() || number == 0 && !is_first { line.to_owned() } else { format!("{room}{line}") }
    };
    text.split('\n').enumerate().map(line).collect::<Vec<_>>().join("\n")
}

impl Writer<'_> {
    fn lose(&self, what: &'static str) {
        let mut losses = self.losses.borrow_mut();
        if !losses.contains(&what) {
            losses.push(what);
        }
    }

    fn blocks(&self, blocks: &[Block], is_tight: bool) -> String {
        let mut out = String::new();
        for (at, block) in blocks.iter().enumerate() {
            if at > 0 {
                out += match block {
                    _ if is_tight => "\n",
                    Block::Heading { level: 1 | 2, .. } => "\n\n\n",
                    _ => "\n\n",
                };
            }
            out += &self.block(block);
        }
        out
    }

    fn block(&self, block: &Block) -> String {
        match block {
            Block::Heading { words, .. } | Block::Paragraph { words, .. } => self.line(words),
            Block::Quote(blocks) => set_in(&self.blocks(blocks, false), "    ", true),
            Block::Code { text, .. } => text.trim_end_matches('\n').to_owned(),
            Block::Rule => "----------".to_owned(),
            Block::List(list) => {
                let item = |(at, item): (usize, &Item)| {
                    let sign = match item.is_done {
                        Some(true) => "[x] ".to_owned(),
                        Some(false) => "[ ] ".to_owned(),
                        None if list.marker == Marker::Dot => "- ".to_owned(),
                        None => format!("{}. ", list.marker.shown(list.first + at as u32)),
                    };
                    let room = " ".repeat(sign.len());
                    sign + &set_in(&self.blocks(&item.blocks, list.is_tight), &room, false)
                };
                let items: Vec<String> = list.items.iter().enumerate().map(item).collect();
                items.join(if list.is_tight { "\n" } else { "\n\n" })
            }
            Block::Table(table) => self.table(table),
        }
    }

    fn line(&self, words: &[Piece]) -> String {
        let mut out = String::new();
        for (at, piece) in words.iter().enumerate() {
            if piece.style.without(Style::CODE) != Style::default() {
                self.lose(LOOKS);
            }
            match &piece.what {
                What::Text(text) => out += text,
                What::Break => out.push('\n'),
                What::Picture(shown) => {
                    self.lose(PICTURES);
                    if !shown.words.is_empty() {
                        out += &format!("[{}]", shown.words);
                    }
                    if let Source::Address(address) = &shown.source
                        && address.contains("://")
                    {
                        out += &format!(" <{address}>");
                    }
                }
                What::Note(note) => {
                    let mut notes = self.notes.borrow_mut();
                    let number = notes.iter().position(|known| known == note).unwrap_or(notes.len());
                    if number == notes.len() && *note < self.document.notes.len() {
                        notes.push(*note);
                    }
                    out += &format!("[{}]", number + 1);
                }
                What::Name(_) => {}
            }
            // An address goes behind the last piece of its link, unless that is what it says.
            let is_last = words.get(at + 1).is_none_or(|next| next.link != piece.link);
            if let Some(link) = piece.link.as_deref().filter(|link| is_last && !link.starts_with('#')) {
                let begin = words[..=at].iter().rposition(|other| other.link != piece.link).map_or(0, |before| before + 1);
                let said = plain(&words[begin..=at]);
                let bare = link.trim_start_matches("mailto:").trim_end_matches('/');
                if !bare.contains(said.trim().trim_end_matches('/')) || said.trim().is_empty() {
                    out += &format!(" <{}>", link.trim_start_matches("mailto:"));
                }
            }
        }
        out.replace('\u{A0}', " ")
    }

    /// Columns that stand below each other.
    fn table(&self, table: &Table) -> String {
        let rows = grid(table);
        let width = rows.iter().map(Vec::len).max().unwrap_or(0);
        let texts = |field: &super::Field| -> Vec<String> {
            self.blocks(&field.blocks, true).split('\n').map(|line| line.replace('\t', " ")).collect()
        };
        let cells: Vec<Vec<Vec<String>>> =
            rows.iter().map(|row| row.iter().map(|place| place.field().map(texts).unwrap_or_default()).collect()).collect();
        // A cell that reaches over others is not what makes a column wide.
        let widest = |at: usize| {
            let is_own = |place: &Place| matches!(place, Place::Cell(_, (1, _)));
            let own = rows.iter().zip(&cells).filter(|(row, _)| row.get(at).is_some_and(is_own));
            own.flat_map(|(_, cells)| &cells[at]).map(|line| wide(line)).max().unwrap_or(0)
        };
        let widths: Vec<usize> = (0..width).map(widest).collect();
        let mut out = if table.title.is_empty() { String::new() } else { self.line(&table.title) + "\n\n" };
        for (number, row) in cells.iter().enumerate() {
            for line in 0..row.iter().map(Vec::len).max().unwrap_or(1).max(1) {
                let (mut text, mut end) = (String::new(), 0);
                for (cell, width) in row.iter().zip(&widths) {
                    if let Some(own) = cell.get(line).filter(|own| !own.is_empty()) {
                        text += &" ".repeat(end - wide(&text).min(end));
                        if wide(&text) > end {
                            text += "  ";
                        }
                        text += own;
                    }
                    end += width + 2;
                }
                out += text.trim_end();
                out.push('\n');
            }
            if number + 1 == table.heads {
                out += &widths.iter().map(|&width| "-".repeat(width)).collect::<Vec<_>>().join("  ");
                out.push('\n');
            }
        }
        out.trim_end_matches('\n').to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(text: &str) -> String {
        super::super::markdown::write(&read(text), &|_| String::new()).0
    }

    #[test]
    fn wrapped_lines_become_paragraphs() {
        let text = "  Uzun bir metin, satırları yetmiş harfte biten eski bir dosyadan\ngeliyor ve her satırın sonunda bir kelimelik bile yer kalmadığı için\nsatırların kendisi bir şey anlatmıyor.\n  İkinci paragraf içeriden başlıyor ve o da birkaç satır sürüyor, yani\nyine aynı yerden bitiyor.\n\nBölüm 2\n\nSon.\n";
        assert_eq!(
            shown(text),
            "Uzun bir metin, satırları yetmiş harfte biten eski bir dosyadan geliyor ve her satırın sonunda bir kelimelik bile yer kalmadığı için satırların kendisi bir şey anlatmıyor.\n\nİkinci paragraf içeriden başlıyor ve o da birkaç satır sürüyor, yani yine aynı yerden bitiyor.\n\n# Bölüm 2\n\nSon.\n"
        );
    }

    #[test]
    fn lines_that_were_meant_stay() {
        assert_eq!(shown("Gül Sokak 5\nİzmir\n\nMerhaba,\nnasılsın?\n"), "Gül Sokak 5  \nİzmir\n\nMerhaba,  \nnasılsın?\n");
        let long = "kelime ".repeat(40);
        assert_eq!(read(&format!("{long}\n{long}\n{long}")).blocks.len(), 3);
    }

    #[test]
    fn lists_tables_and_links_are_seen() {
        assert_eq!(shown("- süt\n- ekmek,\n  taze\n\n1. bir\n2. iki\n"), "- süt\n- ekmek, taze\n\n1. bir\n2. iki\n");
        assert_eq!(shown("- Geldin mi?\n\n1999. yıl\n"), "\\- Geldin mi?\n\n1999\\. yıl\n");
        assert_eq!(shown("a    b\nşş   c\n"), "```\na    b\nşş   c\n```\n");
        assert_eq!(shown("Bak: https://a.b/c.\n"), "Bak: <https://a.b/c>.\n");
        for (line, is_name) in [
            ("CHAPTER IV", true),
            ("2. Bölüm: Işık", true),
            ("第三章 东京", true),
            ("Chapter and verse", false),
            ("ГЛАВА 1", true),
        ] {
            assert_eq!(is_part(line), is_name, "{line}");
        }
    }

    #[test]
    fn documents_are_told_in_plain_text() {
        let page = "<h1>Başlık</h1><p>Bir <b>kalın</b> <a href='https://a.b'>bağ</a> ve <a href='https://a.b'>https://a.b</a>.</p>\
                    <ol type=i start=3><li>x<ul><li>y</ul><li>z</ol><blockquote><p>a<br>b</blockquote>\
                    <table><tr><th>Ad<th>Sayı<tr><td>北京<td>1<tr><td colspan=2>uzun bir hücre</table><p><img src='x.png' alt='Resim'>";
        let (text, losses) = write(&super::super::page::read(page, &|_| None));
        assert_eq!(
            text,
            "Başlık\n\nBir kalın bağ <https://a.b> ve https://a.b.\n\niii. x\n     - y\niv. z\n\n    a\n    b\n\nAd    Sayı\n----  ----\n北京  1\nuzun bir hücre\n\n[Resim]\n"
        );
        assert_eq!(losses, [LOOKS, PICTURES]);
    }

    #[test]
    fn plain_texts_come_back() {
        for text in ["Bir\niki\n\nüç\n", "- a\n- b\n", "1. a\n2. b\n\nson\n", "a    b\ncc   d\n", "tek\n"] {
            assert_eq!(write(&read(text)).0, text);
        }
    }
}
