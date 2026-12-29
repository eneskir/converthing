//! Follows the words of a drawing and gathers what they make. The words up to version 7 are published; the later ones are
//! learned from files. What only a newer Illustrator understands comes twice: as it is, on lines that older ones take for
//! comments, and made of plain objects beside it. The plain objects are read here.

use std::collections::HashMap;
use std::rc::Rc;

use super::art::{Art, Clip, Color, Gradient, Group, Layer, Line, Look, Paint, Picture, Shape, Spot, SpotLook, Stamp, Text};
use super::document::{self, Value};
use super::old::{Align, Manner, Old, Piece};
use super::scan::{Scanner, Token, find};
use crate::matrix::{Bounds, Matrix};
use crate::pdf::filter::ascii_hex;
use crate::pdf::outline::moved;
use crate::vector::{Point, Segment};

/// More points than any real drawing; they stop a small file from filling the memory.
const MOST_POINTS: usize = 8_000_000;
const MOST_OBJECTS: usize = 2_000_000;
const DEEPEST: usize = 100;

pub const TOO_MUCH: &str = "the rest left out: the file paints more than any real drawing";

const AS_CURVES: &str = "text is there as curves: the file keeps it that way";

/// The colours that a drawing is made for. Many colours are written for both.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Model {
    Rgb,
    #[default]
    Cmyk,
}

/// The colours of a gradient.
#[derive(Debug, Default)]
pub struct Ramp {
    pub is_round: bool,
    pub stops: Vec<Stop>,
}

#[derive(Debug)]
pub struct Stop {
    /// From 0 to 1.
    pub at: f64,
    /// Where between this stop and the next both colours are even.
    pub middle: f64,
    pub color: Color,
    pub opacity: f64,
}

pub struct Tile {
    pub bounds: Bounds,
    pub items: Vec<Art>,
}

/// What a drawing holds, before it is laid on pages.
#[derive(Default)]
pub struct Drawing {
    pub model: Model,
    /// Whether colours of both models lie side by side and the file does not say which one it is made for.
    pub is_mixed: bool,
    /// Points for each unit of the drawing.
    pub scale: f64,
    pub is_from_illustrator: bool,
    /// Whether the words go on to their end.
    pub is_whole: bool,
    /// The page in files that know only one, and the extent of everything.
    pub crop: Option<Bounds>,
    pub extent: Option<Bounds>,
    pub notes: Value,
    pub ramps: HashMap<Vec<u8>, Ramp>,
    pub tiles: HashMap<Vec<u8>, Tile>,
    pub styles: HashMap<Vec<u8>, Style>,
    /// The documents of the text engine: the real one, and the one for older programs.
    pub texts: [Option<Vec<u8>>; 2],
    pub items: Vec<Art>,
    /// What was left out, by layer.
    pub losses: Vec<(String, &'static str)>,
}

/// A look with a name, which text asks for.
pub struct Style {
    pub fill: Option<Paint>,
    pub stroke: Option<(Paint, Line)>,
    pub is_over: (bool, bool),
    pub look: Look,
}

#[derive(Clone)]
struct State {
    fill: Paint,
    stroke: Paint,
    is_over: (bool, bool),
    is_even_odd: bool,
    line: Line,
    look: Look,
    is_hidden: bool,
    is_locked: bool,
}

enum Kind {
    Page,
    Layer {
        name: String,
        is_shown: bool,
        is_locked: bool,
        /// Of objects in it.
        locks: usize,
    },
    Group,
    /// A path of several parts.
    Compound(Option<Box<Shape>>),
    /// A group inside such a path.
    Part,
}

/// Something that is not closed yet.
struct Open {
    kind: Kind,
    is_hidden: bool,
    is_locked: bool,
    look: Look,
    items: Vec<Art>,
    clips: Vec<Clipping>,
}

/// A path that hides what lies outside it.
struct Clipping {
    /// How many items were there before it.
    at: usize,
    clip: Clip,
    /// The path itself, when it is painted too.
    shape: Option<Box<Shape>>,
}

/// What the next words after an object may still say about it.
#[derive(Clone, Copy, PartialEq)]
enum Fresh {
    No,
    Item,
    Said,
}

/// The head of a picture, whose dots follow.
#[derive(Default)]
struct Raster {
    space: Vec<u8>,
    head: Vec<f64>,
}

pub struct Reader<'a> {
    scanner: Scanner<'a>,
    out: Drawing,
    operands: Vec<Token<'a>>,
    /// Whether lines for newer programs count: in patterns there is nothing else.
    sees_new: bool,
    is_drawing: bool,
    state: State,
    path: Vec<Segment>,
    last: Point,
    clips_next: bool,
    open: Vec<Open>,
    /// How many more were opened than anybody nests.
    beyond: usize,
    fresh: Fresh,
    raster: Raster,
    ramp: Option<(Vec<u8>, Ramp)>,
    spots: HashMap<Vec<u8>, Rc<Spot>>,
    /// Whether the file names its colour model, and which models its colours are of.
    says_model: bool,
    has_light: bool,
    has_inks: bool,
    text: Option<Text>,
    stamp: Option<Stamp>,
    /// Text that is being read, and how its next letters look.
    old: Option<(Old, Manner)>,
    /// The name of the style being read, and whether its look has begun.
    style: (Vec<u8>, bool),
    /// Which document of the text engine comes next.
    document: Option<usize>,
    /// How large the page of an old file is, and where its middle lies.
    size: Option<[f64; 2]>,
    middle: Option<[f64; 2]>,
    /// Whether the words are about an object with a gradient.
    has_gradient: bool,
    points: usize,
    objects: usize,
    /// What a file leaves out many times is counted once by layer.
    is_full: bool,
}

pub fn read(data: &[u8]) -> Drawing {
    let mut reader = Reader::new(Scanner::new(data, 0), false);
    reader.out.scale = 1.0;
    reader.run();
    reader.finish()
}

fn is_in(line: &[u8], marks: &[&str]) -> bool {
    marks.iter().any(|mark| line.starts_with(mark.as_bytes()))
}

/// The numbers behind the colon of a comment.
fn numbers_of(line: &[u8]) -> Vec<f64> {
    let text = String::from_utf8_lossy(line);
    let said = text.split_once(':').map_or("", |(_, said)| said);
    said.split_whitespace().filter_map(|word| word.parse().ok()).filter(|number: &f64| number.is_finite()).collect()
}

fn box_of(numbers: &[f64]) -> Option<Bounds> {
    let &[x0, y0, x1, y1] = numbers else { return None };
    let bounds = Bounds { left: x0.min(x1), bottom: y0.min(y1), right: x0.max(x1), top: y0.max(y1) };
    (bounds.right > bounds.left && bounds.top > bounds.bottom).then_some(bounds)
}

/// Names are UTF-8 in files of today and the letters of the computer before.
pub fn letters(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => bytes.iter().map(|byte| char::from(*byte)).collect(),
    }
}

impl<'a> Reader<'a> {
    fn new(scanner: Scanner<'a>, sees_new: bool) -> Self {
        let black = Paint::Color(Color::Gray(0.0));
        let line = Line { width: 1.0, cap: 0, join: 0, miter_limit: 10.0, dashes: Vec::new(), dash_start: 0.0 };
        let state = State {
            fill: black.clone(),
            stroke: black,
            is_over: (false, false),
            is_even_odd: false,
            line,
            look: Look::PLAIN,
            is_hidden: false,
            is_locked: false,
        };
        let page = Open {
            kind: Kind::Page,
            is_hidden: false,
            is_locked: false,
            look: Look::PLAIN,
            items: Vec::new(),
            clips: Vec::new(),
        };
        Self {
            scanner,
            out: Drawing::default(),
            operands: Vec::new(),
            sees_new,
            is_drawing: sees_new,
            state,
            path: Vec::new(),
            last: Point { x: 0.0, y: 0.0 },
            clips_next: false,
            open: vec![page],
            fresh: Fresh::No,
            raster: Raster::default(),
            ramp: None,
            spots: HashMap::new(),
            says_model: false,
            has_light: false,
            has_inks: false,
            text: None,
            stamp: None,
            old: None,
            style: (Vec::new(), false),
            document: None,
            size: None,
            middle: None,
            has_gradient: false,
            beyond: 0,
            points: 0,
            objects: 0,
            is_full: false,
        }
    }

    fn run(&mut self) {
        const MOST_OPERANDS: usize = 4096;
        while let Some((token, is_new)) = self.scanner.next() {
            let counts = !is_new || self.sees_new;
            match token {
                Token::Comment(line) if counts => {
                    let goes_on = self.comment(line);
                    if !goes_on {
                        break;
                    }
                }
                Token::Name(b"ASCII85Decode") => {
                    let data = self.scanner.ascii_85();
                    self.data(data);
                }
                // Colours of gradients end with a word for newer programs.
                Token::Word(word) if counts || matches!(word, b"Bs" | b"BS" | b"Br") => {
                    if self.sees_new && word == b"E" {
                        break;
                    }
                    let operands = std::mem::take(&mut self.operands);
                    self.word(word, &operands);
                }
                // Data for newer programs could be taken for words.
                Token::Comment(line) if is_in(line, &["%%BeginData"]) => self.skip_data(line),
                Token::Comment(_) | Token::Word(_) => {}
                token if counts && self.operands.len() < MOST_OPERANDS => self.operands.push(token),
                _ => {}
            }
            if self.is_full {
                self.lose(TOO_MUCH);
                break;
            }
        }
    }

    fn finish(mut self) -> Drawing {
        while self.open.len() > 1 {
            self.close();
        }
        if let Some(page) = self.open.pop() {
            self.out.items = clipped(page.items, page.clips);
        }
        // Files from before version 9 say nothing, and their colours are what they are.
        if !self.says_model && self.has_light {
            self.out.model = if self.has_inks { Model::Cmyk } else { Model::Rgb };
            self.out.is_mixed = self.has_inks;
        }
        self.out
    }

    /// The name of the layer that lies around what is read now.
    fn layer(&self) -> String {
        let name = |open: &Open| if let Kind::Layer { name, .. } = &open.kind { Some(name.clone()) } else { None };
        self.open.iter().find_map(name).unwrap_or_default()
    }

    fn lose(&mut self, what: &'static str) {
        self.out.losses.push((self.layer(), what));
    }

    /// Whether the file goes on.
    fn comment(&mut self, line: &'a [u8]) -> bool {
        if is_in(line, &["%%PageTrailer", "%%Trailer"]) {
            self.out.is_whole = self.is_drawing;
            return !self.is_drawing;
        }
        if self.is_drawing {
            self.comment_in_drawing(line);
        } else {
            self.comment_in_setup(line);
        }
        true
    }

    fn comment_in_setup(&mut self, line: &'a [u8]) {
        if is_in(line, &["%%Creator"]) {
            self.out.is_from_illustrator = !String::from_utf8_lossy(line).contains("Corel");
        } else if is_in(line, &["%AI9_ColorModel"]) {
            self.out.model = if numbers_of(line) == [1.0] { Model::Rgb } else { Model::Cmyk };
            self.says_model = true;
        } else if is_in(line, &["%AI3_Cropmarks", "%AI5_Cropmarks"]) {
            self.out.crop = box_of(&numbers_of(line));
        } else if is_in(line, &["%AI5_ArtSize"]) {
            self.size = numbers_of(line).first_chunk().copied();
        } else if is_in(line, &["%AI3_TemplateBox"]) {
            self.middle = numbers_of(line).first_chunk().copied();
        } else if is_in(line, &["%%HiResBoundingBox", "%%BoundingBox"]) {
            self.out.extent = box_of(&numbers_of(line)).or(self.out.extent);
        } else if is_in(line, &["%AI24_LargeCanvasScale"]) {
            let scale = numbers_of(line).first().copied().unwrap_or(1.0);
            self.out.scale = if (1.0..=100.0).contains(&scale) { scale } else { 1.0 };
        } else if is_in(line, &["%%BeginProlog"]) {
            self.skip_to("%%EndProlog");
        } else if is_in(line, &["%%BeginData"]) {
            self.skip_data(line);
        } else if is_in(line, &["%AI9_BeginDocumentData"]) {
            self.out.notes = document::read(&mut self.scanner, b"%AI9_EndDocumentData");
        } else if is_in(line, &["%AI3_BeginPattern"]) {
            self.pattern();
        } else if is_in(line, &["%%EndSetup"]) || is_in(line, &["%AI5_BeginLayer"]) && !self.has_setup() {
            self.begin();
        }
        self.operands.clear();
    }

    fn begin(&mut self) {
        self.is_drawing = true;
        if let (None, Some([width, height]), Some([x, y])) = (self.out.crop, self.size, self.middle) {
            self.out.crop = box_of(&[x - width / 2.0, y - height / 2.0, x + width / 2.0, y + height / 2.0]);
        }
        self.state = Self::new(Scanner::new(b"", 0), false).state;
        self.style.1 = false;
        self.path.clear();
    }

    /// Whether a setup that is still open has an end.
    fn has_setup(&self) -> bool {
        find(self.scanner.data, self.scanner.at, b"%%EndSetup").is_some()
    }

    fn comment_in_drawing(&mut self, line: &'a [u8]) {
        if is_in(line, &["%%BeginData"]) {
            let losses = self.picture();
            losses.into_iter().for_each(|what| self.lose(what));
        } else if is_in(line, &["%%BeginDocument"]) {
            self.skip_to("%%EndDocument");
        } else if is_in(line, &["%AI5_EndPlace", "%AI3_EndPlace"]) {
            self.lose("linked picture left out: the file holds only its name");
        }
    }

    /// The mark of the end may come up in the data, whose length the line tells.
    fn skip_data(&mut self, line: &[u8]) {
        let length = numbers_of(line).first().map_or(0, |length| length.max(0.0) as usize);
        self.scanner.at = self.scanner.at.saturating_add(length).min(self.scanner.data.len());
        self.skip_to("%%EndData");
    }

    fn skip_to(&mut self, end: &str) {
        self.scanner.at = find(self.scanner.data, self.scanner.at, end.as_bytes()).unwrap_or(self.scanner.data.len());
    }

    /// Data in digits: of the text engine, or an object of another program.
    fn data(&mut self, data: Vec<u8>) {
        if let Some(place) = self.document.take() {
            self.out.texts[place] = Some(data);
        }
        self.operands.clear();
    }

    fn pattern(&mut self) {
        let mut corners = Vec::new();
        let mut name = Vec::new();
        while corners.len() < 4 {
            match self.scanner.next() {
                Some((Token::Text(text), _)) => name = text,
                Some((Token::Number(number), _)) => corners.push(number),
                _ => return,
            }
        }
        let mut inner = Reader::new(Scanner::new(self.scanner.data, self.scanner.at), true);
        inner.points = self.points;
        inner.objects = self.objects;
        inner.run();
        // Before version 9 the objects stand in strings, layer by layer.
        let texts: Vec<_> = std::mem::take(&mut inner.operands);
        let old: Vec<u8> = texts
            .iter()
            .filter_map(|token| if let Token::Text(text) = token { Some(&text[..]) } else { None })
            .collect::<Vec<_>>()
            .join(&b"\n"[..]);
        (self.scanner.at, self.points, self.objects) = (inner.scanner.at, inner.points, inner.objects);
        let mut items = inner.finish().items;
        if items.is_empty() && !old.is_empty() {
            let mut inner = Reader::new(Scanner::new(&old, 0), true);
            (inner.points, inner.objects) = (self.points, self.objects);
            inner.run();
            (self.points, self.objects) = (inner.points, inner.objects);
            items = inner.finish().items;
        }
        if let Some(bounds) = box_of(&corners) {
            self.out.tiles.insert(name, Tile { bounds, items });
        }
    }

    fn word(&mut self, word: &[u8], operands: &[Token<'a>]) {
        let numbers: Vec<f64> =
            operands.iter().filter_map(|token| if let Token::Number(n) = token { Some(*n) } else { None }).collect();
        let name = operands.iter().rev().find_map(|token| if let Token::Text(text) = token { Some(&text[..]) } else { None });
        match word {
            b"Bd" => {
                let is_round = numbers.first() == Some(&1.0);
                self.ramp = name.map(|name| (name.to_vec(), Ramp { is_round, stops: Vec::new() }));
            }
            b"Bs" | b"BS" => {
                let stop = self.stop(&numbers, name);
                if let (Some((_, ramp)), Some(stop)) = (&mut self.ramp, stop) {
                    ramp.stops.push(stop);
                }
            }
            b"BD" => {
                if let Some((name, mut ramp)) = self.ramp.take() {
                    ramp.stops.sort_by(|a, b| a.at.total_cmp(&b.at));
                    self.out.ramps.insert(name, ramp);
                }
            }
            _ if !self.is_drawing => self.word_in_setup(word, operands, &numbers, name),
            _ if self.text.is_some() || self.stamp.is_some() => self.word_in_object(word, operands, &numbers),
            b":" => match operands.last() {
                Some(Token::Name(b"AI11Text")) => {
                    self.text = Some(Text { old: None, is_plain: false, frame: 0, story: 0, look: Look::PLAIN });
                }
                Some(Token::Name(b"ForeignObject")) => {
                    let look = Look::PLAIN;
                    self.stamp = Some(Stamp { file: Rc::default(), bounds: [0.0; 4], look });
                }
                _ => {}
            },
            b"To" if !self.out.is_from_illustrator => self.lose(AS_CURVES),
            b"To" => {
                let align = Align::default();
                self.old = Some((Old { matrix: Matrix::IDENTITY, align, frame: None, pieces: Vec::new() }, Manner::default()));
                self.path.clear();
            }
            _ if self.old.is_some() => self.word_in_old_text(word, operands, &numbers, name),
            _ => self.draw(word, operands, &numbers, name),
        }
    }

    fn word_in_old_text(&mut self, word: &[u8], operands: &[Token<'a>], numbers: &[f64], name: Option<&[u8]>) {
        let Some((mut old, mut manner)) = self.old.take() else { return };
        let font = operands.iter().find_map(|token| if let Token::Name(name) = token { Some(*name) } else { None });
        match word {
            b"Tp" => {
                if let Some(matrix) = numbers.first_chunk() {
                    old.matrix = Matrix(*matrix);
                }
            }
            b"Ta" => {
                old.align = match numbers.first() {
                    Some(1.0) => Align::Middle,
                    Some(2.0) => Align::Right,
                    _ => Align::Left,
                }
            }
            b"Tx" | b"Tj" => {
                let state = &self.state;
                let stroke = (state.stroke.clone(), state.line.clone());
                let text = letters(name.unwrap_or_default());
                old.pieces.push(Piece { manner: manner.clone(), text, fill: state.fill.clone(), stroke });
            }
            b"TO" => {
                if old.frame.is_some() {
                    self.lose("text set anew: its lines may fall elsewhere");
                }
                if !old.pieces.is_empty() {
                    let look = self.state.look;
                    self.add(Art::Text(Text { old: Some(Rc::new(old)), is_plain: false, frame: 0, story: 0, look }));
                }
                self.path.clear();
                return;
            }
            _ if manner.take(word, numbers, font) => {}
            _ => {
                // The path that text runs in or along is not a shape of its own here.
                if !self.path.is_empty() && matches!(word, b"n" | b"N" | b"TP") {
                    old.frame = Bounds::of_path(&self.path);
                }
                self.draw(word, operands, numbers, name);
            }
        }
        self.old = Some((old, manner));
    }

    /// Styles say how an object looks with the words that also paint.
    fn word_in_setup(&mut self, word: &[u8], operands: &[Token<'a>], numbers: &[f64], name: Option<&[u8]>) {
        match (word, operands.last()) {
            (b",", Some(Token::Name(b"Name"))) => self.style = (name.unwrap_or_default().to_vec(), false),
            (b":", Some(Token::Name(b"SimpleStyle"))) => self.style.1 = true,
            (b":", Some(Token::Name(b"AI11TextDocument"))) => self.document = Some(0),
            (b":", Some(Token::Name(b"AI11UndoFreeTextDocument"))) => self.document = Some(1),
            (b"Xd", _) if self.style.1 => {
                let (name, _) = std::mem::take(&mut self.style);
                let State { fill, stroke, is_over, line, look, .. } = self.state.clone();
                let is_on = |index: usize| numbers.get(index) == Some(&1.0);
                let style = Style { fill: is_on(1).then_some(fill), stroke: is_on(0).then_some((stroke, line)), is_over, look };
                self.out.styles.insert(name, style);
            }
            _ if self.style.1 => self.draw(word, operands, numbers, name),
            _ => {}
        }
    }

    /// The parts of text and of objects of other programs.
    fn word_in_object(&mut self, word: &[u8], operands: &[Token<'a>], numbers: &[f64]) {
        let key = operands.iter().rev().find_map(|token| if let Token::Name(name) = token { Some(*name) } else { None });
        let number = numbers.first().map_or(0, |number| *number as usize);
        match (word, key) {
            (b"," | b";", Some(b"ConfiningPath")) => {}
            (b",", Some(b"FreeUndo")) => self.text.iter_mut().for_each(|text| text.is_plain = number == 1),
            (b",", Some(b"FrameIndex")) => self.text.iter_mut().for_each(|text| text.frame = number),
            (b",", Some(b"StoryIndex")) => self.text.iter_mut().for_each(|text| text.story = number),
            (b",", Some(b"Bounds")) => {
                if let (Some(stamp), Ok(bounds)) = (&mut self.stamp, numbers.try_into()) {
                    stamp.bounds = bounds;
                }
            }
            (b",", Some(b"Data")) => {
                let file = self.scanner.ascii_85();
                self.stamp.iter_mut().for_each(|stamp| stamp.file = Rc::new(file.clone()));
            }
            (b":", Some(b"Art")) => self.path_of_text(),
            // CorelDRAW writes the letters once more, as shapes.
            (b";", _) if self.text.is_some() && !self.out.is_from_illustrator => {
                self.text = None;
                self.lose(AS_CURVES);
            }
            (b";", _) => {
                let art = self.text.take().map(Art::Text).or_else(|| self.stamp.take().map(Art::Stamp));
                art.into_iter().for_each(|art| self.add(art));
                self.fresh = Fresh::Item;
            }
            _ => {}
        }
    }

    /// The path that text runs in or along. It is an object of its own when it is painted.
    fn path_of_text(&mut self) {
        let text = self.text.take();
        while let Some((token, is_new)) = self.scanner.next() {
            match token {
                _ if is_new && !self.sees_new => {}
                Token::Word(b"X+") => break,
                Token::Word(b";") => break,
                Token::Word(word) => {
                    let operands = std::mem::take(&mut self.operands);
                    self.word(word, &operands);
                }
                Token::Comment(_) => {}
                token => self.operands.push(token),
            }
        }
        self.operands.clear();
        // The list that the path stands in ends with a word of its own.
        let end = self.scanner.at;
        if !matches!(self.scanner.next(), Some((Token::Word(b";"), _))) {
            self.scanner.at = end;
        }
        self.text = text;
    }

    fn draw(&mut self, word: &[u8], operands: &[Token<'a>], numbers: &[f64], name: Option<&[u8]>) {
        let n = |index: usize| numbers.get(index).copied().unwrap_or(0.0);
        let is_on = n(0) == 1.0;
        match word {
            b"m" => {
                self.last = Point { x: n(0), y: n(1) };
                self.point(Segment::Move(self.last));
            }
            b"L" | b"l" => {
                self.last = Point { x: n(0), y: n(1) };
                self.point(Segment::Line(self.last));
            }
            b"C" | b"c" if numbers.len() >= 6 => self.curve(n(0), n(1), n(2), n(3), n(4), n(5)),
            b"V" | b"v" if numbers.len() >= 4 => self.curve(self.last.x, self.last.y, n(0), n(1), n(2), n(3)),
            b"Y" | b"y" if numbers.len() >= 4 => self.curve(n(0), n(1), n(2), n(3), n(2), n(3)),
            b"N" => self.paint(false, false, false),
            b"n" => self.paint(true, false, false),
            b"F" => self.paint(false, true, false),
            b"f" => self.paint(true, true, false),
            b"S" => self.paint(false, false, true),
            b"s" => self.paint(true, false, true),
            b"B" => self.paint(false, true, true),
            b"b" => self.paint(true, true, true),
            b"W" => self.clips_next = true,
            b"*" => {
                self.path.clear();
                self.lose("guide left out");
            }

            b"g" => self.state.fill = Paint::Color(Color::Gray(n(0))),
            b"G" => self.state.stroke = Paint::Color(Color::Gray(n(0))),
            b"k" | b"Xa" | b"x" | b"Xx" | b"Xk" => {
                let color = self.color(numbers, name, word);
                color.into_iter().for_each(|color| self.state.fill = Paint::Color(color));
            }
            b"K" | b"XA" | b"X" | b"XX" | b"XK" => {
                let color = self.color(numbers, name, word);
                color.into_iter().for_each(|color| self.state.stroke = Paint::Color(color));
            }
            b"p" | b"P" => {
                let paint = pattern(numbers, name);
                let place = if word == b"p" { &mut self.state.fill } else { &mut self.state.stroke };
                paint.into_iter().for_each(|paint| *place = paint);
            }
            b"Bg" if numbers.len() >= 11 => {
                let change = Matrix(std::array::from_fn(|index| n(5 + index)));
                let name = name.unwrap_or_default().to_vec();
                let gradient = Gradient { name, start: (n(1), n(2)), angle: n(3), length: n(4), change, matrix: None };
                self.state.fill = Paint::Gradient(gradient);
            }
            b"Xm" => {
                if let (Paint::Gradient(gradient), Ok(matrix)) = (&mut self.state.fill, numbers.try_into()) {
                    gradient.matrix = Some(Matrix(matrix));
                }
            }
            b"Bb" => self.has_gradient = true,
            b"BB" => {
                self.has_gradient = false;
                if n(0) >= 1.0 {
                    self.outline_last(n(0) == 2.0);
                }
            }

            b"O" => self.state.is_over.0 = is_on,
            b"R" => self.state.is_over.1 = is_on,
            b"XR" => self.state.is_even_odd = is_on,
            b"w" => self.state.line.width = n(0).abs(),
            b"J" => self.state.line.cap = n(0) as u8,
            b"j" => self.state.line.join = n(0) as u8,
            b"M" => self.state.line.miter_limit = n(0).max(1.0),
            b"d" => {
                let split = operands.iter().position(|token| *token == Token::Close).unwrap_or(0);
                let dashes = numbers.len().min(split.saturating_sub(1));
                self.state.line.dashes = numbers[..dashes].iter().map(|dash| dash.abs()).collect();
                self.state.line.dash_start = n(dashes);
            }
            b"Xy" if numbers.len() >= 4 => {
                let opacity = n(1).clamp(0.0, 1.0);
                self.state.look = Look { opacity, blend: n(0) as u8, is_isolated: n(2) == 1.0, is_knockout: n(3) == 1.0 };
            }
            b"XW" => self.style(n(0) == 6.0 && name.is_some_and(<[u8]>::is_empty)),
            b"A" => self.state.is_locked = is_on,
            b"Xw" => self.state.is_hidden = is_on,

            b"Lb" => self.open_as(Kind::Layer { name: String::new(), is_shown: is_on, is_locked: n(2) != 1.0, locks: 0 }),
            b"Ln" => {
                if let (Some(Open { kind: Kind::Layer { name, .. }, .. }), Some(said)) = (self.open.last_mut(), name) {
                    *name = letters(said);
                }
            }
            b"LB" => {
                while self.open.len() > 1 && !matches!(self.open.last(), Some(Open { kind: Kind::Layer { .. }, .. })) {
                    self.close();
                }
                self.close();
            }
            b"u" | b"q" => self.open_as(Kind::Group),
            b"*u" => self.open_as(Kind::Compound(None)),
            b"U" | b"Q" | b"*U" => {
                let is_layer = matches!(self.open.last(), Some(Open { kind: Kind::Layer { .. } | Kind::Page, .. }));
                if !is_layer {
                    self.close();
                }
            }

            b"XN" => {
                let space =
                    operands.iter().find_map(|token| if let Token::Name(name) = token { Some(name.to_vec()) } else { None });
                self.raster.space = space.or_else(|| name.map(<[u8]>::to_vec)).unwrap_or_default();
            }
            b"Xh" => self.raster.head.clear(),
            _ => {}
        }
        if matches!(word, b"Xh" | b"XG") {
            self.operands.clear();
        }
    }

    fn point(&mut self, segment: Segment) {
        self.points += 1;
        self.is_full |= self.points > MOST_POINTS;
        self.path.push(segment);
    }

    fn curve(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, x: f64, y: f64) {
        self.last = Point { x, y };
        self.point(Segment::Curve(Point { x: x1, y: y1 }, Point { x: x2, y: y2 }, self.last));
    }

    /// A colour as the drawing means it. Several words write it for ink and for light.
    fn color(&mut self, numbers: &[f64], name: Option<&[u8]>, word: &[u8]) -> Option<Color> {
        if let Some(name) = name {
            let kind = if matches!(word, b"x" | b"X") { None } else { numbers.last().copied() };
            let tint = numbers.len().checked_sub(1 + usize::from(kind.is_some()))?;
            let parts = &numbers[..tint];
            return self
                .spot(name, parts, kind.unwrap_or(0.0))
                .map(|spot| Color::Spot(spot, 1.0 - numbers[tint].clamp(0.0, 1.0)));
        }
        self.process(numbers)
    }

    fn process(&mut self, numbers: &[f64]) -> Option<Color> {
        let part = |index: usize| numbers[index].clamp(0.0, 1.0);
        let color = match numbers.len() {
            1 => Color::Gray(part(0)),
            3 => Color::Rgb(std::array::from_fn(part)),
            7.. if self.out.model == Model::Rgb => Color::Rgb(std::array::from_fn(|index| part(4 + index))),
            4.. => Color::Cmyk(std::array::from_fn(part)),
            _ => return None,
        };
        self.has_light |= matches!(color, Color::Rgb(_));
        self.has_inks |= matches!(color, Color::Cmyk(_));
        Some(color)
    }

    /// `kind` says what follows the four inks: nothing, light, or Lab.
    fn spot(&mut self, name: &[u8], parts: &[f64], kind: f64) -> Option<Rc<Spot>> {
        if let Some(spot) = self.spots.get(name) {
            return Some(spot.clone());
        }
        let look = match (parts.len(), kind as u8) {
            (7, 2) => SpotLook::Lab {
                lab: std::array::from_fn(|index| parts[4 + index]),
                cmyk: std::array::from_fn(|index| parts[index].clamp(0.0, 1.0)),
            },
            _ => match self.process(parts)? {
                Color::Rgb(parts) => SpotLook::Rgb(parts),
                Color::Cmyk(parts) => SpotLook::Cmyk(parts),
                _ => return None,
            },
        };
        let spot = Rc::new(Spot { name: letters(name), look });
        self.spots.insert(name.to_vec(), spot.clone());
        Some(spot)
    }

    /// One colour of a gradient: its parts, its kind, in later files its opacity and a 6, then the middle and the place.
    fn stop(&mut self, numbers: &[f64], name: Option<&[u8]>) -> Option<Stop> {
        let [parts @ .., middle, at] = numbers else { return None };
        let (parts, opacity) = match parts {
            [parts @ .., opacity, 6.0] if parts.len() >= 2 => (parts, opacity.clamp(0.0, 1.0)),
            _ => (parts, 1.0),
        };
        let (kind, parts) = parts.split_last()?;
        let color = match name {
            Some(name) => {
                let (tint, parts) = parts.split_last()?;
                Color::Spot(self.spot(name, parts, 0.0)?, 1.0 - tint.clamp(0.0, 1.0))
            }
            None if *kind == 0.0 => Color::Gray(parts.first()?.clamp(0.0, 1.0)),
            None => self.process(parts)?,
        };
        Some(Stop { at: (at / 100.0).clamp(0.0, 1.0), middle: (middle / 100.0).clamp(0.01, 0.99), color, opacity })
    }

    fn paint(&mut self, closes: bool, fills: bool, strokes: bool) {
        self.fresh = Fresh::No;
        let mut path = std::mem::take(&mut self.path);
        let clips = std::mem::take(&mut self.clips_next);
        if path.is_empty() || !(clips || fills || strokes) {
            return;
        }
        if closes {
            path.push(Segment::Close);
        }
        let state = &self.state;
        // A gradient paints the outline when there is nothing else to paint.
        let is_outline = self.has_gradient && !fills && matches!(state.fill, Paint::Gradient(_));
        let outline = if is_outline { &state.fill } else { &state.stroke };
        let shape = Box::new(Shape {
            path,
            is_even_odd: state.is_even_odd,
            fill: fills.then(|| state.fill.clone()),
            stroke: strokes.then(|| (outline.clone(), state.line.clone())),
            is_over: state.is_over,
            look: state.look,
        });
        let around = self.open.iter_mut().rev().find(|open| !matches!(open.kind, Kind::Part));
        let Some(Open { kind: Kind::Compound(whole), clips: marks, .. }) = around else {
            return self.add_shape(shape, clips);
        };
        if clips && marks.is_empty() {
            let clip = Clip { path: Vec::new(), is_even_odd: shape.is_even_odd };
            marks.push(Clipping { at: 0, clip, shape: None });
        }
        match whole {
            None => *whole = Some(shape),
            Some(whole) => {
                whole.path.extend(shape.path);
                // The last paint is what is seen.
                whole.fill = shape.fill.or(whole.fill.take());
                whole.stroke = shape.stroke.or(whole.stroke.take());
            }
        }
    }

    /// The outline of what a gradient has filled.
    fn outline_last(&mut self, closes: bool) {
        if self.state.is_hidden && !self.is_in_hidden_layer() {
            return;
        }
        let stroke = (self.state.stroke.clone(), self.state.line.clone());
        let last = match self.open.last_mut() {
            Some(Open { kind: Kind::Compound(whole), .. }) => whole.as_mut(),
            Some(Open { items, .. }) => {
                items.last_mut().and_then(|item| if let Art::Shape(shape) = item { Some(shape) } else { None })
            }
            None => None,
        };
        if let Some(shape) = last.filter(|shape| shape.stroke.is_none()) {
            shape.stroke = Some(stroke);
            if closes && shape.path.last() != Some(&Segment::Close) {
                shape.path.push(Segment::Close);
            }
        }
    }

    fn add_shape(&mut self, mut shape: Box<Shape>, clips: bool) {
        place_gradient(&mut shape);
        if !clips {
            return self.add(Art::Shape(shape));
        }
        let clip = Clip { path: shape.path.clone(), is_even_odd: shape.is_even_odd };
        let shape = (shape.fill.is_some() || shape.stroke.is_some()).then_some(shape);
        if let Some(open) = self.open.last_mut() {
            open.clips.push(Clipping { at: open.items.len(), clip, shape });
        }
    }

    fn add(&mut self, art: Art) {
        self.objects += 1;
        self.is_full |= self.objects > MOST_OBJECTS;
        if self.state.is_hidden {
            // The objects of a hidden layer are hidden with it.
            return if self.is_in_hidden_layer() { self.push(art) } else { self.lose("hidden object left out") };
        }
        self.count_lock(self.state.is_locked);
        self.push(art);
    }

    /// Counts the lock of an object that nothing around it locks already.
    fn count_lock(&mut self, is_locked: bool) {
        let locks_all = |open: &Open| open.is_locked || matches!(open.kind, Kind::Layer { is_locked: true, .. });
        if !is_locked || self.open.iter().any(locks_all) {
            return;
        }
        for open in self.open.iter_mut().rev() {
            if let Kind::Layer { locks, .. } = &mut open.kind {
                *locks += 1;
                return;
            }
        }
    }

    fn is_in_hidden_layer(&self) -> bool {
        self.open.iter().any(|open| matches!(open.kind, Kind::Layer { is_shown: false, .. }))
    }

    fn push(&mut self, art: Art) {
        if let Some(open) = self.open.last_mut() {
            open.items.push(art);
        }
    }

    fn open_as(&mut self, kind: Kind) {
        self.fresh = Fresh::No;
        self.path.clear();
        self.clips_next = false;
        if self.open.len() > DEEPEST {
            self.beyond += 1;
            return;
        }
        let is_layer = matches!(kind, Kind::Layer { .. });
        let is_part = self.open.iter().any(|open| matches!(open.kind, Kind::Compound(_)));
        let kind = if is_part { Kind::Part } else { kind };
        let (is_hidden, is_locked) = (self.state.is_hidden && !is_layer, self.state.is_locked && !is_layer);
        self.open.push(Open { kind, is_hidden, is_locked, look: Look::PLAIN, items: Vec::new(), clips: Vec::new() });
    }

    fn close(&mut self) {
        if self.beyond > 0 {
            self.beyond -= 1;
            return;
        }
        if self.open.len() < 2 {
            return;
        }
        let Some(Open { kind, is_hidden, is_locked, look, items, clips }) = self.open.pop() else { return };
        self.fresh = Fresh::Item;
        let art = match kind {
            Kind::Part | Kind::Page => {
                items.into_iter().for_each(|item| self.push(item));
                return;
            }
            Kind::Compound(whole) => {
                self.fresh = Fresh::No;
                let Some(whole) = whole else { return };
                if is_hidden && !self.is_in_hidden_layer() {
                    return self.lose("hidden object left out");
                }
                let before = (self.state.is_hidden, self.state.is_locked);
                (self.state.is_hidden, self.state.is_locked) = (false, is_locked);
                self.add_shape(whole, !clips.is_empty());
                (self.state.is_hidden, self.state.is_locked) = before;
                return;
            }
            Kind::Layer { name, is_shown, is_locked, locks } => {
                Art::Layer(Layer { name, is_shown, is_locked, locks, look, clip: None, items: clipped(items, clips) })
            }
            Kind::Group => {
                let mut items = clipped(items, clips);
                match &mut items[..] {
                    [] => return,
                    // A group that only clips.
                    [Art::Group(group)] if group.look == Look::PLAIN && look == Look::PLAIN && group.clip.is_some() => {
                        items.swap_remove(0)
                    }
                    _ => Art::Group(Group { look, clip: None, items }),
                }
            }
        };
        if is_hidden && !self.is_in_hidden_layer() {
            return self.lose("hidden object left out");
        }
        self.count_lock(is_locked);
        self.push(art);
    }

    /// What follows an object that is not a path says how it mixes with what lies under it. After the last object of a layer
    /// the layer says the same about itself.
    fn style(&mut self, is_mixed: bool) {
        let look = if is_mixed { self.state.look } else { Look::PLAIN };
        let Some(open) = self.open.last_mut() else { return };
        match (self.fresh, &open.kind) {
            (Fresh::Item, _) => {
                match open.items.last_mut() {
                    Some(Art::Group(group)) => group.look = look,
                    Some(Art::Text(text)) => text.look = look,
                    Some(Art::Stamp(stamp)) => stamp.look = look,
                    _ => {}
                }
                self.fresh = Fresh::Said;
            }
            (Fresh::Said, Kind::Layer { .. }) => open.look = look,
            _ => {}
        }
    }

    /// The dots of an embedded picture. Says what is wrong with it.
    fn picture(&mut self) -> Option<&'static str> {
        const DAMAGED: Option<&str> = Some("damaged object left out");
        let numbers: Vec<f64> = self
            .operands
            .drain(..)
            .filter_map(|token| if let Token::Number(number) = token { Some(number) } else { None })
            .collect();
        let end = find(self.scanner.data, self.scanner.at, b"%%EndData").unwrap_or(self.scanner.data.len());
        let [a, b, c, d, e, f, left, bottom, right, top, _, _, bits, _, solid, _, is_binary, is_mask, ..] = numbers[..] else {
            self.scanner.at = end;
            return DAMAGED;
        };
        let channels = match &self.raster.space[..] {
            b"DeviceCMYK" => 4,
            b"DeviceRGB" => 3,
            _ if numbers[13] == 4.0 => 4,
            _ if numbers[13] == 3.0 => 3,
            _ => 1,
        };
        let (width, height, bits) = ((right - left) as usize, (top - bottom) as usize, bits as usize);
        let row = width.checked_mul(channels * bits).map_or(usize::MAX, |bits| bits.div_ceil(8));
        let size = row.saturating_mul(height);
        let mut lines = self.scanner.at..self.scanner.data.len();
        self.scanner.at = end;
        if size == 0 || size > MOST_BYTES || !matches!(bits, 1 | 8) {
            return DAMAGED;
        }
        // A word and the end of its line stand before the dots.
        let data = self.scanner.data;
        let Some(word) = data[lines.clone()].windows(2).take(16).position(|word| word == b"XI") else { return DAMAGED };
        lines.start += word + 2;
        lines.start += match data[lines.clone()] {
            [b'\r', b'\n', ..] => 2,
            [_, ..] => 1,
            [] => 0,
        };
        let dots = width.checked_mul(height).filter(|_| solid > 0.0);
        let whole = size + dots.unwrap_or(0);
        let mut bytes = if is_binary == 1.0 {
            // The mark of the end may come up in the dots.
            let bytes = &data[lines.start..data.len().min(lines.start + whole)];
            self.scanner.at = end.max(lines.start + bytes.len());
            bytes.to_vec()
        } else {
            ascii_hex(&data[lines.start..end.max(lines.start)])
        };
        let is_cut = bytes.len() < whole;
        // A few bytes must not become a gigabyte.
        if bytes.len().saturating_mul(16) < whole {
            return DAMAGED;
        }
        bytes.resize(whole, 0);
        let alpha = dots.map(|_| Rc::new(bytes.split_off(size)));
        let ink = (channels == 1 && is_mask == 1.0)
            .then(|| if let Paint::Color(color) = &self.state.fill { Some(color.clone()) } else { None });
        // The first row begins at the origin, and rows run down.
        let matrix = Matrix([a, b, c, d, e, f]);
        let picture = Picture {
            matrix,
            width,
            height,
            bits,
            channels,
            pixels: Rc::new(bytes),
            alpha,
            ink: ink.flatten(),
            look: self.state.look,
        };
        self.add(Art::Picture(picture));
        self.fresh = Fresh::No;
        is_cut.then_some("part of a picture is missing: its data breaks off")
    }
}

/// More than any picture that Illustrator can hold.
const MOST_BYTES: usize = 1 << 30;

fn pattern(numbers: &[f64], name: Option<&[u8]>) -> Option<Paint> {
    let [.., a, b, c, d, e, f] = *numbers else { return None };
    let &[across, up, wide, high, turn, is_mirrored, mirror, slant, slant_axis, ..] = numbers else { return None };
    // First the pattern itself is changed, then it goes along with the object.
    let (sin, cos) = turn.to_radians().sin_cos();
    let mut own = Matrix([wide, 0.0, 0.0, high, 0.0, 0.0]);
    if slant != 0.0 {
        let (sin, cos) = slant_axis.to_radians().sin_cos();
        let (there, back) = (Matrix([cos, -sin, sin, cos, 0.0, 0.0]), Matrix([cos, sin, -sin, cos, 0.0, 0.0]));
        own = own.then(there).then(Matrix([1.0, 0.0, slant.to_radians().tan(), 1.0, 0.0, 0.0])).then(back);
    }
    if is_mirrored == 1.0 {
        let (sin, cos) = (2.0 * mirror).to_radians().sin_cos();
        own = own.then(Matrix([cos, sin, sin, -cos, 0.0, 0.0]));
    }
    own = own.then(Matrix([cos, sin, -sin, cos, across, up]));
    Some(Paint::Pattern { name: name?.to_vec(), matrix: own.then(Matrix([a, b, c, d, e, f])) })
}

/// Lays a gradient on its object when the file does not say where it lies. Its places are parts of the object's extent
/// along the gradient, before the object was changed.
fn place_gradient(shape: &mut Shape) {
    let paint = shape.fill.as_mut().or(shape.stroke.as_mut().map(|(paint, _)| paint));
    let Some(Paint::Gradient(gradient)) = paint else { return };
    if gradient.matrix.is_some() {
        return;
    }
    let (sin, cos) = gradient.angle.to_radians().sin_cos();
    let along = Matrix([cos, sin, -sin, cos, 0.0, 0.0]);
    let Some(back) = along.then(gradient.change).inverse() else { return };
    let Some(Bounds { left, bottom, right, top }) = Bounds::of_path(&moved(&shape.path, back)) else { return };
    let (width, height) = (right - left, top - bottom);
    let length = (gradient.length * width).max(1e-3);
    let placed =
        Matrix([length, 0.0, 0.0, height.max(1e-3), left + gradient.start.0 * width, bottom + gradient.start.1 * height]);
    gradient.matrix = Some(placed.then(along).then(gradient.change));
}

/// Puts what a path clips into a group with it. A path at the end clips all that lies before it, as Illustrator writes it
/// from version 9 on; before, the path came first.
fn clipped(mut items: Vec<Art>, clips: Vec<Clipping>) -> Vec<Art> {
    for Clipping { at, clip, shape } in clips.into_iter().rev() {
        let from = if at >= items.len() { 0 } else { at };
        let inside = items.split_off(from);
        let (fill, stroke) = match shape {
            Some(mut shape) => {
                let stroke = shape.stroke.take().map(|stroke| {
                    Box::new(Shape {
                        path: shape.path.clone(),
                        is_even_odd: shape.is_even_odd,
                        fill: None,
                        stroke: Some(stroke),
                        is_over: shape.is_over,
                        look: shape.look,
                    })
                });
                (shape.fill.is_some().then_some(shape), stroke)
            }
            None => (None, None),
        };
        items.extend(fill.map(Art::Shape));
        if !inside.is_empty() {
            items.push(Art::Group(Group { look: Look::PLAIN, clip: Some(clip), items: inside }));
        }
        items.extend(stroke.map(Art::Shape));
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_names_no_colour_model_is_of_the_one_it_paints_with() {
        let model = |head: &str, paints: &str| {
            let file = format!("%!PS-Adobe-3.0\n{head}%%EndSetup\n{paints}%%PageTrailer\n%%Trailer\n%%EOF\n");
            let drawing = read(file.as_bytes());
            (drawing.model, drawing.is_mixed)
        };
        let (light, inks) = ("1 0 0 Xa\n", "0 1 0 0 k\n");
        assert_eq!(model("", light), (Model::Rgb, false));
        assert_eq!(model("", inks), (Model::Cmyk, false));
        assert_eq!(model("", "0.5 g\n"), (Model::Cmyk, false));
        assert_eq!(model("", &format!("{light}{inks}")), (Model::Cmyk, true));
        assert_eq!(model("%AI9_ColorModel: 2\n", light), (Model::Cmyk, false));
    }
}
