//! Sets a paragraph: letters become glyphs, and glyphs become lines.

use std::collections::HashMap;
use std::rc::Rc;

use super::super::web::is_turned;
use super::super::{Align, Piece, Source, Style, What, plain};
use super::breaks::{breaks, is_room};
use super::joins::{Form, joined};
use super::letters::{Glyph, Letters, Role};
use super::tree::{Node, Slot};
use super::turns::{is_mark, levels, mirrored, order};
use super::{Area, Colour, Manner, Paint, Part, Run, Setter, Slab};

/// How a piece of the text looks and where it belongs.
#[derive(Clone)]
pub struct Look {
    pub role: Role,
    pub size: f64,
    /// Above the line of the letters.
    pub rise: f64,
    pub colour: Colour,
    pub style: Style,
    /// None for what is only there for the eye.
    pub slot: Option<Slot>,
    pub link: Option<Rc<str>>,
}

struct Shown {
    picture: usize,
    width: f64,
    height: f64,
}

/// Text as one row of letters. A picture stands in it as one sign.
#[derive(Default)]
pub struct Text {
    letters: Vec<char>,
    /// By the letter: its number in `kinds`.
    looks: Vec<u16>,
    kinds: Vec<Look>,
    /// By the place of their sign.
    pictures: HashMap<usize, Shown>,
    /// The places of marks and the numbers of their notes.
    notes: Vec<(usize, usize)>,
    /// What links lead to.
    names: Vec<(usize, Rc<str>)>,
}

const PICTURE: char = '\u{FFFC}';

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Letter,
    Mark,
    Room,
    /// Shown only at the end of a line.
    Hyphen,
    Picture,
}

/// A glyph in its place in the text.
#[derive(Clone, Copy)]
pub struct Shape {
    glyph: Glyph,
    letters: Letters,
    /// The first of its letters.
    at: u32,
    look: u16,
    kind: Kind,
    width: f32,
}

/// Shapes from one to another, the last of them not included.
type Line = (usize, usize);

impl Text {
    pub fn add(&mut self, text: impl IntoIterator<Item = char>, look: &Look) {
        let before = self.letters.len();
        self.letters.extend(text);
        if self.letters.len() == before {
            return;
        }
        if self.kinds.len() < usize::from(u16::MAX) {
            self.kinds.push(look.clone());
        }
        self.looks.resize(self.letters.len(), (self.kinds.len() - 1) as u16);
    }

    fn look(&self, shape: &Shape) -> &Look {
        &self.kinds[usize::from(shape.look)]
    }
}

fn is_unseen(letter: char) -> bool {
    letter.is_control() && letter != '\t'
        || matches!(letter, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}')
        || matches!(letter, '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}' | '\u{E0000}'..='\u{E0FFF}')
}

/// How wide room of a kind of its own is, in parts of the text size.
fn room(letter: char) -> Option<f64> {
    Some(match letter {
        '\t' => 2.0,
        '\u{2001}' | '\u{2003}' | '\u{3000}' => 1.0,
        '\u{2000}' | '\u{2002}' | '\u{2007}' => 0.5,
        '\u{2004}' => 1.0 / 3.0,
        '\u{2005}' | '\u{205F}' => 0.25,
        '\u{2006}' | '\u{2009}' | '\u{202F}' => 0.17,
        '\u{200A}' => 0.1,
        _ => return None,
    })
}

/// Letters that many fonts have as one sign.
const JOINED: [(&[char], char); 5] = [
    (&['f', 'f', 'i'], '\u{FB03}'),
    (&['f', 'f', 'l'], '\u{FB04}'),
    (&['f', 'f'], '\u{FB00}'),
    (&['f', 'i'], '\u{FB01}'),
    (&['f', 'l'], '\u{FB02}'),
];

impl Setter<'_> {
    /// The paragraph as lines. What it says belongs to `node`.
    pub fn paragraph(&mut self, words: &[Piece], align: Align, manner: &Manner, area: Area, node: Node) -> Vec<Slab> {
        let is_turned = is_turned(&plain(words)).unwrap_or(self.is_turned);
        let align = if align == Align::Usual { manner.align } else { align };
        let mut slabs = Vec::new();
        for line in words.split(|piece| piece.what == What::Break) {
            let text = self.text_of(line, manner, area, node);
            self.lines(&text, align, is_turned, manner, area, &mut slabs);
        }
        // No line stands alone at the top or at the foot of a page.
        let count = slabs.len();
        for (at, slab) in slabs.iter_mut().enumerate() {
            slab.is_tied |= at + 1 < count && (at == 0 || at + 2 == count);
        }
        slabs
    }

    pub fn text_of(&mut self, words: &[Piece], manner: &Manner, area: Area, node: Node) -> Text {
        let mut text = Text::default();
        // The slot of the words before, with their link.
        let mut last: Option<(Option<Rc<str>>, Slot)> = None;
        for piece in words {
            let slot = match &last {
                Some((link, slot)) if *link == piece.link => *slot,
                _ => {
                    let owner = if piece.link.is_some() { self.tree.node(node, "Link") } else { node };
                    self.tree.slot(owner)
                }
            };
            last = Some((piece.link.clone(), slot));
            let mut look = manner.look(piece.style, Some(slot));
            if piece.link.is_some() {
                look.colour = Colour::LINK;
                look.link.clone_from(&piece.link);
            }
            match &piece.what {
                What::Text(words) => text.add(words.chars(), &look),
                What::Break => {}
                What::Name(name) => text.names.push((text.letters.len(), name.clone())),
                What::Note(note) => {
                    let number = self.note(*note);
                    let reference = self.tree.node(node, "Reference");
                    let link = self.tree.node(reference, "Link");
                    let mut look = manner.look(piece.style | Style::RAISED, Some(self.tree.slot(link)));
                    look.link = Some(format!("#{}", super::name_of_note(number)).into());
                    text.notes.push((text.letters.len(), number));
                    text.names.push((text.letters.len(), super::name_of_mark(number)));
                    text.add((number + 1).to_string().chars(), &look);
                    last = None;
                }
                What::Picture(shown) => {
                    let size = if let Source::Inside(at) = shown.source { self.size_of(at, shown, area) } else { None };
                    if let (Source::Inside(picture), Some((width, height))) = (&shown.source, size) {
                        let figure = self.tree.node(node, "Figure");
                        self.tree.describe(figure, &shown.words);
                        look.slot = Some(self.tree.slot(figure));
                        text.pictures.insert(text.letters.len(), Shown { picture: *picture, width, height });
                        text.add([PICTURE], &look);
                        last = None;
                    } else if !shown.words.is_empty() {
                        look.colour = Colour::GREY;
                        text.add(format!("[{}]", shown.words).chars(), &look);
                    }
                }
            }
        }
        text
    }

    /// The glyphs of the text, each as wide as it is with its neighbour.
    pub fn shapes(&self, text: &Text, levels: &[u8]) -> Vec<Shape> {
        let forms = joined(&text.letters);
        let mut shapes: Vec<Shape> = Vec::with_capacity(text.letters.len());
        let mut at = 0;
        while at < text.letters.len() {
            let (letter, kind) = (text.letters[at], text.looks[at]);
            let look = &text.kinds[usize::from(kind)];
            let place = at;
            at += 1;
            let mut shape = Shape {
                glyph: Glyph { face: 0, glyph: 0 },
                letters: [letter, '\0', '\0'],
                at: place as u32,
                look: kind,
                kind: Kind::Letter,
                width: 0.0,
            };
            let form = forms.get(place).copied().unwrap_or(Form::Same);
            if is_unseen(letter) || form == Form::Gone {
                continue;
            }
            if let Some(shown) = text.pictures.get(&place) {
                shapes.push(Shape { kind: Kind::Picture, width: shown.width as f32, ..shape });
                continue;
            }
            if let Some(width) = room(letter) {
                shape.glyph = self.cast.glyph(look.role, ' ');
                shape.letters[0] = ' ';
                let kind = if is_room(letter) { Kind::Room } else { Kind::Letter };
                shapes.push(Shape { kind, width: (width * look.size) as f32, ..shape });
                continue;
            }
            let is_left = levels.get(place).is_some_and(|level| level % 2 == 1);
            let seen = match letter {
                '\u{A0}' => ' ',
                '\u{AD}' | '\u{2010}' | '\u{2011}' => '-',
                _ if is_left => mirrored(letter).unwrap_or(letter),
                _ => letter,
            };
            shape.glyph = self.cast.glyph(look.role, seen);
            shape.letters[0] = seen;
            shape.kind = match letter {
                ' ' => Kind::Room,
                '\u{AD}' => Kind::Hyphen,
                _ if is_mark(letter) && !shapes.is_empty() => Kind::Mark,
                _ => Kind::Letter,
            };
            match form {
                Form::Other(form) => shape.glyph = self.cast.beside(shape.glyph, form).unwrap_or(shape.glyph),
                Form::WithNext(form) => {
                    if let Some(glyph) = self.cast.beside(shape.glyph, form) {
                        shape.glyph = glyph;
                        let next = text.letters[at..].iter().find(|letter| !is_mark(**letter));
                        shape.letters[1] = next.copied().unwrap_or('\0');
                    }
                }
                _ => {}
            }
            if letter == 'f' && self.has_ligatures && !look.role.is_code {
                let rest = &text.letters[place..];
                let is_one = |count: usize| text.looks[place..place + count].iter().all(|other| *other == kind);
                let fits = |(letters, _): &&(&[char], char)| rest.starts_with(letters) && is_one(letters.len());
                if let Some((letters, sign)) = JOINED.iter().find(fits)
                    && let Some(glyph) = self.cast.beside(shape.glyph, *sign)
                {
                    shape.glyph = glyph;
                    shape.letters[..letters.len()].copy_from_slice(letters);
                    at = place + letters.len();
                }
            }
            shape.width = (self.cast.width(shape.glyph) * look.size) as f32;
            if shape.kind == Kind::Hyphen {
                shape.width = 0.0;
            }
            if let Some(before) = shapes.last_mut()
                && before.look == shape.look
                && before.kind != Kind::Picture
                && !look.role.is_code
                && !is_left
            {
                before.width += (self.cast.between(before.glyph, shape.glyph) * look.size) as f32;
            }
            shapes.push(shape);
        }
        shapes
    }

    /// How wide the text is at least, and without any end of a line.
    pub fn widths(&self, text: &Text) -> (f64, f64) {
        let shapes = self.shapes(text, &[]);
        let may = breaks(&text.letters);
        let (mut widest, mut word, mut room, mut all) = (0.0_f64, 0.0, 0.0, 0.0);
        for shape in &shapes {
            if may[shape.at as usize] {
                (word, room) = (0.0, 0.0);
            }
            let width = f64::from(shape.width);
            all += width;
            if shape.kind == Kind::Room {
                room += width;
            } else {
                word += width + room;
                room = 0.0;
                widest = widest.max(word);
            }
        }
        (widest, all - room)
    }

    /// Sets the text between two ends of lines.
    pub fn lines(&mut self, text: &Text, align: Align, is_turned: bool, manner: &Manner, area: Area, out: &mut Vec<Slab>) {
        let levels = levels(&text.letters, is_turned);
        let shapes = self.shapes(text, &levels);
        let may = breaks(&text.letters);
        let lines = broken(&shapes, &may, area.width());
        let count = lines.len();
        for (at, line) in lines.iter().enumerate() {
            let is_filled = align == Align::Both && at + 1 < count;
            let mut slab = self.line(text, &shapes, *line, &levels, (align, is_turned, is_filled), manner, area);
            let from = if at == 0 { 0 } else { shapes[line.0].at as usize };
            let to = lines.get(at + 1).map_or(usize::MAX, |next| shapes[next.0].at as usize);
            slab.notes.extend(between(&text.notes, from, to).iter().map(|(_, note)| *note));
            let names = between(&text.names, from, to).iter();
            slab.parts.extend(names.map(|(_, name)| Part::new(area.left, 0.0, None, Paint::Place(name.clone()))));
            out.push(slab);
        }
    }

    #[expect(clippy::too_many_arguments, reason = "a line is made of all these")]
    fn line(
        &mut self,
        text: &Text,
        shapes: &[Shape],
        (from, to): Line,
        levels: &[u8],
        (align, is_turned, is_filled): (Align, bool, bool),
        manner: &Manner,
        area: Area,
    ) -> Slab {
        let line = &shapes[from..to];
        let mut slab = manner.slab();
        let highest = line.iter().filter_map(|shape| text.pictures.get(&(shape.at as usize))).map(|shown| shown.height);
        let highest = highest.fold(0.0, f64::max);
        if highest > slab.base {
            slab.height += highest - slab.base;
            slab.base = highest;
        }
        let is_hyphened = line.last().is_some_and(|shape| shape.kind == Kind::Hyphen);
        let width_of = |place: usize, shape: &Shape| {
            if is_hyphened && place + 1 == line.len() {
                self.cast.width(shape.glyph) * text.look(shape).size
            } else {
                f64::from(shape.width)
            }
        };
        let widths: Vec<f64> = line.iter().enumerate().map(|(place, shape)| width_of(place, shape)).collect();
        let free = area.width() - widths.iter().sum::<f64>();
        let rooms = line.iter().filter(|shape| shape.kind == Kind::Room).count();
        // Very wide rooms look worse than a line that is not filled.
        let more = if is_filled && rooms > 0 && free / rooms as f64 <= manner.size { free / rooms as f64 } else { 0.0 };
        let mut x = area.left
            + match align {
                _ if more > 0.0 => 0.0,
                Align::Left => 0.0,
                Align::Right => free,
                Align::Middle => free / 2.0,
                Align::Usual | Align::Both if is_turned => free,
                Align::Usual | Align::Both => 0.0,
            };
        let places = if levels.is_empty() {
            (0..line.len()).collect()
        } else {
            order(&line.iter().map(|shape| levels[shape.at as usize]).collect::<Vec<_>>())
        };
        // Of each part with letters: where the first of them stands in the text. Whoever takes the text out of the file gets it
        // in the order of the parts, so words that run to the left are parts of their own, and the first comes first.
        let mut spoken: Vec<(usize, Part)> = Vec::new();
        let mut last = None;
        // Where the letters of one look began.
        let mut begin = x;
        for (count, place) in places.iter().enumerate() {
            let shape = &line[*place];
            let look = text.look(shape);
            let mut width = widths[*place];
            if shape.kind == Kind::Room {
                width += more;
            }
            if let Some(shown) = text.pictures.get(&(shape.at as usize)) {
                let paint = Paint::Picture { picture: shown.picture, width: shown.width, height: shown.height };
                spoken.push((*place, Part::new(x, slab.base - shown.height, look.slot, paint)));
                last = None;
            } else if shape.kind != Kind::Hyphen || is_hyphened && *place + 1 == line.len() {
                let number = self.cast.number(shape.glyph, shape.letters);
                let step = self.cast.width(shape.glyph) * look.size;
                let sign = (number, (width - step) as f32);
                let level = levels.get(shape.at as usize).copied().unwrap_or(0);
                let kin = Some((shape.look, shape.glyph.face, level, level % 2 == 1 && shape.kind == Kind::Room));
                match spoken.last_mut() {
                    Some((first, Part { what: Paint::Letters(run), .. })) if last == kin => {
                        run.signs.push(sign);
                        *first = (*first).min(*place);
                    }
                    _ => {
                        let run = Run { face: shape.glyph.face, size: look.size, colour: look.colour, signs: vec![sign] };
                        spoken.push((*place, Part::new(x, slab.base - look.rise, look.slot, Paint::Letters(run))));
                    }
                }
                last = kin;
            }
            x += width;
            if places.get(count + 1).is_none_or(|next| line[*next].look != shape.look) {
                adorn(&mut slab, look, begin, x);
                begin = x;
            }
        }
        spoken.sort_by_key(|(first, _)| *first);
        slab.parts.extend(spoken.into_iter().map(|(_, part)| part));
        slab
    }
}

/// Those with places from one to another, which come in order.
fn between<T>(places: &[(usize, T)], from: usize, to: usize) -> &[(usize, T)] {
    let begin = places.partition_point(|(place, _)| *place < from);
    let end = places.partition_point(|(place, _)| *place < to);
    &places[begin..end.max(begin)]
}

/// The lines and links of letters that stand from one place to another.
fn adorn(slab: &mut Slab, look: &Look, from: f64, to: f64) {
    let base = slab.base - look.rise;
    let mut put = |y: f64, height: f64, colour: Colour| {
        slab.parts.push(Part::new(from, y, None, Paint::Fill { width: to - from, height, colour }));
    };
    if look.style.has(Style::UNDER) {
        put(base + look.size * 0.1, look.size * 0.05, look.colour);
    }
    if look.style.has(Style::STRUCK) {
        put(base - look.size * 0.26, look.size * 0.05, look.colour);
    }
    if look.style.has(Style::MARKED) {
        let part = Part::new(
            from,
            base - look.size * 0.85,
            None,
            Paint::Fill { width: to - from, height: look.size * 1.15, colour: Colour::MARKED },
        );
        // Under the letters.
        slab.parts.insert(0, part);
    }
    if let Some(target) = &look.link {
        let what = Paint::Link { width: to - from, height: look.size * 1.2, target: target.clone() };
        slab.parts.push(Part::new(from, base - look.size * 0.9, look.slot, what));
    }
}

/// Finds the ends of lines that leave the least room at the right on the whole.
fn broken(shapes: &[Shape], may: &[bool], width: f64) -> Vec<Line> {
    const FORCED: f64 = 1.0;
    const AT_HYPHEN: f64 = 0.02;
    /// A last line with less than this part of the width looks lost.
    const SHORT: f64 = 0.12;
    const FOR_SHORT: f64 = 0.05;
    /// No line has more places than this where it can end, unless its letters have no width.
    const MOST: usize = 2000;
    if shapes.is_empty() {
        return vec![(0, 0)];
    }
    let mut sums = Vec::with_capacity(shapes.len() + 1);
    // For every place, the one behind the last letter before it.
    let mut kept = Vec::with_capacity(shapes.len() + 1);
    let (mut sum, mut last) = (0.0, 0);
    for (at, shape) in shapes.iter().enumerate() {
        sums.push(sum);
        kept.push(last);
        sum += f64::from(shape.width);
        if shape.kind != Kind::Room {
            last = at + 1;
        }
    }
    sums.push(sum);
    kept.push(last);
    let wide = |from: usize, to: usize| sums[kept[to].max(from)] - sums[from];
    let mut ends: Vec<(usize, f64)> = vec![(0, 0.0)];
    let usual = (1..shapes.len()).filter(|at| may[shapes[*at].at as usize]).chain([shapes.len()]);
    for end in usual {
        let from = ends.last().map_or(0, |(at, _)| *at);
        if wide(from, end) > width {
            // A word without end is cut wherever it has to be.
            ends.extend((from + 1..end).filter(|at| shapes[*at].kind != Kind::Mark).map(|at| (at, FORCED)));
        }
        let is_hyphen = shapes[end - 1].kind == Kind::Hyphen;
        ends.push((end, if is_hyphen { AT_HYPHEN } else { 0.0 }));
    }
    let mut best: Vec<(f64, usize)> = vec![(0.0, 0)];
    for to in 1..ends.len() {
        let is_last = to + 1 == ends.len();
        let mut found = (f64::INFINITY, to - 1);
        for from in (0..to).rev().take(MOST) {
            let length = wide(ends[from].0, ends[to].0);
            if length > width + 0.01 && from + 1 < to {
                break;
            }
            let free = (1.0 - length / width).max(0.0);
            let cost = match is_last {
                false => free * free,
                true if from > 0 && length < width * SHORT => FOR_SHORT,
                true => 0.0,
            };
            let whole = best[from].0 + cost + ends[to].1;
            if whole < found.0 {
                found = (whole, from);
            }
        }
        best.push(found);
    }
    let mut lines = Vec::new();
    let mut to = ends.len() - 1;
    while to > 0 {
        let from = best[to].1;
        let begin = ends[from].0;
        lines.push((begin, kept[ends[to].0].max(begin)));
        to = from;
    }
    lines.reverse();
    lines
}
