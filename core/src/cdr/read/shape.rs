//! The paths of rectangles, ellipses, polygons and curves, in the units of their object.

use std::f64::consts::{FRAC_PI_2, PI};

use crate::cdr::read::tree::{f64_at, i32_at, u32_at};
use crate::matrix::{Bounds, Matrix};
use crate::vector::{Point, Segment};

/// How far the handles of a quarter of a circle reach, in parts of its radius.
const HANDLE: f64 = 0.552_284_75;

fn at(x: f64, y: f64) -> Point {
    Point { x, y }
}

fn finite(value: f64) -> Option<f64> {
    (value.is_finite() && value.abs() < 1e12).then_some(value)
}

/// What a square of side 1 from the origin becomes.
pub fn square(matrix: Matrix) -> Vec<Segment> {
    let [a, b, c, d] = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].map(|(x, y)| matrix.apply(x, y));
    vec![Segment::Move(a), Segment::Line(b), Segment::Line(c), Segment::Line(d), Segment::Close]
}

/// How a corner is cut.
#[derive(Clone, Copy, PartialEq)]
enum Corner {
    Round,
    Hollow,
    Straight,
}

/// Its sides, then its four corners.
pub fn rectangle(bytes: &[u8], version: u32) -> Option<Vec<Segment>> {
    if version < 1500 {
        let side = |index: usize| i32_at(bytes, 4 * index).map(f64::from);
        let (width, height) = (side(0)?, side(1)?);
        let last = side(2).unwrap_or(0.0);
        let radius = |index: usize| if version < 900 { last } else { side(index).unwrap_or(0.0) };
        let most = width.abs().min(height.abs()) / 2.0;
        let corner = |radius: f64| (radius.abs().min(most), radius.abs().min(most), Corner::Round);
        return Some(cornered(width, height, [radius(5), radius(4), radius(3), last].map(corner)));
    }
    let number = |at: usize| f64_at(bytes, at);
    let (width, height) = (finite(number(0)?)?, finite(number(8)?)?);
    let (across, up) = (number(16)?.abs(), number(24)?.abs());
    let (across, up) = (if across > 0.0 { across } else { 1.0 }, if up > 0.0 { up } else { 1.0 });
    // Radii are parts of half of the shorter side, or lengths.
    let whole = if bytes.get(32) == Some(&0) { (width.abs() * across).min(height.abs() * up) / 2.0 } else { 1.0 };
    let corner = |place: usize| {
        let radius = number(place).and_then(finite).unwrap_or(0.0).abs() * whole;
        let kind = match bytes.get(place + 8) {
            Some(1) => Corner::Hollow,
            Some(2) => Corner::Straight,
            _ => Corner::Round,
        };
        ((radius / across).min(width.abs()), (radius / up).min(height.abs()), kind)
    };
    Some(cornered(width, height, [112, 88, 64, 40].map(corner)))
}

/// The corners: at the origin, above it, across from it, and beside it.
fn cornered(width: f64, height: f64, corners: [(f64, f64, Corner); 4]) -> Vec<Segment> {
    let places = [(0.0, 0.0), (0.0, height), (width, height), (width, 0.0)];
    let mut path = Vec::new();
    for index in 0..4 {
        let (x, y) = places[index];
        let (before, after) = (places[(index + 3) % 4], places[(index + 1) % 4]);
        let (across, up, kind) = corners[index];
        // How far the cut goes along each of the two sides.
        let toward = |(to_x, to_y): (f64, f64)| {
            let (dx, dy) = (to_x - x, to_y - y);
            at(x + across * if dx == 0.0 { 0.0 } else { dx.signum() }, y + up * if dy == 0.0 { 0.0 } else { dy.signum() })
        };
        let (from, to) = (toward(before), toward(after));
        let step = |point: Point| if index == 0 { Segment::Move(point) } else { Segment::Line(point) };
        path.push(step(from));
        if across <= 0.0 || up <= 0.0 {
            continue;
        }
        let middle = if kind == Corner::Hollow { at(from.x + to.x - x, from.y + to.y - y) } else { at(x, y) };
        let handle = |end: Point| at(end.x + (middle.x - end.x) * HANDLE, end.y + (middle.y - end.y) * HANDLE);
        path.push(if kind == Corner::Straight { Segment::Line(to) } else { Segment::Curve(handle(from), handle(to), to) });
    }
    path.push(Segment::Close);
    path
}

/// Its box, two angles in millionths of a degree, and whether a part of it is a slice.
pub fn ellipse(bytes: &[u8], matrix: Matrix, told: Option<Bounds>) -> Option<Vec<Segment>> {
    const WHOLE: f64 = 360.0;
    let number = |index: usize| i32_at(bytes, 4 * index).map(f64::from);
    let (across, up) = (number(0)? / 2.0, number(1)? / 2.0);
    let (from, to) = (number(2)? / 1e6, number(3)? / 1e6);
    let is_slice = u32_at(bytes, 16).unwrap_or(0) != 0;
    if (to - from).rem_euclid(WHOLE) == 0.0 {
        return Some(arc((across, up), 0.0, 2.0 * PI, None));
    }
    let (start, turn) = (from.to_radians(), (to - from).rem_euclid(WHOLE).to_radians());
    let part = |sign: f64| arc((across, up), sign * start, sign * turn, Some(is_slice));
    // The box of the object tells which way round the angles run.
    let miss = |path: &[Segment]| {
        let on_page: Vec<_> = path.iter().map(|segment| segment.map(|point| matrix.apply(point.x, point.y))).collect();
        let (Some(own), Some(told)) = (Bounds::of_path(&on_page), told) else { return 0.0 };
        (own.left - told.left).abs()
            + (own.right - told.right).abs()
            + (own.top - told.top).abs()
            + (own.bottom - told.bottom).abs()
    };
    let (one, other) = (part(if up < 0.0 { -1.0 } else { 1.0 }), part(if up < 0.0 { 1.0 } else { -1.0 }));
    Some(if miss(&other) + 1e-3 < miss(&one) { other } else { one })
}

/// From an angle on, around the middle of the box. `None` for a whole one, else whether it goes through the middle.
fn arc((across, up): (f64, f64), start: f64, turn: f64, slice: Option<bool>) -> Vec<Segment> {
    let on = |angle: f64| at(across + across.abs() * angle.cos(), up + up.abs() * angle.sin());
    let steps = (turn.abs() / FRAC_PI_2).ceil().max(1.0);
    let step = turn / steps;
    let reach = 4.0 / 3.0 * (step / 4.0).tan();
    let mut path = vec![Segment::Move(on(start))];
    for index in 0..steps as usize {
        let (from, to) = (start + step * index as f64, start + step * (index + 1) as f64);
        let handle = |angle: f64, reach: f64| {
            let point = on(angle);
            at(point.x - across.abs() * angle.sin() * reach, point.y + up.abs() * angle.cos() * reach)
        };
        path.push(Segment::Curve(handle(from, reach), handle(to, -reach), on(to)));
    }
    if slice == Some(true) {
        path.push(Segment::Line(at(across, up)));
    }
    if slice != Some(false) {
        path.push(Segment::Close);
    }
    path
}

/// How many nodes there are, where they lie, and what each one is.
pub fn curve(bytes: &[u8]) -> Option<Vec<Segment>> {
    const KIND: u8 = 0xc0;
    const LINE: u8 = 0x40;
    const CURVE: u8 = 0x80;
    const HANDLE: u8 = 0xc0;
    const CLOSED: u8 = 0x08;
    let count = u32_at(bytes, 0)? as usize;
    let kinds = bytes.get(4_usize.checked_add(count.checked_mul(8)?)?..)?.get(..count)?;
    let mut path = Vec::new();
    let (mut handles, mut is_open) = (Vec::new(), false);
    for (index, kind) in kinds.iter().enumerate() {
        let point = at(i32_at(bytes, 4 + 8 * index)?.into(), i32_at(bytes, 8 + 8 * index)?.into());
        match kind & KIND {
            HANDLE => {
                handles.push(point);
                continue;
            }
            LINE if is_open => path.push(Segment::Line(point)),
            CURVE if is_open => path.push(match handles[..] {
                [.., first, second] => Segment::Curve(first, second, point),
                _ => Segment::Line(point),
            }),
            _ => {
                path.push(Segment::Move(point));
                is_open = true;
                handles.clear();
                continue;
            }
        }
        handles.clear();
        if kind & CLOSED != 0 {
            path.push(Segment::Close);
            is_open = false;
        }
    }
    (!path.is_empty()).then_some(path)
}

/// One side of a star or a polygon, which goes around its middle.
pub fn polygon(bytes: &[u8], corners: &[u8]) -> Option<Vec<Segment>> {
    const MOST: u32 = 1000;
    let side = curve(bytes)?;
    let (count, next) = (u32_at(corners, 4)?, u32_at(corners, 8)?.max(1));
    if !(3..=MOST).contains(&count) || next >= count {
        return None;
    }
    let (wide, high) = (finite(f64_at(corners, 16)?)?, finite(f64_at(corners, 24)?)?);
    let middle = (f64::from(i32_at(corners, 32)?), f64::from(i32_at(corners, 36)?));
    let lies = Matrix([wide, 0.0, 0.0, high, middle.0, middle.1]);
    let (mut a, mut b) = (count, next);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let mut path = Vec::new();
    for ring in 0..a {
        for index in 0..count / a {
            let (sin, cos) = (2.0 * PI * f64::from(ring + index * next) / f64::from(count)).sin_cos();
            let turned = Matrix([cos, sin, -sin, cos, 0.0, 0.0]).then(lies);
            path.extend(side.iter().filter(|part| **part != Segment::Close).map(|part| match *part {
                Segment::Move(point) if index > 0 => Segment::Line(turned.apply(point.x, point.y)),
                part => part.map(|point| turned.apply(point.x, point.y)),
            }));
        }
        path.push(Segment::Close);
    }
    Some(path)
}

/// Whether a path has only corners along the axes, as a box has.
pub fn is_box(path: &[Segment]) -> bool {
    let mut last: Option<Point> = None;
    path.iter().filter(|part| matches!(part, Segment::Move(_))).count() == 1
        && path.iter().all(|part| match *part {
            Segment::Move(point) => {
                last = Some(point);
                true
            }
            Segment::Line(point) => {
                let from = last.replace(point);
                from.is_none_or(|from| (from.x - point.x).abs() <= 2.0 || (from.y - point.y).abs() <= 2.0)
            }
            Segment::Curve(..) => false,
            Segment::Close => true,
        })
        && path.iter().filter(|part| matches!(part, Segment::Line(_))).count() <= 4
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rectangle_with_one_round_corner() {
        let numbers = |values: &[f64]| values.iter().flat_map(|value| value.to_le_bytes()).collect::<Vec<_>>();
        let mut bytes = numbers(&[100.0, -40.0, 1.0, 1.0]);
        bytes.extend([0; 8]);
        bytes.extend(numbers(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]));
        let path = rectangle(&bytes, 2100).unwrap();
        let curves: Vec<_> = path.iter().filter(|part| matches!(part, Segment::Curve(..))).collect();
        assert_eq!(curves.len(), 1);
        assert!(path.contains(&Segment::Line(at(100.0, -20.0))));
        assert!(matches!(curves[0], Segment::Curve(_, _, end) if *end == at(80.0, 0.0)));
    }

    #[test]
    fn a_whole_ellipse_and_half_of_one() {
        let bytes = |numbers: [i32; 5]| numbers.into_iter().flat_map(i32::to_le_bytes).collect::<Vec<_>>();
        let whole = ellipse(&bytes([200, -100, 90_000_000, 90_000_000, 0]), Matrix::IDENTITY, None).unwrap();
        let bounds = Bounds::of_path(&whole).unwrap();
        assert!((bounds.left.abs() + (bounds.right - 200.0).abs() + (bounds.bottom + 100.0).abs() + bounds.top.abs()) < 1e-6);
        let upper = Bounds { left: 0.0, bottom: -50.0, right: 200.0, top: 0.0 };
        let half = ellipse(&bytes([200, -100, 0, 180_000_000, 0]), Matrix::IDENTITY, Some(upper)).unwrap();
        assert!((Bounds::of_path(&half).unwrap().bottom + 50.0).abs() < 1e-6);
        assert_ne!(half.last(), Some(&Segment::Close));
    }
}
