//! A document of what a file says about its own parts.

use std::collections::{HashMap, HashSet};

use super::super::lines::{CONTENTS, field_of};
use super::super::slides::{DRAWINGS, EDGES};
use super::super::{Align, Block, Field, Item, List, Marker, Piece, Style, Table, What, Words, trimmed};
use super::row::{self, Row, Sign, signed};
use super::text::{Kind, Text, breaks, is_heading};
use super::{Levels, Maker, table};
use crate::pdf::{self, Area, Kid, Part, Word};

/// What stands in a paragraph.
enum Bit {
    Words(Vec<Word>),
    Picture(Piece),
}

struct Reader<'m, 'a> {
    maker: &'m mut Maker<'a>,
    words: HashMap<(usize, u32), Vec<Word>>,
    pictures: HashMap<(usize, u32), Vec<usize>>,
    /// Whether the file says which paragraphs are headings.
    has_heads: bool,
    levels: Levels,
    /// The names of the notes, and their numbers.
    notes: Vec<(String, usize)>,
    /// Where the last paragraph begins, whether that is behind the sign of an item, and where those outside of lists do.
    begin: Option<f64>,
    behind: Option<f64>,
    usual: Vec<f64>,
    /// The page on which the last table ends.
    table: Option<usize>,
    /// How many lists are open.
    inside: usize,
    /// The notes something led to already.
    told: HashSet<usize>,
    /// Whether the next line may begin with the sign of an item, and what was found there.
    sign: Option<Option<Sign>>,
    /// Where the words are that were read last.
    reach: Option<Area>,
    /// Where they stand.
    page: usize,
    /// Where the lines of one page begin and end.
    lines: Option<(usize, Vec<(f64, f64)>)>,
}

/// Whether it never stands in a line of a text.
fn is_block(role: &str) -> bool {
    const ROLES: [&str; 26] = [
        "Document",
        "Part",
        "Art",
        "Sect",
        "Div",
        "Aside",
        "BlockQuote",
        "Caption",
        "TOC",
        "TOCI",
        "Index",
        "P",
        "L",
        "LI",
        "LBody",
        "Table",
        "THead",
        "TBody",
        "TFoot",
        "TR",
        "TH",
        "TD",
        "Pre",
        "Form",
        "Artifact",
        "DocumentFragment",
    ];
    ROLES.contains(&role) || is_heading_role(role)
}

fn is_note(role: &str) -> bool {
    matches!(role, "Note" | "FENote" | "Footnote" | "Endnote")
}

fn is_heading_role(role: &str) -> bool {
    level_of(role).is_some() || role == "H"
}

fn level_of(role: &str) -> Option<u8> {
    match role {
        "Title" => Some(1),
        _ => role.strip_prefix('H').and_then(|level| level.parse().ok()).filter(|level| *level > 0).map(|level: u8| level.min(6)),
    }
}

fn each<'p>(parts: &'p [Kid], see: &mut dyn FnMut(&'p Kid)) {
    for kid in parts {
        see(kid);
        if let Kid::Part(part) = kid {
            each(&part.kids, see);
        }
    }
}

/// Reads the document by its own parts. False when it says too little of them.
pub fn read(maker: &mut Maker) -> bool {
    /// Of the letters, how many must be in some part.
    const ENOUGH: f64 = 0.98;
    let parts: Vec<Kid> = pdf::parts(maker.source).into_iter().map(Kid::Part).collect();
    let (mut told, mut heads, mut notes) = (HashSet::new(), 0, Vec::new());
    each(&parts, &mut |kid| match kid {
        Kid::Mark { page, number } => {
            told.insert((*page, *number));
        }
        Kid::Part(part) => {
            heads += usize::from(is_heading_role(&part.role));
            if is_note(&part.role) {
                notes.push(part);
            }
        }
    });
    let (mut words, mut pictures) = (HashMap::<_, Vec<Word>>::new(), HashMap::<_, Vec<usize>>::new());
    let (mut inside, mut all, mut has_edges) = (0, 0, false);
    let mut outside = vec![HashSet::new(); maker.sheets.len()];
    for (page, sheet) in maker.sheets.iter().enumerate() {
        for (at, word) in sheet.words.iter().enumerate() {
            let letters = word.text.chars().count();
            let mark = word.tag.map(|tag| (page, tag)).filter(|mark| told.contains(mark));
            if let Some(mark) = mark {
                words.entry(mark).or_default().push(word.clone());
                inside += letters;
            }
            if word.is_outside && mark.is_none() {
                has_edges = true;
                outside[page].insert(at);
            }
            all += if word.is_outside && mark.is_none() { 0 } else { letters };
        }
        for (at, picture) in sheet.pictures.iter().enumerate() {
            if let Some(tag) = picture.tag {
                pictures.entry((page, tag)).or_default().push(at);
            }
        }
    }
    if all == 0 || (inside as f64) < ENOUGH * all as f64 {
        return false;
    }
    maker.outside = outside;
    let mut reader = Reader {
        maker,
        words,
        pictures,
        has_heads: false,
        levels: Levels::default(),
        notes: Vec::new(),
        told: HashSet::new(),
        begin: None,
        behind: None,
        usual: Vec::new(),
        table: None,
        inside: 0,
        sign: None,
        reach: None,
        page: 0,
        lines: None,
    };
    // Some call only the first of their headings one.
    reader.has_heads = heads * 3 >= reader.find_levels(&parts).max(1);
    for part in notes {
        reader.read_note(part);
    }
    let blocks = reader.blocks(&parts, 0);
    let is_empty = blocks.is_empty();
    maker.document.blocks = blocks;
    if has_edges {
        maker.document.lose(EDGES);
    }
    !is_empty
}

impl Reader<'_, '_> {
    /// Collects how the headings look when only that tells them.
    fn find_levels(&mut self, parts: &[Kid]) -> usize {
        let mut found = Vec::new();
        let mut open: Vec<&Kid> = parts.iter().collect();
        while let Some(kid) = open.pop() {
            let Kid::Part(part) = kid else { continue };
            if matches!(part.role.as_str(), "Table" | "L" | "TOC") {
                continue;
            }
            if part.role == "P" {
                let mut words = Vec::new();
                each(&part.kids, &mut |kid| {
                    if let Kid::Mark { page, number } = kid {
                        words.extend(self.words.get(&(*page, *number)).into_iter().flatten().cloned());
                    }
                });
                let rows = row::in_order(&words);
                if !rows.is_empty() && is_heading(&rows, &self.maker.looks) {
                    found.push(heading(rows));
                }
            }
            open.extend(&part.kids);
        }
        self.levels = Levels::of(&found.iter().collect::<Vec<_>>(), &self.maker.looks);
        found.len()
    }

    fn read_note(&mut self, part: &Part) {
        let mut blocks = self.blocks(&part.kids, 1);
        let name = blocks.first_mut().and_then(Block::words_mut).and_then(|words| {
            let What::Text(text) = &mut words.first_mut()?.what else { return None };
            let count = text.chars().take_while(|sign| sign.is_ascii_digit() || "*†‡§¶".contains(*sign)).count();
            let name: String = text.chars().take(count).collect();
            *text = text.chars().skip(count).collect::<String>().trim_start_matches(['.', ')', ' ']).to_owned();
            *words = trimmed(std::mem::take(words));
            Some(name).filter(|name| !name.is_empty())
        });
        let number = self.maker.document.notes.len();
        self.notes.push((name.unwrap_or_default(), number));
        self.maker.document.notes.push(blocks);
    }

    fn is_line(&self, kid: &Kid) -> bool {
        match kid {
            Kid::Mark { .. } => true,
            // What a note says stands at the place that leads to it.
            Kid::Part(part) => is_note(&part.role) || !is_block(&part.role) && part.kids.iter().all(|kid| self.is_line(kid)),
        }
    }

    fn blocks(&mut self, kids: &[Kid], depth: usize) -> Vec<Block> {
        let mut out = Vec::new();
        let mut at = 0;
        while at < kids.len() {
            let count = kids[at..].iter().take_while(|kid| self.is_line(kid)).count();
            if count > 0 {
                let mut bits = Vec::new();
                kids[at..at + count].iter().for_each(|kid| self.collect(kid, &mut bits));
                out.extend(self.paragraph(bits, "P"));
                at += count;
                continue;
            }
            if let Some((code, count)) = self.code(&kids[at..]) {
                out.push(code);
                at += count;
                continue;
            }
            if let Kid::Part(part) = &kids[at] {
                let before = out.len();
                self.begin = None;
                self.part(part, depth, &mut out);
                self.go_on(part, before, &mut out);
            }
            at += 1;
        }
        out
    }

    /// Lines of code that are told as a paragraph each, and how many those are.
    fn code(&self, kids: &[Kid]) -> Option<(Block, usize)> {
        if self.maker.looks.is_even {
            return None;
        }
        let (mut rows, mut count, mut lines) = (Vec::new(), 0, 0);
        for (at, kid) in kids.iter().enumerate() {
            let Kid::Part(part) = kid else { break };
            if !matches!(part.role.as_str(), "P" | "Code" | "Pre" | "Span" | "Div") {
                break;
            }
            let mut words = Vec::new();
            let mut is_plain = true;
            each(&part.kids, &mut |kid| match kid {
                Kid::Mark { page, number } => {
                    is_plain &= !self.pictures.contains_key(&(*page, *number));
                    words.extend(self.words.get(&(*page, *number)).into_iter().flatten().cloned());
                }
                Kid::Part(part) => is_plain &= !matches!(part.role.as_str(), "Figure" | "Table" | "L"),
            });
            if !is_plain || words.iter().any(|word| !word.is_even) {
                break;
            }
            if !words.is_empty() {
                rows.extend(row::in_order(&words));
                (count, lines) = (at + 1, lines + 1);
            }
        }
        // One line alone can also be a name.
        (lines > 1)
            .then(|| (Block::Code { language: String::new(), text: Text { kind: Kind::Code, ..heading(rows) }.code() }, count))
    }

    /// Word parts a list from the paragraphs that belong to its last item; only where they begin tells it.
    fn go_on(&mut self, part: &Part, before: usize, out: &mut Vec<Block>) {
        const NEAR: f64 = 1.0;
        if self.inside > 0 {
            return;
        }
        fn put(list: &mut List, own: Block) {
            let Some(item) = list.items.last_mut() else { return };
            if let Some(Block::List(inner)) = item.blocks.last_mut() {
                return put(inner, own);
            }
            item.blocks.push(own);
            list.is_tight = false;
        }
        if part.role == "BlockQuote" && before > 0 && out.len() == before + 1 {
            // Every paragraph of a quotation can be told as one of its own.
            if let [Block::Quote(known), Block::Quote(own)] = &mut out[before - 1..] {
                known.append(own);
                out.pop();
            }
        }
        if part.role == "Table" {
            let mut pages: Option<(usize, usize)> = None;
            each(&part.kids, &mut |kid| {
                if let Kid::Mark { page, .. } = kid {
                    pages = Some(pages.map_or((*page, *page), |(first, last)| (first.min(*page), last.max(*page))));
                }
            });
            let is_next = pages.zip(self.table).is_some_and(|((first, _), last)| first == last + 1);
            let width = |table: &Table| table.rows.iter().map(|row| row.iter().map(|field| field.across).sum::<usize>()).max();
            if is_next
                && before > 0
                && out.len() == before + 1
                && let [Block::Table(known), Block::Table(rest)] = &mut out[before - 1..=before]
                && width(known) == width(rest)
            {
                table::go_on(known, std::mem::take(rest));
                out.pop();
            }
            self.table = pages.map(|(_, last)| last);
        }
        if part.role == "L" {
            let end = out.len().min(before + 1);
            if before > 0
                && let [Block::List(known), Block::List(next)] = &mut out[before - 1..end]
            {
                let is_next = known.first + known.items.len() as u32 == next.first;
                if known.marker == next.marker && known.marker != Marker::Dot && is_next {
                    known.items.append(&mut next.items);
                    out.remove(before);
                }
            }
            self.behind = self.begin;
            return;
        }
        let begin = self.begin;
        let is_near = |place: &f64| begin.is_some_and(|begin| (begin - place).abs() < NEAR);
        let is_same = self.behind.as_ref().is_some_and(is_near) && !self.usual.iter().any(is_near);
        if part.role != "P" || !is_same || out.len() != before + 1 || !matches!(out[before], Block::Paragraph { .. }) {
            self.behind = None;
            self.usual.extend(begin.filter(|_| !self.usual.iter().any(is_near)));
            return;
        }
        if let Some(own) = out.pop() {
            match out.last_mut() {
                Some(Block::List(list)) => put(list, own),
                _ => out.push(own),
            }
        }
    }

    fn part(&mut self, part: &Part, depth: usize, out: &mut Vec<Block>) {
        match part.role.as_str() {
            "Artifact" => {}
            "TOC" | "TOCI" => self.maker.document.lose(CONTENTS),
            role if is_note(role) => {}
            "L" => out.extend(self.list(part, depth)),
            "Table" => out.extend(self.table(part, depth)),
            "BlockQuote" => {
                let inner = self.blocks(&part.kids, depth + 1);
                if !inner.is_empty() {
                    out.push(Block::Quote(inner));
                }
            }
            role @ ("P" | "Code" | "Caption" | "Pre") | role if part.kids.iter().all(|kid| self.is_line(kid)) => {
                let mut bits = Vec::new();
                part.kids.iter().for_each(|kid| self.collect(kid, &mut bits));
                out.extend(self.paragraph(bits, role));
            }
            role if is_heading_role(role) => {
                let mut bits = Vec::new();
                self.collect_all(&part.kids, &mut bits);
                out.extend(self.paragraph(bits, role));
            }
            _ => out.extend(self.blocks(&part.kids, depth + 1)),
        }
    }

    fn collect_all(&mut self, kids: &[Kid], bits: &mut Vec<Bit>) {
        kids.iter().for_each(|kid| self.collect(kid, bits));
    }

    fn collect(&mut self, kid: &Kid, bits: &mut Vec<Bit>) {
        match kid {
            Kid::Mark { page, number } => {
                let mark = (*page, *number);
                for at in self.pictures.get(&mark).cloned().unwrap_or_default() {
                    self.show(*page, at, "", bits);
                }
                if let Some(words) = self.words.get(&mark) {
                    self.page = *page;
                    match bits.last_mut() {
                        Some(Bit::Words(before)) => before.extend(words.iter().cloned()),
                        _ => bits.push(Bit::Words(words.clone())),
                    }
                }
            }
            Kid::Part(part) if part.role == "Figure" => {
                let mut found = Vec::new();
                each(&part.kids, &mut |kid| {
                    if let Kid::Mark { page, number } = kid {
                        let own = self.pictures.get(&(*page, *number)).into_iter().flatten();
                        found.extend(own.map(|&at| (*page, at)));
                    }
                });
                let words = part.words.split_whitespace().collect::<Vec<_>>().join(" ");
                if found.is_empty() {
                    let place = part.page.zip(part.place);
                    let area = place.and_then(|(page, place)| Some((page, self.maker.sheets[page].area_of(place)?)));
                    let own = area.and_then(|(page, area)| self.maker.drawn(page, area, &words));
                    if own.is_none() {
                        self.maker.document.lose(DRAWINGS);
                        self.collect_all(&part.kids, bits);
                    }
                    bits.extend(own.map(Bit::Picture));
                }
                for (page, at) in found {
                    self.show(page, at, &words, bits);
                }
            }
            Kid::Part(part) if part.role == "Artifact" || is_note(&part.role) => {}
            Kid::Part(part) => self.collect_all(&part.kids, bits),
        }
    }

    fn show(&mut self, page: usize, at: usize, words: &str, bits: &mut Vec<Bit>) {
        const SMALLEST: f64 = 6.0;
        let area = self.maker.sheets[page].pictures[at].area;
        if area.width().min(area.height()) > SMALLEST {
            bits.extend(self.maker.shown(page, at, words).map(Bit::Picture));
        }
    }

    fn paragraph(&mut self, bits: Vec<Bit>, role: &str) -> Option<Block> {
        let (mut words, mut all) = (Words::new(), Vec::new());
        let looks = self.maker.looks;
        let is_single = bits.len() == 1;
        for bit in bits {
            let own = match bit {
                Bit::Picture(piece) => {
                    words.push(piece);
                    continue;
                }
                Bit::Words(own) => own,
            };
            let mut rows = row::in_order(&own);
            for row in &rows {
                self.reach = Some(self.reach.map_or(row.area, |reach| reach.with(row.area)));
            }
            if let (Some(None), Some((sign, rest))) = (self.sign, rows.first().and_then(signed)) {
                self.sign = Some(Some(sign));
                rows[0] = rest;
            }
            self.begin = rows.first().map(|row| row.area.left).or(self.begin);
            self.refer(&mut rows);
            let is_code = matches!(role, "Code" | "Pre") || rows.len() > 1;
            if is_single && is_code && !looks.is_even && !rows.is_empty() && rows.iter().all(|row| row.is_even) {
                let text = Text { kind: Kind::Code, ..heading(rows) };
                return Some(Block::Code { language: String::new(), text: text.code() });
            }
            let breaks = if is_heading_role(role) { Vec::new() } else { breaks(&rows, self.end(&rows)) };
            words.extend(row::sewn(&rows, &breaks, &self.maker.known));
            all.extend(rows);
        }
        let mut words = trimmed(words);
        if words.is_empty() {
            return None;
        }
        let first = all.first().and_then(|row| row.words.first()).cloned();
        super::see_even(&mut self.maker.even, &all);
        let is_turned = all.iter().flat_map(|row| &row.words).any(|word| row::has_left(&word.text));
        let align = if self.inside > 0 || is_turned || all.is_empty() {
            Align::Usual
        } else {
            self.maker.align(self.page, all.iter().map(|row| (row.area, row.size)))
        };
        let level = match level_of(role) {
            Some(level) => Some(level),
            None if role == "H" => Some(2),
            None if role == "P" && !self.has_heads && self.sign.is_none() && is_heading(&all, &looks) => {
                Some(self.levels.level(&heading(all), &looks))
            }
            None => None,
        };
        let Some(level) = level else { return Some(Block::Paragraph { words, align }) };
        let head = &mut self.maker.heads[usize::from(level.clamp(1, 6)) - 1];
        *head = head.take().or(first);
        let is_bold = |piece: &Piece| !matches!(piece.what, What::Text(_)) || piece.style.has(Style::BOLD);
        if words.iter().all(is_bold) {
            words.iter_mut().for_each(|piece| piece.style.set(Style::BOLD, false));
        }
        Some(Block::Heading { level, words: trimmed(words), align })
    }

    /// How far the lines go on that begin where these do. Nothing when something stands beside these, as they may have less room.
    fn end(&mut self, rows: &[row::Row]) -> Option<f64> {
        const NEAR: f64 = 2.0;
        let area = rows.iter().map(|row| row.area).reduce(Area::with).filter(|_| rows.len() > 1 && self.inside == 0)?;
        let sheet = &self.maker.sheets[self.page];
        if self.lines.as_ref().is_none_or(|(page, _)| *page != self.page) {
            let rows = row::blocks(&sheet.words).into_iter().flatten();
            self.lines = Some((self.page, rows.map(|row| (row.area.left, row.area.right)).collect()));
        }
        let is_level = |other: &Area| other.top < area.bottom && other.bottom > area.top && other.right > area.right + NEAR;
        let words = sheet.words.iter().map(|word| &word.area);
        let pictures = sheet.pictures.iter().map(|picture| &picture.area);
        if words
            .chain(pictures)
            .chain(&sheet.lines)
            .chain(&sheet.boxes)
            .any(|other| is_level(other) && other.left > area.left + NEAR)
        {
            return None;
        }
        let (_, lines) = self.lines.as_ref()?;
        let ends = lines.iter().filter(|(left, _)| (left - area.left).abs() < NEAR).map(|(_, right)| *right);
        ends.max_by(f64::total_cmp).filter(|end| *end > area.right + NEAR)
    }

    /// Leads the raised numbers to their notes.
    fn refer(&mut self, rows: &mut [Row]) {
        if self.notes.is_empty() {
            return;
        }
        for row in rows {
            for at in row.raised().collect::<Vec<_>>() {
                let word = &mut row.words[at];
                // Names begin anew in every part of a text, and one note can be told several times.
                let places: Vec<usize> = (0..self.notes.len()).filter(|&at| self.notes[at].0 == word.text).collect();
                if let Some(&place) = places.iter().find(|at| !self.told.contains(at)).or(places.last()) {
                    word.note = Some(self.notes[place].1);
                    self.told.insert(place);
                }
            }
        }
    }

    fn list(&mut self, part: &Part, depth: usize) -> Vec<Block> {
        let mut lists: Vec<List> = Vec::new();
        let mut next = 0;
        let mut items: Vec<&Part> = Vec::new();
        let mut inner = Vec::new();
        for kid in &part.kids {
            match kid {
                // Some put a list that belongs to an item beside it.
                Kid::Part(own) if own.role == "L" => inner.push((items.len(), own)),
                // Browsers do not always call them items.
                Kid::Part(item) => items.push(item),
                Kid::Mark { .. } => {}
            }
        }
        let count = items.len();
        self.inside += 1;
        for (at, item) in items.into_iter().enumerate() {
            let outer = self.sign.replace(None);
            let mut blocks = Vec::new();
            let is_label = |kid: &Kid| matches!(kid, Kid::Part(part) if part.role == "Lbl");
            for kids in item.kids.chunk_by(|one, next| is_label(one) == is_label(next)) {
                if is_label(&kids[0]) && self.sign == Some(None) {
                    self.sign = Some(self.label(kids));
                } else {
                    blocks.extend(self.blocks(kids, depth + 1));
                }
            }
            let sign = std::mem::replace(&mut self.sign, outer).flatten();
            for (_, own) in inner.iter().filter(|(place, _)| *place == at + 1) {
                blocks.extend(self.list(own, depth + 1));
            }
            if blocks.is_empty() && count == 1 {
                continue;
            }
            // Lists that follow each other are often told as one.
            let (marker, number) = sign.map_or((Marker::Dot, next), |sign| (sign.marker, sign.number));
            let item = Item { is_done: sign.and_then(|sign| sign.is_done), blocks };
            match lists.last_mut() {
                Some(list) if sign.is_none() || list.marker == marker && (marker == Marker::Dot || number == next) => {
                    list.items.push(item);
                }
                _ => lists.push(List { marker, first: number.max(1), is_tight: true, items: vec![item] }),
            }
            next = number + 1;
        }
        self.inside -= 1;
        let is_plain = |item: &Item| item.blocks.iter().filter(|block| !matches!(block, Block::List(_))).count() < 2;
        lists.iter_mut().for_each(|list| list.is_tight = list.items.iter().all(is_plain));
        lists.into_iter().map(Block::List).collect()
    }

    fn label(&mut self, kids: &[Kid]) -> Option<Sign> {
        let mut words = Vec::new();
        each(kids, &mut |kid| {
            if let Kid::Mark { page, number } = kid {
                words.extend(self.words.get(&(*page, *number)).into_iter().flatten().cloned());
            }
        });
        // A sign is only one before something else.
        let last = words.last()?.clone();
        words.push(Word {
            text: "a".into(),
            area: Area { left: last.area.right + last.size, right: last.area.right + 2.0 * last.size, ..last.area },
            ..last
        });
        Some(
            signed(row::in_order(&words).first()?)
                .map_or(Sign { marker: Marker::Dot, number: 1, is_done: None, is_certain: true }, |(sign, _)| sign),
        )
    }

    fn table(&mut self, part: &Part, depth: usize) -> Vec<Block> {
        fn rows_of<'p>(part: &'p Part, out: &mut Vec<&'p Part>, title: &mut Vec<&'p Part>) {
            for kid in &part.kids {
                match kid {
                    Kid::Part(row) if row.role == "TR" => out.push(row),
                    Kid::Part(own) if own.role == "Caption" => title.push(own),
                    Kid::Part(own) if own.role != "Table" => rows_of(own, out, title),
                    _ => {}
                }
            }
        }
        let (mut rows, mut titles) = (Vec::new(), Vec::new());
        rows_of(part, &mut rows, &mut titles);
        let outer = self.sign.take();
        let mut made = Table::default();
        let mut places = Vec::new();
        for title in titles {
            let mut bits = Vec::new();
            self.collect_all(&title.kids, &mut bits);
            if let Some(Block::Paragraph { words, .. }) = self.paragraph(bits, "Caption") {
                made.title = words;
            }
        }
        for row in rows {
            let (mut fields, mut own, mut is_head) = (Vec::new(), Vec::new(), true);
            for kid in &row.kids {
                let Kid::Part(cell) = kid else { continue };
                is_head &= cell.role == "TH";
                let before = self.reach.take();
                let had_heads = std::mem::replace(&mut self.has_heads, true);
                let blocks = self.blocks(&cell.kids, depth + 1);
                self.has_heads = had_heads;
                own.push(self.reach);
                self.reach = before;
                fields.push(Field { across: cell.across, down: cell.down, ..field_of(blocks) });
            }
            if fields.is_empty() {
                continue;
            }
            made.heads += usize::from(is_head && made.heads == made.rows.len());
            made.rows.push(fields);
            places.push(own);
        }
        self.sign = outer;
        let count = made.rows.iter().map(Vec::len).max().unwrap_or(0);
        let is_whole = made.rows.iter().flatten().all(|field| field.across * field.down == 1);
        if is_whole {
            // Empty cells at the end are not always told.
            made.rows.iter_mut().for_each(|row| row.resize_with(count, Field::default));
            places.iter_mut().for_each(|row: &mut Vec<Option<Area>>| row.resize(count, None));
        }
        if made.rows.is_empty() {
            return Vec::new();
        }
        if is_whole {
            table::align(&mut made, &places, count, self.maker.looks.size);
        }
        table::settle(&mut made, is_whole);
        match super::super::lines::unframed(&mut made) {
            Some(blocks) => blocks,
            None => vec![Block::Table(made)],
        }
    }
}

fn heading(rows: Vec<Row>) -> Text {
    Text { kind: Kind::Heading, rows, breaks: Vec::new(), start: 0.0, is_full: false, is_loose: false, next: None }
}
