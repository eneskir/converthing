//! The blocks of a Markdown text, line after line, by the rules of CommonMark and GitHub.

use std::fmt::Write;

use super::Manner;
use super::line::{self, Links, folded, html_length, label_end, room, unescaped};
use crate::writing::Align;
use crate::xml::{escaped, quoted};

/// What is nested deeper is not looked for.
const DEEPEST: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Marks {
    sign: char,
    first: Option<u32>,
    offset: usize,
    padding: usize,
}

#[derive(Clone, Debug, PartialEq)]
enum What {
    Page,
    Quote,
    List(Marks),
    Item(Marks),
    /// What a note says, by its number.
    Note(usize),
    Paragraph,
    Heading(u8),
    Fenced {
        sign: char,
        length: usize,
        offset: usize,
    },
    SetIn,
    /// With the number of the rule by which it ends.
    Html(u8),
    Rule,
}

impl What {
    /// Whether every line goes into it, whatever it looks like.
    fn is_raw(&self) -> bool {
        matches!(self, Self::Fenced { .. } | Self::SetIn | Self::Html(_))
    }
}

#[derive(Debug)]
struct Block {
    what: What,
    children: Vec<usize>,
    parent: usize,
    text: String,
    is_open: bool,
    /// Its first and last line.
    lines: (usize, usize),
}

struct Reader {
    all: Vec<Block>,
    /// The innermost block that is open.
    tip: usize,
    links: Links,
    notes: Vec<String>,
    number: usize,
    line: String,
    /// Where the line is read, in bytes and in columns.
    at: usize,
    column: usize,
    is_in_tab: bool,
    /// The next sign that is no room.
    next: usize,
    next_column: usize,
    is_blank: bool,
    /// Whether every block that was open goes on in this line.
    is_all_open: bool,
    last_matched: usize,
    old_tip: usize,
}

enum Goes {
    On,
    Not,
    /// The line is done.
    Done,
}

enum Begins {
    Not,
    /// Blocks can begin in it.
    Holder,
    Leaf,
}

/// The text as a page of HTML.
pub fn read(text: &str, manner: Manner) -> String {
    let page = Block { what: What::Page, children: Vec::new(), parent: 0, text: String::new(), is_open: true, lines: (0, 0) };
    let mut reader = Reader {
        all: vec![page],
        tip: 0,
        links: Links::new(),
        notes: Vec::new(),
        number: 0,
        line: String::new(),
        at: 0,
        column: 0,
        is_in_tab: false,
        next: 0,
        next_column: 0,
        is_blank: false,
        is_all_open: true,
        last_matched: 0,
        old_tip: 0,
    };
    for line in text.lines() {
        reader.line.clear();
        reader.line += line;
        reader.take_line();
    }
    while reader.tip != 0 {
        reader.end(reader.tip, reader.number);
    }
    reader.page(manner)
}

fn is_room(byte: Option<u8>) -> bool {
    matches!(byte, Some(b' ' | b'\t'))
}

impl Reader {
    fn indent(&self) -> usize {
        self.next_column - self.column
    }

    fn is_set_in(&self) -> bool {
        self.indent() >= 4
    }

    fn byte(&self, at: usize) -> Option<u8> {
        self.line.as_bytes().get(at).copied()
    }

    fn rest(&self) -> &str {
        self.line.get(self.next..).unwrap_or_default()
    }

    fn find_next(&mut self) {
        let (mut at, mut column) = (self.at, self.column);
        while let Some(byte @ (b' ' | b'\t')) = self.byte(at) {
            column += if byte == b'\t' { 4 - column % 4 } else { 1 };
            at += 1;
        }
        (self.next, self.next_column) = (at, column);
        self.is_blank = at >= self.line.len();
    }

    fn go_to_next(&mut self) {
        (self.at, self.column, self.is_in_tab) = (self.next, self.next_column, false);
    }

    fn go_to_end(&mut self) {
        self.at = self.line.len();
    }

    /// Goes on by some columns; a tab can be passed in part.
    fn go(&mut self, columns: usize) {
        let mut left = columns;
        while left > 0
            && let Some(byte) = self.byte(self.at)
        {
            let width = if byte == b'\t' { 4 - self.column % 4 } else { 1 };
            self.is_in_tab = width > left;
            self.column += width.min(left);
            self.at += usize::from(!self.is_in_tab);
            left -= width.min(left);
        }
    }

    fn go_over_room(&mut self) {
        if is_room(self.byte(self.at)) {
            self.go(1);
        }
    }

    fn end(&mut self, block: usize, line: usize) {
        self.all[block].is_open = false;
        let last = self.all[block].children.last().map(|&child| self.all[child].lines.1);
        match self.all[block].what {
            What::Paragraph => self.find_links(block),
            What::SetIn => {
                let text = &mut self.all[block].text;
                text.truncate(text.trim_end_matches([' ', '\t', '\n']).len());
                text.push('\n');
            }
            What::Fenced { .. } | What::Html(1..=5) | What::Quote => self.all[block].lines.1 = line,
            _ => self.all[block].lines.1 = last.unwrap_or(self.all[block].lines.1),
        }
        self.tip = self.all[block].parent;
    }

    fn end_unmatched(&mut self) {
        while !self.is_all_open && self.old_tip != self.last_matched {
            let parent = self.all[self.old_tip].parent;
            self.end(self.old_tip, self.number - 1);
            self.old_tip = parent;
        }
        self.is_all_open = true;
    }

    fn can_hold(&self, block: usize, what: &What) -> bool {
        match self.all[block].what {
            What::Page | What::Quote | What::Item(_) | What::Note(_) => !matches!(what, What::Item(_)),
            What::List(_) => matches!(what, What::Item(_)),
            _ => false,
        }
    }

    fn add(&mut self, what: What) -> usize {
        while !self.can_hold(self.tip, &what) {
            self.end(self.tip, self.number - 1);
        }
        let lines = (self.number, self.number);
        self.all.push(Block { what, children: Vec::new(), parent: self.tip, text: String::new(), is_open: true, lines });
        let new = self.all.len() - 1;
        self.all[self.tip].children.push(new);
        self.tip = new;
        new
    }

    fn add_line(&mut self) {
        let room = if self.is_in_tab { 4 - self.column % 4 } else { 0 };
        let rest = self.line.get(self.at + usize::from(self.is_in_tab)..).unwrap_or_default();
        let tip = &mut self.all[self.tip];
        tip.text.extend(std::iter::repeat_n(' ', room));
        tip.text += rest;
        tip.text.push('\n');
        if !rest.trim_matches([' ', '\t']).is_empty() {
            tip.lines.1 = self.number;
        }
    }

    fn take_line(&mut self) {
        let (mut holder, mut depth) = (0, 0);
        self.old_tip = self.tip;
        (self.at, self.column, self.is_in_tab, self.is_blank) = (0, 0, false, false);
        self.number += 1;
        while let Some(last) = self.all[holder].children.last().copied().filter(|&last| self.all[last].is_open) {
            self.find_next();
            match self.goes_on(last) {
                Goes::On => holder = last,
                Goes::Not => break,
                Goes::Done => return,
            }
            depth += 1;
        }
        self.is_all_open = holder == self.old_tip;
        self.last_matched = holder;
        let mut is_done = self.all[holder].what.is_raw();
        while !is_done {
            self.find_next();
            match self.begins(holder, depth) {
                Begins::Not => {
                    self.go_to_next();
                    break;
                }
                Begins::Holder => holder = self.tip,
                Begins::Leaf => {
                    holder = self.tip;
                    is_done = true;
                }
            }
            depth += 1;
        }
        // A paragraph goes on in a line that only forgot the signs before it.
        if !self.is_all_open && !self.is_blank && self.all[self.tip].what == What::Paragraph {
            return self.add_line();
        }
        self.end_unmatched();
        let what = self.all[holder].what.clone();
        if what.is_raw() || what == What::Paragraph {
            self.add_line();
            if let What::Html(kind @ 1..=5) = what
                && ends_html(kind, &self.line)
            {
                self.end(holder, self.number);
            }
        } else if self.at < self.line.len() && !self.is_blank {
            self.add(What::Paragraph);
            self.go_to_next();
            self.add_line();
        }
    }

    /// Whether an open block goes on in this line.
    fn goes_on(&mut self, block: usize) -> Goes {
        match self.all[block].what {
            What::Page | What::List(_) => {}
            What::Quote => {
                if self.is_set_in() || self.byte(self.next) != Some(b'>') {
                    return Goes::Not;
                }
                self.go_to_next();
                self.go(1);
                self.go_over_room();
            }
            What::Item(_) if self.is_blank && self.all[block].children.is_empty() => return Goes::Not,
            What::Item(_) | What::Note(_) | What::SetIn if self.is_blank => {
                // Lines of code that have nothing but room can still have some of their own.
                if self.is_set_in() && self.all[block].what == What::SetIn { self.go(4) } else { self.go_to_next() }
            }
            What::Item(Marks { offset, padding, .. }) if self.indent() >= offset + padding => self.go(offset + padding),
            What::Note(_) | What::SetIn if self.is_set_in() => self.go(4),
            What::Fenced { sign, length, offset } => {
                let rest = self.rest();
                let count = rest.chars().take_while(|&other| other == sign).count();
                if !self.is_set_in() && count >= length && rest[count..].trim_matches([' ', '\t']).is_empty() {
                    self.end(block, self.number);
                    return Goes::Done;
                }
                (0..offset).for_each(|_| self.go_over_room());
            }
            What::Html(6 | 7) | What::Paragraph if self.is_blank => return Goes::Not,
            What::Html(_) | What::Paragraph => {}
            _ => return Goes::Not,
        }
        Goes::On
    }

    fn begins(&mut self, holder: usize, depth: usize) -> Begins {
        let is_in_paragraph = self.all[holder].what == What::Paragraph;
        let is_deep = depth >= DEEPEST;
        if self.is_set_in() {
            if self.is_blank || self.all[self.tip].what == What::Paragraph {
                return Begins::Not;
            }
            self.go(4);
            self.end_unmatched();
            self.add(What::SetIn);
            return Begins::Leaf;
        }
        let rest = self.rest().to_owned();
        if rest.starts_with('>') && !is_deep {
            self.go_to_next();
            self.go(1);
            self.go_over_room();
            self.end_unmatched();
            self.add(What::Quote);
            return Begins::Holder;
        }
        if let Some((level, text)) = heading(&rest) {
            self.end_unmatched();
            let block = self.add(What::Heading(level));
            self.all[block].text = text.to_owned();
            self.go_to_end();
            return Begins::Leaf;
        }
        if let Some((sign, length)) = fence(&rest) {
            let offset = self.indent();
            self.end_unmatched();
            self.add(What::Fenced { sign, length, offset });
            // What stands behind the signs becomes the first line of the text.
            self.go_to_next();
            self.go(length);
            return Begins::Leaf;
        }
        if let Some(kind) = begins_html(&rest) {
            let is_lazy = !self.is_all_open && !self.is_blank && self.all[self.tip].what == What::Paragraph;
            if kind < 7 || !is_in_paragraph && !is_lazy {
                self.end_unmatched();
                self.add(What::Html(kind));
                return Begins::Leaf;
            }
        }
        if is_in_paragraph && let Some(level) = underline(&rest) {
            self.end_unmatched();
            self.find_links(holder);
            if !self.all[holder].text.is_empty() {
                self.all[holder].what = What::Heading(level);
                self.all[holder].lines.1 = self.number;
                self.go_to_end();
                return Begins::Leaf;
            }
        }
        if is_rule(&rest) {
            self.end_unmatched();
            self.add(What::Rule);
            self.go_to_end();
            return Begins::Leaf;
        }
        if is_deep || is_in_paragraph && aligns(&rest).is_some() && rest.contains('|') {
            return Begins::Not;
        }
        if self.begins_item(holder, &rest) || !is_in_paragraph && self.begins_note(&rest) {
            return Begins::Holder;
        }
        Begins::Not
    }

    fn begins_item(&mut self, holder: usize, rest: &str) -> bool {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let sign = rest[digits..].chars().next().unwrap_or(' ');
        let (first, length) = match digits {
            0 if ['*', '+', '-'].contains(&sign) => (None, 1),
            1..=9 if ['.', ')'].contains(&sign) => (rest[..digits].parse::<u32>().ok(), digits + 1),
            _ => return false,
        };
        let is_in_paragraph = self.all[holder].what == What::Paragraph;
        let behind = &rest[length..];
        let is_empty = behind.trim_matches([' ', '\t']).is_empty();
        if !behind.is_empty() && !behind.starts_with([' ', '\t'])
            || is_in_paragraph && (is_empty || first.is_some_and(|first| first != 1))
        {
            return false;
        }
        let offset = self.indent();
        self.go_to_next();
        self.go(length);
        let begin = (self.at, self.column, self.is_in_tab);
        self.go(1);
        while self.column - begin.1 < 5 && is_room(self.byte(self.at)) {
            self.go(1);
        }
        let width = self.column - begin.1;
        let padding = if (1..5).contains(&width) && !is_empty {
            length + width
        } else {
            (self.at, self.column, self.is_in_tab) = begin;
            self.go_over_room();
            length + 1
        };
        let marks = Marks { sign, first, offset, padding };
        self.end_unmatched();
        let is_same =
            |what: &What| matches!(what, What::List(other) if other.sign == sign && other.first.is_some() == first.is_some());
        if !is_same(&self.all[self.tip].what) {
            self.add(What::List(marks));
        }
        self.add(What::Item(marks));
        true
    }

    fn begins_note(&mut self, rest: &str) -> bool {
        let Some(end) = rest.strip_prefix("[^").and_then(label_end).filter(|&end| end > 0 && rest[end + 3..].starts_with(':'))
        else {
            return false;
        };
        self.go_to_next();
        // The name can have letters of several bytes, and each is a column.
        self.at = self.next + end + 4;
        self.column += rest[..end + 4].chars().count();
        self.end_unmatched();
        let name = folded(&rest[2..end + 2]);
        let number = self.notes.len();
        // Only the first note of a name is one.
        self.notes.push(if self.notes.contains(&name) { String::new() } else { name });
        self.add(What::Note(number));
        true
    }

    /// Takes the places that links lead to by name from the beginning of a paragraph.
    fn find_links(&mut self, block: usize) {
        let text = std::mem::take(&mut self.all[block].text);
        let mut rest = text.as_str();
        while let Some((name, target, length)) = link(rest) {
            self.links.entry(folded(name)).or_insert(target);
            rest = &rest[length..];
        }
        rest.clone_into(&mut self.all[block].text);
    }

    /// Whether an empty line stands between items, or between the blocks of one.
    fn is_loose(&self, list: usize) -> bool {
        let is_apart = |blocks: &[usize]| blocks.windows(2).any(|two| self.all[two[1]].lines.0 > self.all[two[0]].lines.1 + 1);
        let items = &self.all[list].children;
        is_apart(items) || items.iter().any(|&item| is_apart(&self.all[item].children))
    }

    fn page(&self, manner: Manner) -> String {
        let mut out = String::new();
        self.write_all(0, false, manner, &mut out);
        if !self.notes.is_empty() {
            out += "<section class=\"footnotes\"><ol>\n";
            for at in 0..self.all.len() {
                if let What::Note(number) = self.all[at].what {
                    let _ = write!(out, "<li id=\"note-{}\">", number + 1);
                    self.write_all(at, false, manner, &mut out);
                    out += "</li>\n";
                }
            }
            out += "</ol></section>\n";
        }
        out
    }

    fn write_all(&self, parent: usize, is_tight: bool, manner: Manner, out: &mut String) {
        self.all[parent].children.iter().for_each(|&block| self.write(block, is_tight, manner, out));
    }

    fn write(&self, block: usize, is_tight: bool, manner: Manner, out: &mut String) {
        let Block { what, text, .. } = &self.all[block];
        let line = |text: &str| line::read(text, &self.links, &self.notes, manner);
        match what {
            What::Page | What::Note(_) | What::Item(_) => {}
            What::Paragraph if text.trim().is_empty() => {}
            What::Paragraph => match table(text) {
                Some((before, rows, aligns)) => {
                    if !before.is_empty() {
                        let _ = writeln!(out, "<p>{}</p>", line(before));
                    }
                    write_table(&rows, &aligns, &line, out);
                }
                None if is_tight => *out += &format!("{}\n", line(text)),
                None => *out += &format!("<p>{}</p>\n", line(text)),
            },
            What::Heading(level) => *out += &format!("<h{level}>{}</h{level}>\n", line(text)),
            What::Rule => *out += "<hr>\n",
            What::Html(_) => *out += text,
            What::SetIn => *out += &format!("<pre><code>{}</code></pre>\n", escaped(text)),
            What::Fenced { .. } => {
                let (told, text) = text.split_once('\n').unwrap_or((text, ""));
                let language = unescaped(told.split_whitespace().next().unwrap_or_default());
                let class =
                    if language.is_empty() { String::new() } else { format!(" class=\"language-{}\"", quoted(&language)) };
                *out += &format!("<pre><code{class}>{}</code></pre>\n", escaped(text));
            }
            What::Quote => {
                *out += "<blockquote>\n";
                self.write_all(block, false, manner, out);
                *out += "</blockquote>\n";
            }
            What::List(marks) => {
                let is_tight = !self.is_loose(block);
                let name = if marks.first.is_some() { "ol" } else { "ul" };
                let first = marks.first.map_or(String::new(), |first| format!(" start=\"{first}\""));
                *out += &format!("<{name}{first}>\n");
                for &item in &self.all[block].children {
                    *out += "<li>";
                    self.write_item(item, is_tight, manner, out);
                    *out += "</li>\n";
                }
                *out += &format!("</{name}>\n");
            }
        }
    }

    fn write_item(&self, item: usize, is_tight: bool, manner: Manner, out: &mut String) {
        let children = &self.all[item].children;
        let first = children.first().map(|&first| &self.all[first]).filter(|first| first.what == What::Paragraph);
        let task = first.and_then(|first| {
            let marks = [("[ ]", ""), ("[x]", " checked"), ("[X]", " checked")];
            let (mark, checked) = marks.into_iter().find(|(mark, _)| first.text.starts_with(mark))?;
            let rest = &first.text[mark.len()..];
            (rest.starts_with([' ', '\t', '\n']) && !rest.trim().is_empty()).then_some((rest, checked))
        });
        let Some((rest, checked)) = task else { return self.write_all(item, is_tight, manner, out) };
        let rest = line::read(rest, &self.links, &self.notes, manner);
        let (begin, end) = if is_tight { ("", "") } else { ("<p>", "</p>") };
        *out += &format!("{begin}<input type=\"checkbox\"{checked}> {rest}{end}\n");
        children[1..].iter().for_each(|&block| self.write(block, is_tight, manner, out));
    }
}

fn heading(rest: &str) -> Option<(u8, &str)> {
    let level = rest.bytes().take_while(|&byte| byte == b'#').count();
    let text = &rest[level..];
    if !(1..=6).contains(&level) || !(text.is_empty() || text.starts_with([' ', '\t'])) {
        return None;
    }
    let text = text.trim_matches([' ', '\t']);
    let open = text.trim_end_matches('#');
    let is_closed = open.is_empty() || open.ends_with([' ', '\t']);
    Some((level as u8, if is_closed { open.trim_end_matches([' ', '\t']) } else { text }))
}

fn fence(rest: &str) -> Option<(char, usize)> {
    let sign = rest.chars().next().filter(|sign| ['`', '~'].contains(sign))?;
    let length = rest.chars().take_while(|&other| other == sign).count();
    (length >= 3 && !(sign == '`' && rest[length..].contains('`'))).then_some((sign, length))
}

fn underline(rest: &str) -> Option<u8> {
    let rest = rest.trim_end_matches([' ', '\t']);
    let is_all = |sign: char| !rest.is_empty() && rest.chars().all(|other| other == sign);
    if is_all('=') { Some(1) } else { is_all('-').then_some(2) }
}

fn is_rule(rest: &str) -> bool {
    let Some(sign) = rest.chars().next().filter(|sign| ['*', '-', '_'].contains(sign)) else { return false };
    rest.chars().all(|other| other == sign || other == ' ' || other == '\t') && rest.matches(sign).count() >= 3
}

/// The rule by which a line begins a part in HTML.
fn begins_html(rest: &str) -> Option<u8> {
    const BLOCKS: &str = " address article aside base basefont blockquote body caption center col colgroup dd details dialog dir div dl dt \
        fieldset figcaption figure footer form frame frameset h1 h2 h3 h4 h5 h6 head header hr html iframe legend li link main menu \
        menuitem nav noframes ol optgroup option p param search section summary table tbody td tfoot th thead title tr track ul ";
    let inner = rest.strip_prefix('<')?;
    let is_letter = |sign: char| sign.is_ascii_alphabetic();
    match () {
        () if inner.starts_with("!--") => return Some(2),
        () if inner.starts_with('?') => return Some(3),
        () if inner.starts_with("![CDATA[") => return Some(5),
        () if inner.strip_prefix('!').is_some_and(|inner| inner.starts_with(is_letter)) => return Some(4),
        () => {}
    }
    let open = inner.strip_prefix('/').unwrap_or(inner);
    let end = open.find(|sign: char| !sign.is_ascii_alphanumeric()).unwrap_or(open.len());
    let (name, behind) = (open[..end].to_ascii_lowercase(), &open[end..]);
    let is_ended = behind.is_empty() || behind.starts_with([' ', '\t', '>']);
    let is_raw = ["pre", "script", "style", "textarea"].contains(&name.as_str());
    if is_raw && is_ended && open.len() == inner.len() {
        return Some(1);
    }
    if !name.is_empty() && BLOCKS.contains(&format!(" {name} ")) && (is_ended || behind.starts_with("/>")) {
        return Some(6);
    }
    let length = html_length(rest).filter(|_| open.starts_with(is_letter) && !is_raw)?;
    rest[length..].trim_matches([' ', '\t']).is_empty().then_some(7)
}

fn ends_html(kind: u8, line: &str) -> bool {
    match kind {
        1 => {
            let line = line.to_ascii_lowercase();
            ["</pre>", "</script>", "</style>", "</textarea>"].iter().any(|end| line.contains(end))
        }
        2 => line.contains("-->"),
        3 => line.contains("?>"),
        4 => line.contains('>'),
        _ => line.contains("]]>"),
    }
}

/// The name, the address and the title of a place at the beginning of a text, and how long that is.
fn link(text: &str) -> Option<(&str, (String, String), usize)> {
    let inner = text.strip_prefix('[')?;
    let end = label_end(inner).filter(|&end| !inner[..end].trim().is_empty() && inner[end + 1..].starts_with(':'))?;
    let mut at = end + 3;
    at += room(&text[at..]);
    let (address, length) = line::address(&text[at..]).filter(|&(_, length)| length > 0)?;
    at += length;
    let line_end = |at: usize| {
        let rest = text[at..].trim_start_matches([' ', '\t']);
        (rest.is_empty() || rest.starts_with('\n')).then(|| text.len() - rest.len() + usize::from(!rest.is_empty()))
    };
    let gap = room(&text[at..]);
    if let Some((title, length)) = line::title(&text[at + gap..]).filter(|_| gap > 0)
        && let Some(done) = line_end(at + gap + length)
    {
        return Some((&inner[..end], (address, title), done));
    }
    Some((&inner[..end], (address, String::new()), line_end(at)?))
}

/// The cells of a line of a table.
fn cells(line: &str) -> Vec<String> {
    let line = line.trim_matches([' ', '\t']);
    let mut cells = vec![String::new()];
    let mut signs = line.strip_prefix('|').unwrap_or(line).chars().peekable();
    let mut is_ended = false;
    while let Some(sign) = signs.next() {
        is_ended = sign == '|';
        if is_ended {
            cells.push(String::new());
            continue;
        }
        let Some(cell) = cells.last_mut() else { break };
        match signs.peek() {
            Some('|') if sign == '\\' => cell.extend(signs.next()),
            Some('\\') if sign == '\\' => {
                cell.push(sign);
                cell.extend(signs.next());
            }
            _ => cell.push(sign),
        }
    }
    if is_ended {
        cells.pop();
    }
    cells.iter().map(|cell| cell.trim().to_owned()).collect()
}

/// The sides on which the columns stand, if the line tells nothing else.
fn aligns(line: &str) -> Option<Vec<Align>> {
    let align = |cell: &String| {
        let dashes = cell.strip_prefix(':').unwrap_or(cell);
        let dashes = dashes.strip_suffix(':').unwrap_or(dashes);
        let is_right = !dashes.is_empty() && dashes.bytes().all(|sign| sign == b'-');
        is_right.then_some(match (cell.starts_with(':'), cell.ends_with(':')) {
            (true, true) => Align::Middle,
            (true, _) => Align::Left,
            (_, true) => Align::Right,
            _ => Align::Usual,
        })
    };
    line.contains('-').then(|| cells(line).iter().map(align).collect())?
}

/// Whether a line of the text can stand below the names of a table. Only the reader knows whether it does.
pub fn may_have_table(text: &str) -> bool {
    let mut above = "";
    text.lines().any(|line| {
        let line = line.trim_start_matches([' ', '\t', '>']);
        let has_bar = line.contains('|') || above.contains('|');
        above = line;
        has_bar && line.starts_with(['|', ':', '-']) && aligns(line).is_some()
    })
}

type Piped<'a> = (&'a str, Vec<Vec<String>>, Vec<Align>);

/// A paragraph that is a table, or ends with one: the lines before it, its rows, and the sides of its columns.
fn table(text: &str) -> Option<Piped<'_>> {
    let lines: Vec<&str> = text.lines().collect();
    let (at, aligns) = (1..lines.len()).find_map(|at| {
        let aligns = aligns(lines[at])?;
        let has_bar = lines[at - 1].contains('|') || lines[at].contains('|');
        (has_bar && cells(lines[at - 1]).len() == aligns.len()).then_some((at - 1, aligns))
    })?;
    let before = lines[..at].iter().map(|line| line.len() + 1).sum::<usize>();
    let rows = lines[at..].iter().enumerate().filter(|(number, _)| *number != 1).map(|(_, line)| cells(line)).collect();
    Some((text[..before].trim_end_matches('\n'), rows, aligns))
}

fn write_table(rows: &[Vec<String>], aligns: &[Align], line: &dyn Fn(&str) -> String, out: &mut String) {
    *out += "<table>\n";
    // A table without names of columns has an empty line for them.
    let has_names = rows[0].iter().any(|name| !name.is_empty());
    for (number, row) in rows.iter().enumerate().skip(usize::from(!has_names)) {
        let name = if number == 0 { "th" } else { "td" };
        *out += if number == 0 { "<thead><tr>" } else { "<tr>" };
        for (at, align) in aligns.iter().enumerate() {
            let side = match align {
                Align::Left => " align=\"left\"",
                Align::Middle => " align=\"center\"",
                Align::Right => " align=\"right\"",
                _ => "",
            };
            let cell = row.get(at).map(|cell| line(cell)).unwrap_or_default();
            *out += &format!("<{name}{side}>{cell}</{name}>");
        }
        *out += if number == 0 { "</tr></thead>\n" } else { "</tr>\n" };
    }
    *out += "</table>\n";
}
