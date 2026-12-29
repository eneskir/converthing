//! Writes rich text (version 1.9 of its description) in letters that every program reads.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::rc::Rc;

use super::super::docx::{Ready, WIDE_TABLES, size_of, widths};
use super::super::setting::{Edge, Head, PAGE, Setting};
use super::super::web::{is_mostly_turned, is_turned};
use super::super::{
    Align, Block, Document, Item, List, Marker, Piece, Place, Shown, Source, Style, Table, What, columns, grid, plain,
};
use crate::kind::Kind;

/// The room between the margins of a page of A4, in twentieths of a point.
const STEP: usize = 720;
const DEEPEST: usize = 8;

const QUOTE: usize = 7;
const CODE: usize = 8;
const CAPTION: usize = 9;
const LISTED: usize = 10;
const NOTE: usize = 11;
const QUOTED_LIST: usize = 12;

/// The first of the fonts and of the colours that only headings have, by their levels.
const HEAD_FONTS: usize = 3;
const HEAD_COLOURS: usize = 5;

fn begin(setting: &Setting) -> String {
    let mut out = format!(
        "{{\\rtf1\\ansi\\ansicpg1252\\deff0\\uc1\n\
         {{\\fonttbl{{\\f0\\fswiss\\fcharset0 {};}}{{\\f1\\fmodern\\fcharset0 Consolas;}}{{\\f2\\fnil\\fcharset0 Segoe UI Symbol;}}",
        signs(&setting.font)
    );
    for (at, head) in setting.heads.iter().enumerate() {
        if let Some(font) = &head.font {
            let _ = write!(out, "{{\\f{}\\fnil\\fcharset0 {};}}", HEAD_FONTS + at, signs(font));
        }
    }
    out += "}\n{\\colortbl;\\red5\\green99\\blue193;\\red242\\green242\\blue242;\\red166\\green166\\blue166;\\red255\\green255\\blue0;";
    if setting.heads.iter().any(|head| head.colour.is_some()) {
        for head in &setting.heads {
            let [red, green, blue] = head.colour.unwrap_or_default();
            let _ = write!(out, "\\red{red}\\green{green}\\blue{blue};");
        }
    }
    let _ = write!(out, "}}\n{{\\stylesheet{{{}\\f0\\fs{} Normal;}}\n", usual(setting), setting.size);
    out
}

/// The room between lines and behind a paragraph.
fn usual(setting: &Setting) -> String {
    let after = setting.after;
    setting.line.map_or_else(|| format!("\\sa{after}\\sl264\\slmult1"), |line| format!("\\sa{after}\\sl{line}\\slmult0"))
}

#[derive(Clone, Copy)]
struct Spot {
    indent: usize,
    room: usize,
    /// In a quotation: how many lists are around it there.
    quote: Option<usize>,
    is_cell: bool,
    /// Of a list: its number, how deep it is, and the sign of this item.
    depth: usize,
    is_loose: bool,
}

struct Writer<'a> {
    document: &'a Document,
    /// Whether the next paragraph follows a table.
    is_after_table: bool,
    pictures: &'a [Option<Ready>],
    out: String,
    /// What was said last of a paragraph and of a row. It holds for the next ones until something else is said.
    said: String,
    said_of_row: String,
    lists: Vec<Numbered>,
    places: HashMap<Rc<str>, usize>,
    notes: Vec<usize>,
    is_in_note: bool,
    is_turned: bool,
    losses: Vec<&'static str>,
}

struct Numbered {
    marker: Marker,
    is_done: Option<bool>,
    first: u32,
    depth: usize,
}

pub fn write(document: &Document, name: &str, pictures: &[Option<Ready>]) -> (String, Vec<&'static str>) {
    let mut writer = Writer {
        document,
        is_after_table: false,
        pictures,
        out: String::new(),
        said: String::new(),
        said_of_row: String::new(),
        lists: Vec::new(),
        places: HashMap::new(),
        notes: Vec::new(),
        is_in_note: false,
        is_turned: is_mostly_turned(&document.blocks),
        losses: Vec::new(),
    };
    let spot = Spot { indent: 0, room: document.setting.room().0, quote: None, is_cell: false, depth: 0, is_loose: false };
    writer.blocks(&document.blocks, spot);
    let setting = &document.setting;
    let mut out = begin(setting);
    for level in 1..=6 {
        let _ = writeln!(out, "{{\\s{level}{} heading {level};}}", heading(setting, level));
    }
    for (number, name) in [
        (QUOTE, "Quote"),
        (CODE, "Source Code"),
        (CAPTION, "caption"),
        (LISTED, "List Paragraph"),
        (NOTE, "footnote text"),
        (QUOTED_LIST, "Quote List"),
    ] {
        let _ = writeln!(out, "{{\\s{number}{} {name};}}", look_of(setting, number));
    }
    out += "}\n";
    list_table(&writer.lists, &mut out);
    let _ = write!(out, "{{\\info{{\\title {}}}", signs(&document.name().unwrap_or_else(|| name.to_owned())));
    if !document.author.is_empty() {
        let _ = write!(out, "{{\\author {}}}", signs(&document.author));
    }
    let ((wide, high), [left, top, right, bottom]) = (setting.page, setting.margins);
    let lying = if wide > high { "\\landscape" } else { "" };
    let _ =
        write!(out, "}}\n\\paperw{wide}\\paperh{high}{lying}\\margl{left}\\margr{right}\\margt{top}\\margb{bottom}\\viewkind1\n");
    if setting.first != 1 {
        let _ = write!(out, "\\pgnstart{}", setting.first);
    }
    if setting.begins_bare() {
        out += "\\titlepg";
    }
    for (edge, (name, far)) in setting.edges.iter().zip([("header", "headery"), ("footer", "footery")]) {
        if edge.lines.is_empty() {
            continue;
        }
        let _ = write!(out, "\\{far}{}", edge.far);
        let lines: Vec<String> = edge.lines.iter().map(|line| edge_line(line, setting.room().0, edge)).collect();
        let lines = lines.join("\\par\n");
        for name in [name, &format!("{name}f")].into_iter().take(1 + usize::from(setting.begins_bare() && edge.is_on_first)) {
            let _ = writeln!(out, "{{\\{name} {lines}\\par}}");
        }
    }
    out += &writer.out;
    (out + "}\n", writer.losses)
}

/// What runs over the text or below it, its three parts each at its stop.
fn edge_line([left, middle, right]: &[String; 3], room: usize, edge: &Edge) -> String {
    let (size, look) = (edge.size, if edge.is_italic { "\\i" } else { "" });
    let mut out = format!("\\pard\\plain\\ql\\tqc\\tx{}\\tqr\\tx{room}\\f0{look}\\fs{size} ", room / 2);
    let stops = if !right.is_empty() { 2 } else { usize::from(!middle.is_empty()) };
    for (at, part) in [left, middle, right].into_iter().enumerate().take(stops + 1) {
        out += if at > 0 { "\\tab " } else { "" };
        for (place, text) in part.split(PAGE).enumerate() {
            out += if place > 0 { "{\\field{\\*\\fldinst PAGE}{\\fldrslt 1}}" } else { "" };
            out += &signs(text);
        }
    }
    out
}

fn heading(setting: &Setting, level: usize) -> String {
    let Head { font, size, before, is_bold, is_italic, colour } = &setting.heads[level - 1];
    let font = if font.is_some() { HEAD_FONTS + level - 1 } else { 0 };
    let mut out = format!("\\sb{before}\\sa120\\keep\\keepn\\outlinelevel{}\\f{font}", level - 1);
    out += if *is_bold { "\\b" } else { "" };
    out += if *is_italic { "\\i" } else { "" };
    if colour.is_some() {
        let _ = write!(out, "\\cf{}", HEAD_COLOURS + level - 1);
    }
    let _ = write!(out, "\\fs{size}");
    out
}

/// What a style says, which has to be said again wherever it is used.
fn look_of(setting: &Setting, style: usize) -> String {
    let (usual, size, small) = (usual(setting), setting.size, setting.smaller());
    match style {
        1..=6 => heading(setting, style),
        QUOTE => format!("{usual}\\brdrl\\brdrs\\brdrw45\\brsp200\\brdrcf3\\f0\\fs{size}"),
        CODE => format!("\\sa{}\\cbpat2\\f1\\fs{small}", setting.after),
        CAPTION => format!("{usual}\\keepn\\f0\\i\\fs{size}"),
        LISTED | QUOTED_LIST => format!("{usual}\\contextualspace\\f0\\fs{size}"),
        NOTE => format!("\\f0\\fs{small}"),
        _ => format!("{usual}\\f0\\fs{size}"),
    }
}

fn sign_of(list: &Numbered, level: usize) -> String {
    match list.is_done {
        Some(is_done) => if is_done { "☑" } else { "☐" }.to_owned(),
        None if list.marker == Marker::Dot => ["•", "◦", "▪"][level % 3].to_owned(),
        None => String::new(),
    }
}

fn list_table(lists: &[Numbered], out: &mut String) {
    if lists.is_empty() {
        return;
    }
    // Each has nine levels, so lists of one kind share them, but not a list and the one inside it, which would count together.
    let mut kinds: Vec<&Numbered> = Vec::new();
    let mut kind_of = Vec::new();
    for list in lists {
        let known =
            kinds.iter().position(|kind| (kind.marker, kind.is_done, kind.depth) == (list.marker, list.is_done, list.depth));
        kind_of.push(known.unwrap_or(kinds.len()) + 1);
        if known.is_none() {
            kinds.push(list);
        }
    }
    *out += "{\\*\\listtable\n";
    for (at, list) in kinds.into_iter().enumerate() {
        let number = at + 1;
        let _ = write!(out, "{{\\list\\listtemplateid{number}\\listhybrid");
        for level in 0..=DEEPEST {
            let sign = sign_of(list, level);
            let kind = match list.marker {
                _ if !sign.is_empty() => 23,
                Marker::LargeRoman => 1,
                Marker::SmallRoman => 2,
                Marker::LargeLetter => 3,
                Marker::SmallLetter => 4,
                _ => 0,
            };
            // The text begins with how many signs it has; one of them stands for the number.
            let (text, places) = if sign.is_empty() {
                (format!("\\'02\\'{level:02x}."), "\\'01;")
            } else {
                (format!("\\'01{}", signs(&sign)), ";")
            };
            let font = if list.is_done.is_some() { "\\f2" } else { "\\f0" };
            let _ = write!(
                out,
                "{{\\listlevel\\levelnfc{kind}\\levelnfcn{kind}\\leveljc0\\leveljcn0\\levelfollow0\\levelstartat1\\levelspace0\\levelindent0\
                 {{\\leveltext {text};}}{{\\levelnumbers{places}}}{font}\\fi-360\\li{}}}",
                STEP * (level + 1)
            );
        }
        let _ = writeln!(out, "{{\\listname ;}}\\listid{number}}}");
    }
    *out += "}\n{\\*\\listoverridetable\n";
    for (at, (list, kind)) in lists.iter().zip(kind_of).enumerate() {
        let _ = write!(out, "{{\\listoverride\\listid{kind}\\listoverridecount");
        // The format knows one level that begins anew, or all nine.
        let levels = match (list.is_done, list.marker) {
            (Some(_), _) | (None, Marker::Dot) => 0,
            _ if list.depth == 0 => 1,
            _ => DEEPEST + 1,
        };
        let _ = write!(out, "{levels}");
        for level in 0..levels {
            // Those that are left as they are have to be there too.
            *out += "{\\lfolevel";
            if level == list.depth {
                let _ = write!(out, "\\listoverridestartat\\levelstartat{}", list.first);
            }
            out.push('}');
        }
        let _ = writeln!(out, "\\ls{}}}", at + 1);
    }
    *out += "}\n";
}

impl Writer<'_> {
    /// Says how the next paragraph looks, unless it looks like the one before.
    fn say(&mut self, said: String) {
        if self.said != said {
            self.out += &said;
            self.said = said;
        }
    }

    /// An empty paragraph between tables, or the end of one.
    fn part(&mut self, words: &str) {
        self.out += "\\pard\\plain";
        self.out += words;
        self.out.push('\n');
        (self.said, self.said_of_row) = (String::new(), String::new());
    }

    fn blocks(&mut self, blocks: &[Block], spot: Spot) {
        let mut is_after_table = false;
        for block in blocks {
            // Tables that touch each other would be one.
            let is_table = matches!(block, Block::Table(_));
            if is_after_table && is_table {
                self.part("\\par");
            }
            self.is_after_table = is_after_table;
            self.block(block, spot, None);
            is_after_table = is_table;
        }
    }

    fn block(&mut self, block: &Block, spot: Spot, item: Option<(usize, u32)>) {
        match block {
            Block::Heading { level, words, align } => {
                self.paragraph(words, *align, usize::from((*level).clamp(1, 6)), spot, item);
            }
            Block::Paragraph { words, align } => {
                self.paragraph(words, *align, self.usual_style(spot), spot, item);
            }
            Block::Rule => {
                self.begin(0, Align::Usual, self.is_turned, spot, item);
                self.out += "\\brdrb\\brdrs\\brdrw15\\brdrcf3\\par\n";
                self.said.clear();
            }
            Block::Quote(blocks) => {
                let inner = Spot { indent: spot.indent + STEP, room: spot.room.saturating_sub(STEP), quote: Some(0), ..spot };
                self.blocks(blocks, inner);
            }
            Block::Code { text, .. } => {
                let words = [Piece::text(text.strip_suffix('\n').unwrap_or(text), Style::default())];
                self.paragraph(&words, Align::Usual, CODE, spot, item);
            }
            Block::List(list) => self.list(list, spot),
            Block::Table(table) => self.table(table, spot),
        }
    }

    fn usual_style(&self, spot: Spot) -> usize {
        match spot {
            _ if self.is_in_note => NOTE,
            Spot { quote: Some(0), .. } => QUOTE,
            Spot { quote: Some(_), .. } => QUOTED_LIST,
            Spot { depth, .. } if depth > 0 => LISTED,
            _ => 0,
        }
    }

    fn list(&mut self, list: &List, spot: Spot) {
        let depth = spot.depth.min(DEEPEST);
        let mut signs: Vec<(Option<bool>, usize)> = Vec::new();
        for item in &list.items {
            if !signs.iter().any(|(is_done, _)| *is_done == item.is_done) {
                self.lists.push(Numbered { marker: list.marker, is_done: item.is_done, first: list.first.min(32_767), depth });
                signs.push((item.is_done, self.lists.len()));
            }
        }
        let inner = Spot {
            indent: spot.indent + STEP,
            room: spot.room.saturating_sub(STEP),
            depth: spot.depth + 1,
            is_loose: !list.is_tight,
            quote: spot.quote.map(|lists| lists + 1),
            ..spot
        };
        let mut count = list.first.min(32_767);
        for Item { is_done, blocks } in &list.items {
            let own = signs.iter().find(|(known, _)| known == is_done).map_or(1, |(_, number)| *number);
            let item = Some((own, count));
            count += u32::from(is_done.is_none());
            match blocks.split_first() {
                Some((block @ (Block::Paragraph { .. } | Block::Heading { .. }), rest)) => {
                    self.block(block, inner, item);
                    self.blocks(rest, inner);
                }
                _ => {
                    self.paragraph(&[], Align::Usual, self.usual_style(inner), inner, item);
                    self.blocks(blocks, inner);
                }
            }
        }
    }

    /// Everything that is said of a paragraph before its words.
    fn begin(&mut self, style: usize, align: Align, is_turned: bool, spot: Spot, item: Option<(usize, u32)>) {
        let mut out = String::from("\\pard\\plain");
        if style > 0 {
            let _ = write!(out, "\\s{style}");
        }
        if spot.is_cell {
            out += "\\intbl";
        }
        out += match (align, is_turned) {
            (Align::Usual, true) | (Align::Right, _) => "\\qr",
            (Align::Usual, false) | (Align::Left, _) => "\\ql",
            (Align::Middle, _) => "\\qc",
            (Align::Both, _) => "\\qj",
        };
        out += if is_turned { "\\rtlpar" } else { "\\ltrpar" };
        let look = look_of(&self.document.setting, style);
        let look = if spot.is_loose { look.replace("\\contextualspace", "") } else { look };
        out += if spot.is_cell { look.strip_prefix("\\sa160").unwrap_or(&look) } else { &look };
        // Nothing else keeps it off the table.
        if std::mem::take(&mut self.is_after_table) && !(1..=6).contains(&style) {
            let _ = write!(out, "\\sb{}", self.document.setting.after);
        }
        if spot.indent > 0 {
            let first = if item.is_some() { -360 } else { 0 };
            // In a paragraph that runs from right to left, it is set in on the other side.
            let _ = write!(out, "\\fi{first}{}{}\\lin{}", if is_turned { "\\ri" } else { "\\li" }, spot.indent, spot.indent);
        }
        let Some((number, count)) = item else {
            // Without it a digit at the beginning of the text would belong to the word before.
            out.push(' ');
            return self.say(out);
        };
        {
            let list = &self.lists[number - 1];
            let sign = Some(sign_of(list, list.depth)).filter(|sign| !sign.is_empty());
            let shown = sign.unwrap_or_else(|| format!("{}.", list.marker.shown(count)));
            let font = if list.is_done.is_some() { "\\f2" } else { "\\f0" };
            let _ = write!(out, "\\ls{number}\\ilvl{}", list.depth);
            let shown = format!("{{\\listtext{font} {}\\tab}}", signs(&shown));
            self.say(out);
            self.out += &shown;
        }
    }

    fn paragraph(&mut self, words: &[Piece], align: Align, style: usize, spot: Spot, item: Option<(usize, u32)>) {
        let is_turned = is_turned(&plain(words)).unwrap_or(self.is_turned);
        self.begin(style, align, is_turned, spot, item);
        self.words(words, spot);
        self.out += "\\par\n";
    }

    fn words(&mut self, words: &[Piece], spot: Spot) {
        let mut link: Option<&Rc<str>> = None;
        for piece in words {
            if piece.link.as_ref() != link {
                if link.is_some() {
                    self.out += "}}";
                }
                link = piece.link.as_ref();
                if let Some(address) = link {
                    let field = match address.strip_prefix('#') {
                        Some(name) => format!("\\\\l \"{}\"", self.place(name)),
                        None => format!("\"{}\"", signs(&address.trim().replace('"', "%22"))),
                    };
                    let _ = write!(self.out, "{{\\field{{\\*\\fldinst HYPERLINK {field}}}{{\\fldrslt ");
                }
            }
            self.piece(piece, spot);
        }
        if link.is_some() {
            self.out += "}}";
        }
    }

    /// The name of a place, in letters that need no signs of their own.
    fn place(&mut self, name: &str) -> String {
        let next = self.places.len() + 1;
        format!("place{}", self.places.entry(name.into()).or_insert(next))
    }

    fn piece(&mut self, piece: &Piece, spot: Spot) {
        match &piece.what {
            What::Text(text) => {
                let look = look(piece);
                if look.is_empty() {
                    self.out += &signs(text);
                } else {
                    let _ = write!(self.out, "{{{look} {}}}", signs(text));
                }
            }
            What::Break => self.out += "\\line ",
            What::Name(name) => {
                let name = self.place(name);
                let _ = write!(self.out, "{{\\*\\bkmkstart {name}}}{{\\*\\bkmkend {name}}}");
            }
            What::Note(note) => self.note(*note),
            What::Picture(shown) => self.picture(shown, piece, spot),
        }
    }

    fn note(&mut self, note: usize) {
        let blocks = self.document.notes.get(note).map_or(&[][..], Vec::as_slice);
        if self.is_in_note {
            let words = blocks.iter().map(|block| plain(block.words())).collect::<Vec<_>>();
            self.out += &signs(&format!(" ({})", words.join(" ")));
            return;
        }
        let known = self.notes.iter().position(|&other| other == note);
        let number = known.unwrap_or(self.notes.len()) + 1;
        if known.is_some() {
            let _ = write!(self.out, "{{\\field{{\\*\\fldinst NOTEREF _Note{number} \\\\h}}{{\\fldrslt {{\\super {number}}}}}}}");
            return;
        }
        self.notes.push(note);
        let _ = write!(self.out, "{{\\*\\bkmkstart _Note{number}}}{{\\super\\chftn}}{{\\footnote");
        let spot =
            Spot { indent: 0, room: self.document.setting.room().0, quote: None, is_cell: false, depth: 0, is_loose: false };
        self.is_in_note = true;
        let around = std::mem::take(&mut self.said);
        let begin = self.out.len();
        self.blocks(blocks, spot);
        self.is_in_note = false;
        self.said = around;
        // The mark stands behind all that is said of the first paragraph, and the last one ends with the note.
        let look = look_of(&self.document.setting, NOTE);
        let at = self.out[begin..].find(&look).map_or(begin, |at| begin + at + look.len());
        self.out.insert_str(at, "{\\super\\chftn}");
        let end = self.out.trim_end_matches("\\par\n").len().max(at);
        self.out.truncate(end);
        let _ = write!(self.out, "}}{{\\*\\bkmkend _Note{number}}}");
    }

    fn picture(&mut self, shown: &Shown, piece: &Piece, spot: Spot) {
        let ready = if let Source::Inside(at) = shown.source {
            self.pictures.get(at).and_then(Option::as_ref).map(|ready| (at, ready))
        } else {
            None
        };
        let Some((at, ready)) = ready else {
            let address = if let Source::Address(address) = &shown.source { address.to_string() } else { String::new() };
            let words = if shown.words.is_empty() { address.clone() } else { shown.words.clone() };
            let link = piece.link.clone().or(address.contains("://").then(|| address.into()));
            let is_new = link != piece.link;
            let piece = Piece { link, ..Piece::text(words, piece.style) };
            return if is_new { self.words(&[piece], spot) } else { self.piece(&piece, spot) };
        };
        const TWENTIETH: u64 = 635;
        let own = self.document.pictures[at].size;
        let (width, height) = size_of(shown, own, (spot.room, self.document.setting.room().1));
        let kind = if ready.kind == Kind::Jpeg { "jpegblip" } else { "pngblip" };
        self.out += "{\\*\\shppict{\\pict";
        if !shown.words.is_empty() {
            let _ = write!(self.out, "{{\\*\\picprop{{\\sp{{\\sn wzDescription}}{{\\sv {}}}}}}}", signs(&shown.words));
        }
        let _ = writeln!(
            self.out,
            "\\{kind}\\picw{}\\pich{}\\picwgoal{}\\pichgoal{}",
            own.0,
            own.1,
            width / TWENTIETH,
            height / TWENTIETH
        );
        self.out.reserve(ready.bytes.len() * 2 + ready.bytes.len() / 32);
        for line in ready.bytes.chunks(64) {
            for byte in line {
                let digit = |value: u8| char::from(b"0123456789abcdef"[usize::from(value)]);
                self.out.push(digit(byte >> 4));
                self.out.push(digit(byte & 15));
            }
            self.out.push('\n');
        }
        self.out += "}}";
    }

    fn table(&mut self, table: &Table, spot: Spot) {
        const MOST: usize = 63;
        if !table.title.is_empty() {
            self.paragraph(&table.title, Align::Usual, CAPTION, spot, None);
        }
        let rows = grid(table);
        let width = rows.iter().map(Vec::len).max().unwrap_or(0);
        // Tables in tables become lines of text there, as many programs know no others.
        if spot.is_cell || self.is_in_note {
            for row in &rows {
                let words: Vec<String> = row
                    .iter()
                    .filter_map(|place| place.field())
                    .map(|field| field.blocks.iter().map(|block| plain(block.words())).collect::<Vec<_>>().join(" "))
                    .collect();
                let words = [Piece::text(words.join("\t"), Style::default())];
                self.paragraph(&words, Align::Usual, 0, spot, None);
            }
            return;
        }
        if width > MOST && !self.losses.contains(&WIDE_TABLES) {
            self.losses.push(WIDE_TABLES);
        }
        for from in (0..width).step_by(MOST) {
            if from > 0 {
                self.part("\\par");
            }
            let count = MOST.min(width - from);
            self.rows(&columns(&rows, from, count), table.heads, count, spot);
        }
        self.part("");
    }

    fn rows(&mut self, rows: &[Vec<Place>], heads: usize, width: usize, spot: Spot) {
        let widths = widths(rows, width, spot.room);
        let first = rows.iter().flatten().filter_map(|place| place.field()).flat_map(|field| &field.blocks);
        let is_turned = first.filter_map(|block| is_turned(&plain(block.words()))).next().unwrap_or(self.is_turned);
        for (number, row) in rows.iter().enumerate() {
            let is_head = number < heads;
            let mut out = format!("\\trowd\\trgaph108\\trleft{}{}", spot.indent, if is_turned { "\\rtlrow" } else { "" });
            if is_head {
                out += "\\trhdr";
            }
            let mut cells = Vec::new();
            let (mut at, mut right) = (0, spot.indent);
            while at < width {
                let place = row.get(at).copied().unwrap_or(Place::Empty);
                let across = match place {
                    Place::Cell(_, (across, _)) | Place::Below(across) => across.min(width - at),
                    _ => 1,
                };
                right += widths[at..at + across].iter().sum::<usize>();
                out += match place {
                    Place::Cell(_, (_, down)) if down > 1 => "\\clvmgf",
                    Place::Below(_) => "\\clvmrg",
                    _ => "",
                };
                for side in ["t", "l", "b", "r"] {
                    let _ = write!(out, "\\clbrdr{side}\\brdrs\\brdrw10\\brdrcf3");
                }
                let _ = write!(out, "{}\\cellx{right}", if is_head { "\\clcbpat2" } else { "" });
                cells.push(place);
                at += across;
            }
            out.push('\n');
            if self.said_of_row != out {
                self.out += &out;
                self.said_of_row = out;
            }
            for place in cells {
                self.cell(place, is_head, spot);
            }
            self.out += "\\row\n";
        }
    }

    fn cell(&mut self, place: Place, is_head: bool, spot: Spot) {
        let spot = Spot { indent: 0, room: spot.room / 2, quote: None, is_cell: true, is_loose: false, ..spot };
        let blocks = place.field().map_or(&[][..], |field| &field.blocks);
        for block in blocks {
            let mut block = block.clone();
            if let Block::Paragraph { words, align } = &mut block {
                if *align == Align::Usual {
                    *align = place.field().map(|field| field.align).unwrap_or_default();
                }
                if is_head {
                    words.iter_mut().for_each(|piece| piece.style.set(Style::BOLD, true));
                }
            }
            self.block(&block, spot, None);
        }
        if blocks.is_empty() {
            self.say("\\pard\\plain\\intbl".to_owned());
        } else {
            // The end of the cell ends its last paragraph too.
            self.out.truncate(self.out.trim_end_matches("\\par\n").len());
        }
        self.out += "\\cell\n";
    }
}

fn look(piece: &Piece) -> String {
    let mut out = String::new();
    if piece.link.is_some() {
        out += "\\cf1\\ul";
    }
    for (mark, word) in [
        (Style::CODE, "\\f1\\fs20"),
        (Style::BOLD, "\\b"),
        (Style::ITALIC, "\\i"),
        (Style::STRUCK, "\\strike"),
        (Style::MARKED, "\\highlight4"),
        (Style::RAISED, "\\super"),
    ] {
        if piece.style.has(mark) {
            out += word;
        }
    }
    if piece.style.has(Style::UNDER) && piece.link.is_none() {
        out += "\\ul";
    }
    if piece.style.has(Style::LOWERED) && !piece.style.has(Style::RAISED) {
        out += "\\sub";
    }
    out
}

/// Text in the letters of English, and all others by their number.
fn signs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for sign in text.chars() {
        match sign {
            '\\' | '{' | '}' => {
                out.push('\\');
                out.push(sign);
            }
            '\n' => out += "\\line ",
            '\t' => out += "\\tab ",
            '\u{A0}' => out += "\\~",
            ' '..='~' => out.push(sign),
            _ if sign.is_control() => {}
            _ => {
                for half in sign.encode_utf16(&mut [0; 2]) {
                    let _ = write!(out, "\\u{}?", *half as i16);
                }
            }
        }
    }
    out
}
