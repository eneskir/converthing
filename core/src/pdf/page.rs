//! Runs the content of a page and collects what it paints.

mod look;
mod text;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

pub use look::{Look, Seen};

use crate::cdr::whole_dashes;
use crate::error::Result;
use crate::matrix::{Bounds, Matrix};
use crate::pdf::clip::{Clip, box_path, covers, is_box};
use crate::pdf::color::Space;
use crate::pdf::file::{File, find};
use crate::pdf::font::{Font, text_string};
use crate::pdf::function::Function;
use crate::pdf::image;
use crate::pdf::limits::{Left, Limits};
use crate::pdf::mask::{Mask, Masked, has_open_text};
use crate::pdf::object::{Dict, Object, Parser, Stream, Token};
use crate::pdf::shading::Shading;
use crate::raster::{self, Canvas, depends_on_rule, one_way_round, outline_path, pixels_of};
use crate::vector::{
    self, Blend, Cap, Color, Fill, FillRule, Image, Item, Join, Layer, Mix, Picture, Segment, Shape, Stroke, Veil,
};

/// Forms inside forms; more than any program nests.
const MAX_FORMS: usize = 24;
/// Masks inside masks.
const MAX_MASKS: usize = 3;
const MAX_STATES: usize = 1000;
/// Clipping paths inside each other, and layers inside layers.
const MAX_NESTED: usize = 200;

/// Marks what is a group in the program that the drawing comes from. Only files that we make ourselves say so.
pub const GROUP: &str = "ConverthingGroup";
/// Goes around an object that is locked in that program, or stands empty in its layer for each one.
pub const LOCK: &str = "ConverthingLock";

/// CorelDRAW's name for the only layer of a new page.
const ONLY_LAYER: &str = "Layer 1";

const CUT_PICTURE: &str = "part of a picture is missing: its data breaks off";
const NO_OVERPRINT: &str = "overprint left out";
const TOO_MUCH: &str = "the rest left out: the file paints more than any real drawing";

/// Losses of a page: the layer and what changed, with how often.
pub type Losses = BTreeMap<(String, String), usize>;

pub struct Painted {
    pub layers: Vec<Layer>,
    pub losses: Losses,
}

/// What a path or letter is painted with.
#[derive(Clone)]
enum Paint {
    Color(Color),
    Shading(Rc<Shading>),
    Tiles(Rc<Tiles>),
    /// Nothing is painted, and the report says why.
    Lost(String),
    Nothing,
}

/// Copies of a small drawing side by side.
struct Tiles {
    cell: Rc<Stream>,
    content: Vec<u8>,
    /// From the cell's units to the page.
    matrix: Matrix,
    /// From the units in which the pattern was set.
    base: Matrix,
    /// Left, bottom, right and top of the cell.
    sides: [f64; 4],
    step: (f64, f64),
    /// For a cell that has no colours of its own.
    color: Option<Color>,
}

#[derive(Clone)]
struct Ink {
    space: Rc<Space>,
    paint: Paint,
    opacity: f64,
    overprints: bool,
}

#[derive(Clone)]
struct TextState {
    font: Option<Rc<Font>>,
    size: f64,
    letter_space: f64,
    word_space: f64,
    stretch: f64,
    leading: f64,
    rise: f64,
    mode: i32,
}

#[derive(Clone)]
struct State {
    matrix: Matrix,
    fill: Ink,
    stroke: Ink,
    width: f64,
    cap: Cap,
    join: Join,
    miter_limit: f64,
    dashes: Vec<f64>,
    /// How far into the first dash or its gap lines begin.
    dash_start: f64,
    blend: Blend,
    /// Whether an ink of nothing leaves what lies below it when it is printed over it.
    keeps_below: bool,
    /// How the group being painted mixes with what lies under it.
    group: Mix,
    mask: Option<Rc<Mask>>,
    clip: Option<Rc<Clip>>,
    text: TextState,
}

/// Something opened by a marked-content operator, closed by the next EMC.
enum Mark {
    Plain,
    Layer,
    /// A layer inside a layer becomes a group with its name. Holds the items around it, and whether it is locked.
    Group(Vec<Item>, String, bool),
    /// An object that nobody is to change. Holds the items around it.
    Locked(Vec<Item>),
    /// Content of a layer that is switched off inside another one, with its number.
    Hidden(Vec<Item>, u32, String),
}

/// Letters that one operator paints together.
struct Letters {
    path: Vec<Segment>,
    is_filled: bool,
    is_outlined: bool,
    /// What the report says about them.
    why: Option<&'static str>,
}

pub struct Painter<'a> {
    file: &'a File,
    /// Layers that are switched off, by object number.
    hidden: &'a HashSet<u32>,
    /// Layers that nobody is to change, by object number.
    pub locked: HashSet<u32>,
    /// The layer that the last of the layers so far was.
    ended: Option<u32>,
    limits: &'a Limits,
    /// With its bleed.
    page: Bounds,
    /// From the page's or form's own units, in which patterns lie.
    base: Matrix,
    state: State,
    saved: Vec<State>,
    path: Vec<Segment>,
    /// In the page content's own units, for the shorthand curve operator.
    current: (f64, f64),
    clips_next: Option<FillRule>,
    text_matrix: Matrix,
    line_matrix: Matrix,
    fonts: HashMap<u32, Rc<Font>>,
    /// By place in the file and what else changes the pixels.
    images: HashMap<String, Rc<Image>>,
    marks: Vec<Mark>,
    /// How many of the open marks and forms' marks are groups.
    groups: usize,
    /// The layer being painted, if the content named one, and the finished ones.
    layer: Option<(u32, String)>,
    items: Vec<Item>,
    layers: Vec<Layer>,
    /// Layers that were switched off inside others, and how many layers lie below each.
    apart: Vec<(usize, Layer)>,
    losses: Losses,
    forms: usize,
    /// Where the forms being painted start in the file.
    open_forms: Vec<usize>,
    masks: usize,
    /// Whether all text becomes curves, not only what CorelDRAW cannot show as text.
    pub text_as_curves: bool,
    /// Whether what only CorelDRAW lacks stays.
    pub is_free: bool,
    /// Letters to be written as curves.
    curves: Option<Letters>,
    /// Letters that later objects show in, until the text ends.
    text_clip: Vec<Segment>,
    /// The line of text that the next letters may continue.
    line: Option<text::Line>,
    /// Measures the pictures instead of reading them: dots an inch by place in the file.
    pub dots: Option<HashMap<usize, f64>>,
    /// Gathers the text instead of painting anything.
    pub reading: Option<Reading>,
}

/// The text of a page, piece by piece, whether it can be seen or not.
#[derive(Default)]
pub struct Reading {
    pub words: Vec<Word>,
    /// How much of the page lies under pictures, in square units.
    pub pictures: f64,
    /// How many of the open marks are of hidden layers.
    hidden: usize,
    /// All that is no text, if that is wanted too.
    pub look: Option<Look>,
}

impl Reading {
    /// Reads all that stands on the page, not only its text.
    pub fn of_all() -> Self {
        Self { look: Some(Look::default()), ..Self::default() }
    }
}

pub struct Word {
    pub text: String,
    /// From its first letter, whose baseline starts at the origin.
    pub matrix: Matrix,
    pub width: f64,
    pub size: f64,
    pub is_seen: bool,
    /// Letters that the file does not name.
    pub unknown: usize,
    pub font: Option<Rc<Font>>,
    /// Painted with an outline of its own colour, which makes it heavier.
    pub is_outlined: bool,
    /// None for a pattern.
    pub colour: Option<Color>,
    /// Where each of its letters ends, as far as that is known.
    pub ends: Vec<f64>,
    pub tag: Option<u32>,
    /// Not a part of what the page says, such as its number.
    pub is_outside: bool,
}

impl<'a> Painter<'a> {
    pub fn new(file: &'a File, hidden: &'a HashSet<u32>, limits: &'a Limits, matrix: Matrix, page: Bounds) -> Self {
        let black = Ink { space: Rc::new(Space::Gray), paint: Paint::Color(Color::Gray(0.0)), opacity: 1.0, overprints: false };
        let text = TextState {
            font: None,
            size: 0.0,
            letter_space: 0.0,
            word_space: 0.0,
            stretch: 1.0,
            leading: 0.0,
            rise: 0.0,
            mode: 0,
        };
        let state = State {
            matrix,
            fill: black.clone(),
            stroke: black,
            width: 1.0,
            cap: Cap::Butt,
            join: Join::Miter,
            miter_limit: 10.0,
            dashes: Vec::new(),
            dash_start: 0.0,
            blend: Blend::Normal,
            keeps_below: false,
            group: Mix::SOLID,
            mask: None,
            clip: None,
            text,
        };
        Self {
            file,
            hidden,
            locked: HashSet::new(),
            ended: None,
            limits,
            page,
            base: matrix,
            state,
            saved: Vec::new(),
            path: Vec::new(),
            current: (0.0, 0.0),
            clips_next: None,
            text_matrix: Matrix::IDENTITY,
            line_matrix: Matrix::IDENTITY,
            fonts: HashMap::new(),
            images: HashMap::new(),
            marks: Vec::new(),
            groups: 0,
            layer: None,
            items: Vec::new(),
            layers: Vec::new(),
            apart: Vec::new(),
            losses: Losses::new(),
            forms: 0,
            open_forms: Vec::new(),
            masks: 0,
            text_as_curves: false,
            is_free: false,
            curves: None,
            text_clip: Vec::new(),
            line: None,
            dots: None,
            reading: None,
        }
    }

    pub fn finish(mut self) -> Painted {
        while !self.marks.is_empty() {
            self.end_mark();
        }
        self.end_layer();
        for (below, layer) in self.apart.into_iter().rev() {
            self.layers.insert(below.min(self.layers.len()), layer);
        }
        Painted { layers: self.layers, losses: self.losses }
    }

    fn lose(&mut self, what: impl Into<String>) {
        let layer = self.layer.as_ref().map(|(_, name)| name.clone()).unwrap_or_default();
        *self.losses.entry((layer, what.into())).or_default() += 1;
    }

    /// Runs a piece of content. A broken operator is skipped, as every reader does.
    pub fn run(&mut self, content: &[u8], resources: &Dict) {
        let mut parser = Parser::content(content);
        let mut operands: Vec<Object> = Vec::new();
        while let Some(token) = parser.next_token() {
            match token {
                Token::Object(object) => operands.push(object),
                Token::Keyword(word) if word == b"BI" => {
                    let length = inline_picture_length(&content[parser.at..]);
                    self.inline_picture(&content[parser.at..parser.at + length], resources);
                    parser.at += length;
                    operands.clear();
                }
                Token::Keyword(word) => {
                    match self.limits.take_operator() {
                        Left::Some => {}
                        Left::JustOut => return self.lose(TOO_MUCH),
                        Left::None => return,
                    }
                    self.operator(&word, &operands, resources);
                    operands.clear();
                }
            }
        }
    }

    fn operator(&mut self, word: &[u8], operands: &[Object], resources: &Dict) {
        let n = |index: usize| operands.get(index).and_then(Object::number).unwrap_or(0.0);
        let name = || operands.last().and_then(Object::name).unwrap_or_default();
        let numbers = || operands.iter().filter_map(Object::number).collect::<Vec<_>>();
        if self.reading.as_ref().is_some_and(|reading| reading.look.is_none() || matches!(word, b"sh" | b"gs")) && is_paint(word)
        {
            return;
        }
        match word {
            b"q" if self.saved.len() < MAX_STATES => self.saved.push(self.state.clone()),
            b"Q" => {
                if let Some(state) = self.saved.pop() {
                    self.state = state;
                }
            }
            b"cm" => self.state.matrix = Matrix([n(0), n(1), n(2), n(3), n(4), n(5)]).then(self.state.matrix),
            b"w" => self.state.width = n(0).abs(),
            b"J" => self.state.cap = cap_of(n(0)),
            b"j" => self.state.join = join_of(n(0)),
            b"M" => self.state.miter_limit = n(0),
            b"d" => self.set_dashes(operands),
            b"gs" => {
                let settings = self.file.dict(self.file.dict(resources.get("ExtGState")).get(name()));
                self.settings(&settings);
            }

            b"m" => self.move_to(n(0), n(1)),
            b"l" => self.line_to(n(0), n(1)),
            b"c" => self.curve_to([n(0), n(1), n(2), n(3), n(4), n(5)]),
            b"v" => self.curve_to([self.current.0, self.current.1, n(0), n(1), n(2), n(3)]),
            b"y" => self.curve_to([n(0), n(1), n(2), n(3), n(2), n(3)]),
            b"h" => self.path.push(Segment::Close),
            b"re" => {
                let (x, y, width, height) = (n(0), n(1), n(2), n(3));
                self.move_to(x, y);
                self.line_to(x + width, y);
                self.line_to(x + width, y + height);
                self.line_to(x, y + height);
                self.path.push(Segment::Close);
                self.current = (x, y);
            }
            b"n" => self.paint_path(None, false),
            b"f" | b"F" => self.paint_path(Some(FillRule::NonZero), false),
            b"f*" => self.paint_path(Some(FillRule::EvenOdd), false),
            b"S" => self.paint_path(None, true),
            b"B" => self.paint_path(Some(FillRule::NonZero), true),
            b"B*" => self.paint_path(Some(FillRule::EvenOdd), true),
            b"s" | b"b" | b"b*" => {
                self.path.push(Segment::Close);
                let rule = if word == b"b*" { FillRule::EvenOdd } else { FillRule::NonZero };
                self.paint_path((word != b"s").then_some(rule), true);
            }
            b"W" => self.clips_next = Some(FillRule::NonZero),
            b"W*" => self.clips_next = Some(FillRule::EvenOdd),

            b"g" => set_color(&mut self.state.fill, Space::Gray, &numbers()),
            b"G" => set_color(&mut self.state.stroke, Space::Gray, &numbers()),
            b"rg" => set_color(&mut self.state.fill, Space::Rgb, &numbers()),
            b"RG" => set_color(&mut self.state.stroke, Space::Rgb, &numbers()),
            b"k" => set_color(&mut self.state.fill, Space::Cmyk, &numbers()),
            b"K" => set_color(&mut self.state.stroke, Space::Cmyk, &numbers()),
            b"cs" | b"CS" => self.set_space(word == b"CS", operands.last().unwrap_or(&Object::Null), resources),
            b"sc" | b"scn" | b"SC" | b"SCN" => self.set_parts(word[0] == b'S', operands, resources),
            b"sh" => {
                let shading = self.file.dict(resources.get("Shading")).get(name()).cloned().unwrap_or(Object::Null);
                self.flood(&shading, resources);
            }
            b"Do" => {
                let object = self.file.dict(resources.get("XObject")).get(name()).map(|object| self.file.resolve(object));
                if let Some(Object::Stream(stream)) = object {
                    self.outside_object(&stream, resources);
                }
            }

            b"BT" => {
                self.text_matrix = Matrix::IDENTITY;
                self.line_matrix = Matrix::IDENTITY;
            }
            b"ET" => {
                self.end_line();
                if !self.text_clip.is_empty() {
                    let path = std::mem::take(&mut self.text_clip);
                    self.show_only(path, FillRule::NonZero);
                }
            }
            b"Tc" => self.state.text.letter_space = n(0),
            b"Tw" => self.state.text.word_space = n(0),
            b"Tz" => self.state.text.stretch = n(0) / 100.0,
            b"TL" => self.state.text.leading = n(0),
            b"Ts" => self.state.text.rise = n(0),
            b"Tr" => self.state.text.mode = n(0) as i32,
            b"Tf" => {
                let font = operands.first().and_then(Object::name).unwrap_or_default();
                let font = self.file.dict(resources.get("Font")).get(font).cloned();
                self.state.text.font = font.map(|font| self.font(&font));
                self.state.text.size = n(1);
            }
            b"Td" => self.next_line(n(0), n(1)),
            b"TD" => {
                self.state.text.leading = -n(1);
                self.next_line(n(0), n(1));
            }
            b"T*" => self.next_line(0.0, -self.state.text.leading),
            b"Tm" => {
                self.line_matrix = Matrix([n(0), n(1), n(2), n(3), n(4), n(5)]);
                self.text_matrix = self.line_matrix;
            }
            b"Tj" | b"TJ" | b"'" | b"\"" => {
                if word == b"\"" {
                    self.state.text.word_space = n(0);
                    self.state.text.letter_space = n(1);
                }
                if word == b"'" || word == b"\"" {
                    self.next_line(0.0, -self.state.text.leading);
                }
                match operands.last() {
                    Some(Object::Array(parts)) => {
                        let tracking = self.tracking(parts);
                        parts.iter().for_each(|part| self.show(part, tracking));
                    }
                    Some(text) => self.show(text, 0.0),
                    None => {}
                }
                if let Some(letters) = self.curves.take().filter(|letters| !letters.path.is_empty()) {
                    if let Some(why) = letters.why {
                        self.lose(why);
                    }
                    let waiting = (std::mem::replace(&mut self.path, letters.path), self.clips_next.take());
                    self.paint_path(letters.is_filled.then_some(FillRule::NonZero), letters.is_outlined);
                    (self.path, self.clips_next) = waiting;
                }
            }

            b"BMC" => self.begin_group(operands),
            b"BDC" => self.begin_mark(operands, resources),
            b"EMC" => self.end_mark(),
            _ => {}
        }
    }

    fn set_dashes(&mut self, operands: &[Object]) {
        let mut dashes = operands.first().map(|dashes| self.file.numbers(dashes)).unwrap_or_default();
        if !dashes.len().is_multiple_of(2) {
            dashes.extend_from_within(..);
        }
        let whole: f64 = dashes.iter().sum();
        let mut start = operands.get(1).and_then(Object::number).unwrap_or(0.0).rem_euclid(whole.max(f64::MIN_POSITIVE));
        // A pattern may start at another of its dashes, but not inside one.
        const SAME: f64 = 1e-3;
        while whole > 0.0 && start >= dashes[0] + dashes[1] - SAME * whole && start > 0.0 {
            start -= dashes[0] + dashes[1];
            dashes.rotate_left(2);
        }
        self.state.dash_start = if whole > 0.0 && start.abs() > SAME * whole { start } else { 0.0 };
        self.state.dashes = dashes;
    }

    fn settings(&mut self, settings: &Dict) {
        let number = |key: &str| self.file.entry(settings, key).number();
        if let Some(cap) = number("LC") {
            self.state.cap = cap_of(cap);
        }
        if let Some(join) = number("LJ") {
            self.state.join = join_of(join);
        }
        if let Some(dashes) = self.file.entry(settings, "D").array() {
            self.set_dashes(dashes);
        }
        if let Some([font, size]) = self.file.entry(settings, "Font").array() {
            self.state.text.font = Some(self.font(font));
            self.state.text.size = self.file.resolve(size).number().unwrap_or(0.0);
        }
        if let Some(width) = number("LW") {
            self.state.width = width.abs();
        }
        if let Some(limit) = number("ML") {
            self.state.miter_limit = limit;
        }
        if let Some(opacity) = number("ca") {
            self.state.fill.opacity = opacity;
        }
        if let Some(opacity) = number("CA") {
            self.state.stroke.opacity = opacity;
        }
        let blend = self.file.entry(settings, "BM");
        let blend = blend.name().or_else(|| blend.array()?.first()?.name());
        if let Some(name) = blend {
            self.state.blend = blend_mode(name).unwrap_or_else(|| {
                self.lose(format!("blend mode {name} written as Normal"));
                Blend::Normal
            });
        }
        match self.file.entry(settings, "SMask") {
            Object::Null => {}
            mask => {
                self.end_line();
                self.state.mask = mask.dict().and_then(|mask| self.mask(mask)).map(Rc::new);
            }
        }
        let flag = |key| if let Object::Bool(is_on) = self.file.entry(settings, key) { Some(is_on) } else { None };
        // The one for outlines holds for both where the other is not named.
        let (outlines, fills) = (flag("OP"), flag("op").or_else(|| flag("OP")));
        self.state.stroke.overprints = outlines.unwrap_or(self.state.stroke.overprints);
        self.state.fill.overprints = fills.unwrap_or(self.state.fill.overprints);
        if let Some(mode) = number("OPM") {
            self.state.keeps_below = mode == 1.0;
        }
    }

    fn mask(&mut self, mask: &Dict) -> Option<Mask> {
        let Object::Stream(form) = self.file.entry(mask, "G") else { return None };
        let content = self.file.unpack_stream(&form).ok().filter(|_| self.masks < MAX_MASKS && self.forms < MAX_FORMS);
        let Some(content) = content else {
            self.lose("opacity mask left out");
            return None;
        };
        let by_light = self.file.entry(mask, "S").name() == Some("Luminosity");
        let ground = by_light.then(|| {
            let group = self.file.dict(form.dict.get("Group"));
            let space = Space::read(self.file, group.get("CS")?, &Dict::default()).ok()?;
            let parts = self.file.numbers(mask.get("BC")?);
            (parts.len() == space.components()).then(|| space.color(&parts))
        });
        let transfer = mask.get("TR").and_then(|function| Function::read(self.file, function).ok());

        // The mask starts afresh, but lies where the page's own units lie now.
        let fresh = Self::new(self.file, self.hidden, self.limits, self.state.matrix, self.page).state;
        let outside = std::mem::replace(&mut self.state, fresh);
        let around = std::mem::take(&mut self.items);
        self.masks += 1;
        self.form(&form, &content, &Dict::default());
        self.masks -= 1;
        self.state = outside;
        let items = std::mem::replace(&mut self.items, around);
        Some(Mask { veil: Rc::new(Veil { items, by_light, ground: ground.flatten() }), transfer })
    }

    /// Items as the current mask shows them. `None` when nothing is left of them.
    fn masked(&mut self, items: Vec<Item>, blend: Blend, area: Bounds) -> Option<Vec<Item>> {
        let Some(mask) = self.state.mask.clone() else { return Some(items) };
        // The dots of a picture can hold the mask as well.
        if self.is_free && mask.transfer.is_none() && !matches!(items[..], [Item::Picture(_)]) {
            return match mask.is_open(area.common(self.page)) {
                Some(true) => Some(items),
                Some(false) => None,
                None => {
                    let (mix, veil) = (Mix { opacity: 1.0, blend }, Some(Rc::clone(&mask.veil)));
                    Some(vec![Item::Group(vector::Group { items, mix, veil, ..vector::Group::default() })])
                }
            };
        }
        match mask.over(&items, blend, area.common(self.page), self.limits) {
            Masked::Same => Some(items),
            Masked::Hidden => None,
            Masked::Picture(picture) => {
                if !matches!(items[..], [Item::Picture(_)]) {
                    self.lose("object under an opacity mask written as a picture");
                }
                Some(vec![Item::Picture(picture)])
            }
            Masked::Impossible => {
                self.lose("opacity mask left out: it needs text drawn as pixels");
                Some(items)
            }
        }
    }

    fn move_to(&mut self, x: f64, y: f64) {
        self.current = (x, y);
        self.path.push(Segment::Move(self.state.matrix.apply(x, y)));
    }

    fn line_to(&mut self, x: f64, y: f64) {
        if self.path.is_empty() {
            return self.move_to(x, y);
        }
        self.current = (x, y);
        self.path.push(Segment::Line(self.state.matrix.apply(x, y)));
    }

    fn curve_to(&mut self, [x1, y1, x2, y2, x, y]: [f64; 6]) {
        if self.path.is_empty() {
            self.move_to(x1, y1);
        }
        self.current = (x, y);
        let place = |x, y| self.state.matrix.apply(x, y);
        self.path.push(Segment::Curve(place(x1, y1), place(x2, y2), place(x, y)));
    }

    fn paint_path(&mut self, fill: Option<FillRule>, stroke: bool) {
        let path = std::mem::take(&mut self.path);
        let bounds = Bounds::of_path(&path);
        if self.reading.is_some() {
            self.see_path(&path, fill.is_some(), stroke);
        } else if let Some(bounds) = bounds
            && (fill.is_some() || stroke)
        {
            self.end_line();
            if let Some(rule) = fill {
                self.fill_path(&path, rule, bounds);
            }
            let clip = self.state.clip.clone();
            if stroke && self.filled_outline(&path) {
                // Painted already.
            } else if stroke && let Some(stroke) = self.stroke() {
                let reach = stroke.width / 2.0;
                let (mix, name) = (self.mix(true), self.spot_name(true));
                self.shape(Shape { path: path.clone(), fill: None, stroke: Some(stroke), mix, name }, bounds.grown(reach), clip);
            }
        }
        if let Some(rule) = self.clips_next.take() {
            self.show_only(path, rule);
        }
    }

    /// What follows shows only inside this path too.
    fn show_only(&mut self, path: Vec<Segment>, rule: FillRule) {
        let outer = self.state.clip.take();
        let is_same = |outer: &Rc<Clip>| outer.rule == rule && outer.path == path;
        if outer.as_ref().is_some_and(is_same) {
            self.state.clip = outer;
        } else if outer.as_ref().is_some_and(|outer| outer.depth >= MAX_NESTED) {
            self.lose("clipping path left out: too many lie inside each other");
            self.state.clip = outer;
        } else {
            self.state.clip = Some(Clip::new(path, rule, outer));
        }
    }

    /// CorelDRAW has neither gradients nor patterns for outlines, but the area of one can be filled with them. Says whether it
    /// was painted.
    fn filled_outline(&mut self, path: &[Segment]) -> bool {
        const MOST_SEGMENTS: usize = 50_000;
        let State { cap, join, width, miter_limit, matrix, ref dashes, .. } = self.state;
        if !matches!(self.state.stroke.paint, Paint::Shading(_) | Paint::Tiles(_)) {
            return false;
        }
        let scale = matrix.scale();
        let dashes =
            if dashes.iter().sum::<f64>() > 0.0 { dashes.iter().map(|length| length * scale).collect() } else { Vec::new() };
        let is_box = matches!(path, [Segment::Move(_), Segment::Line(_)]) && dashes.is_empty() && cap != Cap::Round;
        let color = Color::Gray(0.0);
        let area = outline_path(
            path,
            &Stroke {
                color,
                width: width * scale,
                cap,
                join,
                miter_limit,
                dashes,
                dash_start: self.state.dash_start * scale,
                overprint: false,
            },
        );
        if width == 0.0 || area.len() > MOST_SEGMENTS {
            return false;
        }
        let Some(bounds) = Bounds::of_path(&area) else { return false };
        if !matrix.is_even() {
            self.lose("outline of uneven width written with one width");
        }
        if !is_box {
            self.lose("outline with a gradient or pattern written as a filled shape");
        }
        let ink = std::mem::replace(&mut self.state.fill, self.state.stroke.clone());
        self.fill_path(&area, FillRule::NonZero, bounds);
        self.state.fill = ink;
        true
    }

    fn fill_path(&mut self, path: &[Segment], rule: FillRule, bounds: Bounds) {
        let paint = match self.state.fill.paint.clone() {
            Paint::Shading(shading) => {
                if let Some(color) = shading.background
                    && !shading.covers(bounds, self.is_free)
                {
                    let paint = vector::Paint::Color(color);
                    let mix = self.mix(false);
                    let shape = Shape {
                        path: path.to_vec(),
                        fill: Some(Fill { paint, rule, overprint: false }),
                        stroke: None,
                        mix,
                        name: None,
                    };
                    self.shape(shape, bounds, self.state.clip.clone());
                }
                let outer = self.state.clip.clone();
                let outer = shading.frame().map(|frame| Clip::new(frame, FillRule::NonZero, outer.clone())).or(outer);
                return self.shade(&shading, Clip::new(path.to_vec(), rule, outer));
            }
            Paint::Tiles(tiles) => return self.fill_tiles(&tiles, Clip::new(path.to_vec(), rule, self.state.clip.clone())),
            _ => match self.color(false) {
                Some(color) => vector::Paint::Color(color),
                None => return,
            },
        };
        let mix = self.mix(false);
        let name = self.spot_name(false);
        let overprint = self.overprints(false);
        let shape = Shape { path: path.to_vec(), fill: Some(Fill { paint, rule, overprint }), stroke: None, mix, name };
        self.shape(shape, bounds, self.state.clip.clone());
    }

    /// Fills an area with a shading: with a gradient, or with a picture for a kind that CorelDRAW does not have.
    fn shade(&mut self, shading: &Shading, area: Rc<Clip>) {
        let Some(gradient) = shading.gradient(self.is_free) else {
            return self.shading_picture(shading, area);
        };
        self.lose_spot_inks(shading.space());
        let overprint = self.state.fill.overprints && self.leaves_inks(shading.space());
        // Two colours at one place make a hard edge, which shows where it stands.
        let is_between = |at: f64| (at * 100.0 - (at * 100.0).round()).abs() > 0.1;
        if gradient.stops.windows(2).any(|pair| pair[0].at == pair[1].at && is_between(pair[0].at)) {
            self.lose("hard edge inside a gradient moved to a whole percent of its length");
        }
        let outer = area.outer.clone();
        // A gradient goes on to the edge of its object, so one that ends before gets a smaller place to show in.
        let outer =
            shading.reach(area.bounds, self.is_free).map(|part| Clip::new(part, FillRule::NonZero, outer.clone())).or(outer);
        let fill = Some(Fill { paint: vector::Paint::Gradient(gradient), rule: area.rule, overprint });
        let shape = Shape { path: area.path.clone(), fill, stroke: None, mix: self.mix(false), name: None };
        self.shape(shape, area.bounds, outer);
    }

    /// Paints everything that shows with a shading.
    fn flood(&mut self, object: &Object, resources: &Dict) {
        self.end_line();
        let shading = match Shading::read(self.file, object, resources, self.state.matrix) {
            Ok(shading) => shading,
            Err(error) => return self.lose(format!("{error} left out")),
        };
        let clip = self.state.clip.clone();
        let frame = shading.frame().map(|frame| Clip::new(frame, FillRule::NonZero, clip.clone()));
        let area = frame.or(clip).unwrap_or_else(|| Clip::new(box_path(self.page), FillRule::NonZero, None));
        self.shade(&shading, area);
    }

    /// The box on the page in which an area shows.
    fn seen(&self, area: &Clip) -> Option<Bounds> {
        let mut seen = area.bounds.common(self.page);
        let mut outer = area.outer.clone();
        while let Some(clip) = outer {
            seen = seen.common(clip.bounds);
            outer = clip.outer.clone();
        }
        (seen.left < seen.right && seen.bottom < seen.top).then_some(seen)
    }

    fn shading_picture(&mut self, shading: &Shading, area: Rc<Clip>) {
        let Some(seen) = self.seen(&area) else { return };
        if let Some((image, matrix)) = shading.picture(seen, area.shows_holes(), self.limits) {
            self.lose_spot_inks(shading.space());
            if self.state.fill.overprints {
                self.lose(NO_OVERPRINT);
            }
            self.lose(if shading.mesh_bounds().is_some() {
                "gradient mesh written as a picture"
            } else if shading.is_known_kind(self.is_free) {
                "gradient with more colours than CorelDRAW has places for written as a picture"
            } else {
                "gradient of a kind that CorelDRAW does not have written as a picture"
            });
            let mix = self.mix(false);
            self.picture(Picture { image: Rc::new(image), matrix: matrix.0, crop: None, mix, name: None }, Some(area));
        } else if shading.mesh_bounds().is_some_and(|mesh| mesh.touches(seen)) {
            self.lose("gradient mesh left out");
        }
    }

    /// How the next object mixes with what lies under it.
    fn mix(&mut self, stroke: bool) -> Mix {
        let State { group, blend, .. } = self.state;
        let opacity = (self.ink(stroke).opacity * group.opacity).clamp(0.0, 1.0);
        Mix { opacity, blend: if blend == Blend::Normal { group.blend } else { blend } }
    }

    /// Whether the next object is printed over the inks below it.
    fn overprints(&mut self, stroke: bool) -> bool {
        let Ink { overprints, ref space, .. } = *self.ink(stroke);
        let space = space.clone();
        overprints && self.leaves_inks(&space)
    }

    /// Whether what overprints in these colours leaves the inks below that it does not use, as CorelDRAW does.
    fn leaves_inks(&mut self, space: &Space) -> bool {
        let leaves = match space {
            Space::Inks { .. } => true,
            Space::Cmyk => self.state.keeps_below,
            _ => false,
        };
        if !leaves {
            self.lose(NO_OVERPRINT);
        }
        leaves
    }

    fn lose_spot_inks(&mut self, space: &Space) {
        for name in space.spot_inks() {
            self.lose(format!("spot colour {name} written as a mix of other colours"));
        }
    }

    /// Printers find what they cut or varnish by the name of its ink, so the object carries it.
    fn spot_name(&mut self, stroke: bool) -> Option<vector::Name> {
        let space = self.ink(stroke).space.clone();
        let names = space.spot_inks();
        (!names.is_empty()).then(|| names.join(" + ").into())
    }

    /// The one colour to paint with now.
    fn color(&mut self, stroke: bool) -> Option<Color> {
        let ink = self.ink(stroke);
        let (paint, space) = (ink.paint.clone(), ink.space.clone());
        match paint {
            Paint::Color(color) => {
                self.lose_spot_inks(&space);
                Some(color)
            }
            Paint::Shading(shading) => {
                let what = if stroke { "an outline" } else { "a text" };
                self.lose(format!("gradient of {what} written as one colour"));
                Some(shading.mean())
            }
            Paint::Tiles(_) => {
                self.lose(if stroke { "outline with a pattern left out" } else { "text with a pattern left out" });
                None
            }
            Paint::Lost(why) => {
                self.lose(why);
                None
            }
            Paint::Nothing => None,
        }
    }

    fn stroke(&mut self) -> Option<Stroke> {
        let color = self.color(true)?;
        let scale = self.state.matrix.scale();
        if !self.state.matrix.is_even() {
            self.lose("outline of uneven width written with one width");
        }
        let dashes = &self.state.dashes;
        let dashes =
            if dashes.iter().sum::<f64>() > 0.0 { dashes.iter().map(|length| length * scale).collect() } else { Vec::new() };
        if self.state.dash_start != 0.0 && !self.is_free {
            self.lose("dashes of an outline start at another place");
        }
        let stroke = Stroke {
            color,
            width: self.state.width * scale,
            cap: self.state.cap,
            join: self.state.join,
            miter_limit: self.state.miter_limit,
            dashes,
            dash_start: if self.is_free { self.state.dash_start * scale } else { 0.0 },
            overprint: self.overprints(true),
        };
        if !self.is_free && !whole_dashes(&stroke).1 {
            self.lose("dashes of an outline only about as long: CorelDRAW counts them in whole widths of the line, ten at most");
        }
        Some(stroke)
    }

    fn shape(&mut self, mut shape: Shape, mut bounds: Bounds, mut clip: Option<Rc<Clip>>) {
        /// CorelDRAW's largest page has sides of 1800 inches; its places end a few times further out.
        const FAR: f64 = 1800.0 * 72.0;
        let reach = self.page.grown(FAR);
        if !reach.contains(bounds) {
            if is_box(&shape.path) {
                bounds = bounds.common(reach);
                shape.path = box_path(bounds);
            } else {
                self.lose("object that reaches far beyond any page may be cut off there");
            }
        }
        let clips = loop {
            let Some(clips) = cutting(clip.clone(), bounds) else { return };
            // A plain fill that reaches past the area it shows in is better a shape of that area.
            let (Some(area), Some(fill), None) = (clips.last(), &mut shape.fill, &shape.stroke) else { break clips };
            if covers(&shape.path, fill.rule, area.bounds) {
                (shape.path, fill.rule, bounds) = (area.path.clone(), area.rule, area.bounds);
            } else if is_box(&shape.path) && is_box(&area.path) {
                bounds = bounds.common(area.bounds);
                shape.path = box_path(bounds);
            } else {
                break clips;
            }
            clip = without(clip, area);
        };
        if self.state.mask.is_some() {
            let area = clips.iter().fold(bounds, |area, clip| area.common(clip.bounds));
            let blend = std::mem::replace(&mut shape.mix.blend, Blend::Normal);
            let mut shown = self.masked(vec![Item::Shape(shape)], blend, area).unwrap_or_default();
            match &mut shown[..] {
                [Item::Picture(picture)] => return self.place_picture(picture.clone(), clip),
                [Item::Group(_)] => return self.slot(&clips).append(&mut shown),
                [Item::Shape(same)] => {
                    same.mix.blend = blend;
                    shape = same.clone();
                }
                _ => return,
            }
        }
        let items = self.slot(&clips);
        // Programs paint a filled and outlined path twice; it is one object.
        if let (Some(Item::Shape(last)), None) = (items.last_mut(), &shape.fill)
            && last.stroke.is_none()
            && last.path == shape.path
            && last.mix == shape.mix
        {
            last.stroke = shape.stroke;
            last.name = last.name.take().or(shape.name);
            return;
        }
        items.push(Item::Shape(shape));
    }

    fn slot(&mut self, clips: &[Rc<Clip>]) -> &mut Vec<Item> {
        if !self.is_free && clips.iter().any(|clip| clip.shows_holes()) {
            self.lose("clipping path that lies on itself shows holes there");
        }
        slot(&mut self.items, clips, self.is_free)
    }

    fn picture(&mut self, mut picture: Picture, clip: Option<Rc<Clip>>) {
        if self.state.mask.is_some() {
            let Some(bounds) = Bounds::of_square(Matrix(picture.matrix)) else { return };
            let Some(clips) = cutting(clip.clone(), bounds) else { return };
            let area = clips.iter().fold(bounds, |area, clip| area.common(clip.bounds));
            let blend = std::mem::replace(&mut picture.mix.blend, Blend::Normal);
            let Some(Item::Picture(shown)) =
                self.masked(vec![Item::Picture(picture)], blend, area).and_then(|mut items| items.pop())
            else {
                return;
            };
            picture = shown;
            picture.mix.blend = blend;
        }
        self.place_picture(picture, clip);
    }

    fn place_picture(&mut self, mut picture: Picture, clip: Option<Rc<Clip>>) {
        let matrix = Matrix(picture.matrix);
        let Some(bounds) = Bounds::of_square(matrix) else { return };
        let Some(mut clips) = cutting(clip, bounds) else { return };
        // A frame would show holes, and the pixels of a picture can hold the area as well.
        while let Some(at) = clips.iter().position(|clip| clip.shows_holes()).filter(|_| !self.is_free) {
            let seen = clips.iter().fold(bounds, |area, clip| area.common(clip.bounds));
            let area = clips.remove(at);
            let blend = std::mem::replace(&mut picture.mix.blend, Blend::Normal);
            match Mask::of_area(area.path.clone()).over(
                &[Item::Picture(picture.clone())],
                blend,
                seen.common(self.page),
                self.limits,
            ) {
                Masked::Hidden => return,
                Masked::Picture(cut) => picture = cut,
                Masked::Same | Masked::Impossible => picture.mix.blend = blend,
            }
        }
        let matrix = Matrix(picture.matrix);
        let Some(bounds) = Bounds::of_square(matrix) else { return };
        // A picture can hold one outline of its own, which keeps the picture whole and needs no frame.
        if let [area] = &clips[..]
            && matrix.keeps_boxes()
            && !area.shows_holes()
        {
            let is_one_part = area.path.iter().filter(|segment| matches!(segment, Segment::Move(_))).count() == 1;
            picture.crop = if is_box(&area.path) {
                Some(box_path(area.bounds.common(bounds)))
            } else {
                (is_one_part && bounds.contains(area.bounds)).then(|| area.path.clone())
            };
            if picture.crop.is_some() {
                clips.clear();
            }
        }
        self.slot(&clips).push(Item::Picture(picture));
    }

    fn inline_picture(&mut self, content: &[u8], resources: &Dict) {
        let mut parser = Parser::content(content);
        let mut entries = Vec::new();
        while let Some(Token::Object(object)) = parser.next_token() {
            entries.push(object);
        }
        let named =
            entries.chunks_exact(2).filter_map(|pair| Some((image::full_name(pair[0].name()?).to_owned(), pair[1].clone())));
        let dict = Dict::new(named.collect());
        self.end_line();
        // One space parts the word ID from the data, and one mostly the data from EI.
        let data = content.strip_suffix(b"EI").unwrap_or(content);
        let end = data.len() - usize::from(data.last().is_some_and(u8::is_ascii_whitespace));
        let start = (parser.at + 1).min(end);
        self.file_picture(&dict, &content[start..end], None, resources);
    }

    /// `place` tells the pictures of the file apart.
    fn file_picture(&mut self, dict: &Dict, raw: &[u8], place: Option<usize>, resources: &Dict) {
        if let Some(dots) = &mut self.dots {
            let [a, b, c, d, ..] = self.state.matrix.0;
            let side = |key: &str| self.file.entry(dict, key).number().unwrap_or(0.0);
            // A picture is drawn as a square of 1 by 1, and 72 units are an inch.
            let own = (side("Width") * 72.0 / a.hypot(b)).min(side("Height") * 72.0 / c.hypot(d));
            if let Some(place) = place.filter(|_| own.is_finite() && own > 0.0) {
                dots.entry(place).and_modify(|least| *least = least.min(own)).or_insert(own);
            }
            return;
        }
        if let Some(reading) = &mut self.reading {
            let corners = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].map(|(x, y)| self.state.matrix.apply(x, y));
            let shown = Bounds::around(corners).map(|bounds| bounds.common(self.page));
            reading.pictures +=
                shown.map_or(0.0, |shown| (shown.right - shown.left).max(0.0) * (shown.top - shown.bottom).max(0.0));
            return self.see_picture(dict, raw, place, resources);
        }
        let Mix { opacity, blend } = self.mix(false);
        let is_stencil = self.file.entry(dict, "ImageMask") == Object::Bool(true);
        let color = if is_stencil { self.color(false) } else { None };
        if is_stencil && color.is_none() {
            return;
        }
        let key = place.map(|place| format!("{place} {opacity} {color:?}"));
        let known = key.as_ref().and_then(|key| self.images.get(key)).cloned();
        let image = match (known, color) {
            (Some(image), _) => image,
            (None, Some(color)) => match image::read_stencil(self.file, dict, raw, color, opacity) {
                Ok(found) => {
                    if found.is_cut {
                        self.lose(CUT_PICTURE);
                    }
                    Rc::new(found.image)
                }
                Err(error) => return self.lose(format!("picture left out: {error}")),
            },
            (None, None) => match image::read(self.file, dict, raw, resources, opacity) {
                Ok(found) => {
                    self.lose_spot_inks(&found.space);
                    if found.is_cut {
                        self.lose(CUT_PICTURE);
                    }
                    Rc::new(found.image)
                }
                Err(error) => return self.lose(format!("picture left out: {error}")),
            },
        };
        if let Some(key) = key {
            self.images.insert(key, image.clone());
        }
        // The pixels already hold the opacity.
        let mix = Mix { opacity: 1.0, blend };
        self.picture(Picture { image, matrix: self.state.matrix.0, crop: None, mix, name: None }, self.state.clip.clone());
    }

    fn set_space(&mut self, stroke: bool, object: &Object, resources: &Dict) {
        match Space::read(self.file, object, resources) {
            Ok(space) => {
                let initial = space.initial();
                self.set_ink(stroke, space, &initial);
            }
            Err(error) => {
                self.lose(format!("colour written as black: {error}"));
                self.set_ink(stroke, Rc::new(Space::Gray), &[0.0]);
            }
        }
    }

    fn set_parts(&mut self, stroke: bool, operands: &[Object], resources: &Dict) {
        if let Some(name) = operands.last().and_then(Object::name) {
            let pattern = self.file.dict(self.file.dict(resources.get("Pattern")).get(name));
            self.ink(stroke).paint = if self.file.entry(&pattern, "PatternType").number() == Some(2.0) {
                let own = pattern.get("Matrix").and_then(|matrix| self.file.numbers(matrix).try_into().ok());
                let matrix = own.map_or(Matrix::IDENTITY, Matrix).then(self.base);
                match Shading::read(self.file, pattern.get("Shading").unwrap_or(&Object::Null), resources, matrix) {
                    Ok(shading) => Paint::Shading(Rc::new(shading)),
                    Err(error) => Paint::Lost(format!("{error} left out")),
                }
            } else {
                let parts: Vec<_> = operands.iter().filter_map(Object::number).collect();
                let color = self.ink(stroke).space.color(&parts);
                let cell = self.file.entry(&self.file.dict(resources.get("Pattern")), name);
                let tiles = self.tiles(cell, color);
                // Whatever gets filled with it, letters too, shows its pictures at this size.
                if let Some(tiles) = tiles.as_ref().filter(|_| self.dots.is_some()) {
                    self.paint_tile(tiles, (0.0, 0.0), None, Mix::SOLID);
                }
                tiles.map_or_else(|| Paint::Lost("damaged pattern left out".into()), |tiles| Paint::Tiles(Rc::new(tiles)))
            };
            return;
        }
        let parts: Vec<_> = operands.iter().filter_map(Object::number).collect();
        let space = self.ink(stroke).space.clone();
        self.set_ink(stroke, space, &parts);
    }

    fn tiles(&self, cell: Object, color: Color) -> Option<Tiles> {
        let Object::Stream(cell) = cell else { return None };
        let number = |key: &str| self.file.entry(&cell.dict, key).number();
        let own = cell.dict.get("Matrix").and_then(|matrix| self.file.numbers(matrix).try_into().ok());
        let [x0, y0, x1, y1]: [f64; 4] = self.file.numbers(cell.dict.get("BBox")?).try_into().ok()?;
        let sides = [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)];
        let step = (number("XStep")?.abs(), number("YStep")?.abs());
        let is_sound = sides[2] > sides[0] && sides[3] > sides[1] && step.0 > 0.0 && step.1 > 0.0;
        let is_plain = number("PaintType") == Some(2.0);
        let matrix = own.map_or(Matrix::IDENTITY, Matrix).then(self.base);
        matrix.inverse().filter(|_| is_sound)?;
        let content = self.file.unpack_stream(&cell).ok()?;
        Some(Tiles { cell, content, matrix, base: self.base, sides, step, color: is_plain.then_some(color) })
    }

    /// Fills an area with tiles: each as objects while they are few, else all of them as a picture.
    fn fill_tiles(&mut self, tiles: &Tiles, area: Rc<Clip>) {
        const MOST_TILES: f64 = 400.0;
        const MOST_ITEMS: f64 = 4000.0;
        let (Some(seen), Some(back)) = (self.seen(&area), tiles.matrix.inverse()) else { return };
        if self.forms >= MAX_FORMS {
            return self.lose("pattern fill left out");
        }
        let corners = [(seen.left, seen.bottom), (seen.right, seen.bottom), (seen.right, seen.top), (seen.left, seen.top)];
        let Some(reach) = Bounds::around(corners.map(|(x, y)| back.apply(x, y))) else { return };
        let ([left, bottom, right, top], (across, up)) = (tiles.sides, tiles.step);
        let columns = (((reach.left - right) / across).ceil(), ((reach.right - left) / across).floor());
        let rows = (((reach.bottom - top) / up).ceil(), ((reach.top - bottom) / up).floor());
        let count = (columns.1 - columns.0 + 1.0).max(0.0) * (rows.1 - rows.0 + 1.0).max(0.0);

        let mix = self.mix(false);
        let one = self.paint_tile(tiles, (0.0, 0.0), None, Mix::SOLID);
        if area.shows_holes() || count > MOST_TILES || count * count_items(&one) as f64 > MOST_ITEMS {
            let Some(image) = tile_picture(tiles, &one, seen, back, self.limits) else {
                return self.lose("pattern fill left out");
            };
            self.lose("pattern fill written as a picture");
            if has_open_text(&one) {
                self.lose("text in a pattern left out: the file does not bring its font along");
            }
            return self.picture(Picture { mix, ..image }, Some(area));
        }
        let is_masked = self.state.mask.is_some();
        // Each copy would tell its losses again.
        let losses = self.losses.clone();
        let mut inside = Vec::new();
        for row in rows.0 as i64..=rows.1 as i64 {
            for column in columns.0 as i64..=columns.1 as i64 {
                let shift = (column as f64 * across, row as f64 * up);
                inside.extend(self.paint_tile(tiles, shift, Some(area.clone()), if is_masked { Mix::SOLID } else { mix }));
            }
        }
        for (loss, _) in std::mem::replace(&mut self.losses, losses) {
            self.losses.entry(loss).or_insert(1);
        }
        if is_masked { self.put_masked(inside, mix) } else { self.put_back(inside, true) }
    }

    fn paint_tile(&mut self, tiles: &Tiles, shift: (f64, f64), clip: Option<Rc<Clip>>, group: Mix) -> Vec<Item> {
        let (from, to) = (tiles.matrix.apply(0.0, 0.0), tiles.matrix.apply(shift.0, shift.1));
        let page = tiles.base.then(Matrix([1.0, 0.0, 0.0, 1.0, to.x - from.x, to.y - from.y]));
        let mut fresh = Self::new(self.file, self.hidden, self.limits, page, self.page).state;
        if let Some(color) = tiles.color {
            fresh.fill.paint = Paint::Color(color);
            fresh.stroke.paint = Paint::Color(color);
        }
        (fresh.clip, fresh.group) = (clip, group);
        let outside = std::mem::replace(&mut self.state, fresh);
        let around = std::mem::take(&mut self.items);
        self.form(&tiles.cell, &tiles.content, &Dict::default());
        self.state = outside;
        std::mem::replace(&mut self.items, around)
    }

    fn ink(&mut self, stroke: bool) -> &mut Ink {
        if stroke { &mut self.state.stroke } else { &mut self.state.fill }
    }

    fn set_ink(&mut self, stroke: bool, space: Rc<Space>, parts: &[f64]) {
        let paint = if space.is_invisible() { Paint::Nothing } else { Paint::Color(space.color(parts)) };
        let ink = self.ink(stroke);
        ink.space = space;
        ink.paint = paint;
    }

    fn outside_object(&mut self, stream: &Stream, resources: &Dict) {
        self.end_line();
        if self.is_hidden(stream.dict.get("OC")) {
            return self.lose("hidden object left out");
        }
        match self.file.entry(&stream.dict, "Subtype").name() {
            Some("Image") => self.file_picture(&stream.dict, self.file.raw(stream), Some(stream.data.start), resources),
            Some("Form") if self.forms < MAX_FORMS => {
                let Ok(content) = self.file.unpack_stream(stream) else { return self.lose("damaged object left out") };
                self.form(stream, &content, resources);
            }
            Some("Form") => self.lose("object inside too many others left out"),
            _ => {}
        }
    }

    fn form(&mut self, stream: &Stream, content: &[u8], resources: &Dict) {
        if self.open_forms.contains(&stream.data.start) {
            return self.lose("object that holds itself left out");
        }
        match self.limits.take_form() {
            Left::Some => {}
            Left::JustOut => return self.lose(TOO_MUCH),
            Left::None => return,
        }
        let dict = &stream.dict;
        let own = if dict.contains_key("Resources") { self.file.dict(dict.get("Resources")) } else { resources.clone() };
        let numbers = |key: &str| dict.get(key).map(|value| self.file.numbers(value)).unwrap_or_default();
        let matrix = numbers("Matrix").try_into().map_or(Matrix::IDENTITY, Matrix);
        let area = <[f64; 4]>::try_from(numbers("BBox")).ok();

        let outer = (self.state.clone(), std::mem::take(&mut self.saved), std::mem::take(&mut self.path));
        let text = (self.text_matrix, self.line_matrix, std::mem::take(&mut self.text_clip));
        let marks = std::mem::take(&mut self.marks);
        let around = std::mem::take(&mut self.items);
        self.state.matrix = matrix.then(self.state.matrix);
        if let Some([x0, y0, x1, y1]) = area {
            let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(|(x, y)| self.state.matrix.apply(x, y));
            let [first, rest @ ..] = corners;
            let path = [Segment::Move(first)].into_iter().chain(rest.map(Segment::Line)).chain([Segment::Close]).collect();
            self.show_only(path, FillRule::NonZero);
        }
        let is_group = self.file.entry(dict, "Group").dict().is_some();
        let mut group = Mix::SOLID;
        if is_group {
            // What is set outside counts once for the whole group.
            group = self.mix(false);
            // A mask counts for the whole group too, so the group is painted by itself first.
            self.state.group = if self.is_free || self.state.mask.is_some() { Mix::SOLID } else { group };
            self.state.fill.opacity = 1.0;
            self.state.stroke.opacity = 1.0;
            self.state.blend = Blend::Normal;
            self.state.mask = None;
        }
        let mixes = is_group && group != Mix::SOLID;
        let base = std::mem::replace(&mut self.base, self.state.matrix);
        self.forms += 1;
        self.open_forms.push(stream.data.start);
        self.run(content, &own);
        self.open_forms.pop();
        self.forms -= 1;
        self.end_line();
        while !self.marks.is_empty() {
            self.end_mark();
        }
        self.marks = marks;
        self.base = base;
        (self.state, self.saved, self.path) = outer;
        (self.text_matrix, self.line_matrix, self.text_clip) = text;
        let mut inside = std::mem::replace(&mut self.items, around);
        let group_is = |key: &str| self.file.entry(&self.file.dict(dict.get("Group")), key) == Object::Bool(true);
        let given = if self.is_free { Mix::SOLID } else { group };
        if is_group && group_is("K") && have_overlap(&inside) && !are_all(&inside, given) {
            self.lose("group whose objects do not show through each other: they do now");
        }
        // Drawing the group for a mask keeps it apart already.
        let is_apart = is_group && group_is("I") && self.state.mask.is_none() && isolate(&mut inside, &mut Vec::new());
        if is_apart && !self.is_free {
            self.lose("blend mode inside a group reaches what lies under the group");
        }
        if is_group && self.state.mask.is_some() {
            return self.put_masked(inside, group);
        }
        if self.is_free && (mixes || is_apart) {
            return self.put_one(inside, group, is_apart);
        }
        // CorelDRAW has no such setting for a group, so each object got it. They show through each other where they touch.
        if mixes && have_overlap(&inside) && join_equals(&mut inside) {
            self.lose("objects of one colour joined into one, so that they do not show through each other");
        }
        // The mode takes the colour alone and keeps the light, so the last object decides, as in a group.
        let last_decides = group == Mix { opacity: 1.0, blend: Blend::Color } && are_all(&inside, group);
        if mixes && !last_decides && have_overlap(&inside) {
            self.lose("opacity or blend mode of a group given to each of its objects");
        }
        self.put_back(inside, is_group);
    }

    /// Adds a group that was painted by itself, as the mask and the settings outside it show it.
    fn put_masked(&mut self, inside: Vec<Item>, group: Mix) {
        let area = Bounds { left: f64::MIN, bottom: f64::MIN, right: f64::MAX, top: f64::MAX };
        if inside.is_empty() {
            return;
        }
        let Some(mut inside) = self.masked(inside, group.blend, area) else { return };
        if let [Item::Picture(picture)] = &mut inside[..] {
            picture.mix.opacity *= group.opacity;
            let clip = self.state.clip.clone();
            return self.place_picture(picture.clone(), clip);
        }
        if self.is_free {
            return self.put_one(inside, group, false);
        }
        inside.iter_mut().for_each(|item| give(item, group));
        self.put_back(inside, true);
    }

    /// Adds finished items that mix as one with what lies under them. Where none lies on another each can have it by itself.
    fn put_one(&mut self, mut items: Vec<Item>, mix: Mix, is_apart: bool) {
        if is_apart || have_overlap(&items) || !are_all_plain(&items) && mix.blend != Blend::Normal {
            return self.items.push(Item::Group(vector::Group { items, mix, is_apart, ..vector::Group::default() }));
        }
        items.iter_mut().for_each(|item| give(item, mix));
        self.put_back(items, true);
    }

    /// Adds finished items, as a group when they belong together. A group of one is just that object.
    fn put_back(&mut self, mut inside: Vec<Item>, as_group: bool) {
        if as_group && inside.len() > 1 {
            self.items.push(Item::Group(vector::Group { items: inside, ..vector::Group::default() }));
        } else {
            self.items.append(&mut inside);
        }
    }

    /// Stamps, filled form fields and the like, which lie on the page. Comments stay out.
    pub fn annotations(&mut self, page: &Dict) {
        const HIDDEN: u32 = 1 << 1;
        const NO_VIEW: u32 = 1 << 5;
        const COMMENTS: [&str; 6] = ["Text", "Popup", "Highlight", "Underline", "StrikeOut", "Squiggly"];
        let list = self.file.entry(page, "Annots");
        let Some(list) = list.array().filter(|list| !list.is_empty()) else { return };
        while !self.marks.is_empty() {
            self.end_mark();
        }
        self.end_layer();
        self.saved.clear();
        self.state = Self::new(self.file, self.hidden, self.limits, self.base, self.page).state;
        for annotation in list {
            let dict = self.file.dict(Some(annotation));
            let number = |key: &str| self.file.entry(&dict, key).number();
            let numbers = |dict: &Dict, key: &str| dict.get(key).map(|value| self.file.numbers(value)).unwrap_or_default();
            let looks = self.file.entry(&self.file.dict(dict.get("AP")), "N");
            // A field that can be on or off has a look for each.
            let look = match (&looks, self.file.entry(&dict, "AS").name()) {
                (Object::Dict(looks), Some(state)) => self.file.entry(looks, state),
                _ => looks,
            };
            let Object::Stream(look) = look else { continue };
            // Notes, and stamps that only show in print, are no part of the drawing, but their pictures count.
            let is_measured = self.dots.is_some();
            if !is_measured && number("F").unwrap_or(0.0) as u32 & (HIDDEN | NO_VIEW) != 0 {
                continue;
            }
            if self.is_hidden(dict.get("OC")) {
                self.lose("hidden object left out");
                continue;
            }
            if !is_measured && self.file.entry(&dict, "Subtype").name().is_some_and(|kind| COMMENTS.contains(&kind)) {
                self.lose("comment left out");
                continue;
            }
            let [Ok([x0, y0, x1, y1]), Ok([left, bottom, right, top])] =
                [numbers(&dict, "Rect"), numbers(&look.dict, "BBox")].map(<[f64; 4]>::try_from)
            else {
                self.lose("damaged object left out");
                continue;
            };
            // Its box, turned by its own matrix, is fitted into its place on the page.
            let own = numbers(&look.dict, "Matrix").try_into().map_or(Matrix::IDENTITY, Matrix);
            let corners = [(left, bottom), (right, bottom), (right, top), (left, top)].map(|(x, y)| own.apply(x, y));
            let Some(area) = Bounds::around(corners) else { continue };
            let fit = |from: f64, to: f64, start: f64, end: f64| if to > from { (end - start).abs() / (to - from) } else { 1.0 };
            let (across, up) = (fit(area.left, area.right, x0, x1), fit(area.bottom, area.top, y0, y1));
            let shift = (x0.min(x1) - area.left * across, y0.min(y1) - area.bottom * up);
            let outside = self.state.clone();
            self.state.matrix = Matrix([across, 0.0, 0.0, up, shift.0, shift.1]).then(outside.matrix);
            match self.file.unpack_stream(&look) {
                Ok(content) => self.form(&look, &content, &Dict::default()),
                Err(_) => self.lose("damaged object left out"),
            }
            self.state = outside;
        }
    }

    /// The number and name of the layer that content marked `/OC /name` belongs to.
    fn layer_of(&self, object: &Object) -> Option<(u32, String)> {
        let dict = self.file.dict(Some(object));
        // A membership names one or more layers; the first stands for it.
        let group = match self.file.entry(&dict, "Type").name() {
            Some("OCMD") => match dict.get("OCGs")? {
                Object::Array(groups) => groups.first()?.clone(),
                group => group.clone(),
            },
            _ => object.clone(),
        };
        let Object::Reference(number) = group else { return None };
        let dict = self.file.dict(Some(&group));
        let name = self.file.entry(&dict, "Name").string().map(text_string).unwrap_or_default();
        Some((number, name))
    }

    fn is_hidden(&self, object: Option<&Object>) -> bool {
        object.and_then(|object| self.layer_of(object)).is_some_and(|(number, _)| self.hidden.contains(&number))
    }

    fn begin_mark(&mut self, operands: &[Object], resources: &Dict) {
        self.end_line();
        self.begin_tag(operands, resources);
        let named = operands.last().and_then(Object::name);
        let layer = match (operands.first().and_then(Object::name), named) {
            (Some("OC"), Some(name)) => {
                self.file.dict(resources.get("Properties")).get(name).and_then(|object| self.layer_of(object))
            }
            _ => None,
        };
        let mark = match layer {
            None => Mark::Plain,
            Some(layer) if self.layer.is_none() && self.forms == 0 => {
                self.end_layer();
                self.layer = Some(layer);
                Mark::Layer
            }
            Some((number, name)) if self.hidden.contains(&number) => {
                self.reading.iter_mut().for_each(|reading| reading.hidden += 1);
                Mark::Hidden(std::mem::take(&mut self.items), number, name)
            }
            Some(_) if self.groups >= MAX_NESTED => {
                self.lose("layer inside too many others is not one any more");
                Mark::Plain
            }
            Some((number, name)) => {
                let is_locked = |number: &u32| self.locked.contains(number);
                let is_locked = is_locked(&number) && !self.layer.as_ref().is_some_and(|(outer, _)| is_locked(outer));
                if is_locked && !self.is_free {
                    self.lose("lock of a layer left out");
                }
                self.groups += 1;
                Mark::Group(std::mem::take(&mut self.items), name, is_locked)
            }
        };
        self.marks.push(mark);
    }

    fn begin_group(&mut self, operands: &[Object]) {
        self.begin_tag(operands, &Dict::default());
        let name = operands.last().and_then(Object::name);
        if name == Some(LOCK) {
            if self.is_free && self.groups < MAX_NESTED {
                self.end_line();
                self.groups += 1;
                return self.marks.push(Mark::Locked(std::mem::take(&mut self.items)));
            }
            self.lose("lock of an object left out");
        }
        if name != Some(GROUP) || self.groups >= MAX_NESTED {
            return self.marks.push(Mark::Plain);
        }
        self.end_line();
        self.groups += 1;
        self.marks.push(Mark::Group(std::mem::take(&mut self.items), String::new(), false));
    }

    fn end_mark(&mut self) {
        self.end_line();
        if !self.marks.is_empty() {
            self.end_tag();
        }
        match self.marks.pop() {
            None | Some(Mark::Plain) => {}
            Some(Mark::Layer) => self.end_layer(),
            Some(Mark::Group(around, name, locked)) => {
                self.groups -= 1;
                let items = std::mem::replace(&mut self.items, around);
                if name.is_empty() || items.is_empty() {
                    self.put_back(items, true);
                } else {
                    let name = Some(name.into());
                    self.items.push(Item::Group(vector::Group { name, items, locked, ..vector::Group::default() }));
                }
            }
            Some(Mark::Locked(around)) => {
                self.groups -= 1;
                let items = std::mem::replace(&mut self.items, around);
                if items.is_empty() {
                    self.lose("lock of an object left out");
                } else {
                    self.items.push(Item::Group(vector::Group { items, locked: true, ..vector::Group::default() }));
                }
            }
            Some(Mark::Hidden(around, number, name)) => {
                self.reading.iter_mut().for_each(|reading| reading.hidden -= 1);
                let items = std::mem::replace(&mut self.items, around);
                if !items.is_empty() {
                    self.set_apart((number, &name), items);
                }
            }
        }
    }

    /// Only whole layers can be hidden, so what is hidden inside one becomes a layer of its own above it.
    fn set_apart(&mut self, (own, name): (u32, &str), items: Vec<Item>) {
        let Some((number, outer)) = self.layer.as_ref().filter(|_| self.forms == 0) else {
            return self.lose("hidden object left out");
        };
        let locked = [number, &own].into_iter().any(|number| self.locked.contains(number));
        let is_going_on = self.ended == Some(*number);
        let below = self.layers.len() + usize::from(!is_going_on);
        let name = format!("{outer}/{name}");
        self.lose("hidden layer in a group written as a layer of its own");
        self.apart.push((below, Layer { name, visible: false, locked, items }));
    }

    fn end_layer(&mut self) {
        self.end_line();
        let items = std::mem::take(&mut self.items);
        let number = self.layer.as_ref().map(|(number, _)| *number);
        let (name, visible, locked) = match self.layer.take() {
            Some((number, name)) => (name, !self.hidden.contains(&number), self.locked.contains(&number)),
            None if items.is_empty() => return,
            None => (ONLY_LAYER.to_owned(), true, false),
        };
        match self.layers.last_mut() {
            // Content of one layer may come in several pieces.
            Some(last) if self.ended == number => last.items.extend(items),
            _ => self.layers.push(Layer { name, visible, locked, items }),
        }
        self.ended = number;
    }
}

/// The areas that hide part of an object, the outermost first. `None` when they hide all of it.
fn cutting(mut clip: Option<Rc<Clip>>, mut shown: Bounds) -> Option<Vec<Rc<Clip>>> {
    let mut clips = Vec::new();
    while let Some(area) = clip {
        if !area.bounds.touches(shown) {
            return None;
        }
        clip = area.outer.clone();
        if !covers(&area.path, area.rule, shown) {
            // An outer area that covers what an inner one shows hides nothing more.
            shown = shown.common(area.bounds);
            clips.insert(0, area);
        }
    }
    Some(clips)
}

/// The same areas but one.
fn without(clip: Option<Rc<Clip>>, left_out: &Rc<Clip>) -> Option<Rc<Clip>> {
    let clip = clip?;
    if Rc::ptr_eq(&clip, left_out) {
        return clip.outer.clone();
    }
    let outer = without(clip.outer.clone(), left_out);
    Some(Clip::new(clip.path.clone(), clip.rule, outer))
}

/// Where an object goes that shows inside these areas. Neighbours in the same area share one clip.
fn slot<'a>(items: &'a mut Vec<Item>, clips: &[Rc<Clip>], keeps_rule: bool) -> &'a mut Vec<Item> {
    let Some((outermost, rest)) = clips.split_first() else { return items };
    let rule = if keeps_rule { outermost.rule } else { FillRule::EvenOdd };
    if !matches!(items.last(), Some(Item::Clip(last)) if last.path == outermost.path && last.rule == rule) {
        items.push(Item::Clip(vector::Clip { path: outermost.path.clone(), rule, items: Vec::new() }));
    }
    match items.last_mut() {
        Some(Item::Clip(clip)) => slot(&mut clip.items, rest, keeps_rule),
        _ => unreachable!("a clip was just put last"),
    }
}

fn count_items(items: &[Item]) -> usize {
    let count = |item: &Item| match item {
        Item::Group(vector::Group { items, .. }) | Item::Clip(vector::Clip { items, .. }) => 1 + count_items(items),
        _ => 1,
    };
    items.iter().map(count).sum()
}

fn tile_picture(tiles: &Tiles, cell: &[Item], area: Bounds, back: Matrix, limits: &Limits) -> Option<Picture> {
    /// Pixels per point in print quality.
    const FINE: f64 = 300.0 / 72.0;
    let [left, bottom, right, top] = tiles.sides;
    let (width, height) = (right - left, top - bottom);
    /// Copies of a cell on each other; more would take very long to draw.
    const MOST_COPIES: usize = 64;
    let copies = Canvas::copies((width, height), tiles.step);
    if copies.0.saturating_mul(copies.1) > MOST_COPIES {
        return None;
    }
    let scale = tiles.matrix.scale();
    let finest = scale * limits.resolution(width * scale, height * scale, FINE * Canvas::FINER as f64);
    // Whole pixels from one copy to the next, so that no seam shows where they meet.
    let fitted = |length: f64, step: f64| {
        const SLACK: f64 = 1e-6;
        let pixel = step / (step * finest).ceil().max(1.0);
        let count = (length / pixel - SLACK).ceil().max(1.0);
        (count as u32, count * pixel)
    };
    let ((columns, width), (rows, height)) = (fitted(width, tiles.step.0), fitted(height, tiles.step.1));
    let cell_size = (columns, rows);
    let own = Bounds { left: 0.0, bottom: 0.0, right: width, top: height };
    let to_cell = back.then(Matrix([1.0, 0.0, 0.0, 1.0, -left, -bottom]));
    let mut one = Canvas::new(to_cell.then(pixels_of(own, cell_size)), cell_size, raster::Space::of(cell))?;
    one.draw(cell);
    let (across, up) = (area.right - area.left, area.top - area.bottom);
    let scale = limits.resolution(across, up, FINE);
    let size = ((across * scale).ceil().max(1.0) as u32, (up * scale).ceil().max(1.0) as u32);
    let mut canvas = Canvas::new(pixels_of(area, size), size, raster::Space::of(cell))?;
    canvas.tile(&one, to_cell, (width, height), tiles.step);
    canvas.painted(Blend::Normal)
}

fn are_all_plain(items: &[Item]) -> bool {
    items.iter().all(|item| match item {
        Item::Group(group) => group.mix.blend == Blend::Normal && are_all_plain(group),
        Item::Clip(clip) => are_all_plain(&clip.items),
        Item::Shape(shape) => shape.mix.blend == Blend::Normal,
        Item::Picture(picture) => picture.mix.blend == Blend::Normal,
        Item::Text(line) => line.mix.blend == Blend::Normal,
    })
}

/// Whether every object mixes in this one way.
fn are_all(items: &[Item], mix: Mix) -> bool {
    items.iter().all(|item| match item {
        Item::Group(group) if group.is_one() => group.mix == mix && group.veil.is_none(),
        Item::Group(vector::Group { items, .. }) | Item::Clip(vector::Clip { items, .. }) => are_all(items, mix),
        Item::Shape(shape) => shape.mix == mix,
        Item::Picture(picture) => picture.mix == mix,
        Item::Text(line) => line.mix == mix,
    })
}

/// Blend modes in a group that stands apart work on the group's own objects. One with none of them under it is plain. Says
/// whether another is left, which CorelDRAW lets work on what lies under the group too.
fn isolate(items: &mut [Item], below: &mut Vec<Bounds>) -> bool {
    let mut is_left = false;
    for item in items {
        let bounds = Bounds::of_item(item);
        let mix = match item {
            Item::Group(group) if group.is_one() => &mut group.mix,
            Item::Group(vector::Group { items, .. }) | Item::Clip(vector::Clip { items, .. }) => {
                is_left |= isolate(items, below);
                continue;
            }
            Item::Shape(shape) => &mut shape.mix,
            Item::Picture(picture) => &mut picture.mix,
            Item::Text(line) => &mut line.mix,
        };
        let Some(bounds) = bounds else { continue };
        if mix.blend != Blend::Normal {
            if below.iter().any(|other| other.touches(bounds)) {
                is_left = true;
            } else {
                mix.blend = Blend::Normal;
            }
        }
        below.push(bounds);
    }
    is_left
}

/// Mixes a finished item once more.
fn give(item: &mut Item, group: Mix) {
    let mix = match item {
        Item::Group(group) if group.is_one() => &mut group.mix,
        Item::Group(items) => return items.iter_mut().for_each(|item| give(item, group)),
        Item::Clip(clip) => return clip.items.iter_mut().for_each(|item| give(item, group)),
        Item::Shape(shape) => &mut shape.mix,
        Item::Picture(picture) => &mut picture.mix,
        Item::Text(line) => &mut line.mix,
    };
    mix.opacity *= group.opacity;
    if mix.blend == Blend::Normal {
        mix.blend = group.blend;
    }
}

fn have_overlap(items: &[Item]) -> bool {
    let boxes: Vec<_> = items.iter().filter_map(Bounds::of_item).collect();
    if let [Item::Group(vector::Group { items: inside, .. }) | Item::Clip(vector::Clip { items: inside, .. })] = items {
        return have_overlap(inside);
    }
    do_touch(boxes)
}

/// Whether any two of them touch. A line goes over the page from the left; the boxes on it lie one over the other as long as
/// none touch, so each new one has only its two neighbours to be told from.
fn do_touch(mut boxes: Vec<Bounds>) -> bool {
    boxes.sort_by(|one, other| one.left.total_cmp(&other.left));
    let mut on_line: Vec<Bounds> = Vec::new();
    let mut ends: BTreeMap<(u64, usize), f64> = BTreeMap::new();
    // As whole numbers in the same order.
    let place = |number: f64| {
        let bits = number.to_bits();
        if bits >> 63 == 0 { bits | 1 << 63 } else { !bits }
    };
    for (index, own) in boxes.into_iter().enumerate() {
        while let Some(end) = ends.first_entry().filter(|end| end.key().0 < place(own.left)) {
            let bottom = end.remove();
            let at = on_line.partition_point(|other| other.bottom < bottom);
            on_line.remove(at);
        }
        let at = on_line.partition_point(|other| other.bottom < own.bottom);
        let is_near = |at: Option<usize>| at.and_then(|at| on_line.get(at)).is_some_and(|other| other.touches(own));
        if is_near(at.checked_sub(1)) || is_near(Some(at)) {
            return true;
        }
        on_line.insert(at, own);
        ends.insert((place(own.right), index), own.bottom);
    }
    false
}

/// Joins objects that touch, when all of them are areas of one colour. Says whether it did.
fn join_equals(items: &mut Vec<Item>) -> bool {
    const MOST_SEGMENTS: usize = 50_000;
    let look = |item: &Item| match item {
        Item::Shape(Shape {
            fill: Some(Fill { paint: vector::Paint::Color(color), overprint, .. }), stroke: None, mix, ..
        }) => Some((*color, *mix, *overprint)),
        _ => None,
    };
    let Some(first) = items.first().and_then(look) else { return false };
    if !items.iter().all(|item| look(item) == Some(first)) {
        return false;
    }
    // Everything that touches, directly or through others, is one heap: its box and its members.
    let mut heaps: Vec<(Bounds, Vec<usize>)> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let Some(mut bounds) = Bounds::of_item(item) else { continue };
        let mut members = vec![index];
        while let Some(at) = heaps.iter().position(|(other, _)| other.touches(bounds)) {
            let (other, others) = heaps.swap_remove(at);
            bounds = bounds.with(other);
            members.extend(others);
        }
        heaps.push((bounds, members));
    }
    let mut is_gone = vec![false; items.len()];
    for (_, mut members) in heaps.into_iter().filter(|(_, members)| members.len() > 1) {
        members.sort_unstable();
        let area = |index: &usize| match &items[*index] {
            Item::Shape(Shape { path, fill: Some(Fill { rule, .. }), .. })
                if *rule == FillRule::NonZero || !depends_on_rule(path) =>
            {
                one_way_round(path)
            }
            _ => None,
        };
        let Some(areas) = members.iter().map(area).collect::<Option<Vec<_>>>() else { continue };
        let joined = areas.concat();
        if joined.len() > MOST_SEGMENTS {
            continue;
        }
        if let Item::Shape(Shape { path, fill: Some(fill), .. }) = &mut items[members[0]] {
            (*path, fill.rule) = (joined, FillRule::NonZero);
        }
        members[1..].iter().for_each(|index| is_gone[*index] = true);
    }
    let mut gone = is_gone.iter();
    items.retain(|_| gone.next() == Some(&false));
    is_gone.contains(&true)
}

/// Whether the word only makes or colours shapes, or cuts them.
fn is_paint(word: &[u8]) -> bool {
    const WORDS: &str = "m l c v y h re n f F f* S B B* s b b* W W* sh g G rg RG k K cs CS sc scn SC SCN gs";
    WORDS.split(' ').any(|paint| paint.as_bytes() == word)
}

fn cap_of(number: f64) -> Cap {
    [Cap::Butt, Cap::Round, Cap::Square][(number as usize).min(2)]
}

fn join_of(number: f64) -> Join {
    [Join::Miter, Join::Round, Join::Bevel][(number as usize).min(2)]
}

fn blend_mode(name: &str) -> Option<Blend> {
    Some(match name {
        "Normal" | "Compatible" => Blend::Normal,
        "Multiply" => Blend::Multiply,
        "Screen" => Blend::Screen,
        "Overlay" => Blend::Overlay,
        "Darken" => Blend::Darken,
        "Lighten" => Blend::Lighten,
        "ColorDodge" => Blend::ColorDodge,
        "ColorBurn" => Blend::ColorBurn,
        "HardLight" => Blend::HardLight,
        "SoftLight" => Blend::SoftLight,
        "Difference" => Blend::Difference,
        "Exclusion" => Blend::Exclusion,
        "Hue" => Blend::Hue,
        "Saturation" => Blend::Saturation,
        "Color" => Blend::Color,
        "Luminosity" => Blend::Luminosity,
        _ => return None,
    })
}

fn set_color(ink: &mut Ink, space: Space, parts: &[f64]) {
    ink.paint = Paint::Color(space.color(parts));
    ink.space = Rc::new(space);
}

/// How many bytes a picture inside the content takes, up to and with its closing `EI`.
pub fn inline_picture_length(content: &[u8]) -> usize {
    /// More of the content than chance would make out of a picture's data.
    const AHEAD: usize = 12;
    let Some(start) = find(content, b"ID") else { return content.len() };
    let is_text = |byte: &u8| byte.is_ascii_graphic() || byte.is_ascii_whitespace();
    let mut at = start + 3;
    while let Some(found) = content.get(at..).and_then(|rest| find(rest, b"EI")) {
        at += found + 2;
        let after = &content[at..];
        if after.first().is_none_or(u8::is_ascii_whitespace) && after.iter().take(AHEAD).all(is_text) {
            return at;
        }
    }
    content.len()
}

/// The content of a page: one stream or several that count as one.
pub fn content(file: &File, page: &Dict) -> Result<Vec<u8>> {
    let contents = file.entry(page, "Contents");
    let parts = match &contents {
        Object::Array(parts) => parts.iter().map(|part| file.resolve(part)).collect(),
        other => vec![other.clone()],
    };
    let mut bytes = Vec::new();
    for part in parts {
        if let Object::Stream(stream) = part {
            bytes.extend(file.unpack_stream(&stream)?);
            bytes.push(b'\n');
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_touch_when_any_two_of_them_do() {
        // Numbers that look thrown, but are the same each time.
        let mut seed = 7_u64;
        let mut next = |most: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            ((seed >> 33) % most) as f64
        };
        let mut both = [0, 0];
        for turn in 0..4000 {
            let boxes: Vec<Bounds> = (0..2 + turn % 9)
                .map(|_| {
                    let (left, bottom) = (next(60) - 30.0, next(60) - 30.0);
                    Bounds { left, bottom, right: left + next(9), top: bottom + next(9) }
                })
                .collect();
            let each = boxes.iter().enumerate().any(|(at, one)| boxes[at + 1..].iter().any(|other| one.touches(*other)));
            both[usize::from(each)] += 1;
            assert_eq!(do_touch(boxes.clone()), each, "{boxes:?}");
        }
        assert!(both.iter().all(|&count| count > 500), "{both:?}");
    }
}
