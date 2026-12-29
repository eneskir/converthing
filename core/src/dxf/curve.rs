//! The curves of a DXF file as Bézier curves.

use std::f64::consts::{FRAC_PI_2, TAU};

use crate::matrix::Matrix;
use crate::vector::{Point, Segment};

/// Part of an ellipse around `center`: `across` and `up` are its half axes, the angles are in radians and run from the first
/// to the second, once around at most. It goes on from the last point when there is one.
pub fn arc(center: Point, across: Point, up: Point, from: f64, to: f64, path: &mut Vec<Segment>) {
    let to = from + (to - from).clamp(-TAU, TAU);
    let steps = ((to - from).abs() / FRAC_PI_2 - 1e-9).ceil().max(1.0);
    let step = (to - from) / steps;
    let reach = 4.0 / 3.0 * (step / 4.0).tan();
    let at = |x: f64, y: f64| Point { x: center.x + across.x * x + up.x * y, y: center.y + across.y * x + up.y * y };
    let (sin, cos) = from.sin_cos();
    path.push(if path.is_empty() { Segment::Move(at(cos, sin)) } else { Segment::Line(at(cos, sin)) });
    for count in 0..steps as usize {
        let (sin, cos) = (from + step * count as f64).sin_cos();
        let (next_sin, next_cos) = (from + step * (count + 1) as f64).sin_cos();
        path.push(Segment::Curve(
            at(cos - reach * sin, sin + reach * cos),
            at(next_cos + reach * next_sin, next_sin - reach * next_cos),
            at(next_cos, next_sin),
        ));
    }
}

/// Angles in degrees as an arc has them, which always runs to the left.
pub fn turned(from: f64, to: f64) -> (f64, f64) {
    let (from, to) = (from.to_radians(), to.to_radians());
    (from, from + if (to - from - TAU).abs() < 1e-9 { TAU } else { within_a_turn(to - from) })
}

/// The same angle, above zero and once around at most.
pub fn within_a_turn(angle: f64) -> f64 {
    let angle = angle.rem_euclid(TAU);
    if angle < 1e-9 { TAU } else { angle }
}

/// From one point to the next, bent by `bulge`: the tangent of a quarter of the angle, to the left when it is above zero.
pub fn bent(from: Point, to: Point, bulge: f64, path: &mut Vec<Segment>) {
    let (x, y) = (to.x - from.x, to.y - from.y);
    if bulge.abs() < 1e-9 || x.hypot(y) < 1e-12 {
        path.push(Segment::Line(to));
        return;
    }
    // From the middle of the straight way to the centre.
    let aside = (1.0 - bulge * bulge) / (4.0 * bulge);
    let center = Point { x: (from.x + to.x) / 2.0 - y * aside, y: (from.y + to.y) / 2.0 + x * aside };
    let radius = (from.x - center.x).hypot(from.y - center.y);
    let first = (from.y - center.y).atan2(from.x - center.x);
    let angle = 4.0 * bulge.atan();
    let mut part = vec![Segment::Move(from)];
    arc(center, Point { x: radius, y: 0.0 }, Point { x: 0.0, y: radius }, first, first + angle, &mut part);
    // Without the step to its own beginning, and with an end that is exactly where the next one begins.
    if let Some(Segment::Curve(.., end)) = part.last_mut() {
        *end = to;
    }
    path.extend(part.drain(2..));
}

/// A spline. The points come with their weight, by which their place is multiplied already.
pub fn spline(degree: usize, knots: &[f64], points: &[[f64; 3]]) -> Vec<Segment> {
    let count = points.len();
    if degree == 0 || count <= degree || knots.len() < count + degree + 1 || knots.windows(2).any(|pair| pair[1] < pair[0]) {
        return through(&points.iter().map(|point| flat(*point)).collect::<Vec<_>>());
    }
    let slopes: Vec<[f64; 3]> = (0..count - 1)
        .map(|at| {
            let room = knots[at + degree + 1] - knots[at + 1];
            let share = if room > 0.0 { degree as f64 / room } else { 0.0 };
            std::array::from_fn(|i| (points[at + 1][i] - points[at][i]) * share)
        })
        .collect();
    let is_even = points.iter().all(|point| (point[2] - points[0][2]).abs() < 1e-12);
    // Such a part is a Bézier curve itself; others come near it in pieces.
    let pieces = if is_even && degree <= 3 { 1 } else { 6 };
    let mut path = Vec::new();
    for span in degree..count {
        let (from, to) = (knots[span], knots[span + 1]);
        if to - from <= 1e-12 * (knots[count] - knots[degree]).abs() {
            continue;
        }
        let at = |place: f64| {
            let whole = inside(degree, knots, points, span, place);
            let slope = inside(degree - 1, &knots[1..], &slopes, span - 1, place);
            let point = flat(whole);
            let weight = if whole[2].abs() < 1e-12 { 1.0 } else { whole[2] };
            (point, Point { x: (slope[0] - slope[2] * point.x) / weight, y: (slope[1] - slope[2] * point.y) / weight })
        };
        let step = (to - from) / f64::from(pieces);
        for piece in 0..pieces {
            let (start, leaves) = at(from + step * f64::from(piece));
            let (end, comes) = at(from + step * f64::from(piece + 1));
            if path.is_empty() {
                path.push(Segment::Move(start));
            }
            path.push(if degree == 1 {
                Segment::Line(end)
            } else {
                let third = step / 3.0;
                Segment::Curve(
                    Point { x: start.x + leaves.x * third, y: start.y + leaves.y * third },
                    Point { x: end.x - comes.x * third, y: end.y - comes.y * third },
                    end,
                )
            });
        }
    }
    path
}

fn flat([x, y, weight]: [f64; 3]) -> Point {
    let weight = if weight.abs() < 1e-12 { 1.0 } else { weight };
    Point { x: x / weight, y: y / weight }
}

/// The value of a spline at a place between two of its knots, as de Boor found it.
fn inside(degree: usize, knots: &[f64], points: &[[f64; 3]], span: usize, place: f64) -> [f64; 3] {
    let mut held: Vec<[f64; 3]> = (0..=degree).map(|at| points[span + at - degree]).collect();
    for round in 1..=degree {
        for at in (round..=degree).rev() {
            let low = knots[span + at - degree];
            let room = knots[span + 1 + at - round] - low;
            let share = if room > 0.0 { (place - low) / room } else { 0.0 };
            held[at] = std::array::from_fn(|i| held[at - 1][i] * (1.0 - share) + held[at][i] * share);
        }
    }
    held[degree]
}

/// A soft line through all the points.
pub fn through(points: &[Point]) -> Vec<Segment> {
    let Some(&first) = points.first() else { return Vec::new() };
    let is_closed = points.len() > 3 && points.last().is_some_and(|last| (last.x - first.x).hypot(last.y - first.y) < 1e-9);
    let at = |place: isize| {
        let count = points.len() as isize;
        let place = match place {
            place if is_closed => place.rem_euclid(count - 1),
            place => place.clamp(0, count - 1),
        };
        points[place as usize]
    };
    let mut path = vec![Segment::Move(first)];
    for place in 0..points.len() as isize - 1 {
        let [before, from, to, after] = [place - 1, place, place + 1, place + 2].map(at);
        let to = if is_closed && place + 2 == points.len() as isize { first } else { to };
        path.push(Segment::Curve(
            Point { x: from.x + (to.x - before.x) / 6.0, y: from.y + (to.y - before.y) / 6.0 },
            Point { x: to.x - (after.x - from.x) / 6.0, y: to.y - (after.y - from.y) / 6.0 },
            to,
        ));
    }
    path
}

pub fn placed(path: &[Segment], by: Matrix) -> Vec<Segment> {
    let at = |point: Point| by.apply(point.x, point.y);
    path.iter()
        .map(|segment| match *segment {
            Segment::Move(point) => Segment::Move(at(point)),
            Segment::Line(point) => Segment::Line(at(point)),
            Segment::Curve(first, second, point) => Segment::Curve(at(first), at(second), at(point)),
            Segment::Close => Segment::Close,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    /// The largest distance of a curve from a circle around the origin.
    fn off(path: &[Segment], radius: f64) -> f64 {
        let mut from = at(0.0, 0.0);
        let mut most: f64 = 0.0;
        for segment in path {
            match *segment {
                Segment::Move(point) => from = point,
                Segment::Curve(first, second, end) => {
                    for step in 0..=20 {
                        let (t, u) = (f64::from(step) / 20.0, 1.0 - f64::from(step) / 20.0);
                        let mix = |a: f64, b: f64, c: f64, d: f64| {
                            u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d
                        };
                        let point = at(mix(from.x, first.x, second.x, end.x), mix(from.y, first.y, second.y, end.y));
                        most = most.max((point.x.hypot(point.y) - radius).abs());
                    }
                    from = end;
                }
                _ => panic!("not a curve"),
            }
        }
        most
    }

    #[test]
    fn no_angle_is_too_large() {
        for (from, to, angle) in
            [(0.0, 90.0, 90.0), (350.0, 10.0, 20.0), (30.0, 30.0, 360.0), (0.0, 360.0, 360.0), (-90.0, 810.0, 180.0)]
        {
            let (begin, end) = turned(from, to);
            assert!(
                (begin - f64::to_radians(from)).abs() < 1e-12 && ((end - begin).to_degrees() - angle).abs() < 1e-6,
                "{from} {to}"
            );
        }
        for (from, to) in [(0.0, 1e30), (1e30, 0.0), (-1e300, 1e300)] {
            let (begin, end) = turned(from, to);
            let mut path = Vec::new();
            arc(at(0.0, 0.0), at(10.0, 0.0), at(0.0, 10.0), begin, end, &mut path);
            arc(at(0.0, 0.0), at(10.0, 0.0), at(0.0, 10.0), from, to, &mut path);
            assert!(path.len() <= 10, "{}", path.len());
        }
    }

    #[test]
    fn a_bulge_of_one_is_half_a_circle_to_the_left() {
        let mut path = vec![Segment::Move(at(10.0, 0.0))];
        bent(at(10.0, 0.0), at(-10.0, 0.0), 1.0, &mut path);
        assert!(off(&path, 10.0) < 0.01);
        let Segment::Curve(.., top) = path[1] else { panic!() };
        assert!((top.y - 10.0).abs() < 1e-9 && path.len() == 3, "{path:?}");
    }

    #[test]
    fn a_weighted_spline_is_a_circle() {
        let half = 0.5_f64.sqrt();
        let round = [(1.0, 0.0, 1.0), (1.0, 1.0, half), (0.0, 1.0, 1.0), (-1.0, 1.0, half), (-1.0, 0.0, 1.0)];
        let points = round.map(|(x, y, weight)| [x * weight, y * weight, weight]);
        let path = spline(2, &[0.0, 0.0, 0.0, 1.0, 1.0, 2.0, 2.0, 2.0], &points);
        // The usual curve for a quarter of a circle is five times as far off.
        assert!(off(&path, 1.0) < 5e-5, "{}", off(&path, 1.0));
    }

    #[test]
    fn an_even_spline_of_one_part_is_its_own_curve() {
        let points = [[0.0, 0.0, 1.0], [1.0, 3.0, 1.0], [4.0, 3.0, 1.0], [5.0, 0.0, 1.0]];
        let path = spline(3, &[0.0, 0.0, 0.0, 0.0, 2.0, 2.0, 2.0, 2.0], &points);
        assert_eq!(path.len(), 2);
        let Segment::Curve(first, second, end) = path[1] else { panic!() };
        for (point, [x, y, _]) in [first, second, end].into_iter().zip(&points[1..]) {
            assert!((point.x - x).abs() < 1e-9 && (point.y - y).abs() < 1e-9, "{path:?}");
        }
    }
}
