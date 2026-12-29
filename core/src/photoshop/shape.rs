//! Shape layers as curves. How Photoshop puts their parts together and where it lays their outline is told in few words, so
//! curves are only taken where they look like the dots that it drew of them.

use crate::matrix::Matrix;
use crate::raster::{Canvas, Space, one_way_round};
use crate::vector::{
    Cap, Clip, Color, Fill, FillRule, Gradient, GradientKind, Image, Item, Join, Mix, Name, Paint, Pixels, Segment, Shape, Stop,
    Stroke,
};

use super::colour::{self, Lie};
use super::compose::placed;
use super::cursor::Cursor;
use super::descriptor::{Object, Value};
use super::drawing::{Colours, Paper};
use super::sheet::Stuff;
use super::{Layer, Photo, Place, What};

/// What a layer is drawn with.
pub struct Drawing<'s, 'a> {
    pub photo: &'s Photo<'a>,
    pub colours: &'s Colours,
    pub paper: Paper,
    pub mix: Mix,
    pub name: Name,
}

/// How a colour changes on the way to the page.
type Change<'s> = &'s dyn Fn(&mut [f32]);

/// An outline in dots.
struct Line<'a> {
    paint: Object<'a>,
    width: f64,
    side: Side,
    cap: Cap,
    join: Join,
    miter_limit: f64,
    dashes: Vec<f64>,
}

#[derive(Clone, Copy, PartialEq)]
enum Side {
    Inside,
    Middle,
    Outside,
}

impl<'a> Line<'a> {
    /// Nothing if the outline of the layer is not drawn. The second part tells whether its area is.
    fn read(layer: &Layer<'a>) -> (Option<Self>, bool) {
        let read = |body| {
            let mut from = Cursor::new(body);
            from.take(4)?;
            Object::read(&mut from)
        };
        let Some(object) = layer.tag(b"vstk").and_then(read) else { return (None, true) };
        let is_filled = object.is("fillEnabled") != Some(false);
        if object.is("strokeEnabled") != Some(true) {
            return (None, is_filled);
        }
        let word = |name| object.word(name).unwrap_or_default();
        let width = match object.get("strokeStyleLineWidth") {
            Some(Value::Length([b'#', b'P', b'n', b't'], width)) => {
                width * object.number("strokeStyleResolution").unwrap_or(72.0) / 72.0
            }
            Some(Value::Length(_, width) | Value::Number(width)) => *width,
            _ => 1.0,
        };
        let dashes = object.list("strokeStyleLineDashSet").iter().filter_map(|dash| match dash {
            Value::Number(times) | Value::Length(_, times) => Some(times * width),
            _ => None,
        });
        let line = Self {
            paint: object.object("strokeStyleContent").cloned().unwrap_or_default(),
            width,
            side: match word("strokeStyleLineAlignment") {
                "strokeStyleAlignInside" => Side::Inside,
                "strokeStyleAlignOutside" => Side::Outside,
                _ => Side::Middle,
            },
            cap: match word("strokeStyleLineCapType") {
                "strokeStyleRoundCap" => Cap::Round,
                "strokeStyleSquareCap" => Cap::Square,
                _ => Cap::Butt,
            },
            join: match word("strokeStyleLineJoinType") {
                "strokeStyleRoundJoin" => Join::Round,
                "strokeStyleBevelJoin" => Join::Bevel,
                _ => Join::Miter,
            },
            miter_limit: object.number("strokeStyleMiterLimit").unwrap_or(100.0).max(1.0),
            dashes: dashes.collect(),
        };
        (Some(line), is_filled)
    }
}

impl Drawing<'_, '_> {
    /// The objects that look like these dots of the layer, or nothing.
    pub fn curves(&self, layer: &Layer, stuff: &Stuff, change: Change) -> Option<Vec<Item>> {
        let What::Fill(object) = &layer.what else { return None };
        let (line, is_filled) = Line::read(layer);
        let whole = self.photo.place();
        let Some(outline) = &layer.outline else {
            // It fills the whole picture.
            let path = self.paper.square(whole);
            let is_whole = layer.place.is_empty() && layer.mask.is_none();
            return is_whole.then(|| self.items(&path, FillRule::EvenOdd, Some((object, whole)), None, change)).flatten();
        };
        if outline.is_off || outline.is_inverted || outline.begins_full {
            return None;
        }
        let to_page = Matrix([whole.width() as f64, 0.0, 0.0, whole.height() as f64, 0.0, 0.0]).then(self.paper.matrix());
        let path: Vec<Segment> = outline.shapes().iter().flat_map(|(_, path)| placed(path, to_page)).collect();
        let look = Look::of(stuff, self)?;
        let stretch = self.photo.stretch(layer, object);
        let ways = [(Some(path.clone()), FillRule::EvenOdd), (one_way_round(&path), FillRule::NonZero)];
        ways.into_iter().find_map(|(path, rule)| {
            let path = path?;
            let fill = is_filled.then_some((object, stretch));
            let plain = self.items(&path, rule, fill, line.as_ref(), &|_| {})?;
            if look.is_like(&plain, self, false)? { self.items(&path, rule, fill, line.as_ref(), change) } else { None }
        })
    }

    /// Whether they look like these dots of the layer.
    /// Whether text looks like what Photoshop drew. Its letters may be a dot away, as programs fit small ones to the dots.
    pub fn is_text_like(&self, items: &[Item], stuff: &Stuff) -> bool {
        Look::of(stuff, self).and_then(|look| look.is_like(items, self, true)).unwrap_or(false)
    }

    fn items(
        &self,
        path: &[Segment],
        rule: FillRule,
        fill: Option<(&Object, Place)>,
        line: Option<&Line>,
        change: Change,
    ) -> Option<Vec<Item>> {
        let shape = |fill: Option<Fill>, stroke: Option<Stroke>| {
            Item::Shape(Shape { path: path.to_vec(), fill, stroke, mix: self.mix, name: Some(self.name.clone()) })
        };
        let fill = match fill {
            Some((object, place)) => Some(Fill { paint: self.paint(object, place, change)?, rule, overprint: false }),
            None => None,
        };
        let Some(line) = line else { return Some(vec![shape(fill, None)]) };
        // Both lie on each other then, and are half clear one by one.
        if self.mix != Mix::SOLID {
            return None;
        }
        let Paint::Color(color) = self.paint(&line.paint, Place::default(), change)? else { return None };
        let long = f64::midpoint(self.paper.step[0], self.paper.step[1]);
        let stroke = |times: f64| Stroke {
            color,
            width: line.width * times * long,
            cap: line.cap,
            join: line.join,
            miter_limit: line.miter_limit,
            dashes: line.dashes.iter().map(|dash| dash * long).collect(),
            dash_start: 0.0,
            overprint: false,
        };
        Some(match line.side {
            Side::Middle => vec![shape(fill, Some(stroke(1.0)))],
            Side::Outside if fill.is_some() => vec![shape(None, Some(stroke(2.0))), shape(fill, None)],
            Side::Outside => return None,
            Side::Inside => {
                let inside = Item::Clip(Clip {
                    path: path.to_vec(),
                    rule: FillRule::EvenOdd,
                    items: vec![shape(None, Some(stroke(2.0)))],
                });
                fill.map(|fill| shape(Some(fill), None)).into_iter().chain([inside]).collect()
            }
        })
    }

    fn paint(&self, object: &Object, place: Place, change: Change) -> Option<Paint> {
        let color = |mut dot: [f32; 4]| {
            change(&mut dot[..self.photo.hue.numbers()]);
            self.colours.color(&dot)
        };
        if object.object("Clr").is_some() {
            let (dot, _) = colour::shade(object, place, self.photo)?(0, 0);
            return Some(Paint::Color(color(dot)));
        }
        let ramp = colour::ramp(object, self.photo)?;
        let Lie { middle, direction: (right, up), length, kind } = colour::lie(object, place);
        let kind = match kind.as_str() {
            "Lnr" => GradientKind::Linear,
            "Rdl" => GradientKind::Round,
            _ => return None,
        };
        let matrix = self.paper.matrix();
        let at = |along: f64, across: f64| {
            let (x, y) = (along * right - across * up, along * up + across * right);
            matrix.apply(middle.0 + x * length, middle.1 - y * length)
        };
        let from = if kind == GradientKind::Linear { -0.5 } else { 0.0 };
        let (start, end, side) = (at(from, 0.0), at(0.5, 0.0), at(from, 0.5));
        let across = crate::vector::Point { x: side.x - start.x, y: side.y - start.y };
        // A drawing takes its colours at whole percents.
        let mut steps = Vec::new();
        for percent in 0..=100 {
            let (dot, solid) = ramp.color(percent as f32 / 100.0);
            if solid < 0.999 {
                return None;
            }
            steps.push(color(dot));
        }
        Some(Paint::Gradient(Gradient { kind, start, end, focus: None, across, stops: few(&steps) }))
    }
}

/// The colours that cannot be told from those beside them, taken away.
fn few(steps: &[Color]) -> Vec<Stop> {
    let numbers = |color: Color| match color {
        Color::Rgb([r, g, b]) => [r, g, b, 0.0],
        Color::Cmyk(inks) => inks,
        Color::Gray(light) => [light, 0.0, 0.0, 0.0],
    };
    let last = steps.len() - 1;
    let is_line = |from: usize, to: usize| {
        (from + 1..to).all(|at| {
            let part = (at - from) as f64 / (to - from) as f64;
            let between = numbers(steps[from].toward(steps[to], part));
            numbers(steps[at]).iter().zip(between).all(|(own, between)| (own - between).abs() < 0.75 / 255.0)
        })
    };
    let mut kept = vec![0];
    while let Some(&from) = kept.last().filter(|from| **from < last) {
        kept.push((from + 1..=last).rev().find(|to| is_line(from, *to)).unwrap_or(from + 1));
    }
    kept.into_iter().map(|at| Stop { at: at as f64 / last as f64, color: steps[at] }).collect()
}

/// What Photoshop drew, not larger than is needed to tell whether something else looks the same.
struct Look {
    place: Place,
    /// So many dots of the picture are one of these, across and down.
    share: usize,
    image: Image,
}

impl Look {
    fn of(stuff: &Stuff, drawing: &Drawing) -> Option<Self> {
        const ENOUGH: usize = 1 << 22;
        let place = stuff.place;
        let share = (1..).find(|share| place.width() / share * (place.height() / share) <= ENOUGH).unwrap_or(1);
        let small =
            Place { left: 0, top: 0, right: place.width().div_ceil(share) as i32, bottom: place.height().div_ceil(share) as i32 };
        let numbers = drawing.photo.hue.numbers();
        let image = drawing.colours.image(small, |_, (x, y), dot| {
            let mut sum = [0.0_f32; 5];
            for index in 0..share * share {
                let (right, down) = (x as usize * share + index % share, y as usize * share + index / share);
                if right >= place.width() || down >= place.height() {
                    continue;
                }
                let solid = stuff.cover[down * place.width() + right];
                let mut own = [0.0; 4];
                stuff.paint.dot(place.left + right as i32, place.top + down as i32, &mut own[..numbers]);
                sum[..4].iter_mut().zip(own).for_each(|(sum, own)| *sum += own * solid);
                sum[4] += solid;
            }
            if sum[4] > 0.0 {
                dot[..numbers].iter_mut().zip(sum).for_each(|(dot, part)| *dot = part / sum[4]);
                dot[numbers] = sum[4] / (share * share) as f32;
            }
        });
        Some(Self { place, share, image: image.ok()? })
    }

    fn is_like(&self, items: &[Item], drawing: &Drawing, is_loose: bool) -> Option<bool> {
        let back = drawing.paper.matrix().inverse()?;
        let small = 1.0 / self.share as f64;
        let move_ = Matrix([1.0, 0.0, 0.0, 1.0, -f64::from(self.place.left), -f64::from(self.place.top)]);
        let to_dots = back.then(move_).then(Matrix([small, 0.0, 0.0, small, 0.0, 0.0]));
        let space = if drawing.colours.is_ink() { Space::Cmyk } else { Space::Rgb };
        let mut canvas = Canvas::new(to_dots, (self.image.width, self.image.height), space)?;
        canvas.draw(items);
        let drawn = canvas.whole();
        let (own, other) = match (&self.image.pixels, &drawn.pixels) {
            (Pixels::Rgb(own), Pixels::Rgb(other)) | (Pixels::Cmyk(own), Pixels::Cmyk(other)) => (own, other),
            _ => return None,
        };
        let channels = if drawing.colours.is_ink() { 4 } else { 3 };
        let count = self.image.width as usize * self.image.height as usize;
        let solid = |image: &Image, at: usize| image.alpha.as_ref().map_or(255, |alpha| alpha[at]);
        let wide = self.image.width as usize;
        // Whether nothing of a dot that is solid here is there, not even beside it.
        let is_missing = |here: &Image, there: &Image, at: usize| {
            const EDGE: u8 = 160;
            const FAINT: u8 = 64;
            let (x, y) = (at % wide, at / wide);
            let rows = y.saturating_sub(1)..(y + 2).min(count / wide);
            solid(here, at) > EDGE
                && rows
                    .flat_map(|y| (x.saturating_sub(1)..(x + 2).min(wide)).map(move |x| y * wide + x))
                    .all(|at| solid(there, at) < FAINT)
        };
        let (mut seen, mut others, mut missing) = (0, 0, 0);
        for at in 0..count {
            const EDGE: u8 = 128;
            const COLOR: u8 = 24;
            let (first, second) = (solid(&self.image, at), solid(&drawn, at));
            let is_colored = first > EDGE && second > EDGE;
            let is_other = is_colored
                && own[at * channels..][..channels]
                    .iter()
                    .zip(&other[at * channels..])
                    .any(|(own, other)| own.abs_diff(*other) > COLOR);
            seen += usize::from(first > EDGE);
            let is_elsewhere = if is_loose {
                is_missing(&self.image, &drawn, at) || is_missing(&drawn, &self.image, at)
            } else {
                first.abs_diff(second) > EDGE
            };
            others += usize::from(is_elsewhere || is_other);
            missing += usize::from(is_loose && is_elsewhere);
        }
        // A few dots where lines meet are drawn another way by every program.
        // Of a large text that would let a whole comma go, so what is missing altogether has a limit of its own.
        const MISSING: usize = 16;
        Some(others <= 8 + seen / 200 && missing <= MISSING && (seen > 0 || !is_loose))
    }
}
