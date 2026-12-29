//! Draws what the records say, as an SVG in millimetres.

use std::collections::HashMap;
use std::f64::consts::{PI, TAU};
use std::fmt::Write;

use super::dib::{Dots, Picture};
use super::state::{BLACK, Brush, MIXED_PLAIN, Object, Pen, State, Tone, WHITE};
use super::words::Letters;
use crate::dxf::curve::arc;
use crate::error::{Error, Result};
use crate::matrix::{Bounds, Matrix};
use crate::media::png_of;
use crate::vector::{Point, Segment};
use crate::writing::base64;

pub const OTHERS: &str = "objects of an unknown kind left out";
pub const PICTURES: &str = "pictures of an unknown kind left out";
const TOO_MUCH: &str = "parts of a drawing that repeats itself without end left out";
const MIXING: &str = "colours that mix in a rare way drawn without mixing";
const CUTS: &str = "cutout made of several areas left out";
pub const LETTERS_AS_AREA: &str = "letters that only cut something out left out";
const THREE_CORNERS: &str = "gradient between three corners drawn in one colour";

const MOST: usize = 1_000_000;
const DEEPEST: usize = 48;
const MM_AN_INCH: f64 = 25.4;

struct Put {
    cuts: Vec<usize>,
    words: String,
}

/// Dots in greys, kept until it is clear whether they cut out the picture that comes next.
struct Mask {
    dots: Dots,
    /// They made white where the picture will stand; the others made black what is not around it.
    is_light: bool,
    place: [Point; 3],
    cuts: Vec<usize>,
}

pub struct Painter {
    pub now: State,
    saved: Vec<State>,
    pub objects: HashMap<u32, Object>,
    /// From dots to millimetres on the page.
    pub page: Matrix,
    /// How many dots a millimetre has.
    pub dots: [f64; 2],
    all: Vec<Put>,
    defs: String,
    known: HashMap<String, usize>,
    /// The path that is told one piece after the other, and whether it is complete.
    path: Vec<Segment>,
    is_open: bool,
    /// A line of which the next piece may still come.
    line: Vec<Segment>,
    mask: Option<Mask>,
    pub reached: Option<Bounds>,
    losses: Vec<&'static str>,
    pub letters: Letters,
}

/// As few signs as say it to a ten thousandth.
pub fn short(number: f64) -> String {
    const FARTHEST: f64 = 1e7;
    let number = if number.is_finite() { number.clamp(-FARTHEST, FARTHEST) } else { 0.0 };
    let text = format!("{number:.4}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" { "0".to_owned() } else { text.to_owned() }
}

pub fn told(matrix: Matrix) -> String {
    // The turning part may be tiny where a drawing has large numbers.
    let parts = matrix.0.map(|part| if part.is_finite() { format!("{}", (part * 1e9).round() / 1e9) } else { "0".to_owned() });
    format!("matrix({})", parts.join(" "))
}

fn color([red, green, blue]: Tone) -> String {
    format!("#{red:02x}{green:02x}{blue:02x}")
}

fn way(path: &[Segment]) -> String {
    let at = |point: &Point| format!("{} {}", short(point.x), short(point.y));
    let mut out = String::new();
    for segment in path {
        _ = match segment {
            Segment::Move(to) => write!(out, "M{}", at(to)),
            Segment::Line(to) => write!(out, "L{}", at(to)),
            Segment::Curve(one, other, to) => write!(out, "C{} {} {}", at(one), at(other), at(to)),
            Segment::Close => write!(out, "Z"),
        };
    }
    out
}

pub fn closed(points: &[Point]) -> Vec<Segment> {
    let mut path = open(points);
    path.extend((!points.is_empty()).then_some(Segment::Close));
    path
}

pub fn open(points: &[Point]) -> Vec<Segment> {
    let step = |(at, point): (usize, &Point)| if at == 0 { Segment::Move(*point) } else { Segment::Line(*point) };
    points.iter().enumerate().map(step).collect()
}

pub fn bent(points: &[Point]) -> Vec<Segment> {
    let Some((first, rest)) = points.split_first() else { return Vec::new() };
    let curves = rest.chunks_exact(3).map(|three| Segment::Curve(three[0], three[1], three[2]));
    std::iter::once(Segment::Move(*first)).chain(curves).collect()
}

pub fn corners([left, top, right, bottom]: [f64; 4]) -> [Point; 4] {
    [(left, top), (right, top), (right, bottom), (left, bottom)].map(|(x, y)| Point { x, y })
}

/// The part of an ellipse that is drawn.
#[derive(Clone, Copy, PartialEq)]
pub enum Slice {
    Arc,
    Chord,
    Pie,
}

impl Painter {
    pub fn new(page: Matrix, dots: [f64; 2]) -> Self {
        Self {
            now: State::new(),
            saved: Vec::new(),
            objects: HashMap::new(),
            page,
            dots,
            all: Vec::new(),
            defs: String::new(),
            known: HashMap::new(),
            path: Vec::new(),
            is_open: false,
            line: Vec::new(),
            mask: None,
            reached: None,
            losses: Vec::new(),
            letters: Letters::default(),
        }
    }

    pub fn lose(&mut self, what: &'static str) {
        if !self.losses.contains(&what) {
            self.losses.push(what);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty() && self.line.is_empty() && self.mask.is_none()
    }

    /// From the numbers of the drawing to the page.
    pub fn place(&self) -> Matrix {
        self.now.world.then(self.now.mapped(self.dots)).then(self.page)
    }

    pub fn save(&mut self) {
        const MOST_SAVED: usize = 4096;
        if self.saved.len() < MOST_SAVED {
            self.saved.push(self.now.clone());
        }
    }

    /// Below zero: so many back; else the one of that number.
    pub fn restore(&mut self, to: i32) {
        let count = self.saved.len();
        let to = if to < 0 { count.checked_sub(to.unsigned_abs() as usize) } else { (to as usize).checked_sub(1) };
        if let Some(state) = to.and_then(|to| self.saved.drain(to.min(count)..).next()) {
            self.now = state;
        }
    }

    pub fn select(&mut self, object: Object) {
        match object {
            Object::Pen(pen) => self.now.pen = pen,
            Object::Brush(brush) => self.now.brush = brush,
            Object::Font(font) => self.now.font = font,
            Object::Palette(palette) => self.now.palette = palette,
            Object::Region(region) => self.cut_to(&region, self.place(), true),
        }
    }

    fn put(&mut self, words: String, reach: Option<Bounds>) {
        self.unmask();
        self.put_with(words, reach, self.now.cuts.clone());
    }

    pub fn put_with(&mut self, words: String, reach: Option<Bounds>, cuts: Vec<usize>) {
        if self.all.len() >= MOST {
            return self.lose(TOO_MUCH);
        }
        self.reached = match (self.reached, reach) {
            (Some(known), Some(reach)) => Some(known.with(reach)),
            (known, reach) => known.or(reach),
        };
        self.all.push(Put { cuts, words });
    }

    /// How a colour is mixed with what lies there, and the colour that does it. None if nothing is to be seen.
    fn mixed(&mut self, tone: Tone) -> Option<(Tone, &'static str)> {
        const MULTIPLY: &str = " style=\"mix-blend-mode:multiply\"";
        const SCREEN: &str = " style=\"mix-blend-mode:screen\"";
        const DIFFERENCE: &str = " style=\"mix-blend-mode:difference\"";
        let turned = tone.map(|part| 255 - part);
        Some(match self.now.mixing {
            MIXED_PLAIN => (tone, ""),
            1 => (BLACK, ""),
            16 => (WHITE, ""),
            11 => return None,
            4 => (turned, ""),
            6 => (WHITE, DIFFERENCE),
            7 => (tone, DIFFERENCE),
            10 => (turned, DIFFERENCE),
            9 => (tone, MULTIPLY),
            3 => (turned, MULTIPLY),
            15 => (tone, SCREEN),
            12 => (turned, SCREEN),
            _ => {
                self.lose(MIXING);
                (tone, "")
            }
        })
    }

    /// The words for an area, None for one that is empty.
    fn filled(&mut self) -> Option<String> {
        let rule = if self.now.is_winding { "" } else { " fill-rule=\"evenodd\"" };
        let brush = self.now.brush.clone();
        let (paint, mix) = match brush {
            Brush::None => return None,
            Brush::Solid(tone) => {
                let (tone, mix) = self.mixed(tone)?;
                (color(tone), mix)
            }
            Brush::Hatched(tone, kind) => {
                let (tone, mix) = self.mixed(tone)?;
                (self.hatch(tone, kind), mix)
            }
            Brush::Tile(picture) => {
                let (_, mix) = self.mixed(BLACK)?;
                (self.tile(&picture)?, mix)
            }
        };
        Some(format!(" fill=\"{paint}\"{rule}{mix}"))
    }

    fn defined(&mut self, words: String, make: impl FnOnce(usize) -> String) -> usize {
        if let Some(known) = self.known.get(&words) {
            return *known;
        }
        let number = self.known.len() + 1;
        self.defs += &make(number);
        self.known.insert(words, number);
        number
    }

    fn hatch(&mut self, tone: Tone, kind: u32) -> String {
        /// Eight dots of a usual screen, whatever the drawing was made for.
        const STEP: f64 = 8.0 * MM_AN_INCH / 96.0;
        const WIDE: f64 = MM_AN_INCH / 96.0;
        let (step, half) = (short(STEP), short(STEP / 2.0));
        let lines = match kind {
            0 => format!("M0 {half}H{step}"),
            1 => format!("M{half} 0V{step}"),
            4 => format!("M0 {half}H{step}M{half} 0V{step}"),
            // Turned as a whole, so that no corner is missing.
            2 | 3 => format!("M0 {half}H{step}"),
            _ => format!("M0 {half}H{step}M{half} 0V{step}"),
        };
        let turn = match kind {
            0 | 1 | 4 => "",
            3 => " patternTransform=\"rotate(-45) scale(.70711)\"",
            _ => " patternTransform=\"rotate(45) scale(.70711)\"",
        };
        let ground = if self.now.has_ground {
            format!("<rect width=\"{step}\" height=\"{step}\" fill=\"{}\"/>", color(self.now.ground))
        } else {
            String::new()
        };
        let body = format!(
            " width=\"{step}\" height=\"{step}\" patternUnits=\"userSpaceOnUse\"{turn}>{ground}\
             <path d=\"{lines}\" fill=\"none\" stroke=\"{}\" stroke-width=\"{}\"/></pattern>\n",
            color(tone),
            short(WIDE)
        );
        let number = self.defined(body.clone(), |number| format!("<pattern id=\"d{number}\"{body}"));
        format!("url(#d{number})")
    }

    fn tile(&mut self, picture: &Picture) -> Option<String> {
        let Picture::Dots(dots) = picture else { return None };
        let [wide, high] = [dots.width, dots.height].map(|side| short(side as f64 * MM_AN_INCH / 96.0));
        let file = packed(dots)?;
        let body = format!(
            " width=\"{wide}\" height=\"{high}\" patternUnits=\"userSpaceOnUse\"><image width=\"{wide}\" height=\"{high}\" \
             preserveAspectRatio=\"none\" href=\"{file}\"/></pattern>\n"
        );
        let number = self.defined(body.clone(), |number| format!("<pattern id=\"d{number}\"{body}"));
        Some(format!("url(#d{number})"))
    }

    fn stroked(&mut self) -> Option<(String, f64)> {
        const THINNEST: f64 = 0.03;
        let Pen { color: tone, width, cap, join, dashes } = self.now.pen.clone()?;
        let (tone, mix) = self.mixed(tone)?;
        let dot = self.page.scale();
        let width = (width * self.place().scale()).max(dot).max(THINNEST);
        let mut words = format!(
            " stroke=\"{}\" stroke-width=\"{}\" stroke-linecap=\"{cap}\" stroke-linejoin=\"{join}\"{mix}",
            color(tone),
            short(width)
        );
        if join == "miter" {
            _ = write!(words, " stroke-miterlimit=\"{}\"", short(self.now.miter.max(1.0)));
        }
        if !dashes.is_empty() {
            let dashes: Vec<String> = dashes.iter().map(|part| short((part * width).max(0.01))).collect();
            _ = write!(words, " stroke-dasharray=\"{}\"", dashes.join(" "));
        }
        Some((words, width))
    }

    /// Draws a path of the drawing, or adds it to the one that is told.
    pub fn shape(&mut self, path: Vec<Segment>, has_area: bool, has_line: bool) {
        let place = self.place();
        let path = path.into_iter().map(|segment| segment.map(|point| place.apply(point.x, point.y)));
        if self.is_open {
            self.path.extend(path);
        } else {
            self.on_page(&path.collect::<Vec<_>>(), has_area, has_line);
        }
    }

    fn on_page(&mut self, path: &[Segment], has_area: bool, has_line: bool) {
        let Some(area) = Bounds::of_path(path) else { return };
        let fill = if has_area { self.filled() } else { None };
        let line = if has_line { self.stroked() } else { None };
        if fill.is_none() && line.is_none() {
            return;
        }
        let way = way(path);
        let wide = line.as_ref().map_or(0.0, |(_, width)| width / 2.0);
        let line = line.map(|(words, _)| words);
        // One attribute can stand only once, and both mix the same way.
        let words = match (fill, line) {
            (Some(fill), Some(line)) if fill.contains("mix-blend-mode") => {
                self.put(format!("<path d=\"{way}\"{fill}/>"), Some(area));
                line
            }
            (fill, line) => fill.unwrap_or_default() + &line.unwrap_or_default(),
        };
        self.put(format!("<path d=\"{way}\"{words}/>"), Some(area.grown(wide)));
    }

    pub fn move_to(&mut self, to: Point) {
        // Many programs say again where they are already.
        if to == self.now.at && !self.is_open {
            return;
        }
        self.end_line();
        self.now.at = to;
        if self.is_open {
            let to = self.place().apply(to.x, to.y);
            self.path.push(Segment::Move(to));
        }
    }

    /// Goes on from where the last piece ended.
    pub fn line_on(&mut self, pieces: &[Segment]) {
        let place = self.place();
        let on = |point: Point| place.apply(point.x, point.y);
        let from = on(self.now.at);
        let line = if self.is_open { &mut self.path } else { &mut self.line };
        if line.is_empty() || matches!(line.last(), Some(Segment::Close)) {
            line.push(Segment::Move(from));
        }
        line.extend(pieces.iter().map(|piece| piece.map(on)));
        if let Some(Segment::Move(to) | Segment::Line(to) | Segment::Curve(.., to)) = pieces.last() {
            self.now.at = *to;
        }
    }

    /// Back to where this piece of a line began.
    pub fn close_line(&mut self) {
        let line = if self.is_open { &mut self.path } else { &mut self.line };
        if !line.is_empty() {
            line.push(Segment::Close);
        }
    }

    /// The line is complete: something else comes.
    pub fn end_line(&mut self) {
        let mut line = std::mem::take(&mut self.line);
        let ends = match (line.first(), line.last()) {
            (Some(Segment::Move(from)), Some(Segment::Line(to) | Segment::Curve(.., to))) => Some((*from, *to)),
            _ => None,
        };
        if ends.is_some_and(|(from, to)| from == to) && line.len() > 3 {
            line.push(Segment::Close);
        }
        if !line.is_empty() {
            self.on_page(&line, false, true);
        }
    }

    pub fn begin_path(&mut self) {
        self.path.clear();
        self.is_open = true;
    }

    pub fn end_path(&mut self) {
        self.is_open = false;
    }

    pub fn drop_path(&mut self) {
        self.begin_path();
        self.is_open = false;
    }

    pub fn close_figure(&mut self) {
        if self.is_open && !self.path.is_empty() {
            self.path.push(Segment::Close);
        }
    }

    pub fn is_telling_a_path(&self) -> bool {
        self.is_open
    }

    pub fn draw_path(&mut self, has_area: bool, has_line: bool) {
        self.is_open = false;
        let path = std::mem::take(&mut self.path);
        self.on_page(&path, has_area, has_line);
    }

    pub fn ellipse(&mut self, [left, top, right, bottom]: [f64; 4]) {
        let (center, across, up) = halves([left, top, right, bottom]);
        let mut path = Vec::new();
        arc(center, across, up, 0.0, TAU, &mut path);
        path.push(Segment::Close);
        self.shape(path, true, true);
    }

    /// Between the rays from the middle through two points.
    pub fn slice(&mut self, area: [f64; 4], from: Point, to: Point, kind: Slice) -> Option<Point> {
        let (center, across, up) = halves(area);
        if across.x == 0.0 || up.y == 0.0 {
            return None;
        }
        let angle = |point: Point| ((point.y - center.y) / up.y).atan2((point.x - center.x) / across.x);
        let (start, end) = (angle(from), angle(to));
        let far = if self.runs_right() { (end - start).rem_euclid(TAU) } else { -(start - end).rem_euclid(TAU) };
        let far = if far.abs() < 1e-9 { if self.runs_right() { TAU } else { -TAU } } else { far };
        let mut path = Vec::new();
        arc(center, across, up, start, start + far, &mut path);
        match kind {
            Slice::Arc => {}
            Slice::Chord => path.push(Segment::Close),
            Slice::Pie => path.extend([Segment::Line(center), Segment::Close]),
        }
        let last = path.iter().rev().find_map(|segment| match segment {
            Segment::Curve(.., to) => Some(*to),
            _ => None,
        });
        self.shape(path, kind != Slice::Arc, true);
        last
    }

    /// Whether arcs run the way that angles grow in the numbers of the drawing.
    fn runs_right(&self) -> bool {
        let [a, b, c, d, ..] = self.place().0;
        self.now.is_clockwise == (a * d - b * c > 0.0)
    }

    /// The pieces of an arc that a line goes on with; `from` and `far` are angles to the left, in radians.
    pub fn arc_on(&mut self, center: Point, radius: f64, from: f64, far: f64) {
        let mut path = Vec::new();
        arc(center, Point { x: radius, y: 0.0 }, Point { x: 0.0, y: -radius }, from, from + far, &mut path);
        if let Some(Segment::Move(to)) = path.first().copied() {
            path[0] = Segment::Line(to);
        }
        self.line_on(&path);
    }

    /// The same between the rays from the middle through two points.
    pub fn arc_between(&mut self, area: [f64; 4], from: Point, to: Point) {
        let (center, across, up) = halves(area);
        if across.x == 0.0 || up.y == 0.0 {
            return;
        }
        let angle = |point: Point| ((point.y - center.y) / up.y).atan2((point.x - center.x) / across.x);
        let (start, end) = (angle(from), angle(to));
        let far = if self.runs_right() { (end - start).rem_euclid(TAU) } else { -(start - end).rem_euclid(TAU) };
        let mut path = Vec::new();
        arc(center, across, up, start, start + far, &mut path);
        if let Some(Segment::Move(to)) = path.first().copied() {
            path[0] = Segment::Line(to);
        }
        self.line_on(&path);
    }

    pub fn round(&mut self, [left, top, right, bottom]: [f64; 4], [wide, high]: [f64; 2]) {
        let [left, right] = [left.min(right), left.max(right)];
        let [top, bottom] = [top.min(bottom), top.max(bottom)];
        let across = Point { x: (wide.abs() / 2.0).min((right - left) / 2.0), y: 0.0 };
        let up = Point { x: 0.0, y: (high.abs() / 2.0).min((bottom - top) / 2.0) };
        let mut path = Vec::new();
        for (x, y, from) in [
            (right - across.x, bottom - up.y, 0.0),
            (left + across.x, bottom - up.y, PI / 2.0),
            (left + across.x, top + up.y, PI),
            (right - across.x, top + up.y, PI * 1.5),
        ] {
            arc(Point { x, y }, across, up, from, from + PI / 2.0, &mut path);
        }
        path.push(Segment::Close);
        self.shape(path, true, true);
    }

    pub fn regions(&mut self, all: &[[f64; 4]], brush: Option<Brush>) {
        let path = all.iter().flat_map(|area| closed(&corners(*area))).collect();
        let before = self.now.clone();
        self.now.brush = brush.unwrap_or(before.brush.clone());
        self.shape(path, true, false);
        self.now.brush = before.brush;
    }

    /// Fills an area with a brush as one of the ways says that pictures are put.
    pub fn block(&mut self, area: [f64; 4], how: u32) {
        let before = (self.now.brush.clone(), self.now.mixing);
        match how & PLAIN_PART {
            PUT_BRUSH => self.now.mixing = MIXED_PLAIN,
            0x42 => (self.now.brush, self.now.mixing) = (Brush::Solid(BLACK), MIXED_PLAIN),
            0xFF_0062 => (self.now.brush, self.now.mixing) = (Brush::Solid(WHITE), MIXED_PLAIN),
            0x55_0009 => (self.now.brush, self.now.mixing) = (Brush::Solid(WHITE), 7),
            0x5A_0049 => self.now.mixing = 7,
            0xA0_00C9 => self.now.mixing = 9,
            0xFA_0089 => self.now.mixing = 15,
            NOTHING => return,
            _ => self.lose(MIXING),
        }
        self.shape(closed(&corners(area)), true, false);
        (self.now.brush, self.now.mixing) = before;
    }

    pub fn cut_to(&mut self, areas: &[[f64; 4]], place: Matrix, is_new: bool) {
        let path: Vec<Segment> = areas.iter().flat_map(|area| closed(&corners(*area))).collect();
        self.cut(&path.iter().map(|part| part.map(|point| place.apply(point.x, point.y))).collect::<Vec<_>>(), is_new, false);
    }

    pub fn cut_anew(&mut self) {
        self.now.cuts.truncate(self.now.kept_cuts);
    }

    /// What is drawn from now on shows only inside this path of the page.
    fn cut(&mut self, path: &[Segment], is_new: bool, is_even: bool) {
        if is_new {
            self.cut_anew();
        }
        if self.now.cuts.len() >= DEEPEST {
            return self.lose(CUTS);
        }
        let rule = if is_even { " clip-rule=\"evenodd\"" } else { "" };
        // One without any place hides all.
        let words = format!("<path d=\"{}\"{rule}/>", if path.is_empty() { "M0 0Z".to_owned() } else { way(path) });
        let number = self.defined(words.clone(), |number| format!("<clipPath id=\"d{number}\">{words}</clipPath>\n"));
        if self.now.cuts.last() != Some(&number) {
            self.now.cuts.push(number);
        }
    }

    /// 1 what both have, 2 both together, 3 what one alone has, 4 what this one leaves, 5 only this one.
    pub fn cut_with(&mut self, path: Option<Vec<Segment>>, how: u32) {
        let is_even = path.is_none() && !self.now.is_winding;
        let path = path.unwrap_or_else(|| std::mem::take(&mut self.path));
        self.is_open = false;
        match how {
            1 | 5 => self.cut(&path, how == 5, is_even),
            4 => self.cut_around(path),
            _ if self.now.cuts.len() == self.now.kept_cuts => self.cut(&path, true, is_even),
            _ => {
                self.cut_anew();
                self.lose(CUTS);
            }
        }
    }

    /// Shows what lies outside of a path of the page.
    fn cut_around(&mut self, path: Vec<Segment>) {
        const FAR: f64 = 1e5;
        let around = closed(&corners([-FAR, -FAR, FAR, FAR]));
        self.cut(&[around, path].concat(), false, true);
    }

    pub fn cut_out(&mut self, area: [f64; 4]) {
        let place = self.place();
        self.cut_around(closed(&corners(area).map(|point| place.apply(point.x, point.y))));
    }

    pub fn keep_cuts(&mut self) {
        self.now.kept_cuts = self.now.cuts.len();
    }

    pub fn gradient(&mut self, [left, top, right, bottom]: [f64; 4], from: Tone, to: Tone, is_down: bool) {
        let [start, end] =
            [Point { x: left, y: top }, if is_down { Point { x: left, y: bottom } } else { Point { x: right, y: top } }]
                .map(|point| self.place().apply(point.x, point.y));
        let words = format!(
            " gradientUnits=\"userSpaceOnUse\" x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\"><stop offset=\"0\" stop-color=\"{}\"/>\
             <stop offset=\"1\" stop-color=\"{}\"/></linearGradient>\n",
            short(start.x),
            short(start.y),
            short(end.x),
            short(end.y),
            color(from),
            color(to)
        );
        let number = self.defined(words.clone(), |number| format!("<linearGradient id=\"d{number}\"{words}"));
        let place = self.place();
        let path = closed(&corners([left, top, right, bottom]).map(|point| place.apply(point.x, point.y)));
        self.put(format!("<path d=\"{}\" fill=\"url(#d{number})\"/>", way(&path)), Bounds::of_path(&path));
    }

    pub fn three_corners(&mut self, points: [Point; 3], tones: [Tone; 3]) {
        let tone = std::array::from_fn(|part| (tones.iter().map(|tone| u16::from(tone[part])).sum::<u16>() / 3) as u8);
        if tones.iter().any(|other| *other != tones[0]) {
            self.lose(THREE_CORNERS);
        }
        let before = std::mem::replace(&mut self.now.brush, Brush::Solid(tone));
        self.shape(closed(&points), true, false);
        self.now.brush = before;
    }

    /// Puts a picture between three corners of the drawing: the upper left, the upper right and the lower left one.
    pub fn picture(&mut self, picture: Picture, at: [Point; 3], how: How) {
        const DIFFERENCE: &str = " style=\"mix-blend-mode:difference\"";
        let place = self.place();
        let at = at.map(|point| place.apply(point.x, point.y));
        let (mut dots, how) = match (picture, how) {
            (Picture::Packed { kind, file }, _) => {
                let file = format!("data:image/{kind};base64,{}", base64(&file));
                return self.put_picture(&file, at, "");
            }
            (Picture::Dots(dots), How::Clear(share)) => {
                let words = if share < 1.0 { format!(" opacity=\"{}\"", short(share)) } else { String::new() };
                if let Some(file) = packed(&dots) {
                    self.put_picture(&file, at, &words);
                }
                return;
            }
            (Picture::Dots(dots), How::By(how)) => (dots, how & PLAIN_PART),
        };
        let is_held = |mask: &Mask, dots: &Dots, is_light: bool| {
            mask.is_light == is_light
                && mask.place == at
                && mask.cuts == self.now.cuts
                && (mask.dots.width, mask.dots.height) == (dots.width, dots.height)
        };
        let brush = match self.now.brush {
            Brush::Solid(tone) => tone,
            _ => BLACK,
        };
        let words = match how {
            PUT => "",
            0x33_0008 => {
                dots = dots.turned();
                ""
            }
            NOTHING => return,
            // Only where the mask made white the picture is seen as it is.
            AND if self.mask.as_ref().is_some_and(|mask| is_held(mask, &dots, true)) => {
                let mask = self.mask.take().map(|mask| mask.dots.all).unwrap_or_default();
                dots.all.iter_mut().zip(mask).for_each(|(dot, mask)| *dot = out_of_white(*dot, mask[0]));
                ""
            }
            // What the mask left black is filled now.
            OR | XOR if self.mask.as_ref().is_some_and(|mask| is_held(mask, &dots, false)) => {
                let mask = self.mask.take().map(|mask| mask.dots.all).unwrap_or_default();
                dots.all.iter_mut().zip(mask).for_each(|(dot, mask)| dot[3] = if mask[0] == 0 { 255 } else { 0 });
                ""
            }
            AND | OR if if how == AND { dots.is_mask() } else { dots.is_grey() } => {
                self.unmask();
                self.mask = Some(Mask { dots, is_light: how == OR, place: at, cuts: self.now.cuts.clone() });
                return;
            }
            AND => " style=\"mix-blend-mode:multiply\"",
            OR => " style=\"mix-blend-mode:screen\"",
            XOR => DIFFERENCE,
            // The brush paints where the picture is black, or where it is white.
            0xB8_074A | 0xE2_0746 => {
                let painted = if how == 0xB8_074A { 0 } else { 255 };
                dots.all.iter_mut().for_each(|dot| *dot = [brush[0], brush[1], brush[2], dot[0].abs_diff(255 - painted)]);
                ""
            }
            _ => {
                self.lose(MIXING);
                ""
            }
        };
        if let Some(file) = packed(&dots) {
            self.put_picture(&file, at, words);
        }
    }

    fn put_picture(&mut self, file: &str, at: [Point; 3], words: &str) {
        self.unmask();
        self.put_file(file, at, words, self.now.cuts.clone());
    }

    fn put_file(&mut self, file: &str, [from, across, down]: [Point; 3], words: &str, cuts: Vec<usize>) {
        let matrix = Matrix([across.x - from.x, across.y - from.y, down.x - from.x, down.y - from.y, from.x, from.y]);
        let words = format!(
            "<image width=\"1\" height=\"1\" preserveAspectRatio=\"none\" transform=\"{}\"{words} href=\"{file}\"/>",
            told(matrix)
        );
        self.put_with(words, Bounds::of_square(matrix), cuts);
    }

    /// The mask was meant for itself: it makes darker or lighter what lies there.
    pub fn unmask(&mut self) {
        let Some(Mask { mut dots, is_light, place, cuts }) = self.mask.take() else { return };
        dots.all.iter_mut().for_each(|dot| *dot = if is_light { [255, 255, 255, dot[0]] } else { [0, 0, 0, 255 - dot[0]] });
        if let Some(file) = packed(&dots) {
            self.put_file(&file, place, "", cuts);
        }
    }

    /// The drawing with a page of so many millimetres.
    pub fn whole(mut self, [wide, high]: [f64; 2]) -> Result<(String, Vec<String>)> {
        self.end_line();
        self.unmask();
        if self.all.is_empty() {
            return Err(Error::Lacks("drawing"));
        }
        let (wide, high) = (short(wide), short(high));
        let mut out = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{wide}mm\" height=\"{high}mm\" viewBox=\"0 0 {wide} {high}\" \
             fill=\"none\">\n<defs>\n{}</defs>\n",
            self.defs
        );
        let mut inside: Vec<usize> = Vec::new();
        let ends = [Put { cuts: Vec::new(), words: String::new() }];
        for Put { cuts, words } in self.all.iter().chain(&ends) {
            let same = inside.iter().zip(cuts).take_while(|(one, other)| one == other).count();
            out += &"</g>\n".repeat(inside.len() - same);
            inside.truncate(same);
            for cut in &cuts[same..] {
                _ = writeln!(out, "<g clip-path=\"url(#d{cut})\">");
                inside.push(*cut);
            }
            out += words;
            out.push('\n');
        }
        out += "</svg>\n";
        let losses = self.losses.iter().map(|&loss| loss.to_owned()).collect();
        Ok((out, losses))
    }
}

/// How a picture is put on what lies there.
#[derive(Clone, Copy)]
pub enum How {
    /// By a number that says how its bits are mixed.
    By(u32),
    /// As solid as its dots say, and all of it as solid as this share.
    Clear(f64),
}

const PLAIN_PART: u32 = 0xFF_FFFF;
pub const PUT: u32 = 0xCC_0020;
pub const PUT_BRUSH: u32 = 0xF0_0021;
const NOTHING: u32 = 0xAA_0029;
const AND: u32 = 0x88_00C6;
const OR: u32 = 0xEE_0086;
const XOR: u32 = 0x66_0046;

/// Whether the way needs a picture at all.
pub fn needs_a_picture(how: u32) -> bool {
    let table = how >> 16 & 0xFF;
    // Of eight cases, those with the picture differ from those without it.
    (table >> 2 & 0x33) != (table & 0x33)
}

/// A dot that was mixed with white as far as it can be seen through, as it was before.
fn out_of_white([red, green, blue, _]: [u8; 4], solid: u8) -> [u8; 4] {
    let own = |part: u8| match u32::from(solid) {
        0 => part,
        solid => 255 - (u32::from(255 - part) * 255 / solid).min(255) as u8,
    };
    [own(red), own(green), own(blue), solid]
}

fn packed(dots: &Dots) -> Option<String> {
    let step = if dots.is_clear_somewhere() { 4 } else { 3 };
    let plain: Vec<u8> = dots.all.iter().flat_map(|dot| dot[..step].iter().copied()).collect();
    Some(format!("data:image/png;base64,{}", base64(&png_of(dots.width, step, &plain, 96.0)?)))
}

fn halves([left, top, right, bottom]: [f64; 4]) -> (Point, Point, Point) {
    (
        Point { x: (left + right) / 2.0, y: (top + bottom) / 2.0 },
        Point { x: (right - left).abs() / 2.0, y: 0.0 },
        Point { x: 0.0, y: (bottom - top).abs() / 2.0 },
    )
}
