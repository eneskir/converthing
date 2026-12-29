//! Sets the text of an SVG drawing: every letter in its font and in its place.

use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use super::shape::{Room, Side, moved, scaled, turned};
use super::style::{Anchor, Brought, Line, Style, Tree, share};
use crate::fonts::{Font, Shelf};
use crate::matrix::{Bounds, Matrix};
use crate::pdf::moved as moved_path;
use crate::raster::polylines;
use crate::vector::{Point, Segment};
use crate::writing::joins::{Form, joined};
use crate::writing::turns::{levels, mirrored, order};
use crate::xml::{Element, Node};

/// A font in use, with the glyphs that a file has to take along.
pub struct Face {
    pub font: Font,
    pub used: BTreeSet<(u32, char)>,
}

#[derive(Default)]
pub struct Fonts {
    shelf: OnceCell<Shelf>,
    pub faces: Vec<Face>,
    /// By family, weight, width in tenths of a percent and whether it leans.
    known: HashMap<(String, u16, u16, bool), Option<usize>>,
    /// Families that nobody has.
    pub missing: BTreeSet<String>,
    pub lacks_letters: bool,
}

/// What style sheets call the usual fonts.
const USUAL: [(&str, &str); 8] = [
    ("serif", "Times New Roman"),
    ("sans-serif", "Arial"),
    ("monospace", "Consolas"),
    ("cursive", "Comic Sans MS"),
    ("fantasy", "Impact"),
    ("system-ui", "Segoe UI"),
    ("ui-sans-serif", "Segoe UI"),
    ("helvetica", "Arial"),
];

/// For letters that the font of the text does not have.
const OTHERS: [&str; 11] = [
    "Segoe UI",
    "Arial",
    "Microsoft YaHei",
    "Malgun Gothic",
    "Yu Gothic",
    "Nirmala UI",
    "Leelawadee UI",
    "Segoe UI Symbol",
    "Segoe UI Emoji",
    "Ebrima",
    "Times New Roman",
];

impl Fonts {
    fn find(&mut self, brought: &[Brought], family: &str, style: &Style) -> Option<usize> {
        let family = family.trim().trim_matches(['"', '\'']);
        let key = (family.to_lowercase(), style.weight, (style.wide * 10.0) as u16, style.is_slanted);
        if let Some(known) = self.known.get(&key) {
            return *known;
        }
        let own = brought.iter().filter(|own| own.family.eq_ignore_ascii_case(family));
        let own = own.min_by_key(|own| (own.is_slanted != style.is_slanted, own.weight.abs_diff(style.weight)));
        let shelf = self.shelf.get_or_init(Shelf::new);
        let name = USUAL.iter().find(|(usual, _)| *usual == key.0).map_or(family, |(_, name)| *name);
        let font =
            own.and_then(|own| Font::brought(&own.data)).or_else(|| shelf.find(name, style.weight, style.wide, style.is_slanted));
        let place = font.map(|font| {
            self.faces.push(Face { font, used: BTreeSet::new() });
            self.faces.len() - 1
        });
        self.known.insert(key, place);
        place
    }

    /// The fonts for letters of this style, the best first.
    pub fn of_style(&mut self, brought: &[Brought], style: &Style) -> Vec<usize> {
        let families = Rc::clone(&style.families);
        let mut faces = Vec::new();
        for family in families.split(',').filter(|family| !family.trim().is_empty()) {
            match self.find(brought, family, style) {
                Some(face) => faces.push(face),
                None if faces.is_empty() => {
                    self.missing.insert(family.trim().trim_matches(['"', '\'']).to_owned());
                }
                None => {}
            }
        }
        if !faces.is_empty() {
            // Another name in the list was there: nobody misses the first.
            for family in families.split(',') {
                self.missing.remove(family.trim().trim_matches(['"', '\'']));
            }
        } else {
            faces.extend(self.find(brought, if families.contains("serif") { "Times New Roman" } else { "Arial" }, style));
        }
        faces
    }

    /// How wide a letter is, in parts of its size.
    pub fn width(&mut self, brought: &[Brought], faces: &[usize], letter: char, style: &Style) -> f64 {
        self.glyph(brought, faces, letter, style).map_or(0.0, |(face, glyph)| self.faces[face].font.width(glyph))
    }

    fn glyph(&mut self, brought: &[Brought], faces: &[usize], letter: char, style: &Style) -> Option<(usize, u32)> {
        let find = |fonts: &Self, face: usize| Some((face, fonts.faces[face].font.glyph(letter).filter(|glyph| *glyph != 0)?));
        if let Some(found) = faces.iter().find_map(|face| find(self, *face)) {
            return Some(found);
        }
        OTHERS.iter().find_map(|family| {
            let face = self.find(brought, family, style)?;
            find(self, face)
        })
    }
}

/// A letter where it stands.
pub struct Letter {
    pub face: usize,
    pub glyph: u32,
    pub letter: char,
    pub x: f64,
    pub y: f64,
    /// In radians, to the right.
    pub angle: f64,
    /// How much wider it is than in its font.
    pub stretch: f64,
    pub width: f64,
    pub style: Rc<Style>,
}

impl Letter {
    /// From the units of the font, which grow upwards, to those of the text.
    pub fn matrix(&self) -> Matrix {
        scaled(self.style.size * self.stretch, -self.style.size).then(turned(self.angle)).then(moved(self.x, self.y))
    }

    pub fn path(&self, fonts: &Fonts) -> Vec<Segment> {
        let path = fonts.faces[self.face].font.face().path(self.glyph).unwrap_or_default();
        moved_path(&path, self.matrix())
    }

    /// The box that the letter takes in its line.
    pub fn bounds(&self, fonts: &Fonts) -> Option<Bounds> {
        let (above, below) = fonts.faces[self.face].font.reach();
        let matrix = turned(self.angle).then(moved(self.x, self.y));
        let size = self.style.size;
        let ends = [(0.0, -above * size), (self.width, -above * size), (self.width, -below * size), (0.0, -below * size)];
        Bounds::around(ends.map(|(x, y)| matrix.apply(x, y)))
    }
}

/// A letter that has no place yet.
pub struct Loose {
    pub letter: char,
    pub style: Rc<Style>,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub dx: f64,
    pub dy: f64,
    pub angle: f64,
    /// The path that it stands on, by its place in the list of them.
    pub way: Option<usize>,
    /// How far it stands above its line for a raised or lowered word.
    pub rise: f64,
}

impl Loose {
    pub fn new(letter: char, style: Rc<Style>) -> Self {
        Self { letter, style, x: None, y: None, dx: 0.0, dy: 0.0, angle: 0.0, way: None, rise: 0.0 }
    }
}

/// A path that letters stand on.
pub struct Track {
    points: Vec<Point>,
    start: f64,
}

/// Letters that have to fill a length.
pub struct Span {
    from: usize,
    to: usize,
    length: f64,
    stretches: bool,
}

struct Reader<'t, 'a> {
    tree: &'t Tree<'a>,
    room: Room,
    loose: Vec<Loose>,
    tracks: Vec<Track>,
    spans: Vec<Span>,
    /// The lists of places of the elements around, with the letter each begins at.
    lists: Vec<Lists>,
    ends_blank: bool,
}

struct Lists {
    from: usize,
    x: Vec<f64>,
    y: Vec<f64>,
    dx: Vec<f64>,
    dy: Vec<f64>,
    angles: Vec<f64>,
}

impl Reader<'_, '_> {
    fn element(&mut self, element: &Element, style: &Rc<Style>, way: Option<usize>, rise: f64, depth: usize) {
        const DEEPEST: usize = 64;
        let room = Room { letters: style.size, ..self.room };
        let list = |name: &str, side: Side| -> Vec<f64> {
            let text = self.tree.get(element, name).unwrap_or_default();
            let parts = text.split(|sign: char| sign.is_ascii_whitespace() || sign == ',').filter(|part| !part.is_empty());
            parts.map_while(|part| room.length(part, side)).collect()
        };
        let is_way = element.is("textPath");
        let from = self.loose.len();
        let of_path = |values: Vec<f64>| if is_way { Vec::new() } else { values };
        self.lists.push(Lists {
            from,
            x: of_path(list("x", Side::Across)),
            y: of_path(list("y", Side::Down)),
            dx: list("dx", Side::Across),
            dy: list("dy", Side::Down),
            angles: super::shape::numbers(self.tree.get(element, "rotate").unwrap_or_default()),
        });
        for node in &element.nodes {
            match node {
                Node::Text(text) => self.text(text, style, way, rise),
                Node::Element(child) if depth < DEEPEST && matches!(child.local(), "tspan" | "a" | "textPath" | "tref") => {
                    let own = style.of(self.tree, child, &room);
                    if self.tree.get(child, "display") == Some("none") {
                        continue;
                    }
                    let rise = rise + self.rise(child, &own, style);
                    let way = if child.is("textPath") { self.track(child, &room).or(way) } else { way };
                    self.element(child, &Rc::new(own), way, rise, depth + 1);
                }
                Node::Element(_) => {}
            }
        }
        self.lists.pop();
        if let Some(length) = self.tree.get(element, "textLength").and_then(|text| room.length(text, Side::Across)) {
            let stretches = self.tree.get(element, "lengthAdjust") == Some("spacingAndGlyphs");
            self.spans.push(Span { from, to: self.loose.len(), length, stretches });
        }
    }

    fn rise(&self, element: &Element, own: &Style, outer: &Style) -> f64 {
        let Some(shift) = self.tree.get(element, "baseline-shift") else { return 0.0 };
        match shift {
            "sub" => -0.2 * outer.size,
            "super" => 0.33 * outer.size,
            "baseline" => 0.0,
            _ => {
                let room = Room { height: outer.size, letters: own.size, ..self.room };
                room.length(shift, Side::Down).unwrap_or(0.0)
            }
        }
    }

    fn track(&mut self, element: &Element, room: &Room) -> Option<usize> {
        let line = self.tree.linked(element)?;
        let path = super::lay::outline(self.tree, line, &self.room)?;
        let path = match self.tree.get(line, "transform").and_then(|text| super::shape::change(text, room)) {
            Some(change) => moved_path(&path, change),
            None => path,
        };
        let points: Vec<Point> = polylines(&path, |_| 32).into_iter().flat_map(|line| line.points).collect();
        let whole: f64 = points.windows(2).map(|pair| (pair[1].x - pair[0].x).hypot(pair[1].y - pair[0].y)).sum();
        let start = self.tree.get(element, "startOffset").and_then(|text| {
            let of_line = Room { width: whole, ..*room };
            of_line.length(text, Side::Across)
        });
        self.tracks.push(Track { points, start: start.unwrap_or(0.0) });
        Some(self.tracks.len() - 1)
    }

    fn text(&mut self, text: &str, style: &Rc<Style>, way: Option<usize>, rise: f64) {
        for letter in text.chars() {
            let is_blank = matches!(letter, ' ' | '\t' | '\n' | '\r');
            if is_blank && !style.keeps_blanks && self.ends_blank {
                continue;
            }
            self.ends_blank = is_blank && !style.keeps_blanks;
            let letter = if is_blank { ' ' } else { letter };
            match style.is_capital {
                Some(true) => letter.to_uppercase().for_each(|letter| self.letter(letter, style, way, rise)),
                Some(false) => letter.to_lowercase().for_each(|letter| self.letter(letter, style, way, rise)),
                None => self.letter(letter, style, way, rise),
            }
        }
    }

    fn letter(&mut self, letter: char, style: &Rc<Style>, way: Option<usize>, rise: f64) {
        let at = self.loose.len();
        let find =
            |of: fn(&Lists) -> &Vec<f64>| self.lists.iter().rev().find_map(|lists| of(lists).get(at - lists.from).copied());
        // The last angle holds for all letters behind it.
        let angle = self.lists.iter().rev().find_map(|lists| lists.angles.get(at - lists.from).or(lists.angles.last()).copied());
        self.loose.push(Loose {
            letter,
            style: Rc::clone(style),
            x: find(|lists| &lists.x),
            y: find(|lists| &lists.y),
            dx: find(|lists| &lists.dx).unwrap_or(0.0),
            dy: find(|lists| &lists.dy).unwrap_or(0.0),
            angle: angle.unwrap_or(0.0).to_radians(),
            way,
            rise,
        });
    }
}

/// How far below the line of the letters the line lies that they are set by.
fn drop(line: Line, (above, below): (f64, f64), size: f64) -> f64 {
    size * match line {
        Line::Foot => 0.0,
        Line::Middle => 0.26,
        Line::Central => f64::midpoint(above, below),
        Line::Hanging => above * 0.8,
        Line::Top => above,
        Line::Bottom => below,
    }
}

/// The letters of a `text` element. Those that no font has are left out.
pub fn set(tree: &Tree, fonts: &mut Fonts, element: &Element, style: &Style, room: &Room) -> Vec<Letter> {
    let style = Rc::new(style.clone());
    let mut reader = Reader {
        tree,
        room: *room,
        loose: Vec::new(),
        tracks: Vec::new(),
        spans: Vec::new(),
        lists: Vec::new(),
        ends_blank: true,
    };
    reader.element(element, &style, None, 0.0, 0);
    let Reader { mut loose, tracks, spans, ends_blank, .. } = reader;
    if ends_blank {
        loose.pop();
    }
    placed(tree, fonts, &loose, &tracks, spans, style.is_turned)
}

/// Gives every letter its glyph and its place.
pub fn placed(
    tree: &Tree,
    fonts: &mut Fonts,
    loose: &[Loose],
    tracks: &[Track],
    mut spans: Vec<Span>,
    is_turned: bool,
) -> Vec<Letter> {
    let letters: Vec<char> = loose.iter().map(|loose| loose.letter).collect();
    let forms = joined(&letters);
    let levels = levels(&letters, is_turned);

    let mut faces: HashMap<*const Style, Vec<usize>> = HashMap::new();
    let mut glyphs: Vec<Option<(usize, u32, char)>> = Vec::with_capacity(loose.len());
    for (at, one) in loose.iter().enumerate() {
        let of_style = faces.entry(Rc::as_ptr(&one.style)).or_insert_with(|| fonts.of_style(&tree.fonts, &one.style)).clone();
        let letter = match forms.get(at) {
            Some(Form::Other(form) | Form::WithNext(form)) => *form,
            Some(Form::Gone) => {
                glyphs.push(None);
                continue;
            }
            _ if levels.get(at).is_some_and(|level| level % 2 == 1) => mirrored(one.letter).unwrap_or(one.letter),
            _ => one.letter,
        };
        let mut found = fonts.glyph(&tree.fonts, &of_style, letter, &one.style);
        if found.is_none() && letter != one.letter {
            found = fonts.glyph(&tree.fonts, &of_style, one.letter, &one.style);
        }
        fonts.lacks_letters |= found.is_none() && !letter.is_whitespace() && !letter.is_control() && !is_unseen(letter);
        glyphs.push(found.map(|(face, glyph)| (face, glyph, one.letter)));
    }

    // How far each letter leads on.
    let mut widths: Vec<f64> = Vec::with_capacity(loose.len());
    for (at, one) in loose.iter().enumerate() {
        let Some((face, glyph, _)) = glyphs[at] else {
            widths.push(0.0);
            continue;
        };
        let font = &fonts.faces[face].font;
        let next = glyphs.get(at + 1).copied().flatten().filter(|(other, ..)| *other == face);
        let between =
            next.filter(|_| levels.is_empty() && one.style.moves_letters).map_or(0.0, |(_, next, _)| font.between(glyph, next));
        let words = if one.letter == ' ' { one.style.word_room } else { 0.0 };
        widths.push((font.width(glyph) + between) * one.style.size + one.style.letter_room + words);
    }
    let mut stretches = vec![1.0; loose.len()];
    // The innermost come first.
    spans.sort_by_key(|span| span.to - span.from);
    for Span { from, to, length, stretches: is_wider } in spans {
        let to = to.min(loose.len());
        let count = (from..to).filter(|at| glyphs[*at].is_some()).count();
        let now: f64 = widths[from..to].iter().sum();
        if count == 0 || now <= 0.0 {
            continue;
        }
        for at in (from..to).filter(|at| glyphs[*at].is_some()) {
            if is_wider {
                widths[at] *= length / now;
                stretches[at] = length / now;
            } else if at + 1 < to || count == 1 {
                widths[at] += (length - now) / (count - 1).max(1) as f64;
            }
        }
    }

    let mut out: Vec<Letter> = Vec::new();
    let (mut x, mut y) = (0.0, 0.0);
    let mut from = 0;
    while from < loose.len() {
        let is_new = |at: usize| loose[at].x.is_some() || loose[at].y.is_some() || loose[at].way != loose[at - 1].way;
        let to = (from + 1..loose.len()).find(|at| is_new(*at)).unwrap_or(loose.len());
        x = loose[from].x.unwrap_or(if loose[from].way.is_some() { 0.0 } else { x });
        y = loose[from].y.unwrap_or(if loose[from].way.is_some() { 0.0 } else { y });
        // From left to right, whatever the order in which they are read.
        let places: Vec<usize> = if levels.is_empty() {
            (from..to).collect()
        } else {
            order(&levels[from..to]).into_iter().map(|at| from + at).collect()
        };
        let begin = x;
        let first = out.len();
        for at in places {
            let one = &loose[at];
            x += one.dx;
            y += one.dy;
            if let Some((face, glyph, letter)) = glyphs[at] {
                let down = drop(one.style.line, fonts.faces[face].font.reach(), one.style.size) - one.rise;
                out.push(Letter {
                    face,
                    glyph,
                    letter,
                    x,
                    y: y + down,
                    angle: one.angle,
                    stretch: stretches[at],
                    width: widths[at],
                    style: Rc::clone(&one.style),
                });
            }
            x += widths[at];
        }
        // Room behind the last letter does not count.
        let long = x - begin;
        let share = match (loose[from].style.anchor, is_turned) {
            (Anchor::Middle, _) => 0.5,
            (Anchor::Start, false) | (Anchor::End, true) => 0.0,
            _ => 1.0,
        };
        for letter in &mut out[first..] {
            letter.x -= long * share;
        }
        x -= long * share;
        if let Some(track) = loose[from].way.map(|way| &tracks[way]) {
            let mut at = first;
            while at < out.len() {
                if put(track, &mut out[at]) {
                    at += 1;
                } else {
                    out.remove(at);
                }
            }
        }
        from = to;
    }
    out.retain(|letter| letter.style.size > 0.0);
    out
}

/// Signs that only tell how others are to be set.
fn is_unseen(letter: char) -> bool {
    matches!(letter, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}')
}

/// Puts the letter on the path, its middle right on it. Whether the path is long enough.
fn put(track: &Track, letter: &mut Letter) -> bool {
    let mut left = track.start + letter.x + letter.width / 2.0;
    if left < 0.0 {
        return false;
    }
    for pair in track.points.windows(2) {
        let (across, down) = (pair[1].x - pair[0].x, pair[1].y - pair[0].y);
        let long = across.hypot(down);
        if long > 0.0 && left <= long {
            let angle = down.atan2(across);
            let middle = moved(-letter.width / 2.0, letter.y).then(turned(angle));
            let place = middle.apply(0.0, 0.0);
            letter.x = pair[0].x + across * left / long + place.x;
            letter.y = pair[0].y + down * left / long + place.y;
            letter.angle += angle;
            return true;
        }
        left -= long;
    }
    false
}

/// The rectangles of lines below, through and above letters, each with the letter whose colour it has.
pub fn lines(letters: &[Letter]) -> Vec<(usize, Vec<Segment>)> {
    const THICK: f64 = 0.06;
    /// Where the middle of each line lies, in parts of the size above the letters' own line.
    const PLACES: [f64; 3] = [-0.12, 0.27, 0.86];
    let mut out = Vec::new();
    for (at, letter) in letters.iter().enumerate() {
        for (has_line, place) in letter.style.lines.into_iter().zip(PLACES) {
            if has_line {
                let (thick, y) = (THICK * letter.style.size, -place * letter.style.size);
                let path = super::shape::rectangle([0.0, y - thick / 2.0, letter.width, thick], (0.0, 0.0));
                out.push((at, moved_path(&path, turned(letter.angle).then(moved(letter.x, letter.y)))));
            }
        }
    }
    out
}

/// How solid an element says it is.
pub fn solid(tree: &Tree, element: &Element) -> f64 {
    tree.get(element, "opacity").and_then(share).unwrap_or(1.0)
}
