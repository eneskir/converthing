//! Paths, lines, fills and clips, and how they come onto a page of the PDF.

use std::collections::BTreeMap;
use std::io;
use std::rc::Rc;

use super::bands;
use super::machine::{Act, Done, Halt, Machine, RANGE, TYPE};
use super::page::{Kind, Space};
use super::value::{Table, Value};
use crate::matrix::Matrix;
use crate::pdf::{self, Id, Writer, number, numbers, put_path};
use crate::vector::{Point, Segment};

const NO_POINT: Halt = Halt::Fault("nocurrentpoint");

/// What a line is drawn with.
#[derive(Clone)]
pub struct Pen {
    pub width: f64,
    pub cap: i64,
    pub join: i64,
    pub miter: f64,
    pub dashes: Rc<[f64]>,
    pub start: f64,
}

/// A colour in the words of the PDF, and as the program asked for it.
#[derive(Clone)]
pub struct Ink {
    pub space: Value,
    pub parts: Vec<f64>,
    /// The space as the PDF has it, for all that is more than grey, screen or print colours.
    pub own: Option<Rc<Space>>,
    pub pattern: Option<Value>,
    pub fill: Rc<str>,
    pub line: Rc<str>,
}

pub struct Clip {
    words: String,
    path: Vec<Segment>,
}

#[derive(Clone)]
pub struct State {
    pub matrix: Matrix,
    /// On the page, not in the measures of the program.
    pub path: Vec<Segment>,
    pub at: Option<Point>,
    start: Option<Point>,
    clips: Vec<Rc<Clip>>,
    pub ink: Ink,
    pub pen: Pen,
    pub overprint: bool,
    pub font: Option<Table>,
    /// The path stands for the outline of a line drawn along it so.
    outline: Option<(Pen, Matrix)>,
    /// Colours are given by whoever uses this glyph or pattern.
    pub is_masked: bool,
}

impl Ink {
    pub fn device(parts: &[f64]) -> Self {
        let (space, fill, line) = match parts.len() {
            1 => ("DeviceGray", "g", "G"),
            3 => ("DeviceRGB", "rg", "RG"),
            _ => ("DeviceCMYK", "k", "K"),
        };
        let parts: Vec<f64> = parts.iter().map(|part| part.clamp(0.0, 1.0)).collect();
        let said = numbers(&parts);
        Self {
            space: Value::name(space),
            own: None,
            pattern: None,
            fill: format!("{said} {fill}\n").into(),
            line: format!("{said} {line}\n").into(),
            parts,
        }
    }

    /// The colour that is there already.
    fn given() -> Self {
        Self { fill: "".into(), line: "".into(), ..Self::device(&[0.0]) }
    }

    fn is_ink(&self) -> bool {
        self.own.as_ref().is_some_and(|space| space.kind == Kind::Inks)
    }

    pub fn rgb(&self) -> [f64; 3] {
        match self.parts[..] {
            [ink] if self.is_ink() => [1.0 - ink; 3],
            [gray] => [gray; 3],
            [red, green, blue] => [red, green, blue],
            [cyan, magenta, yellow, black] => [cyan, magenta, yellow].map(|ink| 1.0 - (ink + black).min(1.0)),
            _ => [0.0; 3],
        }
    }

    fn cmyk(&self) -> [f64; 4] {
        match self.parts[..] {
            [ink] if self.is_ink() => [0.0, 0.0, 0.0, ink],
            [gray] => [0.0, 0.0, 0.0, 1.0 - gray],
            [cyan, magenta, yellow, black] => [cyan, magenta, yellow, black],
            _ => {
                let inks = self.rgb().map(|light| 1.0 - light);
                let black = inks.into_iter().fold(1.0, f64::min);
                [inks[0] - black, inks[1] - black, inks[2] - black, black]
            }
        }
    }

    fn gray(&self) -> f64 {
        match self.parts[..] {
            [ink] if self.is_ink() => 1.0 - ink,
            [gray] => gray,
            _ => {
                let [red, green, blue] = self.rgb();
                0.3 * red + 0.59 * green + 0.11 * blue
            }
        }
    }
}

impl State {
    pub fn new() -> Self {
        let pen = Pen { width: 1.0, cap: 0, join: 0, miter: 10.0, dashes: Rc::new([]), start: 0.0 };
        Self {
            matrix: Matrix::IDENTITY,
            path: Vec::new(),
            at: None,
            start: None,
            clips: Vec::new(),
            ink: Ink::device(&[0.0]),
            pen,
            overprint: false,
            font: None,
            outline: None,
            is_masked: false,
        }
    }

    /// As on a new page; only the font stays.
    pub fn renewed(&self) -> Self {
        Self { font: self.font.clone(), ..Self::new() }
    }

    fn forget(&mut self) {
        self.path.clear();
        (self.at, self.start, self.outline) = (None, None, None);
    }

    pub fn move_to(&mut self, to: Point) {
        if let Some(Segment::Move(_)) = self.path.last() {
            self.path.pop();
        }
        self.path.push(Segment::Move(to));
        (self.at, self.start) = (Some(to), Some(to));
    }

    fn line_to(&mut self, to: Point) -> Done {
        self.at.ok_or(NO_POINT)?;
        self.path.push(Segment::Line(to));
        self.at = Some(to);
        Ok(())
    }

    fn curve_to(&mut self, points: [Point; 3]) -> Done {
        self.at.ok_or(NO_POINT)?;
        self.path.push(Segment::Curve(points[0], points[1], points[2]));
        self.at = Some(points[2]);
        Ok(())
    }

    fn close(&mut self) {
        if self.at.is_some() && !matches!(self.path.last(), None | Some(Segment::Close)) {
            self.path.push(Segment::Close);
            self.at = self.start;
        }
    }

    pub fn add(&mut self, path: &[Segment]) {
        for segment in path {
            match *segment {
                Segment::Move(to) => self.move_to(to),
                Segment::Close => self.close(),
                Segment::Line(to) | Segment::Curve(_, _, to) => {
                    self.path.push(*segment);
                    self.at = Some(to);
                }
            }
        }
    }

    /// The current point in the measures of the program.
    pub fn here(&self) -> Result<Point, Halt> {
        let at = self.at.ok_or(NO_POINT)?;
        Ok(self.inverse()?.apply(at.x, at.y))
    }

    pub fn inverse(&self) -> Result<Matrix, Halt> {
        self.matrix.inverse().ok_or(Halt::Fault("undefinedresult"))
    }

    fn clip(&mut self, is_even_odd: bool) {
        let mut words = String::new();
        let shape = bands::joined(&self.path);
        put_path(shape.as_ref().unwrap_or(&self.path), &mut words);
        if self.path.is_empty() {
            // Nothing is left to be seen.
            words.push_str("0 0 m\n");
        }
        words.push_str(if is_even_odd { "W* n\n" } else { "W n\n" });
        self.clips.push(Rc::new(Clip { words, path: self.path.clone() }));
    }

    pub fn clip_to(&mut self, matrix: Matrix, [left, bottom, right, top]: [f64; 4]) {
        let path = std::mem::take(&mut self.path);
        self.path = rectangle(matrix, [left, bottom, right - left, top - bottom]).to_vec();
        self.clip(false);
        self.path = path;
    }
}

pub fn rectangle(matrix: Matrix, [x, y, wide, high]: [f64; 4]) -> [Segment; 5] {
    let point = |x, y| matrix.apply(x, y);
    [
        Segment::Move(point(x, y)),
        Segment::Line(point(x + wide, y)),
        Segment::Line(point(x + wide, y + high)),
        Segment::Line(point(x, y + high)),
        Segment::Close,
    ]
}

/// What was last said about colours and lines, so that it is not said again.
#[derive(Clone, Default)]
struct Said {
    fill: Rc<str>,
    line: Rc<str>,
    pen: String,
    overprint: bool,
}

#[derive(Default)]
struct Canvas {
    words: String,
    clips: Vec<(Rc<Clip>, Said)>,
    said: Said,
    /// Width and box of a glyph, once it told them; a colour of its own takes the box away.
    glyph: Option<([f64; 2], Option<[f64; 4]>)>,
}

/// The PDF as it grows.
pub struct Sheet {
    pub writer: Writer<Vec<u8>>,
    /// Everything that pages, glyphs and patterns name, by its kind.
    named: BTreeMap<&'static str, Vec<Id>>,
    pub resources: Id,
    canvas: Canvas,
    below: Vec<Canvas>,
    pages: Vec<(Id, [f64; 4])>,
    /// Left, bottom, right and top of the page.
    pub area: [f64; 4],
    /// The area is what the file says and not what the program asks for.
    pub is_fixed: bool,
    pub losses: BTreeMap<&'static str, usize>,
    overprints: Option<[String; 2]>,
}

pub fn wrong(_: io::Error) -> Halt {
    Halt::TooMuch
}

impl Sheet {
    pub fn new(area: [f64; 4], is_fixed: bool) -> Self {
        let mut writer = Writer::hasty(Vec::new()).expect("memory takes every byte");
        let resources = writer.reserve();
        Self {
            writer,
            named: BTreeMap::new(),
            resources,
            canvas: Canvas::default(),
            below: Vec::new(),
            pages: Vec::new(),
            area,
            is_fixed,
            losses: BTreeMap::new(),
            overprints: None,
        }
    }

    pub fn miss(&mut self, what: &'static str) {
        *self.losses.entry(what).or_default() += 1;
    }

    /// The name by which contents call an object.
    pub fn name(&mut self, kind: &'static str, id: Id) -> String {
        let all = self.named.entry(kind).or_default();
        if !all.contains(&id) {
            all.push(id);
        }
        format!("/X{id}")
    }

    pub fn put(&mut self, words: &str) {
        self.canvas.words.push_str(words);
    }

    /// Opens and closes the clips until they are those of the state.
    pub fn settle(&mut self, state: &State) {
        let canvas = &mut self.canvas;
        let is_same = |(one, _): &(Rc<Clip>, Said), other: &Rc<Clip>| Rc::ptr_eq(one, other) || one.words == other.words;
        let shared = canvas.clips.iter().zip(&state.clips).take_while(|(one, other)| is_same(one, other)).count();
        while canvas.clips.len() > shared {
            canvas.words.push_str("Q\n");
            canvas.said = canvas.clips.pop().expect("there are more than the shared ones").1;
        }
        for clip in &state.clips[shared..] {
            canvas.words.push_str("q\n");
            canvas.words.push_str(&clip.words);
            canvas.clips.push((clip.clone(), canvas.said.clone()));
        }
        if canvas.said.overprint != state.overprint && !state.is_masked {
            let [off, on] = self.overprints();
            self.canvas.said.overprint = state.overprint;
            self.put(&format!("{} gs\n", if state.overprint { on } else { off }));
        }
    }

    fn overprints(&mut self) -> [String; 2] {
        if self.overprints.is_none() {
            let made = [false, true].map(|is_on| {
                let id = self.writer.object(format!("<</Type/ExtGState/OP {is_on}/op {is_on}/OPM 1>>"));
                self.name("ExtGState", id.expect("memory takes every byte"))
            });
            self.overprints = Some(made);
        }
        self.overprints.clone().expect("it was just made")
    }

    pub fn use_fill(&mut self, state: &State) {
        if *self.canvas.said.fill != *state.ink.fill {
            self.canvas.said.fill = state.ink.fill.clone();
            self.put(&state.ink.fill);
        }
    }

    pub fn use_line(&mut self, state: &State, pen: &Pen, scale: f64) {
        if *self.canvas.said.line != *state.ink.line {
            self.canvas.said.line = state.ink.line.clone();
            self.put(&state.ink.line);
        }
        let dashes: Vec<f64> = pen.dashes.iter().map(|dash| dash * scale).collect();
        let words = format!(
            "{} w {} J {} j {} M [{}] {} d\n",
            number(pen.width * scale),
            pen.cap.clamp(0, 2),
            pen.join.clamp(0, 2),
            number(pen.miter.max(1.0)),
            numbers(&dashes),
            number(pen.start * scale)
        );
        if self.canvas.said.pen != words {
            self.put(&words);
            self.canvas.said.pen = words;
        }
    }

    fn stroke(&mut self, state: &State, pen: &Pen, matrix: Matrix) {
        self.settle(state);
        let inverse = matrix.inverse().filter(|_| !matrix.is_even());
        match inverse {
            None => {
                self.use_line(state, pen, matrix.scale());
                put_path(&state.path, &mut self.canvas.words);
                self.put("S\n");
            }
            // The line itself is wider in one direction than in the other.
            Some(inverse) => {
                let said = self.canvas.said.clone();
                self.put("q\n");
                self.put(&format!("{} cm\n", pdf::exact(matrix)));
                self.use_line(state, pen, 1.0);
                put_path(&pdf::moved(&state.path, inverse), &mut self.canvas.words);
                self.put("S\nQ\n");
                self.canvas.said = said;
            }
        }
    }

    fn fill(&mut self, state: &State, is_even_odd: bool) {
        if state.path.is_empty() {
            return;
        }
        if let Some((pen, matrix)) = &state.outline {
            // The line takes the colour of the fill, which in this language is the same one.
            return self.stroke(state, pen, *matrix);
        }
        self.settle(state);
        self.use_fill(state);
        put_path(&state.path, &mut self.canvas.words);
        self.put(if is_even_odd { "f*\n" } else { "f\n" });
    }

    fn closed(&mut self, canvas: Canvas) -> Canvas {
        let mut canvas = std::mem::replace(&mut self.canvas, canvas);
        for _ in canvas.clips.drain(..) {
            canvas.words.push_str("Q\n");
        }
        canvas
    }

    pub fn has_drawn(&self) -> bool {
        !self.canvas.words.is_empty()
    }

    pub fn has_pages(&self) -> bool {
        !self.pages.is_empty()
    }

    pub fn end_page(&mut self) -> Done {
        const MOST: usize = 10_000;
        if self.pages.len() >= MOST {
            return Err(Halt::TooMuch);
        }
        let words = self.closed(Canvas::default()).words;
        let packed = self.writer.pressed(words.as_bytes());
        let id = self.writer.stream("/Filter/FlateDecode", &packed).map_err(wrong)?;
        self.pages.push((id, self.area));
        Ok(())
    }

    /// What a glyph tells about itself: how wide it is, and its box if it has no colours of its own.
    pub fn tell_glyph(&mut self, wide: [f64; 2], area: Option<[f64; 4]>) {
        self.canvas.glyph = Some((wide, area));
    }

    pub fn finish(mut self) -> io::Result<Vec<u8>> {
        let mut resources = String::from("<<");
        for (kind, ids) in &self.named {
            resources += &format!("/{kind}<<");
            ids.iter().for_each(|id| resources += &format!("/X{id} {id} 0 R"));
            resources += ">>";
        }
        self.writer.fill(self.resources, resources + ">>")?;
        let tree = self.writer.reserve();
        let mut kids = String::new();
        for (content, area) in &self.pages {
            let page = format!(
                "<</Type/Page/Parent {tree} 0 R/MediaBox[{}]/Resources {} 0 R/Contents {content} 0 R>>",
                numbers(area),
                self.resources
            );
            kids += &format!("{} 0 R ", self.writer.object(page)?);
        }
        self.writer.fill(tree, format!("<</Type/Pages/Count {}/Kids[{kids}]>>", self.pages.len()))?;
        let catalog = self.writer.object(format!("<</Type/Catalog/Pages {tree} 0 R>>"))?;
        self.writer.closed(catalog, None)
    }
}

/// What a part of the program drew by itself.
pub struct Caught {
    pub words: String,
    pub glyph: Option<([f64; 2], Option<[f64; 4]>)>,
}

impl Machine {
    /// Runs something that draws a glyph or a pattern, and gives what it drew.
    pub fn catch(&mut self, matrix: Matrix, is_masked: bool, run: impl FnOnce(&mut Self) -> Done) -> Result<Caught, Halt> {
        let fresh = State { matrix, ink: Ink::given(), is_masked, font: self.state.font.clone(), ..State::new() };
        let state = std::mem::replace(&mut self.state, fresh);
        let states = std::mem::take(&mut self.states);
        let outer = std::mem::take(&mut self.sheet.canvas);
        self.sheet.below.push(outer);
        let done = run(self);
        let outer = self.sheet.below.pop().expect("it was pushed above");
        let canvas = self.sheet.closed(outer);
        (self.state, self.states) = (state, states);
        done?;
        Ok(Caught { words: canvas.words, glyph: canvas.glyph })
    }

    pub fn is_inside(&self) -> bool {
        !self.sheet.below.is_empty()
    }

    fn point(&mut self) -> Result<Point, Halt> {
        let [x, y] = self.pop_numbers()?;
        self.on_page(x, y)
    }

    fn on_page(&self, x: f64, y: f64) -> Result<Point, Halt> {
        let point = self.state.matrix.apply(x, y);
        if point.x.is_finite() && point.y.is_finite() { Ok(point) } else { Err(Halt::Fault("undefinedresult")) }
    }

    /// The same from the current point on.
    fn point_from_here(&mut self, x: f64, y: f64) -> Result<Point, Halt> {
        let at = self.state.at.ok_or(NO_POINT)?;
        let Point { x, y } =
            Matrix([self.state.matrix.0[0], self.state.matrix.0[1], self.state.matrix.0[2], self.state.matrix.0[3], at.x, at.y])
                .apply(x, y);
        if x.is_finite() && y.is_finite() { Ok(Point { x, y }) } else { Err(Halt::Fault("undefinedresult")) }
    }

    pub fn set_ink(&mut self, ink: Ink) {
        if !self.state.is_masked {
            self.state.ink = ink;
        }
    }

    pub fn paint(&mut self, is_even_odd: bool) {
        self.sheet.fill(&self.state, is_even_odd);
        self.state.forget();
    }

    fn stroke(&mut self) {
        if !self.state.path.is_empty() {
            let (pen, matrix) = (self.state.pen.clone(), self.state.matrix);
            self.sheet.stroke(&self.state, &pen, matrix);
        }
        self.state.forget();
    }

    fn arc(&mut self, is_back: bool) -> Done {
        let [x, y, radius, from, mut to] = self.pop_numbers()?;
        if is_back {
            to -= ((to - from) / 360.0).ceil().max(0.0) * 360.0;
        } else {
            to += ((from - to) / 360.0).ceil().max(0.0) * 360.0;
        }
        self.arc_to([x, y], radius, from.to_radians(), to.to_radians())
    }

    fn arc_to(&mut self, [x, y]: [f64; 2], radius: f64, from: f64, to: f64) -> Done {
        const MOST: f64 = 10_000.0;
        let steps = ((to - from).abs() / std::f64::consts::FRAC_PI_2 - 1e-9).ceil().clamp(1.0, MOST);
        let step = (to - from) / steps;
        let reach = 4.0 / 3.0 * (step / 4.0).tan() * radius;
        let begin = self.on_page(x + radius * from.cos(), y + radius * from.sin())?;
        if self.state.at.is_some() {
            self.state.line_to(begin)?;
        } else {
            self.state.move_to(begin);
        }
        if from == to {
            return Ok(());
        }
        for turn in 0..steps as usize {
            let (one, other) = (from + step * turn as f64, from + step * (turn + 1) as f64);
            let first = self.on_page(x + radius * one.cos() - reach * one.sin(), y + radius * one.sin() + reach * one.cos())?;
            let end = (x + radius * other.cos(), y + radius * other.sin());
            let second = self.on_page(end.0 + reach * other.sin(), end.1 - reach * other.cos())?;
            let end = self.on_page(end.0, end.1)?;
            self.state.curve_to([first, second, end])?;
        }
        Ok(())
    }

    /// Rounds a corner; gives the two points where the round begins and ends.
    fn corner(&mut self) -> Result<[f64; 4], Halt> {
        let [x1, y1, x2, y2, radius] = self.pop_numbers()?;
        let here = self.state.here()?;
        let (one, other) = ((here.x - x1, here.y - y1), (x2 - x1, y2 - y1));
        let (long, wide) = (one.0.hypot(one.1), other.0.hypot(other.1));
        let cross = one.0 * other.1 - one.1 * other.0;
        if long == 0.0 || wide == 0.0 || cross.abs() < 1e-9 * long * wide || radius == 0.0 {
            let to = self.on_page(x1, y1)?;
            self.state.line_to(to)?;
            return Ok([x1, y1, x1, y1]);
        }
        let (one, other) = ((one.0 / long, one.1 / long), (other.0 / wide, other.1 / wide));
        let half = (one.0 * other.0 + one.1 * other.1).clamp(-1.0, 1.0).acos() / 2.0;
        let (far, to_middle) = (radius / half.tan(), radius / half.sin());
        let (begin, end) = ((x1 + one.0 * far, y1 + one.1 * far), (x1 + other.0 * far, y1 + other.1 * far));
        let between = (one.0 + other.0, one.1 + other.1);
        let length = between.0.hypot(between.1);
        let middle = [x1 + between.0 / length * to_middle, y1 + between.1 / length * to_middle];
        let from = (begin.1 - middle[1]).atan2(begin.0 - middle[0]);
        let mut turn = (end.1 - middle[1]).atan2(end.0 - middle[0]) - from;
        turn -= (turn / std::f64::consts::TAU).round() * std::f64::consts::TAU;
        self.arc_to(middle, radius.abs(), from, from + turn)?;
        Ok([begin.0, begin.1, end.0, end.1])
    }

    /// The rectangles that a word with a list or four numbers means.
    fn rectangles(&mut self) -> Result<Vec<Segment>, Halt> {
        let boxes = match self.stack.last() {
            Some(Value::List(_)) => self.pop()?.row().ok_or(TYPE)?,
            Some(Value::Text(_)) => encoded(&self.pop_text()?.get()).ok_or(TYPE)?,
            _ => self.pop_numbers::<4>()?.to_vec(),
        };
        let matrix = self.state.matrix;
        Ok(boxes.chunks_exact(4).flat_map(|sides| rectangle(matrix, [sides[0], sides[1], sides[2], sides[3]])).collect())
    }

    /// Paints something else than the path, which stays.
    fn aside(&mut self, path: Vec<Segment>, act: impl FnOnce(&mut Self)) {
        let kept = self.state.clone();
        self.state.forget();
        self.state.path = path;
        act(self);
        self.state = kept;
    }

    fn flatten(&mut self) {
        let mut at = Point { x: 0.0, y: 0.0 };
        let mut out = Vec::new();
        for segment in &self.state.path {
            match *segment {
                Segment::Curve(one, other, to) => {
                    let length = (one.x - at.x).hypot(one.y - at.y)
                        + (other.x - one.x).hypot(other.y - one.y)
                        + (to.x - other.x).hypot(to.y - other.y);
                    let count = (length.sqrt() * 2.0).clamp(4.0, 200.0).ceil();
                    for step in 1..=count as usize {
                        let t = step as f64 / count;
                        let mix = |a: f64, b: f64, c: f64, d: f64| {
                            let s = 1.0 - t;
                            s * s * s * a + 3.0 * s * s * t * b + 3.0 * s * t * t * c + t * t * t * d
                        };
                        out.push(Segment::Line(Point { x: mix(at.x, one.x, other.x, to.x), y: mix(at.y, one.y, other.y, to.y) }));
                    }
                    at = to;
                }
                Segment::Move(to) | Segment::Line(to) => {
                    out.push(*segment);
                    at = to;
                }
                Segment::Close => out.push(Segment::Close),
            }
        }
        self.state.path = out;
    }

    fn reverse(&mut self) {
        let mut out = Vec::new();
        let mut parts: Vec<(Vec<Segment>, bool)> = Vec::new();
        for segment in &self.state.path {
            match segment {
                Segment::Move(_) => parts.push((vec![*segment], false)),
                Segment::Close => {
                    if let Some(part) = parts.last_mut() {
                        part.1 = true;
                    }
                }
                _ => {
                    if let Some(part) = parts.last_mut() {
                        part.0.push(*segment);
                    }
                }
            }
        }
        for (part, is_closed) in parts {
            let end = |segment: &Segment| match *segment {
                Segment::Move(to) | Segment::Line(to) | Segment::Curve(_, _, to) => to,
                Segment::Close => Point { x: 0.0, y: 0.0 },
            };
            out.push(Segment::Move(end(&part[part.len() - 1])));
            for at in (1..part.len()).rev() {
                let to = end(&part[at - 1]);
                out.push(match part[at] {
                    Segment::Curve(one, other, _) => Segment::Curve(other, one, to),
                    _ => Segment::Line(to),
                });
            }
            if is_closed {
                out.push(Segment::Close);
            }
        }
        self.state.forget();
        self.state.add(&out);
    }

    fn each_part(&mut self) -> Done {
        let (close, curve, line, start) = (self.pop()?, self.pop()?, self.pop()?, self.pop()?);
        let inverse = self.state.inverse()?;
        for segment in self.state.path.clone() {
            let (points, what) = match segment {
                Segment::Move(to) => (vec![to], &start),
                Segment::Line(to) => (vec![to], &line),
                Segment::Curve(one, other, to) => (vec![one, other, to], &curve),
                Segment::Close => (Vec::new(), &close),
            };
            for point in points {
                let Point { x, y } = inverse.apply(point.x, point.y);
                self.stack.extend([Value::Real(x), Value::Real(y)]);
            }
            match self.run(what) {
                Err(Halt::Exit) => break,
                done => done?,
            }
        }
        Ok(())
    }

    fn path_box(&mut self) -> Done {
        let inverse = self.state.inverse()?;
        let mut sides = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        let mut reach = |point: Point| {
            let Point { x, y } = inverse.apply(point.x, point.y);
            sides = [sides[0].min(x), sides[1].min(y), sides[2].max(x), sides[3].max(y)];
        };
        for segment in &self.state.path {
            match *segment {
                Segment::Move(to) | Segment::Line(to) => reach(to),
                Segment::Curve(one, other, to) => [one, other, to].into_iter().for_each(&mut reach),
                Segment::Close => {}
            }
        }
        if sides[0] > sides[2] {
            return Err(NO_POINT);
        }
        self.stack.extend(sides.map(Value::Real));
        Ok(())
    }

    /// A matrix on top of the stack, which the word fills or uses.
    pub fn pop_matrix(&mut self) -> Result<Matrix, Halt> {
        as_matrix(&self.pop()?)
    }

    fn change(&mut self, own: impl FnOnce(&mut Self) -> Result<Matrix, Halt>) -> Done {
        // With a list behind the numbers the change goes there instead.
        if let Some(Value::List(_)) = self.stack.last() {
            let list = self.pop()?;
            let matrix = own(self)?;
            return self.give_matrix(&list, matrix);
        }
        let matrix = own(self)?;
        self.state.matrix = matrix.then(self.state.matrix);
        Ok(())
    }

    fn give_matrix(&mut self, list: &Value, matrix: Matrix) -> Done {
        list.list().ok_or(TYPE)?.put(0, &matrix.0.map(Value::Real)).ok_or(RANGE)?;
        self.push(list.clone());
        Ok(())
    }

    /// Turns a pair of numbers by the matrix of the page or by one given with it.
    fn transform(&mut self, is_back: bool, is_distance: bool) -> Done {
        let given = if let Some(Value::List(_)) = self.stack.last() { Some(self.pop_matrix()?) } else { None };
        let mut matrix = given.unwrap_or(self.state.matrix);
        if is_distance {
            (matrix.0[4], matrix.0[5]) = (0.0, 0.0);
        }
        if is_back {
            matrix = matrix.inverse().ok_or(Halt::Fault("undefinedresult"))?;
        }
        let [x, y] = self.pop_numbers()?;
        let Point { x, y } = matrix.apply(x, y);
        self.stack.extend([Value::Real(x), Value::Real(y)]);
        Ok(())
    }

    pub fn restore_state(&mut self) {
        if let Some((state, is_kept)) = self.states.pop() {
            if is_kept {
                self.states.push((state.clone(), true));
            }
            self.state = state;
        }
    }

    /// A path in the form of a list of its own is drawn beside the current one.
    fn user_path(&mut self, act: impl FnOnce(&mut Self)) -> Done {
        let what = self.pop()?;
        let kept = self.state.clone();
        self.state.forget();
        let done = self.draw_path(&what);
        if done.is_ok() {
            act(self);
        }
        self.state = kept;
        done
    }

    fn draw_path(&mut self, what: &Value) -> Done {
        const ORDER: [(&str, usize); 12] = [
            ("setbbox", 4),
            ("moveto", 2),
            ("rmoveto", 2),
            ("lineto", 2),
            ("rlineto", 2),
            ("curveto", 6),
            ("rcurveto", 6),
            ("arc", 5),
            ("arcn", 5),
            ("arct", 5),
            ("closepath", 0),
            ("ucache", 0),
        ];
        let list = what.list().ok_or(TYPE)?;
        let system = self.dicts[0].clone();
        // The short form: numbers, and a text with a word in each byte.
        if let [given, Value::Text(words)] = &list.get()[..]
            && !matches!(given, Value::Name(..))
        {
            let given = match given {
                Value::Text(text) => encoded(&text.get()).ok_or(TYPE)?,
                other => other.row().ok_or(TYPE)?,
            };
            let mut given = given.into_iter();
            let mut times = 1;
            for word in words.get() {
                if word > 32 {
                    times = usize::from(word) - 32;
                    continue;
                }
                let (name, count) = ORDER.get(usize::from(word)).ok_or(TYPE)?;
                let act = super::value::look(&system, name).ok_or(TYPE)?;
                for _ in 0..std::mem::replace(&mut times, 1) {
                    self.stack.extend(given.by_ref().take(*count).map(Value::Real));
                    self.run(&act)?;
                }
            }
            return Ok(());
        }
        self.dicts.push(system);
        let depth = self.dicts.len();
        let done = self.run(&Value::List(super::value::List { runs: true, ..list.clone() }));
        self.dicts.truncate(depth - 1);
        done
    }
}

pub fn as_matrix(value: &Value) -> Result<Matrix, Halt> {
    let row: [f64; 6] = value.row().ok_or(TYPE)?.try_into().map_err(|_| RANGE)?;
    Ok(Matrix(row))
}

/// Numbers packed in a text, as some programs write long lists.
fn encoded(text: &[u8]) -> Option<Vec<f64>> {
    let [149, form, high, low, data @ ..] = text else { return None };
    let is_low_first = *form >= 128;
    let form = form & 127;
    let count = usize::from(if is_low_first { u16::from_le_bytes([*high, *low]) } else { u16::from_be_bytes([*high, *low]) });
    let long = |four: &[u8]| {
        let four: [u8; 4] = four.try_into().expect("the parts have four bytes");
        if is_low_first { u32::from_le_bytes(four) } else { u32::from_be_bytes(four) }
    };
    let short =
        |two: &[u8]| if is_low_first { i16::from_le_bytes([two[0], two[1]]) } else { i16::from_be_bytes([two[0], two[1]]) };
    let numbers: Vec<f64> = match form {
        0..=31 => data.chunks_exact(4).map(|four| f64::from(long(four) as i32) / f64::from(form).exp2()).collect(),
        32..=47 => data.chunks_exact(2).map(|two| f64::from(short(two)) / f64::from(form - 32).exp2()).collect(),
        48 | 49 => data.chunks_exact(4).map(|four| f64::from(f32::from_bits(long(four)))).collect(),
        _ => return None,
    };
    (numbers.len() >= count && numbers.iter().all(|number| number.is_finite())).then(|| numbers[..count].to_vec())
}

fn from_hsb([hue, strength, light]: [f64; 3]) -> [f64; 3] {
    let (hue, strength, light) = (hue.clamp(0.0, 1.0) * 6.0, strength.clamp(0.0, 1.0), light.clamp(0.0, 1.0));
    [5.0, 3.0, 1.0].map(|turn: f64| {
        let at = (turn + hue) % 6.0;
        light - light * strength * at.min(4.0 - at).clamp(0.0, 1.0)
    })
}

fn to_hsb([red, green, blue]: [f64; 3]) -> [f64; 3] {
    let (most, least) = (red.max(green).max(blue), red.min(green).min(blue));
    let range = most - least;
    if range == 0.0 {
        return [0.0, 0.0, most];
    }
    let hue = if most == red {
        (green - blue) / range
    } else if most == green {
        2.0 + (blue - red) / range
    } else {
        4.0 + (red - green) / range
    };
    [(hue / 6.0).rem_euclid(1.0), range / most, most]
}

fn give(machine: &mut Machine, values: &[f64]) -> Done {
    machine.stack.extend(values.iter().map(|value| Value::Real(*value)));
    Ok(())
}

pub const WORDS: &[(&str, Act)] = &[
    ("gsave", |m| {
        const DEEPEST: usize = 5000;
        if m.states.len() >= DEEPEST {
            return Err(Halt::Fault("limitcheck"));
        }
        m.states.push((m.state.clone(), false));
        Ok(())
    }),
    ("grestore", |m| {
        m.restore_state();
        Ok(())
    }),
    ("grestoreall", |m| {
        while matches!(m.states.last(), Some((_, false))) && m.states.len() > 1 {
            m.states.pop();
        }
        m.restore_state();
        Ok(())
    }),
    ("save", |m| {
        m.push(Value::Save(m.states.len()));
        m.states.push((m.state.clone(), true));
        Ok(())
    }),
    ("restore", |m| {
        let Value::Save(at) = m.pop()? else { return Err(TYPE) };
        if at >= m.states.len() {
            return Err(Halt::Fault("invalidrestore"));
        }
        m.states.truncate(at + 1);
        m.state = m.states.pop().expect("the length was looked at").0;
        Ok(())
    }),
    ("initgraphics", |m| {
        m.state = m.state.renewed();
        Ok(())
    }),
    ("newpath", |m| {
        m.state.forget();
        Ok(())
    }),
    ("currentpoint", |m| {
        let Point { x, y } = m.state.here()?;
        give(m, &[x, y])
    }),
    ("moveto", |m| {
        let to = m.point()?;
        m.state.move_to(to);
        Ok(())
    }),
    ("rmoveto", |m| {
        let [x, y] = m.pop_numbers()?;
        let to = m.point_from_here(x, y)?;
        m.state.move_to(to);
        Ok(())
    }),
    ("lineto", |m| {
        let to = m.point()?;
        m.state.line_to(to)
    }),
    ("rlineto", |m| {
        let [x, y] = m.pop_numbers()?;
        let to = m.point_from_here(x, y)?;
        m.state.line_to(to)
    }),
    ("curveto", |m| {
        let (to, other, one) = (m.point()?, m.point()?, m.point()?);
        m.state.curve_to([one, other, to])
    }),
    ("rcurveto", |m| {
        let [x1, y1, x2, y2, x3, y3] = m.pop_numbers()?;
        let points = [m.point_from_here(x1, y1)?, m.point_from_here(x2, y2)?, m.point_from_here(x3, y3)?];
        m.state.curve_to(points)
    }),
    ("arc", |m| m.arc(false)),
    ("arcn", |m| m.arc(true)),
    ("arct", |m| m.corner().map(|_| ())),
    ("arcto", |m| {
        let ends = m.corner()?;
        give(m, &ends)
    }),
    ("closepath", |m| {
        m.state.close();
        Ok(())
    }),
    ("flattenpath", |m| {
        m.flatten();
        Ok(())
    }),
    ("reversepath", |m| {
        m.reverse();
        Ok(())
    }),
    ("strokepath", |m| {
        m.state.outline = Some((m.state.pen.clone(), m.state.matrix));
        Ok(())
    }),
    ("pathforall", Machine::each_part),
    ("pathbbox", Machine::path_box),
    ("setbbox", |m| m.pop_numbers::<4>().map(|_| ())),
    ("ucache", |_| Ok(())),
    ("uappend", |m| {
        let what = m.pop()?;
        m.draw_path(&what)
    }),
    ("ufill", |m| m.user_path(|m| m.paint(false))),
    ("ueofill", |m| m.user_path(|m| m.paint(true))),
    ("ustroke", |m| {
        let own =
            if m.stack.last().and_then(Value::row).is_some_and(|row| row.len() == 6) { Some(m.pop_matrix()?) } else { None };
        m.user_path(|m| {
            if let Some(own) = own {
                m.state.matrix = own.then(m.state.matrix);
            }
            m.stroke();
        })
    }),
    ("fill", |m| {
        m.paint(false);
        Ok(())
    }),
    ("eofill", |m| {
        m.paint(true);
        Ok(())
    }),
    ("stroke", |m| {
        m.stroke();
        Ok(())
    }),
    ("clip", |m| {
        m.state.clip(false);
        Ok(())
    }),
    ("eoclip", |m| {
        m.state.clip(true);
        Ok(())
    }),
    ("initclip", |m| {
        m.state.clips.clear();
        Ok(())
    }),
    ("clippath", |m| {
        let [left, bottom, right, top] = m.sheet.area;
        let whole = || rectangle(Matrix::IDENTITY, [left, bottom, right - left, top - bottom]).to_vec();
        let path = m.state.clips.last().map_or_else(whole, |clip| clip.path.clone());
        m.state.forget();
        m.state.add(&path);
        Ok(())
    }),
    ("rectfill", |m| {
        let path = m.rectangles()?;
        m.aside(path, |m| m.paint(false));
        Ok(())
    }),
    ("rectstroke", |m| {
        let is_matrix = m.stack.last().and_then(Value::row).is_some_and(|row| row.len() == 6);
        let own = if is_matrix { Some(m.pop_matrix()?) } else { None };
        let path = m.rectangles()?;
        m.aside(path, |m| {
            if let Some(own) = own {
                m.state.matrix = own.then(m.state.matrix);
            }
            m.stroke();
        });
        Ok(())
    }),
    ("rectclip", |m| {
        let path = m.rectangles()?;
        m.state.forget();
        m.state.path = path;
        m.state.clip(false);
        m.state.forget();
        Ok(())
    }),
    ("setlinewidth", |m| {
        m.state.pen.width = m.pop_number()?.abs();
        Ok(())
    }),
    ("setlinecap", |m| {
        m.state.pen.cap = m.pop_int()?;
        Ok(())
    }),
    ("setlinejoin", |m| {
        m.state.pen.join = m.pop_int()?;
        Ok(())
    }),
    ("setmiterlimit", |m| {
        m.state.pen.miter = m.pop_number()?;
        Ok(())
    }),
    ("setdash", |m| {
        let (start, dashes) = (m.pop_number()?, m.pop()?.row().ok_or(TYPE)?);
        if dashes.iter().any(|dash| *dash < 0.0) {
            return Err(RANGE);
        }
        let is_drawn = dashes.iter().sum::<f64>() > 0.0;
        m.state.pen.dashes = if is_drawn { dashes.into() } else { Rc::new([]) };
        // A PDF file has no start before the first dash.
        let round = m.state.pen.dashes.iter().sum::<f64>() * 2.0;
        m.state.pen.start = if start < 0.0 && is_drawn { start.rem_euclid(round) } else { start.max(0.0) };
        Ok(())
    }),
    ("currentlinewidth", |m| give(m, &[m.state.pen.width])),
    ("currentlinecap", |m| {
        m.push(Value::Int(m.state.pen.cap));
        Ok(())
    }),
    ("currentlinejoin", |m| {
        m.push(Value::Int(m.state.pen.join));
        Ok(())
    }),
    ("currentmiterlimit", |m| give(m, &[m.state.pen.miter])),
    ("currentdash", |m| {
        m.push(Value::numbers(&m.state.pen.dashes));
        give(m, &[m.state.pen.start])
    }),
    ("setoverprint", |m| {
        m.state.overprint = m.pop_flag()?;
        Ok(())
    }),
    ("currentoverprint", |m| {
        m.push(Value::Flag(m.state.overprint));
        Ok(())
    }),
    ("setgray", |m| {
        let parts = m.pop_numbers::<1>()?;
        m.set_ink(Ink::device(&parts));
        Ok(())
    }),
    ("setrgbcolor", |m| {
        let parts = m.pop_numbers::<3>()?;
        m.set_ink(Ink::device(&parts));
        Ok(())
    }),
    ("setcmykcolor", |m| {
        let parts = m.pop_numbers::<4>()?;
        m.set_ink(Ink::device(&parts));
        Ok(())
    }),
    ("sethsbcolor", |m| {
        let parts = m.pop_numbers::<3>()?;
        m.set_ink(Ink::device(&from_hsb(parts)));
        Ok(())
    }),
    ("currentgray", |m| give(m, &[m.state.ink.gray()])),
    ("currentrgbcolor", |m| give(m, &m.state.ink.rgb())),
    ("currentcmykcolor", |m| give(m, &m.state.ink.cmyk())),
    ("currenthsbcolor", |m| give(m, &to_hsb(m.state.ink.rgb()))),
    ("matrix", |m| {
        m.push(Value::numbers(&Matrix::IDENTITY.0));
        Ok(())
    }),
    ("identmatrix", |m| {
        let list = m.pop()?;
        m.give_matrix(&list, Matrix::IDENTITY)
    }),
    ("initmatrix", |m| {
        m.state.matrix = Matrix::IDENTITY;
        Ok(())
    }),
    ("defaultmatrix", |m| {
        let list = m.pop()?;
        m.give_matrix(&list, Matrix::IDENTITY)
    }),
    ("currentmatrix", |m| {
        let list = m.pop()?;
        m.give_matrix(&list, m.state.matrix)
    }),
    ("setmatrix", |m| {
        m.state.matrix = m.pop_matrix()?;
        Ok(())
    }),
    ("concat", |m| {
        m.state.matrix = m.pop_matrix()?.then(m.state.matrix);
        Ok(())
    }),
    ("concatmatrix", |m| {
        let to = m.pop()?;
        let (other, one) = (m.pop_matrix()?, m.pop_matrix()?);
        m.give_matrix(&to, one.then(other))
    }),
    ("invertmatrix", |m| {
        let to = m.pop()?;
        let matrix = m.pop_matrix()?.inverse().ok_or(Halt::Fault("undefinedresult"))?;
        m.give_matrix(&to, matrix)
    }),
    ("translate", |m| {
        m.change(|m| {
            let [x, y] = m.pop_numbers()?;
            Ok(Matrix([1.0, 0.0, 0.0, 1.0, x, y]))
        })
    }),
    ("scale", |m| {
        m.change(|m| {
            let [x, y] = m.pop_numbers()?;
            Ok(Matrix([x, 0.0, 0.0, y, 0.0, 0.0]))
        })
    }),
    ("rotate", |m| {
        m.change(|m| {
            let angle = m.pop_number()?;
            let (sin, cos) = (super::machine::turned(angle, f64::sin), super::machine::turned(angle, f64::cos));
            Ok(Matrix([cos, sin, -sin, cos, 0.0, 0.0]))
        })
    }),
    ("transform", |m| m.transform(false, false)),
    ("dtransform", |m| m.transform(false, true)),
    ("itransform", |m| m.transform(true, false)),
    ("idtransform", |m| m.transform(true, true)),
];
