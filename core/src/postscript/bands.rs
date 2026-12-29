//! Clips that a program cut into flat bands, one for each row of its own dots. A printer covers every dot that such a band
//! touches, a PDF shows next to nothing of it, so the bands become the shape that they were cut from.

use crate::matrix::Bounds;
use crate::vector::{Point, Segment};

/// The shape behind the bands, or nothing if the path is something else.
pub fn joined(path: &[Segment]) -> Option<Vec<Segment>> {
    /// A drawing of a few lines is meant as it is.
    const FEWEST: usize = 8;
    let mut bands = Vec::new();
    for part in path.split_inclusive(|segment| matches!(segment, Segment::Close)).flat_map(parts) {
        bands.push(band(part)?);
    }
    bands.retain(|band| band.right > band.left);
    let flat = bands.iter().filter(|band| band.top == band.bottom).count();
    if flat < FEWEST || flat * 4 < bands.len() {
        return None;
    }
    bands.sort_by(|one, other| one.bottom.total_cmp(&other.bottom).then(one.left.total_cmp(&other.left)));
    let mut rows: Vec<Vec<Bounds>> = Vec::new();
    for band in bands {
        match rows.last_mut() {
            Some(row) if row[0].bottom == band.bottom => row.push(band),
            _ => rows.push(vec![band]),
        }
    }
    let gaps = rows.windows(2).map(|pair| pair[1][0].bottom - pair[0][0].top).filter(|gap| *gap > 0.0);
    let step = gaps.fold(f64::INFINITY, f64::min);
    if !step.is_finite() {
        return None;
    }
    let mut shapes: Vec<Shape> = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    for row in rows {
        let is_next = |shape: &Shape, band: &Bounds| {
            let last = shape.bands.last().expect("a shape begins with a band");
            band.bottom - last.top < step * 1.5 && band.left <= last.right && last.left <= band.right
        };
        // Where a shape parts or two become one, others begin.
        let is_same = open.len() == row.len() && open.iter().zip(&row).all(|(&at, band)| is_next(&shapes[at], band));
        if is_same {
            open.iter().zip(row).for_each(|(&at, band)| shapes[at].bands.push(band));
        } else {
            open = (shapes.len()..shapes.len() + row.len()).collect();
            shapes.extend(row.into_iter().map(|band| Shape { bands: vec![band] }));
        }
    }
    Some(shapes.iter().flat_map(|shape| shape.path(step)).collect())
}

/// Bands above each other.
struct Shape {
    bands: Vec<Bounds>,
}

impl Shape {
    fn path(&self, step: f64) -> Vec<Segment> {
        // Each reaches to where the next one begins.
        let sides = |x: fn(&Bounds) -> f64| {
            let sides = self.bands.iter().map(move |band| {
                let ends =
                    if band.top > band.bottom { vec![band.bottom, band.top + step] } else { vec![band.bottom + step / 2.0] };
                ends.into_iter().map(move |y| Point { x: x(band), y })
            });
            sides.flatten().collect::<Vec<_>>()
        };
        let (left, right) = (sides(|band| band.left), sides(|band| band.right));
        let (first, last) = (self.bands[0], self.bands[self.bands.len() - 1]);
        let below = [first.left, first.right].map(|x| Point { x, y: first.bottom });
        let above = [last.right, last.left].map(|x| Point { x, y: last.top + step });
        let corners = [below[1]].into_iter().chain(right).chain(above).chain(left.into_iter().rev());
        let lines = corners.map(Segment::Line);
        [Segment::Move(below[0])].into_iter().chain(lines).chain([Segment::Close]).collect()
    }
}

/// The parts of a path that begin with a move of their own.
fn parts(path: &[Segment]) -> Vec<&[Segment]> {
    let mut parts = Vec::new();
    let mut from = 0;
    for (at, segment) in path.iter().enumerate() {
        if at > from && matches!(segment, Segment::Move(_)) {
            parts.push(&path[from..at]);
            from = at;
        }
    }
    parts.push(&path[from..]);
    // A move that nothing follows draws nothing.
    parts.retain(|part| part.iter().any(|segment| matches!(segment, Segment::Line(_) | Segment::Curve(..))));
    parts
}

/// The upright box that a part of a path is.
fn band(part: &[Segment]) -> Option<Bounds> {
    let mut corners: Vec<Point> = Vec::with_capacity(5);
    for segment in part {
        match *segment {
            Segment::Move(at) | Segment::Line(at) => corners.push(at),
            Segment::Curve(..) => return None,
            Segment::Close => {}
        }
    }
    if corners.len() > 5 || corners.len() == 5 && corners[4] != corners[0] {
        return None;
    }
    let is_level = corners.windows(2).all(|pair| pair[0].x == pair[1].x || pair[0].y == pair[1].y);
    let side = |of: fn(&Point) -> f64, least: bool| {
        corners
            .iter()
            .map(of)
            .fold(if least { f64::INFINITY } else { f64::NEG_INFINITY }, if least { f64::min } else { f64::max })
    };
    let x = |at: &Point| at.x;
    let y = |at: &Point| at.y;
    is_level.then(|| Bounds { left: side(x, true), bottom: side(y, true), right: side(x, false), top: side(y, false) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(rows: &[(f64, f64, f64, f64)]) -> Vec<Segment> {
        let one = |&(left, right, bottom, top): &(f64, f64, f64, f64)| {
            let at = |x, y| Point { x, y };
            [
                Segment::Move(at(left, bottom)),
                Segment::Line(at(right, bottom)),
                Segment::Line(at(right, top)),
                Segment::Line(at(left, top)),
                Segment::Close,
            ]
        };
        rows.iter().flat_map(one).collect()
    }

    #[test]
    fn bands_become_the_shape_they_were_cut_from() {
        let rows: Vec<_> = (0..20).map(|row| (f64::from(row), 40.0 - f64::from(row), f64::from(row), f64::from(row))).collect();
        let shape = joined(&flat(&rows)).unwrap();
        assert_eq!(shape.iter().filter(|segment| matches!(segment, Segment::Move(_))).count(), 1);
        let holes: Vec<_> = (0..20)
            .flat_map(|row| {
                let y = f64::from(row);
                if (5..15).contains(&row) { vec![(0.0, 10.0, y, y), (30.0, 40.0, y, y)] } else { vec![(0.0, 40.0, y, y)] }
            })
            .collect();
        let shape = joined(&flat(&holes)).unwrap();
        assert_eq!(shape.iter().filter(|segment| matches!(segment, Segment::Move(_))).count(), 4);
    }

    #[test]
    fn other_shapes_stay() {
        assert!(joined(&flat(&[(0.0, 10.0, 0.0, 5.0), (0.0, 10.0, 6.0, 9.0)])).is_none());
        let slanted = [Segment::Move(Point { x: 0.0, y: 0.0 }), Segment::Line(Point { x: 5.0, y: 5.0 }), Segment::Close];
        assert!(joined(&slanted).is_none());
        assert!(joined(&[]).is_none());
    }
}
