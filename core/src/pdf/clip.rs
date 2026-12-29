//! Areas that later objects show in.

use std::cell::OnceCell;
use std::rc::Rc;

use crate::matrix::Bounds;
use crate::raster::depends_on_rule;
use crate::vector::{FillRule, Point, Segment};

/// A path and the areas around it.
pub struct Clip {
    pub path: Vec<Segment>,
    pub rule: FillRule,
    pub bounds: Bounds,
    pub outer: Option<Rc<Clip>>,
    /// How many areas lie around it.
    pub depth: usize,
    shows_holes: OnceCell<bool>,
}

impl Clip {
    pub fn new(path: Vec<Segment>, rule: FillRule, outer: Option<Rc<Clip>>) -> Rc<Self> {
        // An empty path hides everything.
        let bounds = Bounds::of_path(&path).unwrap_or(Bounds::EMPTY);
        let depth = outer.as_ref().map_or(0, |outer| outer.depth + 1);
        Rc::new(Self { path, rule, bounds, outer, depth, shows_holes: OnceCell::new() })
    }

    /// Whether a frame in CorelDRAW, which goes by the other rule, hides parts that show here.
    pub fn shows_holes(&self) -> bool {
        *self.shows_holes.get_or_init(|| self.rule == FillRule::NonZero && depends_on_rule(&self.path))
    }
}

pub fn box_path(area: Bounds) -> Vec<Segment> {
    let Bounds { left, bottom, right, top } = area;
    let [first, rest @ ..] = [(left, bottom), (right, bottom), (right, top), (left, top)].map(|(x, y)| Point { x, y });
    let lines = rest.into_iter().map(Segment::Line);
    [Segment::Move(first)].into_iter().chain(lines).chain([Segment::Close]).collect()
}

/// Whether a path is one rectangle along the page's axes.
pub fn is_box(path: &[Segment]) -> bool {
    const SAME: f64 = 1e-6;
    let mut corners = Vec::new();
    for (index, segment) in path.iter().enumerate() {
        match segment {
            Segment::Move(point) if index == 0 => corners.push(*point),
            Segment::Line(point) => corners.push(*point),
            Segment::Close if index + 1 == path.len() => {}
            _ => return false,
        }
    }
    if corners.len() == 5 && corners[0] == corners[4] {
        corners.pop();
    }
    let along = |a: Point, b: Point| ((a.x - b.x).abs() < SAME, (a.y - b.y).abs() < SAME);
    corners.len() == 4
        && (0..4).all(|i| {
            let (here, next) = (along(corners[i], corners[(i + 1) % 4]), along(corners[(i + 1) % 4], corners[(i + 2) % 4]));
            (here.0 && next.1) || (here.1 && next.0)
        })
}

/// Whether the filled path covers a whole box. Programs round their numbers, so a hundredth of a point may stick out.
pub fn covers(path: &[Segment], rule: FillRule, area: Bounds) -> bool {
    const SLACK: f64 = 0.01;
    let grow = -SLACK.min((area.right - area.left).min(area.top - area.bottom) / 4.0);
    let area = area.grown(grow);
    let middle = Point { x: f64::midpoint(area.left, area.right), y: f64::midpoint(area.bottom, area.top) };
    let mut winding = 0;
    for [from, to] in sides(path) {
        if crosses(from, to, area) {
            return false;
        }
        // Counts the sides that pass a ray from the middle to the right.
        let is_right = || {
            let part = (middle.y - from.y) / (to.y - from.y);
            from.x + part * (to.x - from.x) > middle.x
        };
        if (from.y <= middle.y) != (to.y <= middle.y) && is_right() {
            winding += if to.y > from.y { 1 } else { -1 };
        }
    }
    match rule {
        FillRule::NonZero => winding != 0,
        FillRule::EvenOdd => winding % 2 != 0,
    }
}

/// The path as straight lines, every part closed.
fn sides(path: &[Segment]) -> Vec<[Point; 2]> {
    const STEPS: u32 = 16;
    let mut sides = Vec::new();
    let (mut start, mut from) = (Point { x: 0.0, y: 0.0 }, Point { x: 0.0, y: 0.0 });
    for segment in path {
        match *segment {
            Segment::Move(point) => {
                sides.push([from, start]);
                (start, from) = (point, point);
            }
            Segment::Line(point) => {
                sides.push([from, point]);
                from = point;
            }
            Segment::Curve(first, second, end) => {
                let begin = from;
                for step in 1..=STEPS {
                    let t = f64::from(step) / f64::from(STEPS);
                    let u = 1.0 - t;
                    let blend = |a: f64, b: f64, c: f64, d: f64| {
                        u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d
                    };
                    let point =
                        Point { x: blend(begin.x, first.x, second.x, end.x), y: blend(begin.y, first.y, second.y, end.y) };
                    sides.push([from, point]);
                    from = point;
                }
            }
            Segment::Close => {
                sides.push([from, start]);
                from = start;
            }
        }
    }
    sides.push([from, start]);
    sides
}

/// Whether any of a line lies inside a box: the part of it between the four sides is not empty.
fn crosses(from: Point, to: Point, area: Bounds) -> bool {
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    let (mut first, mut last) = (0.0_f64, 1.0_f64);
    let limits = [(-dx, from.x - area.left), (dx, area.right - from.x), (-dy, from.y - area.bottom), (dy, area.top - from.y)];
    for (speed, room) in limits {
        if speed == 0.0 {
            if room <= 0.0 {
                return false;
            }
        } else if speed < 0.0 {
            first = first.max(room / speed);
        } else {
            last = last.min(room / speed);
        }
    }
    first < last
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(left: f64, bottom: f64, right: f64, top: f64) -> Bounds {
        Bounds { left, bottom, right, top }
    }

    #[test]
    fn a_ring_covers_its_band_and_not_its_hole() {
        let whole = |rule| {
            let ring = [box_path(area(0.0, 0.0, 90.0, 90.0)), box_path(area(30.0, 30.0, 60.0, 60.0))].concat();
            move |part| covers(&ring, rule, part)
        };
        let ring = whole(FillRule::EvenOdd);
        assert!(ring(area(1.0, 1.0, 29.0, 89.0)));
        assert!(ring(area(0.0, 0.0, 30.0, 90.0)));
        assert!(!ring(area(35.0, 35.0, 50.0, 50.0)));
        assert!(!ring(area(20.0, 20.0, 40.0, 40.0)));
        assert!(!ring(area(80.0, 80.0, 95.0, 85.0)));
        assert!(whole(FillRule::NonZero)(area(35.0, 35.0, 50.0, 50.0)));
    }

    #[test]
    fn parts_on_each_other_depend_on_the_rule() {
        let two = |second| [box_path(area(0.0, 0.0, 9.0, 9.0)), box_path(second)].concat();
        assert!(depends_on_rule(&two(area(2.0, 2.0, 5.0, 5.0))));
        assert!(!depends_on_rule(&two(area(20.0, 2.0, 25.0, 5.0))));
        // The other way round, as a hole is drawn.
        assert!(!depends_on_rule(&two(area(5.0, 2.0, 2.0, 5.0))));
        let star = [(50.0, 90.0), (74.0, 15.0), (10.0, 62.0), (90.0, 62.0), (26.0, 15.0)].map(|(x, y)| Point { x, y });
        let star: Vec<_> = [Segment::Move(star[0])].into_iter().chain(star[1..].iter().copied().map(Segment::Line)).collect();
        assert!(depends_on_rule(&star));
    }

    #[test]
    fn a_box_and_what_only_looks_like_one() {
        let mut path = box_path(area(0.0, 0.0, 9.0, 9.0));
        assert!(is_box(&path));
        path[2] = Segment::Line(Point { x: 10.0, y: 9.0 });
        assert!(!is_box(&path));
    }
}
