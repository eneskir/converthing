//! Word and its relatives know paragraphs that look like lists, quotations and code. Here they become these again.

use std::rc::Rc;

use super::{Align, Block, Field, Item, List, Marker, Piece, Style, Table, What, plain};

pub const CONTENTS: &str = "the table of contents with its page numbers is not in it";

/// How far a quotation is set in, at least, and a list of our own.
const STEP: i32 = 720;

/// Where a paragraph stands in a list.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    /// Which list it is, as the file counts them.
    pub list: u32,
    pub level: usize,
    pub marker: Marker,
    pub number: u32,
    pub is_done: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Role {
    #[default]
    Usual,
    Quote,
    /// In a list that stands in a quotation.
    QuotedList,
    /// The title of the table or picture beside it.
    Caption,
    /// Its letters are all as wide as each other, which is how code looks.
    MaybeCode,
    Code,
}

/// A paragraph or a table as the file has it.
#[derive(Clone, Debug)]
pub struct Line {
    pub block: Block,
    pub mark: Option<Mark>,
    /// How far its text is set in, in twentieths of a point.
    pub indent: i32,
    pub role: Role,
    /// Whether there is room between it and the next one of its list.
    pub is_loose: bool,
}

impl Line {
    pub fn of(block: Block) -> Self {
        Self { block, mark: None, indent: 0, role: Role::Usual, is_loose: false }
    }
}

struct Open {
    level: usize,
    mark: Mark,
    indent: i32,
    list: List,
}

pub fn stacked(lines: Vec<Line>) -> Vec<Block> {
    stacked_in(lines, 0)
}

/// How far the levels of a list from this one on set in its text.
fn set_in(mark: Option<&Mark>, from: usize) -> i32 {
    mark.map_or(0, |mark| (mark.level + 1).saturating_sub(from) as i32 * STEP)
}

/// `around` is how many lists are around all of it.
fn stacked_in(lines: Vec<Line>, around: usize) -> Vec<Block> {
    let mut stack = Stack::default();
    let mut lines = lines.into_iter().peekable();
    while let Some(line) = lines.next() {
        match line.role {
            Role::Code | Role::MaybeCode => {
                let (indent, mut is_code) = (line.indent, line.role == Role::Code);
                let mut texts = vec![line];
                while let Some(next) =
                    lines.next_if(|next| matches!(next.role, Role::Code | Role::MaybeCode) && next.mark.is_none())
                {
                    is_code = true;
                    texts.push(next);
                }
                if !is_code {
                    texts.into_iter().for_each(|line| stack.add(line));
                    continue;
                }
                let text = texts.iter().map(|line| plain(line.block.words())).collect::<Vec<_>>().join("\n");
                stack.add(Line { indent, ..Line::of(Block::Code { language: String::new(), text }) });
            }
            Role::Quote | Role::QuotedList => {
                let (begin, lists) = stack.quotation(&line, around);
                let mut in_list =
                    if line.indent - begin - set_in(line.mark.as_ref(), lists) < STEP { Role::Usual } else { line.role };
                let mut inner = vec![Line { role: in_list, ..line }];
                let belongs = |next: &Line| match next.role {
                    Role::Quote => next.indent >= begin,
                    Role::QuotedList => next.indent >= begin + STEP,
                    _ => false,
                };
                while let Some(next) = lines.next_if(belongs) {
                    // What is set in further is a quotation in this one, and what goes on with an item stands where that does.
                    let room = next.indent - begin;
                    let role = match next.role {
                        Role::Quote if room < STEP => Role::Usual,
                        Role::QuotedList if next.mark.is_none() => in_list,
                        Role::QuotedList if room - set_in(next.mark.as_ref(), lists) < STEP => Role::Usual,
                        role => role,
                    };
                    if next.role == Role::QuotedList {
                        in_list = role;
                    }
                    inner.push(Line { role, ..next });
                }
                // It is set in itself, so it only belongs to an item that is less far in.
                let indent = begin - STEP;
                stack.add(Line { indent, ..Line::of(Block::Quote(stacked_in(inner, lists))) });
            }
            Role::Usual | Role::Caption => stack.add(line),
        }
    }
    stack.end()
}

#[derive(Default)]
struct Stack {
    out: Vec<Block>,
    open: Vec<Open>,
}

impl Stack {
    /// Where the quotation of a line begins, and how many lists are around it.
    fn quotation(&self, line: &Line, around: usize) -> (i32, usize) {
        if line.role == Role::Quote {
            let holds = |open: &&Open| line.indent - STEP >= open.indent;
            return (line.indent, self.open.iter().rev().find(holds).map_or(around, |open| open.level + 1));
        }
        let level = line.mark.as_ref().map_or(0, |mark| mark.level);
        let begin = |lists: usize| line.indent - set_in(line.mark.as_ref(), lists).max(STEP);
        let holds = |open: &&Open| open.level < level && begin(open.level + 1) - STEP >= open.indent;
        let lists = self.open.iter().rev().find(holds).map_or(around, |open| open.level + 1);
        (begin(lists), lists)
    }

    fn put(&mut self, block: Block) {
        match self.open.last_mut().and_then(|open| open.list.items.last_mut()) {
            Some(item) => item.blocks.push(block),
            None => self.out.push(block),
        }
    }

    fn close(&mut self) {
        if let Some(mut open) = self.open.pop() {
            let is_plain = |item: &Item| item.blocks.iter().filter(|block| !matches!(block, Block::List(_))).count() < 2;
            open.list.is_tight &= open.list.items.iter().all(is_plain);
            self.put(Block::List(open.list));
        }
    }

    fn add(&mut self, line: Line) {
        let Some(mark) = line.mark else {
            // What is set in as far as an item goes on with it.
            let is_heading = matches!(line.block, Block::Heading { .. });
            while self.open.last().is_some_and(|open| is_heading || line.indent < open.indent || line.indent <= 0) {
                self.close();
            }
            return self.put(line.block);
        };
        let is_next = |open: &Open| {
            let (one, is_same_kind) = (&open.mark, open.mark.marker == mark.marker);
            let is_counted = mark.marker == Marker::Dot || mark.number == one.number.saturating_add(1);
            let is_task = one.is_done.is_some() && mark.is_done.is_some();
            open.level == mark.level && (is_task || is_same_kind && one.list == mark.list && is_counted)
        };
        while self.open.last().is_some_and(|open| open.level > mark.level || open.level == mark.level && !is_next(open)) {
            self.close();
        }
        let item = Item { is_done: mark.is_done, blocks: vec![line.block] };
        match self.open.last_mut().filter(|open| open.level == mark.level) {
            Some(open) => {
                open.list.items.push(item);
                open.list.is_tight &= !line.is_loose;
                open.mark = mark;
                open.indent = line.indent;
            }
            None => {
                let list = List { marker: mark.marker, first: mark.number, is_tight: !line.is_loose, items: vec![item] };
                self.open.push(Open { level: mark.level, mark, indent: line.indent, list });
            }
        }
    }

    fn end(mut self) -> Vec<Block> {
        while !self.open.is_empty() {
            self.close();
        }
        self.out
    }
}

/// Whether all words of a line are written as code.
pub fn is_all_code(words: &[Piece]) -> bool {
    let mut texts = words.iter().filter(|piece| !matches!(piece.what, What::Break | What::Name(_))).peekable();
    texts.peek().is_some() && texts.all(|piece| matches!(piece.what, What::Text(_)) && piece.style.has(Style::CODE))
}

/// Fonts whose letters are all as wide as each other.
pub fn is_mono(font: &str) -> bool {
    const FONTS: [&str; 14] = [
        "consolas",
        "courier",
        "cascadia",
        "lucida console",
        "menlo",
        "monaco",
        "source code",
        "fira code",
        "jetbrains mono",
        "dejavu sans mono",
        "liberation mono",
        "ubuntu mono",
        "roboto mono",
        "andale mono",
    ];
    let font = font.to_ascii_lowercase();
    FONTS.iter().any(|known| font.starts_with(known))
}

/// A cell whose paragraphs all stand on one side stands there itself.
pub fn field_of(mut blocks: Vec<Block>) -> Field {
    let side = |block: &Block| if let Block::Paragraph { align, .. } = block { Some(*align) } else { None };
    let first = blocks.first().and_then(side).unwrap_or_default();
    let is_one = blocks.iter().all(|block| side(block) == Some(first));
    if is_one {
        for block in &mut blocks {
            if let Block::Paragraph { align, .. } = block {
                *align = Align::Usual;
            }
        }
    }
    Field { blocks, align: if is_one { first } else { Align::Usual }, ..Field::default() }
}

/// Finds the rows that name the columns, also where only their bold letters say so.
pub fn settle_heads(table: &mut Table) {
    let is_bold = |row: &[Field]| {
        let mut words = row.iter().flat_map(|field| &field.blocks).flat_map(Block::words).peekable();
        words.peek().is_some() && words.all(|piece| piece.style.has(Style::BOLD) || !matches!(piece.what, What::Text(_)))
    };
    if table.heads >= table.rows.len() {
        table.heads = 0;
    }
    if table.heads == 0 && table.rows.len() > 1 && is_bold(&table.rows[0]) && !is_bold(&table.rows[1]) {
        table.heads = 1;
    }
    for row in &mut table.rows[..table.heads] {
        if is_bold(row) {
            for field in row {
                super::each_mut(&mut field.blocks, &mut |block| {
                    block.words_mut().into_iter().flatten().for_each(|piece| piece.style.set(Style::BOLD, false));
                });
            }
        }
    }
}

/// What is in a table of one cell, which is a frame around a text.
pub fn unframed(table: &mut Table) -> Option<Vec<Block>> {
    if let [row] = &mut table.rows[..]
        && let [field] = &mut row[..]
    {
        return Some(std::mem::take(&mut field.blocks));
    }
    None
}

/// The address in what a field says, if it is a link.
pub fn link_of_field(says: &str) -> Option<Rc<str>> {
    let rest = says.trim_start().strip_prefix("HYPERLINK")?;
    let mut quotes = rest.split('"');
    let (before, first) = (quotes.next().unwrap_or_default(), quotes.next());
    let second = quotes.next().filter(|between| between.contains("\\l")).and(quotes.next());
    let address = match (first, second) {
        (Some(name), _) if before.contains("\\l") => format!("#{name}"),
        (Some(address), Some(name)) => format!("{address}#{name}"),
        (Some(address), None) => address.to_owned(),
        (None, _) => rest.split_whitespace().next()?.to_owned(),
    };
    Some(address.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, mark: Option<(u32, usize, Marker, u32)>, indent: i32) -> Line {
        let mark = mark.map(|(list, level, marker, number)| Mark { list, level, marker, number, is_done: None });
        Line { mark, indent, ..Line::of(Block::paragraph(vec![Piece::text(text, Style::default())])) }
    }

    fn shown(lines: Vec<Line>) -> String {
        let document = super::super::Document { blocks: stacked(lines), ..Default::default() };
        super::super::markdown::write(&document, &|_| String::new()).0
    }

    #[test]
    fn flat_paragraphs_become_lists_again() {
        use Marker::{Dot, Number};
        let lines = vec![
            line("a", Some((1, 0, Dot, 1)), 720),
            line("b", Some((1, 1, Dot, 1)), 1440),
            line("c", Some((1, 0, Dot, 2)), 720),
            line("more", None, 720),
            line("out", None, 0),
            line("x", Some((2, 0, Number, 4)), 720),
            line("y", Some((2, 0, Number, 5)), 720),
            line("z", Some((3, 0, Number, 1)), 720),
        ];
        assert_eq!(shown(lines), "- a\n\n  - b\n\n- c\n\n  more\n\nout\n\n4. x\n5. y\n\n1) z\n");
    }

    #[test]
    fn lists_and_quotations_stay_in_each_other() {
        use super::super::{docx, markdown, rtf};
        let shown = |document: &super::super::Document| markdown::write(document, &|_| String::new()).0;
        for text in [
            "> - a\n> - b\n",
            "> before\n>\n> 1. a\n>\n>    more\n>\n>    - deep\n>\n> 2. b\n>\n> after\n\nout\n",
            "- a\n\n  > said\n  >\n  > - b\n  > - c\n\n- d\n",
            "- a\n\n  > - b\n\n- d\n",
            "> - a\n>\n>   > in\n>   >\n>   > - deep\n>\n> - b\n",
            "> - a\n\n- b\n",
        ] {
            let document = markdown::read(text, &|_| None);
            let mut bytes = std::io::Cursor::new(Vec::new());
            docx::write(&document, "a", &[], &mut bytes).unwrap();
            assert_eq!(shown(&docx::read(bytes.into_inner()).unwrap()), text, "DOCX");
            assert_eq!(shown(&rtf::read(rtf::write(&document, "a", &[]).0.as_bytes()).unwrap()), text, "RTF");
        }
    }

    #[test]
    fn a_first_line_set_in_by_a_tab_stays_so() {
        use super::super::{docx, odt, page, rtf, web};
        let words = vec![Piece::text("\tOne\ttwo", Style::default())];
        let blocks = vec![Block::Paragraph { words, align: Align::Usual }];
        let document = super::super::Document { blocks, ..Default::default() };
        let mut word = std::io::Cursor::new(Vec::new());
        docx::write(&document, "a", &[], &mut word).unwrap();
        let mut open = std::io::Cursor::new(Vec::new());
        odt::write(&document, "a", &[], &mut open).unwrap();
        for back in [
            docx::read(word.into_inner()).unwrap(),
            odt::read(open.into_inner()).unwrap(),
            rtf::read(rtf::write(&document, "a", &[]).0.as_bytes()).unwrap(),
            page::read(&web::whole(&document, "a"), &|_| None),
        ] {
            assert_eq!(super::super::plain(back.blocks[0].words()), "\tOne\ttwo");
        }
    }

    #[test]
    fn code_and_quotations_come_together() {
        let role = |text: &str, role: Role| Line { role, ..line(text, None, 0) };
        let lines = vec![
            role("a", Role::MaybeCode),
            role("b", Role::MaybeCode),
            role("x", Role::Usual),
            role("alone", Role::MaybeCode),
            role("q", Role::Quote),
            role("r", Role::Quote),
        ];
        assert_eq!(shown(lines), "```\na\nb\n```\n\nx\n\nalone\n\n> q\n>\n> r\n");
    }
}
