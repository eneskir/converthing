//! Areas that are filled, with a colour, a blend of two or a pattern of lines.

use super::curve::{arc, bent, spline, turned};
use super::tags::{Entity, Tag};
use crate::matrix::Bounds;
use crate::vector::{Point, Segment};

pub struct Hatch {
    pub edge: Vec<Segment>,
    pub fill: Fill,
}

pub enum Fill {
    Whole,
    /// Two colours as red, green and blue in one number, and the angle in radians.
    Blend([u32; 2], f64),
    Lines(Vec<Family>),
}

/// Lines side by side, all in one direction.
pub struct Family {
    pub path: Vec<Segment>,
    /// Lengths of dash and gap in turn; empty for whole lines.
    pub dashes: Vec<f64>,
}

/// The values of an entity one after the other.
struct Row<'a> {
    tags: &'a [Tag<'a>],
    at: usize,
}

impl Row<'_> {
    /// The next value of this code, when it stands before one of the others.
    fn next(&mut self, code: i32) -> Option<f64> {
        let tag = self.tags.get(self.at).filter(|tag| tag.code == code)?;
        self.at += 1;
        tag.number()
    }

    /// The same, wherever it stands.
    fn find(&mut self, code: i32) -> Option<f64> {
        let ahead = self.tags.get(self.at..)?.iter().position(|tag| tag.code == code)?;
        self.at += ahead + 1;
        self.tags[self.at - 1].number()
    }

    fn point(&mut self, code: i32) -> Option<Point> {
        Some(Point { x: self.find(code)?, y: self.find(code + 10)? })
    }

    /// A place whose two numbers have codes next to each other.
    fn pair(&mut self, code: i32) -> Option<Point> {
        Some(Point { x: self.find(code)?, y: self.find(code + 1)? })
    }

    fn count(&mut self, code: i32) -> usize {
        const MOST: f64 = 1e6;
        self.find(code).unwrap_or(0.0).clamp(0.0, MOST) as usize
    }
}

impl Hatch {
    /// Nothing when too many lines would be needed.
    pub fn read(entity: Entity) -> Option<(Self, bool)> {
        let start = entity.tags.iter().position(|tag| tag.code == 91)?;
        let mut row = Row { tags: entity.tags, at: start };
        let mut edge = Vec::new();
        for _ in 0..row.count(91) {
            edge.extend(border(&mut row).unwrap_or_default());
        }
        let around = Bounds::of_path(&edge)?;
        if entity.whole(450) == 1 {
            let colours: Vec<u32> = entity.numbers(421).into_iter().map(|told| told as u32).collect();
            let first = colours.first().copied().unwrap_or(0);
            let last = colours.last().copied().filter(|_| colours.len() > 1).unwrap_or(0x00FF_FFFF);
            return Some((Self { edge, fill: Fill::Blend([first, last], entity.or(460, 0.0)) }, true));
        }
        if entity.whole(70) == 1 {
            return Some((Self { edge, fill: Fill::Whole }, true));
        }
        let mut families = Vec::new();
        let mut left = 40_000;
        for _ in 0..row.count(78) {
            let (Some(angle), Some(base), Some(step)) = (row.find(53), row.pair(43), row.pair(45)) else { break };
            let dashes: Vec<f64> = (0..row.count(79)).map_while(|_| row.next(49)).collect();
            match lines(angle.to_radians(), base, step, &dashes, around, &mut left) {
                Some(family) => families.push(family),
                None => return Some((Self { edge, fill: Fill::Whole }, false)),
            }
        }
        Some((Self { edge, fill: Fill::Lines(families) }, true))
    }
}

/// One closed line around an area, or around a hole in it.
fn border(row: &mut Row) -> Option<Vec<Segment>> {
    const OF_POINTS: i64 = 2;
    let kind = row.find(92)? as i64;
    let mut path = Vec::new();
    if kind & OF_POINTS != 0 {
        let has_bulges = row.find(72)? != 0.0;
        row.find(73)?;
        let count = row.count(93);
        let mut all: Vec<(Point, f64)> = Vec::new();
        for _ in 0..count {
            let point = row.point(10)?;
            all.push((point, if has_bulges { row.next(42).unwrap_or(0.0) } else { 0.0 }));
        }
        let &(first, _) = all.first()?;
        path.push(Segment::Move(first));
        for (at, &(from, bulge)) in all.iter().enumerate() {
            let to = all.get(at + 1).map_or(first, |next| next.0);
            bent(from, to, bulge, &mut path);
        }
    } else {
        for _ in 0..row.count(93) {
            let piece = edge(row)?;
            append(&mut path, piece);
        }
    }
    path.push(Segment::Close);
    Some(path)
}

fn edge(row: &mut Row) -> Option<Vec<Segment>> {
    let mut path = Vec::new();
    match row.find(72)? as i64 {
        1 => {
            path.push(Segment::Move(row.point(10)?));
            path.push(Segment::Line(row.point(11)?));
        }
        kind @ (2 | 3) => {
            let center = row.point(10)?;
            let (across, up) = if kind == 2 {
                let radius = row.find(40)?;
                (Point { x: radius, y: 0.0 }, Point { x: 0.0, y: radius })
            } else {
                let across = row.point(11)?;
                let share = row.find(40)?;
                (across, Point { x: -across.y * share, y: across.x * share })
            };
            let (from, to) = turned(row.find(50)?, row.find(51)?);
            // One that runs to the right has its angles counted that way too.
            let way = if row.find(73).unwrap_or(1.0) == 0.0 { -1.0 } else { 1.0 };
            arc(center, across, up, from * way, to * way, &mut path);
        }
        4 => {
            let degree = row.count(94);
            row.find(73)?;
            row.find(74)?;
            let (knots, points) = (row.count(95), row.count(96));
            let knots: Vec<f64> = (0..knots).map_while(|_| row.find(40)).collect();
            let mut all = Vec::new();
            for _ in 0..points {
                let point = row.point(10)?;
                let weight = row.next(42).unwrap_or(1.0);
                all.push([point.x * weight, point.y * weight, weight]);
            }
            path = spline(degree, &knots, &all);
        }
        _ => return None,
    }
    Some(path)
}

/// Goes on with a piece where the last one ended.
fn append(path: &mut Vec<Segment>, piece: Vec<Segment>) {
    let end = match path.last() {
        Some(Segment::Move(point) | Segment::Line(point) | Segment::Curve(.., point)) => *point,
        _ => {
            path.extend(piece);
            return;
        }
    };
    let mut piece = piece.into_iter();
    if let Some(Segment::Move(start)) = piece.next()
        && (start.x - end.x).hypot(start.y - end.y) > 1e-9
    {
        path.push(Segment::Line(start));
    }
    path.extend(piece);
}

/// Lines through all of `around`: the first one goes through `base`, the next ones lie `step` further each.
fn lines(angle: f64, base: Point, step: Point, dashes: &[f64], around: Bounds, left: &mut usize) -> Option<Family> {
    let (sin, cos) = angle.sin_cos();
    let along = |point: Point| point.x * cos + point.y * sin;
    let aside = |point: Point| point.y * cos - point.x * sin;
    let apart = aside(step);
    let Bounds { left: west, bottom, right, top } = around;
    let corners =
        [(west, bottom), (right, bottom), (right, top), (west, top)].map(|(x, y)| Point { x: x - base.x, y: y - base.y });
    let range = |of: &dyn Fn(Point) -> f64| {
        let all = corners.map(of);
        (all.into_iter().fold(f64::INFINITY, f64::min), all.into_iter().fold(f64::NEG_INFINITY, f64::max))
    };
    let ((near, far), (from, to)) = (range(&aside), range(&along));
    let (first, last) = if apart.abs() < 1e-12 { (0.0, 0.0) } else { (near / apart, far / apart) };
    let (first, last) = (first.min(last).ceil(), first.max(last).floor());
    if last < first {
        return Some(Family { path: Vec::new(), dashes: Vec::new() });
    }
    let (dashes, shift) = in_turn(dashes);
    let period: f64 = dashes.iter().sum();
    let count = (last - first) as usize + 1;
    let pieces = if period > 0.0 { ((to - from) / period).ceil() } else { 1.0 };
    if count > *left || pieces * count as f64 > 400_000.0 {
        return None;
    }
    *left -= count;
    let mut path = Vec::with_capacity(count * 2);
    for number in 0..count {
        let number = first + number as f64;
        let start = Point { x: base.x + step.x * number, y: base.y + step.y * number };
        let own = along(step) * number;
        let (mut from, to) = (from - own, to - own);
        if period > 0.0 {
            // The first dash begins where one begins that goes through the base.
            from = ((from - shift) / period).floor() * period + shift;
        }
        let at = |far: f64| Point { x: start.x + cos * far, y: start.y + sin * far };
        path.extend([Segment::Move(at(from)), Segment::Line(at(to))]);
    }
    Some(Family { path, dashes })
}

/// Lengths of dash and gap in turn, a dash first, and how far the first one lies from the beginning. In the file gaps are
/// below zero and dots are zero.
pub fn in_turn(told: &[f64]) -> (Vec<f64>, f64) {
    let whole: f64 = told.iter().map(|length| length.abs()).sum();
    if whole <= 0.0 || !told.iter().any(|length| *length < 0.0) || !told.iter().any(|length| *length >= 0.0) {
        return (Vec::new(), 0.0);
    }
    let front = told.iter().take_while(|length| **length < 0.0).count();
    let shift: f64 = told[..front].iter().map(|length| length.abs()).sum();
    let mut made: Vec<f64> = Vec::new();
    for &length in told[front..].iter().chain(&told[..front]) {
        let is_gap = length < 0.0;
        let length = if is_gap { -length } else { length.max(whole * 0.01) };
        if (made.len() % 2 == 1) == is_gap {
            made.push(length);
        } else if let Some(last) = made.last_mut() {
            *last += length;
        }
    }
    if made.len() % 2 == 1 {
        made.push(whole * 0.01);
    }
    (made, shift)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashes_and_gaps_come_in_turn() {
        assert_eq!(in_turn(&[2.0, -1.0]), (vec![2.0, 1.0], 0.0));
        assert_eq!(in_turn(&[-1.0, 2.0]), (vec![2.0, 1.0], 1.0));
        assert_eq!(in_turn(&[0.0, -9.0, 1.0, -1.0]), (vec![0.11, 9.0, 1.0, 1.0], 0.0));
        assert_eq!(in_turn(&[]), (vec![], 0.0));
        assert_eq!(in_turn(&[3.0]), (vec![], 0.0));
    }

    #[test]
    fn lines_go_through_the_whole_area() {
        let around = Bounds { left: 0.0, bottom: 0.0, right: 10.0, top: 10.0 };
        let mut left = 1000;
        let family = lines(0.0, Point { x: 0.0, y: 0.5 }, Point { x: 0.0, y: 2.0 }, &[], around, &mut left).unwrap();
        let rows: Vec<f64> =
            family.path.iter().filter_map(|step| if let Segment::Move(at) = step { Some(at.y) } else { None }).collect();
        assert_eq!(rows, [0.5, 2.5, 4.5, 6.5, 8.5]);
        assert!(lines(0.0, Point { x: 0.0, y: 0.0 }, Point { x: 0.0, y: 1e-5 }, &[], around, &mut left).is_none());
    }
}
