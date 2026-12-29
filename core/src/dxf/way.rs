//! Lines as a cutting machine follows them: made of straight parts and arcs, and cut off where something hides them.

use crate::matrix::Bounds;
use crate::raster::{Polyline, polylines};
use crate::vector::{Point, Segment};

/// How far a line may lie from the one it stands for, in millimetres. No machine is as exact.
pub const EXACT: f64 = 0.01;
/// Points closer than this are one.
const SAME: f64 = 1e-3;

/// A part between two points, as a cubic curve.
#[derive(Clone, Copy, Debug)]
struct Piece {
    points: [Point; 4],
    is_straight: bool,
}

#[derive(Clone, Debug)]
pub struct Way {
    pieces: Vec<Piece>,
    pub is_closed: bool,
}

/// A way of straight parts and arcs. Each point has the bulge of what follows it.
#[derive(Clone, Debug)]
pub struct Bent {
    pub points: Vec<(Point, f64)>,
    pub is_closed: bool,
    /// The centre and radius when it is a whole circle.
    pub circle: Option<(Point, f64)>,
}

fn apart(one: Point, other: Point) -> f64 {
    (one.x - other.x).hypot(one.y - other.y)
}

fn between(one: Point, other: Point, part: f64) -> Point {
    Point { x: one.x + (other.x - one.x) * part, y: one.y + (other.y - one.y) * part }
}

impl Way {
    /// Whether it goes back the way it came, so that nothing lies within it.
    pub fn is_flat(&self) -> bool {
        let points = || self.pieces.iter().flat_map(|piece| piece.points);
        let Some(first) = points().next() else { return true };
        let end = points().max_by(|one, other| apart(first, *one).total_cmp(&apart(first, *other))).unwrap_or(first);
        let long = apart(first, end);
        let beside = |point: Point| (end.x - first.x) * (point.y - first.y) - (end.y - first.y) * (point.x - first.x);
        long < SAME || points().all(|point| beside(point).abs() < SAME * long)
    }
}

impl Piece {
    fn line(from: Point, to: Point) -> Self {
        Self { points: [from, between(from, to, 1.0 / 3.0), between(from, to, 2.0 / 3.0), to], is_straight: true }
    }

    fn at(&self, part: f64) -> Point {
        let [a, b, c, d] = self.points;
        if self.is_straight {
            return between(a, d, part);
        }
        let (ab, bc, cd) = (between(a, b, part), between(b, c, part), between(c, d, part));
        between(between(ab, bc, part), between(bc, cd, part), part)
    }

    fn split(&self, part: f64) -> (Self, Self) {
        let [a, b, c, d] = self.points;
        let (ab, bc, cd) = (between(a, b, part), between(b, c, part), between(c, d, part));
        let (abc, bcd) = (between(ab, bc, part), between(bc, cd, part));
        let middle = if self.is_straight { self.at(part) } else { between(abc, bcd, part) };
        let is_straight = self.is_straight;
        (Self { points: [a, ab, abc, middle], is_straight }, Self { points: [middle, bcd, cd, d], is_straight })
    }

    fn within(&self, from: f64, to: f64) -> Self {
        let (first, _) = self.split(to);
        if from <= 0.0 { first } else { first.split(from / to).1 }
    }

    fn bounds(&self) -> Bounds {
        Bounds::around(self.points).unwrap_or(Bounds::EMPTY)
    }

    /// Into how many straight steps it falls.
    fn steps(&self) -> u32 {
        if self.is_straight { 1 } else { steps(self.points) }
    }

    fn turned(&self) -> Self {
        let [a, b, c, d] = self.points;
        Self { points: [d, c, b, a], is_straight: self.is_straight }
    }
}

/// So many that no step lies further from the curve than half of what is allowed.
fn steps([a, b, c, d]: [Point; 4]) -> u32 {
    let bend = |one: Point, two: Point, three: Point| (one.x - 2.0 * two.x + three.x).hypot(one.y - 2.0 * two.y + three.y);
    let most = bend(a, b, c).max(bend(b, c, d));
    (0.75 * most / (EXACT / 2.0)).sqrt().ceil().clamp(1.0, 500.0) as u32
}

/// The ways of a path. `is_area`: whether each one ends where it began although it does not say so.
pub fn ways(path: &[Segment], is_area: bool) -> Vec<Way> {
    let mut all: Vec<Way> = Vec::new();
    let mut open = Way { pieces: Vec::new(), is_closed: false };
    let (mut first, mut last) = (Point { x: 0.0, y: 0.0 }, Point { x: 0.0, y: 0.0 });
    let mut end = |way: &mut Way, first: Point, last: Point, is_closed: bool| {
        if is_closed && apart(first, last) > SAME {
            way.pieces.push(Piece::line(last, first));
        }
        way.is_closed = is_closed || way.pieces.len() > 1 && apart(first, last) < 1e-6;
        let way = std::mem::replace(way, Way { pieces: Vec::new(), is_closed: false });
        if !way.pieces.is_empty() {
            all.push(way);
        }
    };
    for segment in path {
        match *segment {
            Segment::Move(point) => {
                end(&mut open, first, last, is_area);
                (first, last) = (point, point);
            }
            Segment::Line(point) => {
                if apart(last, point) > 1e-9 {
                    open.pieces.push(Piece::line(last, point));
                }
                last = point;
            }
            Segment::Curve(one, two, point) => {
                if apart(last, one) + apart(one, two) + apart(two, point) > 1e-9 {
                    open.pieces.push(Piece { points: [last, one, two, point], is_straight: false });
                }
                last = point;
            }
            Segment::Close => {
                end(&mut open, first, last, true);
                last = first;
            }
        }
    }
    end(&mut open, first, last, is_area);
    all
}

/// The edge of an area that things are cut off at.
pub struct Edge {
    lines: Vec<Polyline>,
    pieces: Vec<Piece>,
    bounds: Bounds,
    is_box: bool,
}

impl Edge {
    pub fn of(path: &[Segment]) -> Option<Self> {
        let lines = polylines(path, steps);
        let bounds = Bounds::of_path(path)?;
        let corners = lines.first().map(|line| &line.points).filter(|_| lines.len() == 1);
        let is_box = corners.is_some_and(|points| {
            let is_on = |value: f64, one: f64, other: f64| (value - one).abs() < SAME || (value - other).abs() < SAME;
            let straight = points.windows(2).all(|two| (two[0].x - two[1].x).abs() < SAME || (two[0].y - two[1].y).abs() < SAME);
            let on_edge =
                points.iter().all(|point| is_on(point.x, bounds.left, bounds.right) && is_on(point.y, bounds.bottom, bounds.top));
            (4..=5).contains(&points.len()) && straight && on_edge
        });
        Some(Self { lines, pieces: ways(path, true).into_iter().flat_map(|way| way.pieces).collect(), bounds, is_box })
    }

    /// Its steps, each closed to a ring.
    fn sides(&self) -> impl Iterator<Item = (Point, Point)> + '_ {
        self.lines.iter().flat_map(|line| {
            let after = line.points.iter().skip(1).chain(line.points.first());
            line.points.iter().copied().zip(after.copied())
        })
    }

    /// Whether a point lies in it, and whether so near the edge that it cannot be told.
    fn holds(&self, point: Point) -> (bool, bool) {
        let mut turns = 0;
        let mut is_near = false;
        for (from, to) in self.sides() {
            let cross = (to.x - from.x) * (point.y - from.y) - (to.y - from.y) * (point.x - from.x);
            if (from.y <= point.y) != (to.y <= point.y) {
                turns += if to.y > from.y { i32::from(cross > 0.0) } else { -i32::from(cross < 0.0) };
            }
            is_near = is_near || distance(point, from, to) < EXACT;
        }
        (turns != 0, is_near)
    }

    /// The pieces cut where they cross it.
    fn crossed(&self, piece: &Piece) -> Vec<Piece> {
        let around = piece.bounds().grown(SAME);
        let count = piece.steps();
        let steps: Vec<Point> = (0..=count).map(|step| piece.at(f64::from(step) / f64::from(count))).collect();
        let mut cuts = Vec::new();
        for (from, to) in self.sides() {
            if Bounds::around([from, to]).is_none_or(|side| !side.grown(SAME).touches(around)) {
                continue;
            }
            for (number, two) in steps.windows(2).enumerate() {
                let (x, y) = (two[1].x - two[0].x, two[1].y - two[0].y);
                let (along, down) = (to.x - from.x, to.y - from.y);
                let cross = x * down - y * along;
                if cross.abs() < 1e-12 {
                    continue;
                }
                let (left, up) = (from.x - two[0].x, from.y - two[0].y);
                let own = (left * down - up * along) / cross;
                let other = (left * y - up * x) / cross;
                if (0.0..=1.0).contains(&own) && (-1e-9..=1.0 + 1e-9).contains(&other) {
                    cuts.push((number as f64 + own) / f64::from(count));
                }
            }
        }
        cuts.sort_by(f64::total_cmp);
        let mut made = Vec::new();
        let mut from = 0.0;
        for cut in cuts.into_iter().chain([1.0]) {
            if apart(piece.at(from), piece.at(cut)) > SAME || cut - from > 0.5 {
                made.push(piece.within(from, cut));
                from = cut;
            }
        }
        if made.is_empty() {
            made.push(*piece);
        }
        made
    }
}

fn distance(point: Point, from: Point, to: Point) -> f64 {
    let (x, y) = (to.x - from.x, to.y - from.y);
    let length = x * x + y * y;
    let along = if length > 0.0 { (((point.x - from.x) * x + (point.y - from.y) * y) / length).clamp(0.0, 1.0) } else { 0.0 };
    apart(point, between(from, to, along))
}

/// What of the ways lies inside of an edge. Areas get the part of that edge that lies in them.
pub fn cut(ways: Vec<Way>, path: &[Segment], edge: &Edge, is_area: bool) -> Vec<Way> {
    let Some(around) = ways.iter().flat_map(|way| &way.pieces).map(Piece::bounds).reduce(Bounds::with) else { return ways };
    if edge.is_box && edge.bounds.grown(EXACT).contains(around) {
        return ways;
    }
    if !edge.bounds.touches(around) {
        return Vec::new();
    }
    let mut kept = Vec::new();
    let mut is_whole = true;
    let mut all = Vec::new();
    for way in ways {
        let count = kept.len();
        let mut is_all = true;
        for piece in way.pieces.iter().flat_map(|piece| edge.crossed(piece)) {
            let (is_in, is_near) = edge.holds(piece.at(0.5));
            if is_in || is_near { kept.push(piece) } else { is_all = false }
        }
        // One that is not cut stays as it is.
        if is_all {
            kept.truncate(count);
            all.push(way);
        } else {
            is_whole = false;
        }
    }
    if is_area && let Some(own) = Edge::of(path) {
        let sides =
            edge.pieces.iter().flat_map(|piece| own.crossed(piece)).filter(|piece| own.holds(piece.at(0.5)) == (true, false));
        let count = kept.len();
        kept.extend(sides);
        is_whole = is_whole && kept.len() == count;
    }
    if !is_whole {
        all.extend(joined(kept));
    }
    all
}

/// Pieces one after the other where they meet.
fn joined(mut pieces: Vec<Piece>) -> Vec<Way> {
    const MEET: f64 = 5.0 * SAME;
    let mut all = Vec::new();
    while let Some(first) = pieces.pop() {
        let mut way = std::collections::VecDeque::from([first]);
        loop {
            let (start, end) = (way[0].points[0], way[way.len() - 1].points[3]);
            if way.len() > 1 && apart(start, end) < MEET {
                break;
            }
            // The nearest one, at either end and either way round.
            let near = pieces.iter().enumerate().flat_map(|(at, piece)| {
                let [from, .., to] = piece.points;
                [
                    (apart(end, from), at, true, false),
                    (apart(end, to), at, true, true),
                    (apart(start, to), at, false, false),
                    (apart(start, from), at, false, true),
                ]
            });
            let Some((_, at, is_end, is_turned)) =
                near.filter(|near| near.0 < MEET).min_by(|one, other| one.0.total_cmp(&other.0))
            else {
                break;
            };
            let piece = pieces.swap_remove(at);
            let piece = if is_turned { piece.turned() } else { piece };
            if is_end { way.push_back(piece) } else { way.push_front(piece) }
        }
        let is_closed = way.len() > 1 && apart(way[0].points[0], way[way.len() - 1].points[3]) < MEET;
        all.push(Way { pieces: way.into(), is_closed });
    }
    all
}

impl Way {
    /// The centre and radius when it is a whole circle. The curves that stand for one in most files are a little off.
    fn circle(&self) -> Option<(Point, f64)> {
        const OFF: f64 = 4e-4;
        if !self.is_closed || self.pieces.iter().any(|piece| piece.is_straight) {
            return None;
        }
        let points: Vec<Point> = self.pieces.iter().flat_map(|piece| [0.0, 0.25, 0.5, 0.75].map(|part| piece.at(part))).collect();
        let (one, two, three) = (points[0], points[points.len() / 3], points[points.len() * 2 / 3]);
        let (a, b) = (Point { x: two.x - one.x, y: two.y - one.y }, Point { x: three.x - one.x, y: three.y - one.y });
        let double = 2.0 * (a.x * b.y - a.y * b.x);
        if double.abs() < 1e-12 {
            return None;
        }
        let (long, wide) = (a.x * a.x + a.y * a.y, b.x * b.x + b.y * b.y);
        let center = Point { x: one.x + (b.y * long - a.y * wide) / double, y: one.y + (a.x * wide - b.x * long) / double };
        let radius = points.iter().map(|point| apart(*point, center)).sum::<f64>() / points.len() as f64;
        let angle = |from: Point, to: Point| {
            let (from, to) =
                (Point { x: from.x - center.x, y: from.y - center.y }, Point { x: to.x - center.x, y: to.y - center.y });
            (from.x * to.y - from.y * to.x).atan2(from.x * to.x + from.y * to.y)
        };
        let turn: f64 = points.iter().zip(points.iter().cycle().skip(1)).map(|(from, to)| angle(*from, *to)).sum();
        let is_round = points.iter().all(|point| (apart(*point, center) - radius).abs() < (radius * OFF).max(EXACT));
        (is_round && (turn.abs() - std::f64::consts::TAU).abs() < 1e-3).then_some((center, radius))
    }

    pub fn bent(&self) -> Bent {
        let mut points: Vec<(Point, f64)> = Vec::new();
        for piece in &self.pieces {
            if piece.is_straight { points.push((piece.points[0], 0.0)) } else { arcs(piece, 0, &mut points) }
        }
        let end = self.pieces.last().map_or(Point { x: 0.0, y: 0.0 }, |piece| piece.points[3]);
        let points = merged(points, end);
        let mut points = points;
        if !self.is_closed {
            points.push((end, 0.0));
        }
        Bent { points, is_closed: self.is_closed, circle: self.circle() }
    }
}

/// The centre and radius of a bent part; nothing for a straight one.
fn round(from: Point, to: Point, bulge: f64) -> Option<(Point, f64)> {
    let (x, y) = (to.x - from.x, to.y - from.y);
    if bulge.abs() < 1e-7 || x.hypot(y) < 1e-9 {
        return None;
    }
    let aside = (1.0 - bulge * bulge) / (4.0 * bulge);
    let center = Point { x: (from.x + to.x) / 2.0 - y * aside, y: (from.y + to.y) / 2.0 + x * aside };
    Some((center, apart(center, from)))
}

/// How far a point lies from a bent part.
fn off(point: Point, from: Point, to: Point, bulge: f64) -> f64 {
    match round(from, to, bulge) {
        Some((center, radius)) => (apart(point, center) - radius).abs(),
        None => distance(point, from, to),
    }
}

/// The curve as pairs of arcs that go into each other without a corner, as many as it needs.
fn arcs(piece: &Piece, depth: usize, out: &mut Vec<(Point, f64)>) {
    const DEEPEST: usize = 14;
    let [a, b, c, d] = piece.points;
    if distance(b, a, d).max(distance(c, a, d)) < EXACT / 4.0 {
        out.push((a, 0.0));
        return;
    }
    if let Some((middle, first, second)) = pair(piece).filter(|pair| depth >= DEEPEST || is_near(piece, pair)) {
        out.extend([(a, first), (middle, second)]);
        return;
    }
    if depth >= DEEPEST {
        out.push((a, 0.0));
        return;
    }
    let (first, second) = piece.split(0.5);
    arcs(&first, depth + 1, out);
    arcs(&second, depth + 1, out);
}

fn is_near(piece: &Piece, &(middle, first, second): &(Point, f64, f64)) -> bool {
    const LOOKS: u32 = 12;
    // More than half a circle in one piece is never what a curve does.
    if first.abs() > 1.0 || second.abs() > 1.0 {
        return false;
    }
    let [a, .., d] = piece.points;
    (1..LOOKS).all(|look| {
        let point = piece.at(f64::from(look) / f64::from(LOOKS));
        off(point, a, middle, first).min(off(point, middle, d, second)) < EXACT / 2.0
    })
}

fn pair(piece: &Piece) -> Option<(Point, f64, f64)> {
    let [a, b, c, d] = piece.points;
    let way = |from: Point, to: Point| {
        let length = apart(from, to);
        (length > 1e-9).then(|| Point { x: (to.x - from.x) / length, y: (to.y - from.y) / length })
    };
    let start = way(a, b).or_else(|| way(a, c)).or_else(|| way(a, d))?;
    let end = way(c, d).or_else(|| way(b, d)).or_else(|| way(a, d))?;
    let chord = Point { x: d.x - a.x, y: d.y - a.y };
    let dot = |one: Point, other: Point| one.x * other.x + one.y * other.y;
    let (square, both) = (2.0 * (1.0 - dot(start, end)), dot(chord, start) + dot(chord, end));
    let whole = dot(chord, chord);
    let reach = if square < 1e-9 {
        if both.abs() < 1e-9 {
            return None;
        }
        whole / (2.0 * both)
    } else {
        ((both * both + square * whole).sqrt() - both) / square
    };
    if !reach.is_finite() || reach <= 0.0 {
        return None;
    }
    let middle = Point { x: (a.x + d.x + reach * (start.x - end.x)) / 2.0, y: (a.y + d.y + reach * (start.y - end.y)) / 2.0 };
    let angle = |one: Point, other: Point| (one.x * other.y - one.y * other.x).atan2(dot(one, other));
    let first = angle(start, Point { x: middle.x - a.x, y: middle.y - a.y });
    let second = angle(Point { x: d.x - middle.x, y: d.y - middle.y }, end);
    Some((middle, (first / 2.0).tan(), (second / 2.0).tan()))
}

/// Arcs that go on in the same circle become one, up to half of it.
fn merged(points: Vec<(Point, f64)>, end: Point) -> Vec<(Point, f64)> {
    let mut made: Vec<(Point, f64)> = Vec::new();
    // The points that the last one runs over.
    let mut over: Vec<Point> = Vec::new();
    for (number, &(point, bulge)) in points.iter().enumerate() {
        let to = points.get(number + 1).map_or(end, |next| next.0);
        if let Some(last) = made.last_mut().filter(|last| last.1 * bulge > 0.0) {
            let whole = ((last.1.atan() + bulge.atan()) * 4.0 / 4.0).tan();
            let half = round(point, to, bulge).map(|(center, radius)| {
                let middle = between(point, to, 0.5);
                let length = apart(middle, center).max(1e-12);
                let side = if bulge.abs() > 1.0 { -radius / length } else { radius / length };
                Point { x: center.x + (middle.x - center.x) * side, y: center.y + (middle.y - center.y) * side }
            });
            let is_one = last.1.atan().abs() + bulge.atan().abs() <= std::f64::consts::FRAC_PI_4 + 1e-3
                && over.iter().chain([&point]).chain(&half).all(|one| off(*one, last.0, to, whole) < EXACT / 4.0);
            if is_one {
                last.1 = whole;
                over.push(point);
                over.extend(half);
                continue;
            }
        }
        over.clear();
        made.push((point, bulge));
    }
    made
}

#[cfg(test)]
mod tests {
    use super::super::curve::arc;
    use super::*;

    fn circle(x: f64, y: f64, radius: f64) -> Vec<Segment> {
        let mut path = Vec::new();
        let (across, up) = (Point { x: radius, y: 0.0 }, Point { x: 0.0, y: radius });
        arc(Point { x, y }, across, up, 0.0, std::f64::consts::TAU, &mut path);
        path.push(Segment::Close);
        path
    }

    fn square(from: f64, to: f64) -> Vec<Segment> {
        let at = |x, y| Point { x, y };
        vec![
            Segment::Move(at(from, from)),
            Segment::Line(at(to, from)),
            Segment::Line(at(to, to)),
            Segment::Line(at(from, to)),
            Segment::Close,
        ]
    }

    #[test]
    fn a_circle_stays_one() {
        let ways = ways(&circle(20.0, 30.0, 15.0), true);
        let bent = ways[0].bent();
        let (center, radius) = bent.circle.unwrap();
        assert!(apart(center, Point { x: 20.0, y: 30.0 }) < 0.01 && (radius - 15.0).abs() < 0.01, "{bent:?}");
        assert!(bent.points.len() <= 4, "{bent:?}");
    }

    #[test]
    fn a_curve_becomes_few_arcs_that_lie_on_it() {
        let at = |x, y| Point { x, y };
        let piece = Piece { points: [at(0.0, 0.0), at(10.0, 40.0), at(30.0, -40.0), at(50.0, 10.0)], is_straight: false };
        let way = Way { pieces: vec![piece], is_closed: false };
        let points = way.bent().points;
        assert!((4..60).contains(&points.len()), "{}", points.len());
        for look in 0..=200 {
            let point = piece.at(f64::from(look) / 200.0);
            let near = points.windows(2).map(|two| off(point, two[0].0, two[1].0, two[0].1)).fold(f64::INFINITY, f64::min);
            assert!(near < EXACT, "{near} at {look}");
        }
    }

    #[test]
    fn an_area_is_cut_by_an_edge_and_closed_along_it() {
        let round = circle(10.0, 10.0, 6.0);
        let edge = Edge::of(&square(0.0, 10.0)).unwrap();
        let made = cut(ways(&round, true), &round, &edge, true);
        assert_eq!(made.len(), 1);
        assert!(made[0].is_closed);
        // A quarter of the circle, and two straight sides that meet in its middle.
        let bent = made[0].bent();
        assert_eq!(bent.points.iter().filter(|point| point.1 == 0.0).count(), 2, "{bent:?}");
        assert!(bent.points.iter().any(|(point, _)| apart(*point, Point { x: 10.0, y: 10.0 }) < 0.01));
        let line = cut(ways(&round, false), &round, &edge, false);
        assert!(line.len() == 1 && !line[0].is_closed);
    }

    #[test]
    fn what_lies_wholly_inside_or_outside() {
        let edge = Edge::of(&circle(10.0, 10.0, 9.0)).unwrap();
        let small = square(8.0, 12.0);
        assert_eq!(cut(ways(&small, true), &small, &edge, true).len(), 1);
        let far = square(30.0, 40.0);
        assert!(cut(ways(&far, true), &far, &edge, true).is_empty());
        // A ground that is larger than what shows of it takes the form of the edge.
        let large = square(-50.0, 50.0);
        let made = cut(ways(&large, true), &large, &edge, true);
        assert!(made.len() == 1 && made[0].bent().circle.is_some());
    }

    #[test]
    fn a_frame_on_the_edge_itself_stays() {
        let path = square(0.0, 10.0);
        let made = cut(ways(&path, true), &path, &Edge::of(&circle(5.0, 5.0, 7.0711)).unwrap(), true);
        assert_eq!(made.len(), 1);
        assert_eq!(made[0].bent().points.len(), 4);
    }
}
