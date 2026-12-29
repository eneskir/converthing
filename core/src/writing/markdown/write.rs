//! Writes documents as Markdown that GitHub, and every reader that follows CommonMark, shows as they are. Each paragraph is read
//! back before it stays: signs that would mean something else get a backslash, and where that does not help HTML does.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::{Manner, blocks, slugs};
use crate::html;
use crate::writing::web::{self, Names, element_of};
use crate::writing::{
    Align, Block, Document, Field, Item, List, Mark, Marker, Piece, Shown, Source, Style, Table, Turn, What, Words, joined,
    nested, page, plain, trimmed,
};
use crate::xml::quoted;

const LETTERS: &str = "lists that count with letters count with numbers in it";
const SIDES: &str = "how its paragraphs stand on the page is not in it";

/// How much is done so that a line is not misunderstood.
#[derive(Clone, Copy, PartialEq)]
enum Care {
    Little,
    /// Every sign that could mean something gets a backslash.
    More,
    /// Elements of HTML stand for bold and the like.
    Most,
}

/// Where a line stands.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Paragraph,
    Heading(u8),
    Cell,
}

struct Writer<'a> {
    document: &'a Document,
    picture: &'a dyn Fn(usize) -> String,
    slugs: HashMap<Rc<str>, String>,
    /// The notes in the order in which they were met.
    notes: RefCell<Vec<usize>>,
    losses: RefCell<Vec<&'static str>>,
}

/// The document, and what is not in it. `picture` gives a picture its address.
pub fn write(document: &Document, picture: &dyn Fn(usize) -> String) -> (String, Vec<&'static str>) {
    let slugs =
        slugs(&document.blocks).into_iter().flat_map(|(names, slug)| names.into_iter().map(move |name| (name, slug.clone())));
    let writer = Writer { document, picture, slugs: slugs.collect(), notes: RefCell::default(), losses: RefCell::default() };
    let mut out = writer.blocks(&document.blocks, false);
    out.push('\n');
    let mut at = 0;
    while let Some(note) = writer.notes.borrow().get(at).copied() {
        at += 1;
        let text = writer.blocks(document.notes.get(note).map_or(&[], Vec::as_slice), false);
        out += &format!("\n[^{at}]: {}\n", set_in(&text, 4));
    }
    (if out.trim().is_empty() { String::new() } else { out }, writer.losses.into_inner())
}

/// All lines but the first one behind some room.
fn set_in(text: &str, width: usize) -> String {
    let room = " ".repeat(width);
    let mut out = String::with_capacity(text.len());
    for (number, line) in text.split('\n').enumerate() {
        if number > 0 {
            out.push('\n');
            if !line.is_empty() {
                out += &room;
            }
        }
        out += line;
    }
    out
}

fn align_of(block: &Block) -> Align {
    match block {
        Block::Heading { align, .. } | Block::Paragraph { align, .. } => *align,
        _ => Align::Usual,
    }
}

impl Writer<'_> {
    fn lose(&self, what: &'static str) {
        let mut losses = self.losses.borrow_mut();
        if !losses.contains(&what) {
            losses.push(what);
        }
    }

    fn blocks(&self, all: &[Block], is_tight: bool) -> String {
        let mut out = String::new();
        let mut side = Align::Usual;
        // Two lists that follow each other would be one if their signs were the same.
        let mut is_other = false;
        for (at, block) in all.iter().enumerate() {
            let align = Some(align_of(block)).filter(|align| [Align::Middle, Align::Right].contains(align)).unwrap_or_default();
            if [Align::Left, Align::Both].contains(&align_of(block)) {
                self.lose(SIDES);
            }
            if side != align && side != Align::Usual {
                out += "\n\n</div>";
            }
            if at > 0 {
                let can_follow = match block {
                    Block::List(list) => list.marker == Marker::Dot || list.first == 1,
                    Block::Code { .. } | Block::Quote(_) => true,
                    _ => false,
                };
                out += if is_tight && can_follow && matches!(all[at - 1], Block::Paragraph { .. }) { "\n" } else { "\n\n" };
            }
            if side != align && align != Align::Usual {
                out += if align == Align::Middle { "<div align=\"center\">\n\n" } else { "<div align=\"right\">\n\n" };
            }
            side = align;
            is_other = match (block, at.checked_sub(1).map(|before| &all[before])) {
                (Block::List(list), Some(Block::List(before))) => {
                    !is_other && (list.marker == Marker::Dot) == (before.marker == Marker::Dot)
                }
                _ => false,
            };
            out += &self.block(block, is_other, at == 0);
        }
        if side != Align::Usual {
            out += "\n\n</div>";
        }
        out
    }

    fn block(&self, block: &Block, is_other: bool, is_first: bool) -> String {
        match block {
            Block::Heading { level, words, .. } => {
                format!("{} {}", "#".repeat(usize::from(*level)), self.line(words, Place::Heading(*level))).trim_end().to_owned()
            }
            Block::Paragraph { words, .. } => self.line(words, Place::Paragraph),
            Block::Rule if is_first => "***".to_owned(),
            Block::Rule => "---".to_owned(),
            Block::Quote(blocks) => {
                let inner = self.blocks(blocks, false);
                let line = |line: &str| if line.is_empty() { ">".to_owned() } else { format!("> {line}") };
                inner.split('\n').map(line).collect::<Vec<_>>().join("\n")
            }
            Block::Code { language, text } => {
                let sign = if language.contains('`') { '~' } else { '`' };
                let mut longest = 2;
                let mut count = 0;
                for other in text.chars() {
                    count = if other == sign { count + 1 } else { 0 };
                    longest = longest.max(count);
                }
                let fence = sign.to_string().repeat(longest + 1);
                let end = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
                format!("{fence}{}\n{text}{end}{fence}", language.split_whitespace().next().unwrap_or_default())
            }
            Block::List(list) => self.list(list, is_other),
            Block::Table(table) => self.table(table),
        }
    }

    fn list(&self, list: &List, is_other: bool) -> String {
        if ![Marker::Dot, Marker::Number].contains(&list.marker) {
            self.lose(LETTERS);
        }
        let is_plain = |item: &Item| item.blocks.iter().filter(|block| matches!(block, Block::Paragraph { .. })).count() < 2;
        let is_tight = list.is_tight && list.items.iter().all(is_plain);
        let mut lines = Vec::new();
        for (number, item) in list.items.iter().enumerate() {
            let mut sign = match (list.marker, is_other) {
                (Marker::Dot, false) => "- ".to_owned(),
                (Marker::Dot, true) => "* ".to_owned(),
                (_, false) => format!("{}. ", list.first as usize + number),
                (_, true) => format!("{}) ", list.first as usize + number),
            };
            let width = sign.len();
            if let Some(is_done) = item.is_done {
                sign += if is_done { "[x] " } else { "[ ] " };
            }
            let text = self.blocks(&item.blocks, is_tight);
            lines.push(format!("{sign}{}", set_in(&text, width)).trim_end().to_owned());
        }
        lines.join(if is_tight { "\n" } else { "\n\n" })
    }

    fn table(&self, table: &Table) -> String {
        let is_simple = |field: &Field| {
            field.across == 1 && field.down == 1 && field.blocks.iter().all(|block| matches!(block, Block::Paragraph { .. }))
        };
        if table.heads > 1 || !table.rows.iter().flatten().all(is_simple) {
            return self.table_in_html(table);
        }
        let mut rows: Vec<Vec<String>> =
            table.rows.iter().map(|row| row.iter().map(|field| self.cell(field)).collect()).collect();
        if table.heads == 0 {
            rows.insert(0, Vec::new());
        }
        let align = |at: usize| {
            let mut aligns =
                table.rows.iter().filter_map(|row| row.get(at)).filter(|field| !field.blocks.is_empty()).map(|field| field.align);
            let first = aligns.next().unwrap_or_default();
            if aligns.all(|align| align == first) { first } else { Align::Usual }
        };
        let aligns: Vec<Align> = (0..rows.iter().map(Vec::len).max().unwrap_or(0)).map(align).collect();
        let title = if table.title.is_empty() { String::new() } else { self.line(&table.title, Place::Paragraph) + "\n\n" };
        title + &piped(&rows, &aligns)
    }

    fn cell(&self, field: &Field) -> String {
        let lines = field.blocks.iter().map(|block| self.line(block.words(), Place::Cell));
        lines.collect::<Vec<_>>().join("<br>")
    }

    /// What Markdown has no signs for: cells that are joined, or have more than words in them.
    fn table_in_html(&self, table: &Table) -> String {
        let mut table = [Block::Table(table.clone())];
        crate::writing::each_mut(&mut table, &mut |block| {
            for piece in block.words_mut().into_iter().flatten() {
                if let What::Note(note) = piece.what {
                    *piece = Piece::text(format!("[{}]", self.number(note)), Style::RAISED);
                }
            }
        });
        let place = |name: &str| format!("#{}", self.slugs.get(name).map_or(name, String::as_str));
        let names = Names { picture: self.picture, place: &place, is_strict: false };
        let mut out = match &table[0] {
            Block::Table(table) => web::table(table, &names),
            _ => String::new(),
        };
        // An empty line would end it.
        while out.contains("\n\n") {
            out = out.replace("\n\n", "\n&#10;");
        }
        out.trim_end().to_owned()
    }

    fn number(&self, note: usize) -> usize {
        let mut notes = self.notes.borrow_mut();
        let at = notes.iter().position(|&known| known == note).unwrap_or(notes.len());
        if at == notes.len() {
            notes.push(note);
        }
        at + 1
    }

    fn address(&self, shown: &Shown) -> String {
        match &shown.source {
            Source::Inside(at) => (self.picture)(*at),
            Source::Address(address) => address.to_string(),
        }
    }

    fn line(&self, words: &[Piece], place: Place) -> String {
        let words = loosened(words, place);
        for care in [Care::Little, Care::More] {
            let line = self.written(&words, place, care);
            if self.is_read_as(&line, &words, place) {
                return finished(line, place);
            }
        }
        finished(self.written(&words, place, Care::Most), place)
    }

    /// Whether readers get the same words from the line.
    fn is_read_as(&self, line: &str, words: &[Piece], place: Place) -> bool {
        let mut text =
            if let Place::Heading(level) = place { format!("{} {line}", "#".repeat(level.into())) } else { line.to_owned() };
        let notes = (1..=self.notes.borrow().len()).filter(|number| line.contains(&format!("[^{number}]")));
        for number in notes {
            text += &format!("\n\n[^{number}]: x");
        }
        let html = blocks::read(&text, Manner { is_strict: true, has_bare_links: false });
        let read =
            page::add(Document::default(), &html::read(&html, false), page::Sheet::default(), &|_| None, &|name| name.into());
        let found = match (&read.blocks[..], place) {
            ([Block::Paragraph { words, .. }], Place::Paragraph | Place::Cell) => words,
            ([Block::Heading { words, level, .. }], Place::Heading(wanted)) if *level == wanted => words,
            ([], _) => return words.is_empty(),
            _ => return false,
        };
        let bare = |words: &[Piece], is_own: bool| -> Words {
            let words = words.iter().filter(|piece| !matches!(piece.what, What::Name(_))).cloned();
            joined(
                words
                    .map(|mut piece| {
                        match &mut piece.what {
                            What::Picture(shown) => {
                                shown.source = Source::Address(self.address(shown).into());
                                shown.size = (None, None);
                            }
                            What::Note(note) if is_own => *note = self.number(*note) - 1,
                            _ => {}
                        }
                        piece.link = piece.link.map(|link| self.link(&link).into());
                        piece
                    })
                    .collect(),
            )
        };
        bare(found, false) == bare(words, true)
    }

    fn link(&self, link: &str) -> String {
        match link.strip_prefix('#').and_then(|name| self.slugs.get(name)) {
            Some(slug) => format!("#{slug}"),
            None => link.to_owned(),
        }
    }

    fn written(&self, words: &[Piece], place: Place, care: Care) -> String {
        let is_alone = |at: usize| {
            let link = &words[at].link;
            let is_other = |other: Option<&Piece>| other.is_none_or(|other| other.link != *link);
            is_other(at.checked_sub(1).and_then(|before| words.get(before))) && is_other(words.get(at + 1))
        };
        // Addresses that are shown as they are.
        let shown: HashSet<usize> = (0..words.len())
            .filter(|&at| match (&words[at].what, &words[at].link) {
                (What::Text(text), Some(link)) => {
                    let is_same = **link == **text && text.contains("://") || link.strip_prefix("mailto:") == Some(text);
                    is_same && is_alone(at) && !words[at].style.has(Style::CODE) && !text.contains([' ', '<', '>'])
                }
                _ => false,
            })
            .collect();
        let (mut out, mut at) = (String::new(), 0);
        let mut link: Option<String> = None;
        let next_sign = |at: usize| {
            words.get(at + 1).and_then(|next| if let What::Text(text) = &next.what { text.chars().next() } else { None })
        };
        nested(words, Style::CODE, &mut |turn| match turn {
            Turn::Begin(Mark::Link(address)) => {
                out.push(if shown.contains(&at) { '<' } else { '[' });
                link = (!shown.contains(&at)).then(|| self.link(address));
            }
            Turn::End(Mark::Link(_)) => match link.take() {
                Some(address) => out += &format!("]({})", bracketed(&address)),
                None => out.push('>'),
            },
            Turn::Begin(Mark::Style(style)) => out += &sign_of(*style, care, true),
            Turn::End(Mark::Style(style)) => out += &sign_of(*style, care, false),
            Turn::Piece(piece) => {
                match &piece.what {
                    What::Text(text) if shown.contains(&at) => out += text,
                    What::Text(text) if piece.style.has(Style::CODE) => out += &coded(text),
                    What::Text(text) if care == Care::Little => {
                        let is_begin = place == Place::Paragraph && (out.is_empty() || out.ends_with('\n'));
                        out += &lightly_escaped(text, is_begin, out.chars().next_back(), next_sign(at));
                    }
                    What::Text(text) => out += &escaped(text),
                    What::Break if place == Place::Paragraph => out += "  \n",
                    What::Break => out += "<br>",
                    What::Picture(shown) => out += &self.shown(shown),
                    What::Note(note) => out += &format!("[^{}]", self.number(*note)),
                    What::Name(name) if self.slugs.contains_key(name) => {}
                    What::Name(name) => out += &format!("<a id=\"{}\"></a>", quoted(name)),
                }
                at += 1;
            }
        });
        out
    }

    fn shown(&self, shown: &Shown) -> String {
        let address = self.address(shown);
        let own =
            if let Source::Inside(at) = shown.source { self.document.pictures.get(at).map(|picture| picture.size) } else { None };
        // Only a size that the picture does not have by itself is worth an element.
        let is_other = |width: f64| own.is_none_or(|(own, _)| (width - f64::from(own)).abs() > f64::from(own) * 0.02);
        if let Some(width) = shown.size.0.filter(|&width| is_other(width)) {
            return format!("<img src=\"{}\" alt=\"{}\" width=\"{}\">", quoted(&address), quoted(&shown.words), width.round());
        }
        format!("![{}]({})", escaped(&shown.words), bracketed(&address))
    }
}

fn finished(line: String, place: Place) -> String {
    if place == Place::Cell { line.replace('|', "\\|") } else { line }
}

fn sign_of(style: Style, care: Care, is_begin: bool) -> String {
    match style {
        Style::BOLD if care != Care::Most => "**".to_owned(),
        Style::ITALIC if care != Care::Most => "*".to_owned(),
        Style::STRUCK if care != Care::Most => "~~".to_owned(),
        _ if is_begin => format!("<{}>", element_of(style)),
        _ => format!("</{}>", element_of(style)),
    }
}

/// An address in its brackets.
fn bracketed(address: &str) -> String {
    let mut out = String::with_capacity(address.len());
    for (at, sign) in address.char_indices() {
        match sign {
            '\\' | '<' | '>' => out.extend(['\\', sign]),
            '&' if html::entity(&address[at + 1..], false).is_some() => out += "&amp;",
            '\n' => out += "%0A",
            '\r' => out += "%0D",
            sign => out.push(sign),
        }
    }
    let mut depth = 0_i32;
    let is_even = address.chars().all(|sign| {
        depth += i32::from(sign == '(') - i32::from(sign == ')');
        depth >= 0
    });
    let is_plain = is_even
        && depth == 0
        && !out.is_empty()
        && !out.starts_with('\\')
        && !out.contains(|sign: char| sign == ' ' || sign.is_control());
    if is_plain { out } else { format!("<{out}>") }
}

fn coded(text: &str) -> String {
    let text = text.replace('\n', " ");
    let runs = text.split(|sign| sign != '`').map(str::len);
    let longest = runs.clone().max().unwrap_or(0);
    let count = (1..=longest + 1).find(|&count| !runs.clone().any(|run| run == count)).unwrap_or(1);
    let fence = "`".repeat(count);
    let is_edged =
        text.starts_with('`') || text.ends_with('`') || text.starts_with(' ') && text.ends_with(' ') && !text.trim().is_empty();
    if is_edged { format!("{fence} {text} {fence}") } else { format!("{fence}{text}{fence}") }
}

/// With a backslash before every sign that means something anywhere.
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for (at, sign) in text.char_indices() {
        if sign.is_ascii_punctuation() && !",;'\"%/?$@^".contains(sign)
            || sign == '&' && html::entity(&text[at + 1..], false).is_some()
        {
            out.push('\\');
        }
        out.push(sign);
    }
    out
}

/// With a backslash only where the sign would mean something here.
fn lightly_escaped(text: &str, is_begin: bool, before: Option<char>, after: Option<char>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut before = before.unwrap_or(' ');
    if is_begin && let Some(at) = begins_block(text) {
        out += &text[..at];
        out.push('\\');
        out += &escaped(&text[at..=at])
            [usize::from(text.as_bytes()[at].is_ascii_punctuation() && escaped(&text[at..=at]).len() > 1)..];
        return out + &lightly_escaped(&text[at + 1..], false, text[at..].chars().next(), after);
    }
    for (at, sign) in text.char_indices() {
        let behind = &text[at + sign.len_utf8()..];
        let next = behind.chars().next().or(after).unwrap_or(' ');
        let is_apart = before.is_whitespace() && next.is_whitespace();
        let is_meant = match sign {
            '\\' => next.is_ascii_punctuation(),
            '*' => !is_apart,
            '_' => !is_apart && (!before.is_alphanumeric() || !next.is_alphanumeric()),
            '~' => !is_apart && text.matches('~').count() > 1,
            '`' => true,
            '[' => behind.contains("](") || behind.starts_with('^'),
            '<' => next.is_ascii_alphabetic() || "/!?".contains(next),
            '&' => html::entity(behind, false).is_some(),
            _ => false,
        };
        if is_meant {
            out.push('\\');
        }
        out.push(sign);
        before = sign;
    }
    out
}

/// Which sign makes the beginning of a text the beginning of something else.
fn begins_block(text: &str) -> Option<usize> {
    let is_ended = |rest: &str| rest.is_empty() || rest.starts_with(' ');
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let first = text.chars().next()?;
    match first {
        '#' => is_ended(text.trim_start_matches('#')).then_some(0),
        '>' => Some(0),
        '-' | '+' => (is_ended(&text[1..]) || text.starts_with("---")).then_some(0),
        '=' => text.trim_matches('=').is_empty().then_some(0),
        _ if (1..=9).contains(&digits) => {
            (text[digits..].starts_with(['.', ')']) && is_ended(&text[digits + 1..])).then_some(digits)
        }
        _ => None,
    }
}

/// The words with the room at the edges of bold and the like outside of these, where alone they can begin and end.
fn loosened(words: &[Piece], place: Place) -> Words {
    let marked = Style::BOLD | Style::ITALIC | Style::STRUCK | Style::UNDER | Style::MARKED | Style::RAISED | Style::LOWERED;
    let mut out: Words = Vec::new();
    for piece in words {
        let What::Text(text) = &piece.what else {
            let mut piece = piece.clone();
            if matches!(piece.what, What::Break | What::Name(_)) {
                piece.style = Style::default();
            }
            out.push(piece);
            continue;
        };
        let text: Cow<str> = if place == Place::Paragraph { text.into() } else { text.replace('\n', " ").into() };
        if piece.style.has(Style::CODE) {
            out.push(Piece { what: What::Text(text.into_owned()), ..piece.clone() });
            continue;
        }
        let text = with_room(text);
        let core = text.trim_matches(' ');
        let begin = text.len() - text.trim_start_matches(' ').len();
        for (part, is_room) in [(&text[..begin], true), (core, core.is_empty()), (&text[begin + core.len()..], true)] {
            let style = if is_room { Style::default() } else { piece.style };
            if !part.is_empty() && (!is_room || begin < text.len() || part.len() == text.len()) {
                out.push(Piece { what: What::Text(part.to_owned()), style, link: piece.link.clone() });
            }
        }
    }
    // Room between two words of one style belongs to it as well.
    for at in 1..out.len().saturating_sub(1) {
        let is_room = matches!(&out[at].what, What::Text(text) if text.trim_matches(' ').is_empty());
        if is_room && !out[at].style.has(Style::CODE) {
            let shared = Style::ALL
                .into_iter()
                .filter(|&style| marked.has(style) && out[at - 1].style.has(style) && out[at + 1].style.has(style));
            out[at].style = shared.fold(Style::default(), |all, style| all | style);
        }
    }
    trimmed(out)
}

/// Rooms that follow each other would be read as one.
fn with_room(text: Cow<str>) -> String {
    if text.contains("  ") { text.replace("  ", "\u{A0} ") } else { text.into_owned() }
}

/// A table drawn with bars, its columns as wide as their longest cells.
pub fn piped(rows: &[Vec<String>], aligns: &[Align]) -> String {
    const WIDEST: usize = 60;
    let width = |at: usize| {
        rows.iter().filter_map(|row| row.get(at)).map(|cell| crate::tables::wide(cell)).max().unwrap_or(0).clamp(3, WIDEST)
    };
    let widths: Vec<usize> = (0..aligns.len()).map(width).collect();
    let mut out = String::new();
    for (number, row) in rows.iter().enumerate() {
        out.push('|');
        for (at, width) in widths.iter().enumerate() {
            let cell = row.get(at).map_or("", String::as_str);
            let room = " ".repeat(width.saturating_sub(crate::tables::wide(cell)));
            out += &if aligns[at] == Align::Right { format!(" {room}{cell} |") } else { format!(" {cell}{room} |") };
        }
        out.push('\n');
        if number == 0 {
            out.push('|');
            for (width, align) in widths.iter().zip(aligns) {
                let (left, right) = match align {
                    Align::Left => (":", "-"),
                    Align::Middle => (":", ":"),
                    Align::Right => ("-", ":"),
                    _ => ("-", "-"),
                };
                out += &format!(" {left}{}{right} |", "-".repeat(width - 2));
            }
            out.push('\n');
        }
    }
    out.trim_end().to_owned()
}

/// Whether two texts look the same, apart from the style of room that nobody sees.
#[cfg(test)]
pub fn is_same(one: &[Block], other: &[Block]) -> bool {
    let words = |blocks: &[Block]| blocks.iter().flat_map(|block| loosened(block.words(), Place::Paragraph)).collect::<Words>();
    joined(words(one)) == joined(words(other))
}

/// What a cell of plain text is between the bars.
pub fn barred(text: &str) -> String {
    let words = vec![Piece::text(text.replace("\r\n", "\n").replace('\r', "\n"), Style::default())];
    let line = |text: &str| {
        // Room at the edges only counts where it is told by its name.
        let core = text.trim_matches([' ', '\t']);
        if core.is_empty() {
            return String::new();
        }
        let begin = text.len() - text.trim_start_matches([' ', '\t']).len();
        let told = |room: &str| room.replace(' ', "&nbsp;").replace('\t', "&#9;");
        let core = lightly_escaped(&with_room(core.into()), false, None, None).replace('\t', "&#9;");
        format!("{}{core}{}", told(&text[..begin]), told(&text[begin + text.trim_matches([' ', '\t']).len()..]))
    };
    plain(&words).split('\n').map(line).collect::<Vec<_>>().join("<br>").replace('|', "\\|")
}
