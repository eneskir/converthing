//! Writes outlines as Photoshop keeps them: knots with two handles, in parts of the picture.

use crate::matrix::Matrix;
use crate::raster::depends_on_rule;
use crate::vector::{Cap, FillRule, Join, Point, Segment, Stroke};

use super::super::outline::Way;
use super::values::{Object, Value};

#[derive(Clone, Copy)]
struct Knot {
    before: Point,
    at: Point,
    after: Point,
}

struct Part {
    knots: Vec<Knot>,
    is_closed: bool,
}

fn is_same(a: Point, b: Point) -> bool {
    const CLOSE: f64 = 1e-6;
    (a.x - b.x).abs() < CLOSE && (a.y - b.y).abs() < CLOSE
}

fn parts(path: &[Segment]) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();
    let mut start = None;
    for segment in path {
        let corner = |at: Point| Knot { before: at, at, after: at };
        match *segment {
            Segment::Move(to) => {
                parts.push(Part { knots: vec![corner(to)], is_closed: false });
                start = Some(to);
            }
            Segment::Close => {
                let Some(part) = parts.last_mut().filter(|part| !part.is_closed) else { continue };
                part.is_closed = true;
                // The last knot lies on the first one, which takes over its handle.
                if part.knots.len() > 1
                    && let (Some(first), Some(last)) = (part.knots.first().copied(), part.knots.last().copied())
                    && is_same(first.at, last.at)
                {
                    part.knots.pop();
                    part.knots[0].before = last.before;
                }
            }
            Segment::Line(to) | Segment::Curve(_, _, to) => {
                // What follows a closed part goes on from its start.
                if parts.last().is_none_or(|part| part.is_closed) {
                    let Some(start) = start else { continue };
                    parts.push(Part { knots: vec![corner(start)], is_closed: false });
                }
                let Some(part) = parts.last_mut() else { continue };
                let mut knot = corner(to);
                if let Segment::Curve(first, second, _) = *segment {
                    if let Some(last) = part.knots.last_mut() {
                        last.after = first;
                    }
                    knot.before = second;
                }
                part.knots.push(knot);
            }
        }
    }
    parts.retain(|part| part.knots.len() > 1);
    parts
}

/// Twice the area, with a sign that tells which way round it runs.
fn turn(part: &Part) -> f64 {
    let knots = &part.knots;
    let next = knots.iter().cycle().skip(1);
    knots.iter().zip(next).map(|(from, to)| from.at.x * to.at.y - to.at.x * from.at.y).sum()
}

/// What each part does to those before it, so that both ways to fill an outline show the same.
fn ways(path: &[Segment], rule: FillRule, parts: &mut [Part]) -> Vec<Way> {
    let first_of_one = |index: usize| if index == 0 { Way::Add } else { Way::Along };
    if rule == FillRule::EvenOdd || !depends_on_rule(path) {
        return (0..parts.len()).map(first_of_one).collect();
    }
    // What runs the other way than most is a hole, and holes come after everything they are cut from.
    let whole: f64 = parts.iter().map(turn).sum();
    let is_hole = |part: &Part| turn(part) * whole < 0.0;
    parts.sort_by_key(is_hole);
    parts.iter().map(|part| if is_hole(part) { Way::Subtract } else { Way::Add }).collect()
}

fn is_smooth(knot: &Knot) -> bool {
    const SAME: f64 = 1e-3;
    let before = (knot.at.x - knot.before.x, knot.at.y - knot.before.y);
    let after = (knot.after.x - knot.at.x, knot.after.y - knot.at.y);
    let (long, wide) = (before.0.hypot(before.1), after.0.hypot(after.1));
    long > 0.0
        && wide > 0.0
        && (before.0 * after.1 - before.1 * after.0).abs() < SAME * long * wide
        && before.0 * after.0 + before.1 * after.1 > 0.0
}

/// The body of a vector mask. `is_open` for a line that is not to be closed.
pub fn outline(path: &[Segment], rule: FillRule, is_open: bool, to_dots: Matrix, (width, height): (u32, u32)) -> Vec<u8> {
    const VERSION: u32 = 3;
    const FILL: u16 = 6;
    const BEGINS_EMPTY: u16 = 8;
    /// Of one record, its number included.
    const REST: usize = 24;
    let mut out = [VERSION, 0].into_iter().flat_map(u32::to_be_bytes).collect::<Vec<u8>>();
    for kind in [FILL, BEGINS_EMPTY] {
        out.extend(kind.to_be_bytes());
        out.extend([0; REST]);
    }
    let mut parts = parts(path);
    let ways = ways(path, rule, &mut parts);
    for (part, way) in parts.iter().zip(ways) {
        let is_closed = part.is_closed || !is_open;
        let number: i16 = match way {
            Way::Along => -1,
            Way::Either => 0,
            Way::Add => 1,
            Way::Subtract => 2,
            Way::Intersect => 3,
        };
        out.extend(if is_closed { 0_u16 } else { 3 }.to_be_bytes());
        out.extend((part.knots.len().min(usize::from(u16::MAX)) as u16).to_be_bytes());
        out.extend(number.to_be_bytes());
        out.extend(1_u16.to_be_bytes());
        out.extend([0; REST - 6]);
        for knot in part.knots.iter().take(usize::from(u16::MAX)) {
            let kind: u16 = if is_closed { 1 } else { 4 } + u16::from(!is_smooth(knot));
            out.extend(kind.to_be_bytes());
            for point in [knot.before, knot.at, knot.after] {
                const ONE: f64 = 16_777_216.0;
                let dot = to_dots.apply(point.x, point.y);
                for (at, all) in [(dot.y, height), (dot.x, width)] {
                    out.extend(((at / f64::from(all) * ONE).round() as i32).to_be_bytes());
                }
            }
        }
    }
    out.resize(out.len().next_multiple_of(4), 0);
    out
}

/// The body of `vstk`: how the outline of a shape is drawn, `paint` being its colour.
pub fn stroke(stroke: &Stroke, is_filled: bool, paint: Object, dots_an_inch: f64) -> Vec<u8> {
    let dashes = stroke.dashes.iter().map(|dash| Value::Length(b"#Nne", dash / stroke.width.max(1e-9))).collect();
    let points = |length: f64| Value::Length(b"#Pnt", length);
    let cap = match stroke.cap {
        Cap::Butt => "strokeStyleButtCap",
        Cap::Round => "strokeStyleRoundCap",
        Cap::Square => "strokeStyleSquareCap",
    };
    let join = match stroke.join {
        Join::Miter => "strokeStyleMiterJoin",
        Join::Round => "strokeStyleRoundJoin",
        Join::Bevel => "strokeStyleBevelJoin",
    };
    let described = Object::new(
        "strokeStyle",
        vec![
            ("strokeStyleVersion", Value::Whole(2)),
            ("strokeEnabled", Value::Is(true)),
            ("fillEnabled", Value::Is(is_filled)),
            ("strokeStyleLineWidth", points(stroke.width)),
            ("strokeStyleLineDashOffset", points(stroke.dash_start)),
            ("strokeStyleMiterLimit", Value::Number(stroke.miter_limit)),
            ("strokeStyleLineCapType", Value::Word("strokeStyleLineCapType", cap)),
            ("strokeStyleLineJoinType", Value::Word("strokeStyleLineJoinType", join)),
            ("strokeStyleLineAlignment", Value::Word("strokeStyleLineAlignment", "strokeStyleAlignCenter")),
            ("strokeStyleScaleLock", Value::Is(false)),
            ("strokeStyleStrokeAdjust", Value::Is(false)),
            ("strokeStyleLineDashSet", Value::List(dashes)),
            ("strokeStyleBlendMode", Value::Word("BlnM", "Nrml")),
            ("strokeStyleOpacity", Value::Length(b"#Prc", 100.0)),
            ("strokeStyleContent", Value::Object(paint)),
            ("strokeStyleResolution", Value::Number(dots_an_inch)),
        ],
    );
    described.whole()
}
