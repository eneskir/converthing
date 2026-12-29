//! Turns the blocks of a document into strips that pages are filled with.

use super::super::web::is_turned;
use super::super::{Align, Block, Item, List, Marker, Piece, Style, plain};
use super::line::{Look, Text};
use super::tree::{Node, Tree};
use super::{Area, Band, Colour, Manner, Paint, Part, Setter, Slab, TEXT, name_of_mark, name_of_note};

/// Below this, text is not set in any further: what is left of a line would hold too few words.
const NARROWEST: f64 = 110.0;

/// How a heading is set, with the room above and below it.
fn heading(level: u8) -> (Manner, f64, f64) {
    let bold = |size: f64, leading: f64| Manner { size, leading, is_bold: true, ..Manner::TEXT };
    match level {
        0 | 1 => (bold(22.0, 28.0), 30.0, 10.0),
        2 => (bold(16.0, 21.0), 24.0, 7.0),
        3 => (bold(13.0, 18.0), 19.0, 5.0),
        4 => (bold(11.0, 16.0), 15.0, 3.0),
        5 => (bold(10.0, 16.0), 14.0, 2.0),
        _ => (Manner { colour: Colour::GREY, ..bold(10.0, 16.0) }, 14.0, 2.0),
    }
}

/// The room around strips that belong together.
fn apart(slabs: &mut [Slab], above: f64, below: f64) {
    if let Some(first) = slabs.first_mut() {
        first.above = first.above.max(above);
    }
    if let Some(last) = slabs.last_mut() {
        last.below = last.below.max(below);
    }
}

/// Which way the first words in these blocks run.
pub fn way(blocks: &[Block]) -> Option<bool> {
    blocks.iter().find_map(|block| is_turned(&plain(block.words())).or_else(|| block.children().into_iter().find_map(way)))
}

impl Area {
    /// Set in on the side where the writing begins, as long as enough is left.
    fn set_in(self, by: f64, is_turned: bool) -> Self {
        match self.width() - by < NARROWEST {
            true => self,
            false if is_turned => Self { right: self.right - by, ..self },
            false => Self { left: self.left + by, ..self },
        }
    }
}

impl Setter<'_> {
    /// The number of a note, counted from 0. Its text will stand at the foot of the page of its first mark.
    pub fn note(&mut self, note: usize) -> usize {
        self.notes.iter().position(|known| *known == note).unwrap_or_else(|| {
            self.notes.push(note);
            self.notes.len() - 1
        })
    }

    pub fn blocks(&mut self, blocks: &[Block], manner: &Manner, area: Area, depth: usize, node: Node) -> Vec<Slab> {
        blocks.iter().flat_map(|block| self.block(block, manner, area, depth, node)).collect()
    }

    fn block(&mut self, block: &Block, manner: &Manner, area: Area, depth: usize, node: Node) -> Vec<Slab> {
        match block {
            Block::Heading { level, words, align } => self.heading(*level, words, *align, manner, area, node),
            Block::Paragraph { words, align } => {
                let node = self.tree.node(node, "P");
                let mut slabs = self.paragraph(words, *align, manner, area, node);
                apart(&mut slabs, manner.gap, manner.gap);
                slabs
            }
            Block::List(list) => self.list(list, manner, area, depth, node),
            Block::Quote(blocks) => self.quote(blocks, manner, area, depth, node),
            Block::Code { text, .. } => self.code(text, manner, area, node),
            Block::Table(table) => self.table(table, manner, area, depth, node),
            Block::Rule => {
                const THICK: f64 = 0.5;
                let line = Paint::Fill { width: area.width(), height: THICK, colour: Colour::HAIR };
                let mut slab = Slab { height: THICK, ..Slab::default() };
                slab.parts.push(Part::new(area.left, 0.0, None, line));
                (slab.above, slab.below) = (manner.leading, manner.leading);
                vec![slab]
            }
        }
    }

    fn heading(&mut self, level: u8, words: &[Piece], align: Align, outer: &Manner, area: Area, node: Node) -> Vec<Slab> {
        const NAMES: [&str; 6] = ["H1", "H2", "H3", "H4", "H5", "H6"];
        let (mut manner, above, below) = heading(level);
        // In a cell or a note no letters are much larger than the text around them.
        if outer.size < Manner::TEXT.size {
            let size = manner.size.min(outer.size * 1.15);
            manner = Manner { size, leading: size * 1.4, ..manner };
        }
        let node = self.tree.node(node, NAMES[usize::from(level.clamp(1, 6)) - 1]);
        let mut slabs = self.paragraph(words, align, &manner, area, node);
        let title: String = plain(words).split_whitespace().collect::<Vec<_>>().join(" ");
        if let Some(first) = slabs.first_mut().filter(|_| !title.is_empty()) {
            first.parts.push(Part::new(area.left, 0.0, None, Paint::Heading { level, title: title.into() }));
        }
        slabs.iter_mut().for_each(|slab| slab.is_tied = true);
        apart(&mut slabs, above, below);
        slabs
    }

    fn quote(&mut self, blocks: &[Block], manner: &Manner, area: Area, depth: usize, node: Node) -> Vec<Slab> {
        const WIDE: f64 = 2.0;
        const SET_IN: f64 = 15.0;
        let is_turned = way(blocks).unwrap_or(self.is_turned);
        let node = self.tree.node(node, "BlockQuote");
        let inner = area.set_in(SET_IN, is_turned);
        let mut slabs = self.blocks(blocks, manner, inner, depth, node);
        if inner.width() < area.width() {
            let left = if is_turned { area.right - WIDE } else { area.left };
            band(&mut slabs, left, WIDE, Colour::HAIR);
        }
        apart(&mut slabs, manner.gap + 2.0, manner.gap + 2.0);
        slabs
    }

    fn list(&mut self, list: &List, manner: &Manner, area: Area, depth: usize, node: Node) -> Vec<Slab> {
        const LEAST: f64 = 18.0;
        const TIGHT: f64 = 2.0;
        const BETWEEN: f64 = 6.5;
        let node = self.tree.node(node, "L");
        if list.marker != Marker::Dot {
            self.tree.say(node, "/A<</O/List/ListNumbering/Decimal>>");
        }
        let is_turned = list.items.iter().find_map(|item| way(&item.blocks)).unwrap_or(self.is_turned);
        let marks: Vec<String> = list.items.iter().enumerate().map(|(at, item)| mark(list, at, item, depth)).collect();
        let widest = marks.iter().max_by_key(|mark| mark.len()).cloned().unwrap_or_default();
        let mut trial = Text::default();
        trial.add(widest.chars(), &manner.look(Style::default(), None));
        let by = (self.widths(&trial).1 + BETWEEN).max(LEAST * manner.size / Manner::TEXT.size);
        let inner = area.set_in(by, is_turned);
        let mut slabs = Vec::new();
        for (item, mark) in list.items.iter().zip(marks) {
            let node = self.tree.node(node, "LI");
            let label = self.tree.node(node, "Lbl");
            let label = self.tree.slot(label);
            let body = self.tree.node(node, "LBody");
            let mut of_item = self.blocks(&item.blocks, manner, inner, depth + 1, body);
            if of_item.is_empty() {
                of_item.push(manner.slab());
            }
            if inner.width() < area.width() {
                let place = match is_turned {
                    true => Area { left: inner.right + BETWEEN, right: area.right },
                    false => Area { left: area.left, right: inner.left - BETWEEN },
                };
                let align = if is_turned { Align::Left } else { Align::Right };
                self.set_beside(
                    &mark,
                    (align, is_turned),
                    &manner.look(Style::default(), Some(label)),
                    manner,
                    place,
                    &mut of_item[0],
                );
            }
            let room = if list.is_tight { TIGHT } else { manner.gap };
            of_item[0].above = room;
            if let Some(last) = of_item.last_mut() {
                last.below = last.below.min(room);
            }
            slabs.extend(of_item);
        }
        apart(&mut slabs, manner.gap, manner.gap);
        slabs
    }

    /// Sets a few letters beside the first line of a strip.
    pub fn set_beside(
        &mut self,
        letters: &str,
        (align, is_turned): (Align, bool),
        look: &Look,
        manner: &Manner,
        area: Area,
        slab: &mut Slab,
    ) {
        let mut text = Text::default();
        text.add(letters.chars(), look);
        let mut lines = Vec::new();
        self.lines(&text, align, is_turned, manner, area, &mut lines);
        let Some(line) = lines.into_iter().next() else { return };
        let down = if slab.rows.is_none() && slab.base > 0.0 { slab.base - line.base } else { 0.0 };
        let parts = line.parts.into_iter().map(|part| Part { y: part.y + down, ..part });
        // What is beside a line is read before it.
        slab.parts.splice(0..0, parts);
    }

    pub fn note_at_foot(&mut self, number: usize, note: usize) -> Vec<Slab> {
        const SET_IN: f64 = 14.0;
        let manner = Manner::NOTE;
        let node = self.tree.node(Tree::ROOT, "Note");
        self.tree.say(node, &format!("/ID(note{})", number + 1));
        let label = self.tree.node(node, "Lbl");
        let link = self.tree.node(label, "Link");
        let mut look = manner.look(Style::RAISED, Some(self.tree.slot(link)));
        look.link = Some(format!("#{}", name_of_mark(number)).into());
        let blocks: &[Block] = self.document.notes.get(note).map_or(&[], Vec::as_slice);
        let is_turned = way(blocks).unwrap_or(self.is_turned);
        let inner = TEXT.set_in(SET_IN, is_turned);
        let mut slabs = self.blocks(blocks, &manner, inner, 0, node);
        if slabs.is_empty() {
            slabs.push(manner.slab());
        }
        let place = match is_turned {
            true => Area { left: inner.right, right: TEXT.right },
            false => Area { left: TEXT.left, right: inner.left },
        };
        let first = &mut slabs[0];
        first.parts.push(Part::new(TEXT.left, 0.0, None, Paint::Place(name_of_note(number).into())));
        self.set_beside(&(number + 1).to_string(), (Align::Usual, is_turned), &look, &manner, place, first);
        slabs
    }
}

/// Lays a stripe along all of these strips.
pub fn band(slabs: &mut [Slab], left: f64, width: f64, colour: Colour) {
    for (at, slab) in slabs.iter_mut().enumerate() {
        slab.bands.insert(0, Band { left, width, colour, goes_on: at > 0 });
    }
}

/// What stands before an item.
fn mark(list: &List, at: usize, item: &Item, depth: usize) -> String {
    let number = list.first.saturating_add(at as u32);
    let sign = match (list.marker, item.is_done) {
        (Marker::Dot, None) => ["•", "–", "▪"][depth % 3].to_owned(),
        (Marker::Dot, Some(_)) => String::new(),
        (marker, _) => format!("{}.", marker.shown(number)),
    };
    let done = match item.is_done {
        Some(true) => "☑",
        Some(false) => "☐",
        None => "",
    };
    if sign.is_empty() || done.is_empty() { sign + done } else { format!("{sign} {done}") }
}
