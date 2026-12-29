//! Makes few long lines and curves of the many points of a border.
//!
//! The first step is that of Peter Selinger, «Potrace: a polygon-based tracing algorithm» (2003): of all polygons that stay near
//! the border the one with the fewest corners is taken, and of these the nearest one. Its sides then tell what is a straight
//! line, what is a corner and what is a part of a curve; each curve is fitted to the points of the border themselves.

use crate::vector::{Point, Segment};

/// How true the points are, in dots.
#[derive(Clone, Copy, Debug)]
pub struct Trust {
    /// How far a point may lie beside a side of the polygon.
    pub side: f64,
    /// How far the middle of a side may be bent and still be called straight.
    pub bend: f64,
    /// How far a curve may lie beside the points.
    pub curve: f64,
    /// Over how many points a direction is taken.
    pub reach: usize,
    /// How much the border turns at a corner at least.
    pub corner: f64,
    /// How long a straight part of a curved border is at least.
    pub line: f64,
    /// How often each point is moved towards those beside it.
    pub calmed: usize,
}

impl Trust {
    pub const SOFT: Self = Self { side: 0.35, bend: 0.06, curve: 0.18, reach: 3, corner: 0.42, line: 3.0, calmed: 0 };
    pub const PACKED: Self = Self { side: 0.5, bend: 0.12, curve: 0.32, reach: 4, corner: 0.6, line: 8.0, calmed: 1 };
    pub const HARD: Self = Self { side: 0.7, bend: 0.2, curve: 0.45, reach: 5, corner: 0.75, line: 12.0, calmed: 3 };
    pub const RUN: Self = Self { side: 0.7, bend: 0.15, curve: 0.5, reach: 3, corner: 0.6, line: 8.0, calmed: 1 };
}

fn plus(one: Point, other: Point) -> Point {
    Point { x: one.x + other.x, y: one.y + other.y }
}

fn minus(one: Point, other: Point) -> Point {
    Point { x: one.x - other.x, y: one.y - other.y }
}

fn times(one: Point, by: f64) -> Point {
    Point { x: one.x * by, y: one.y * by }
}

fn dot(one: Point, other: Point) -> f64 {
    one.x * other.x + one.y * other.y
}

fn cross(one: Point, other: Point) -> f64 {
    one.x * other.y - one.y * other.x
}

fn long(way: Point) -> f64 {
    dot(way, way).sqrt()
}

fn unit(way: Point) -> Point {
    let long = long(way);
    if long > 1e-12 { times(way, 1.0 / long) } else { Point { x: 0.0, y: 0.0 } }
}

/// Twice the area, with a sign for the way round.
fn area(points: impl Iterator<Item = Point>) -> f64 {
    let mut points = points;
    let Some(first) = points.next() else { return 0.0 };
    let (last, sum) =
        points.fold((first, 0.0), |(last, sum), point| (point, sum + cross(minus(last, first), minus(point, first))));
    sum + cross(minus(last, first), Point { x: 0.0, y: 0.0 })
}

/// A closed path around the points.
pub fn around(points: &[Point], trust: Trust) -> Vec<Segment> {
    const FEWEST: usize = 7;
    if points.len() < FEWEST {
        return boxed(points);
    }
    let whole = area(points.iter().copied());
    let mut trust = trust;
    // Too rough a look loses what is thin.
    for _ in 0..4 {
        let path = drawn(points, trust);
        let made = area_of(&path);
        let most = (whole.abs() * 0.06).min(points.len() as f64 * 0.3).max(1.0);
        if path.len() > 2 && (made - whole).abs() < most {
            return path;
        }
        trust = Trust { side: trust.side / 2.0, bend: trust.bend / 2.0, curve: trust.curve / 1.6, reach: 2, calmed: 0, ..trust };
    }
    let lines = points[1..].iter().map(|&point| Segment::Line(point));
    [Segment::Move(points[0])].into_iter().chain(lines).chain([Segment::Close]).collect()
}

/// One dot, or two or three beside each other.
fn boxed(points: &[Point]) -> Vec<Segment> {
    let side = |pick: fn(&Point) -> f64| {
        let least = points.iter().map(pick).fold(f64::INFINITY, f64::min);
        (least, points.iter().map(pick).fold(f64::NEG_INFINITY, f64::max))
    };
    let ((left, right), (top, bottom)) = (side(|point| point.x), side(|point| point.y));
    let is_hole = area(points.iter().copied()) > 0.0;
    let mut corners = [(left, top), (left, bottom), (right, bottom), (right, top)].map(|(x, y)| Point { x, y });
    if is_hole {
        corners.reverse();
    }
    let [first, rest @ ..] = corners;
    [Segment::Move(first)].into_iter().chain(rest.map(Segment::Line)).chain([Segment::Close]).collect()
}

/// Twice the area of one closed path, as `area` tells it of points. Exact: a large circle of a few curves loses nothing.
fn area_of(path: &[Segment]) -> f64 {
    let Some(&Segment::Move(begin)) = path.first() else { return 0.0 };
    let (mut from, mut sum) = (Point { x: 0.0, y: 0.0 }, 0.0);
    for segment in path {
        match *segment {
            Segment::Line(to) => {
                let to = minus(to, begin);
                sum += cross(from, to);
                from = to;
            }
            Segment::Curve(one, other, to) => {
                let [one, other, to] = [one, other, to].map(|point| minus(point, begin));
                sum += 0.6 * (cross(from, one) + cross(other, to)) + 0.1 * cross(from, to);
                sum += 0.3 * (cross(from, other) + cross(one, other) + cross(one, to));
                from = to;
            }
            Segment::Move(_) | Segment::Close => {}
        }
    }
    sum
}

/// The sums that tell how far many points lie from a line.
struct Sums(Vec<[f64; 5]>);

impl Sums {
    fn of(points: &[Point]) -> Self {
        let mut all = Vec::with_capacity(points.len() + 2);
        let mut sum = [0.0; 5];
        all.push(sum);
        for point in points {
            let Point { x, y } = minus(*point, points[0]);
            [x, y, x * x, x * y, y * y].iter().zip(&mut sum).for_each(|(value, sum)| *sum += value);
            all.push(sum);
        }
        Self(all)
    }

    /// How far the points from one to the other lie beside the line between these, times its length.
    fn off(&self, points: &[Point], from: usize, to: usize) -> f64 {
        let [x, y, xx, xy, yy]: [f64; 5] = std::array::from_fn(|at| self.0[to + 1][at] - self.0[from][at]);
        let many = (to + 1 - from) as f64;
        let (start, end) = (minus(points[from], points[0]), minus(points[to], points[0]));
        let way = minus(end, start);
        // Of (y * way.x - x * way.y - c), squared.
        let c = start.y * way.x - start.x * way.y;
        let square = yy * way.x * way.x + xx * way.y * way.y + many * c * c - 2.0 * xy * way.x * way.y - 2.0 * c * way.x * y
            + 2.0 * c * way.y * x;
        (square / many).max(0.0).sqrt()
    }
}

/// The points where the sides of the best polygon along an open row of points begin and end.
fn polygon(points: &[Point], side: f64) -> Vec<usize> {
    let last = points.len() - 1;
    let sums = Sums::of(points);
    // Of every point: how many sides it takes to get here, how far they are off, and where the last one begins.
    let mut best = vec![(usize::MAX, f64::INFINITY, 0); last + 1];
    best[0] = (0, 0.0, 0);
    for from in 0..last {
        let (sides, so_far, _) = best[from];
        reached(points, from, side, |to| {
            let next = &mut best[to];
            if sides < next.0 {
                let off = so_far + sums.off(points, from, to);
                if sides + 1 < next.0 || off < next.1 {
                    *next = (sides + 1, off, from);
                }
            }
        });
    }
    let mut ends = vec![last];
    while let Some(&at) = ends.last().filter(|at| **at > 0) {
        ends.push(best[at].2);
    }
    ends.reverse();
    ends
}

/// Every point that a straight side from this one can end at.
fn reached(points: &[Point], from: usize, side: f64, mut tell: impl FnMut(usize)) {
    /// Longer lines are put together again later.
    const MOST: usize = 1500;
    let last = points.len() - 1;
    let start = points[from];
    let mut cone: Option<(Point, Point)> = None;
    let mut far = 0.0_f64;
    for (to, &point) in points[..=(from + MOST).min(last)].iter().enumerate().skip(from + 1) {
        let way = minus(point, start);
        let gone = long(way);
        if gone < far - 2.0 * side {
            break;
        }
        far = far.max(gone);
        if gone <= side {
            tell(to);
            continue;
        }
        if cone.is_none_or(|(right, left)| cross(right, way) >= 0.0 && cross(way, left) >= 0.0) {
            tell(to);
        }
        let sine = side / gone;
        let cosine = (1.0 - sine * sine).sqrt();
        let turned = |sine: f64| Point { x: way.x * cosine - way.y * sine, y: way.x * sine + way.y * cosine };
        let (right, left) = (turned(-sine), turned(sine));
        cone = Some(match cone {
            None => (right, left),
            Some((old_right, old_left)) => (
                if cross(old_right, right) > 0.0 { right } else { old_right },
                if cross(left, old_left) > 0.0 { left } else { old_left },
            ),
        });
        if cone.is_some_and(|(right, left)| cross(right, left) < 0.0) {
            break;
        }
    }
}

/// A side of the polygon.
struct Side {
    from: usize,
    to: usize,
    middle: Point,
    way: Point,
    is_line: bool,
}

impl Side {
    fn of(points: &[Point], from: usize, to: usize, trust: Trust) -> Self {
        let at = |at: usize| points[at];
        // At its ends the border may already turn.
        let trim = if to - from >= 6 { 1 + usize::from(to - from >= 12) } else { 0 };
        let own = (from + trim..=to - trim).map(at);
        let count = (to + 1 - from - 2 * trim) as f64;
        let middle = times(own.clone().fold(Point { x: 0.0, y: 0.0 }, plus), 1.0 / count);
        let (mut xx, mut xy, mut yy) = (0.0, 0.0, 0.0);
        for point in own.clone() {
            let Point { x, y } = minus(point, middle);
            (xx, xy, yy) = (xx + x * x, xy + x * y, yy + y * y);
        }
        let angle = (2.0 * xy).atan2(xx - yy) / 2.0;
        let chord = minus(at(to), at(from));
        let mut way = Point { x: angle.cos(), y: angle.sin() };
        if dot(way, chord) < 0.0 {
            way = times(way, -1.0);
        }
        let half = long(chord) / 2.0;
        // How much of an arc is in it.
        let (mut sum, mut all) = (0.0, 0.0);
        for point in own {
            let gone = minus(point, middle);
            let along = dot(gone, way) / half.max(1e-6);
            let arc = (3.0 * along * along - 1.0) / 2.0;
            (sum, all) = (sum + arc * cross(way, gone), all + arc * arc);
        }
        let is_whole = from == 0 && to + 1 == points.len();
        let is_line = half * 2.0 >= if is_whole { 3.0 } else { trust.line }
            && (sum / all.max(1e-6)).abs() * 1.5 < trust.bend * (half / 6.0).clamp(0.5, 2.0);
        Self { from, to, middle, way, is_line }
    }

    /// The nearest place on it.
    fn on(&self, point: Point) -> Point {
        plus(self.middle, times(self.way, dot(minus(point, self.middle), self.way)))
    }

    fn off(&self, point: Point) -> f64 {
        cross(self.way, minus(point, self.middle)).abs()
    }

    fn meets(&self, other: &Self) -> Option<Point> {
        let turn = cross(self.way, other.way);
        let part = cross(minus(other.middle, self.middle), other.way) / turn;
        (turn.abs() > 0.05).then(|| plus(self.middle, times(self.way, part)))
    }
}

/// Where one part of the path ends and the next one begins. At the blunt end of a thin line these are two places.
#[derive(Clone, Copy)]
struct Corner {
    end: Point,
    begin: Point,
}

fn drawn(points: &[Point], trust: Trust) -> Vec<Segment> {
    let many = points.len();
    let turned = |by: usize| points[by..].iter().chain(&points[..=by]).copied().collect::<Vec<_>>();
    let corners = corners(points, trust);
    let Some(&first) = corners.first() else {
        if let Some(path) = oval(points, trust) {
            return path;
        }
        // A form without corners may still have straight sides; it is begun at the end of one.
        let own = turned(0);
        let ends = polygon(&own, trust.side);
        let line = ends.windows(2).find(|two| Side::of(&own, two[0], two[1], trust).is_line);
        let Some(line) = line else { return round(points, trust) };
        let own = turned(line[1] % many);
        let mut path = Vec::new();
        run(&own, None, None, trust, &mut path);
        path.push(Segment::Close);
        return path;
    };
    let own = turned(first);
    let ends: Vec<usize> = corners.iter().map(|at| at - first).chain([many]).collect();
    let places: Vec<Corner> = (0..corners.len())
        .map(|at| {
            let before = ends[if at == 0 { corners.len() - 1 } else { at - 1 }];
            corner(&own, before, if at == 0 { many } else { ends[at] }, ends[at], ends[at + 1], trust)
        })
        .collect();
    let mut path = Vec::new();
    for at in 0..corners.len() {
        let (here, next) = (places[at], places[(at + 1) % places.len()]);
        run(&own[ends[at]..=ends[at + 1]], Some(here.begin), Some(next.end), trust, &mut path);
        if long(minus(next.begin, next.end)) > 0.01 {
            path.push(Segment::Line(next.begin));
        }
    }
    path.push(Segment::Close);
    path
}

/// The line on which a row of points begins, or the one on which it ends.
fn edge(points: &[Point], is_end: bool, trust: Trust) -> (Point, Point) {
    let last = points.len() - 1;
    let mut far = 0;
    reached(points, 0, trust.side * 0.8, |to| far = to);
    let own: Vec<Point>;
    let points = if is_end {
        own = points.iter().rev().copied().collect();
        far = 0;
        reached(&own, 1.min(last), trust.side * 0.8, |to| far = to);
        &own
    } else {
        if last > 1 {
            reached(points, 1, trust.side * 0.8, |to| far = to);
        }
        points
    };
    // A curve begins like a line only for a little.
    let mut far = far.max(2).min(last);
    if last >= 2 && !Side::of(points, 0, far, trust).is_line {
        far = far.min(trust.reach + 1);
    }
    let from = usize::from(far >= 3);
    let side = Side::of(points, from, far, trust);
    (side.middle, if is_end { times(side.way, -1.0) } else { side.way })
}

fn corner(points: &[Point], before: usize, here: usize, again: usize, after: usize, trust: Trust) -> Corner {
    let place = points[here];
    if here - before < 2 || after - again < 2 {
        return Corner { end: place, begin: place };
    }
    let (one, in_way) = edge(&points[before..=here], true, trust);
    let (other, out_way) = edge(&points[again..=after], false, trust);
    let turn = cross(in_way, out_way).atan2(dot(in_way, out_way)).abs();
    let sine = cross(in_way, out_way);
    if sine.abs() > 0.08 {
        let meeting = plus(one, times(in_way, cross(minus(other, one), out_way) / sine));
        // The dots have rounded the corner; the sharper it is, the farther out it lies.
        const SHARPEST: f64 = 0.28;
        if long(minus(meeting, place)) <= (0.7 + trust.side) / (turn / 2.0).cos().max(SHARPEST) {
            return Corner { end: meeting, begin: meeting };
        }
    }
    const BLUNT: f64 = 2.4;
    if turn > BLUNT {
        let on = |start: Point, way: Point| plus(start, times(way, dot(minus(place, start), way)));
        return Corner { end: on(one, in_way), begin: on(other, out_way) };
    }
    Corner { end: place, begin: place }
}

/// How much the border turns at a point within the few points beside it, and whether it breaks there: a curve turns ever more
/// the farther one looks, a corner has turned already.
fn turn(points: &[Point], here: usize, trust: Trust) -> (f64, bool) {
    let many = points.len();
    let near = trust.reach.min(many / 5).max(1);
    let point = |by: isize| points[(here as isize + by).rem_euclid(many as isize) as usize];
    let gap = 1;
    let between = |before: Point, after: Point| cross(before, after).atan2(dot(before, after)).abs();
    let step = near as isize;
    let close = between(minus(point(-gap), point(-gap - step)), minus(point(gap + step), point(gap)));
    let far = between(minus(point(-gap - step), point(-gap - 2 * step)), minus(point(gap + 2 * step), point(gap + step)));
    const SURE: f64 = 1.3;
    (close, close > trust.corner && (close > far * 0.62 || close > SURE))
}

fn corners(points: &[Point], trust: Trust) -> Vec<usize> {
    let many = points.len();
    let turns: Vec<(f64, bool)> = (0..many).map(|at| turn(points, at, trust)).collect();
    let reach = trust.reach.min(many / 6).max(1);
    let is_most = |at: usize| {
        (1..=reach).all(|by| turns[at].0 >= turns[(at + by) % many].0 && turns[at].0 > turns[(at + many - by) % many].0)
    };
    (0..many).filter(|&at| turns[at].1 && is_most(at)).collect()
}

/// Takes the steps of the dots out of a border.
fn calmed(points: &[Point], times_over: usize) -> Vec<Point> {
    let mut calm = points.to_vec();
    for _ in 0..times_over {
        let before = calm.clone();
        for at in 1..calm.len() - 1 {
            calm[at] = plus(times(before[at], 0.5), times(plus(before[at - 1], before[at + 1]), 0.25));
        }
    }
    calm
}

/// Straight lines and curves along a row of points without a corner. Where it begins or ends at one, its place is given.
fn run(points: &[Point], start: Option<Point>, end: Option<Point>, trust: Trust, path: &mut Vec<Segment>) {
    let last = points.len() - 1;
    let calmed = calmed(points, trust.calmed);
    let points = &calmed[..];
    let ends = polygon(points, trust.side);
    let mut sides: Vec<Side> = ends.windows(2).map(|two| Side::of(points, two[0], two[1], trust)).collect();
    joined(points, &mut sides, trust);
    shortened(points, &mut sides, trust);
    let count = sides.len();
    let is_closed = start.is_none();
    // Where each side begins, and the last one ends. At a line the place lies on it.
    let mut places: Vec<Point> = (0..=count)
        .map(|at| {
            let point = points[if at == count { last } else { sides[at].from }];
            let before = if at > 0 {
                Some(&sides[at - 1])
            } else if is_closed {
                sides.last()
            } else {
                None
            };
            let after = if at < count {
                Some(&sides[at])
            } else if is_closed {
                sides.first()
            } else {
                None
            };
            match (before.filter(|side| side.is_line), after.filter(|side| side.is_line)) {
                (Some(line), None) | (None, Some(line)) => line.on(point),
                (Some(one), Some(other)) => one.meets(other).filter(|&place| long(minus(place, point)) < 1.0).unwrap_or(point),
                (None, None) => point,
            }
        })
        .collect();
    if let (Some(start), Some(end)) = (start, end) {
        (places[0], places[count]) = (start, end);
    }
    if path.is_empty() {
        path.push(Segment::Move(places[0]));
    }
    let mut at = 0;
    while at < count {
        if sides[at].is_line || last < 3 {
            path.push(Segment::Line(places[at + 1]));
            at += 1;
            continue;
        }
        let next = (at..count).find(|&at| sides[at].is_line).unwrap_or(count);
        let mut own = points[sides[at].from..=sides[next - 1].to].to_vec();
        ended(&mut own, (places[at], at == 0 && !is_closed), (places[next], next == count && !is_closed));
        let begin = if at > 0 {
            Some(sides[at - 1].way)
        } else {
            sides.last().filter(|side| is_closed && side.is_line).map(|side| side.way)
        };
        let finish = if next < count {
            Some(sides[next].way)
        } else {
            sides.first().filter(|side| is_closed && side.is_line).map(|side| side.way)
        };
        fitted(&own, begin, finish, trust, path);
        at = next;
    }
}

/// A line ends where the points begin to leave it; what it would take from a curve beside it is given back.
fn shortened(points: &[Point], sides: &mut [Side], trust: Trust) {
    const SHORTEST: usize = 3;
    let most = trust.bend * 1.6;
    let is_on = |side: &Side, at: usize| side.off(points[at]) <= most;
    for at in 0..sides.len() {
        if !sides[at].is_line {
            continue;
        }
        let (mut from, mut to) = (sides[at].from, sides[at].to);
        if at > 0 && !sides[at - 1].is_line {
            while from + SHORTEST < to && !(is_on(&sides[at], from) && is_on(&sides[at], from + 1)) {
                from += 1;
            }
            sides[at - 1].to = from;
        }
        if at + 1 < sides.len() && !sides[at + 1].is_line {
            while from + SHORTEST < to && !(is_on(&sides[at], to) && is_on(&sides[at], to - 1)) {
                to -= 1;
            }
            sides[at + 1].from = to;
        }
        if (from, to) != (sides[at].from, sides[at].to) {
            sides[at] = Side::of(points, from, to, trust);
        }
    }
}

/// Puts straight sides together that are one line.
fn joined(points: &[Point], sides: &mut Vec<Side>, trust: Trust) {
    let mut at = 1;
    while at < sides.len() {
        let (one, other) = (&sides[at - 1], &sides[at]);
        let is_one = one.is_line && other.is_line && dot(one.way, other.way) > 0.99 && {
            let whole = Side::of(points, one.from, other.to, trust);
            whole.is_line && (one.from..=other.to).all(|at| whole.off(points[at]) <= trust.side)
        };
        if is_one {
            sides[at - 1] = Side::of(points, sides[at - 1].from, sides[at].to, trust);
            sides.remove(at);
        } else {
            at += 1;
        }
    }
}

/// Lets the points of a curve begin and end at these places, of which some are corners.
fn ended(points: &mut Vec<Point>, start: (Point, bool), end: (Point, bool)) {
    for ((place, is_corner), is_end) in [(start, false), (end, true)] {
        if is_end {
            points.reverse();
        }
        // The dots have rounded a corner: the points beside it are not the curve.
        let rounded = if is_corner { 1.2 } else { 0.3 };
        points.remove(0);
        while points.len() > 3 && long(minus(points[0], place)) < rounded {
            points.remove(0);
        }
        points.insert(0, place);
        if is_end {
            points.reverse();
        }
    }
}

/// The circle or the ellipse that these points lie on, if they do: the one with the same area, middle and spread.
fn oval(points: &[Point], trust: Trust) -> Option<Vec<Segment>> {
    /// Half as wide a one is a dot or a line.
    const NARROWEST: f64 = 2.0;
    /// So long the handles of a quarter of a circle are.
    const HANDLE: f64 = 0.552_284_749_8;
    let from = points[0];
    let own: Vec<Point> = points.iter().map(|&point| minus(point, from)).collect();
    let (mut area, mut sum, mut spread) = (0.0, Point { x: 0.0, y: 0.0 }, [0.0; 3]);
    for (&one, &next) in own.iter().zip(own.iter().cycle().skip(1)) {
        let part = cross(one, next);
        area += part / 2.0;
        sum = plus(sum, times(plus(one, next), part / 6.0));
        spread[0] += part * (one.x * one.x + one.x * next.x + next.x * next.x) / 12.0;
        spread[1] += part * (one.y * one.y + one.y * next.y + next.y * next.y) / 12.0;
        spread[2] += part * (2.0 * (one.x * one.y + next.x * next.y) + one.x * next.y + next.x * one.y) / 24.0;
    }
    if area.abs() < NARROWEST * NARROWEST {
        return None;
    }
    let middle = times(sum, 1.0 / area);
    let across = spread[0] / area - middle.x * middle.x;
    let down = spread[1] / area - middle.y * middle.y;
    let both = spread[2] / area - middle.x * middle.y;
    let (half, apart) = ((across + down) / 2.0, ((across - down) / 2.0).hypot(both));
    let (mut wide, mut narrow) = (2.0 * (half + apart).sqrt(), 2.0 * (half - apart).max(0.0).sqrt());
    let mut angle = (2.0 * both).atan2(across - down) / 2.0;
    if wide - narrow < trust.curve / 2.0 {
        (wide, narrow, angle) = ((wide * narrow).sqrt(), (wide * narrow).sqrt(), 0.0);
    }
    if narrow < NARROWEST {
        return None;
    }
    let way = Point { x: angle.cos(), y: angle.sin() };
    let beside = Point { x: -way.y, y: way.x };
    let (mut most, mut squares) = (0.0_f64, 0.0);
    for point in calmed(&own, trust.calmed) {
        let place = minus(point, middle);
        let (x, y) = (dot(place, way) / wide, dot(place, beside) / narrow);
        let steep = 2.0 * (x / wide).hypot(y / narrow);
        let off = (x * x + y * y - 1.0).abs() / steep.max(1e-9);
        most = most.max(off);
        squares += off * off;
    }
    if most > 2.0 * trust.curve || (squares / own.len() as f64).sqrt() > 0.6 * trust.curve {
        return None;
    }
    let (way, beside) = (times(way, wide), times(beside, if area > 0.0 { narrow } else { -narrow }));
    let middle = plus(middle, from);
    let mut path = vec![Segment::Move(plus(middle, way))];
    let turns = [way, beside, times(way, -1.0), times(beside, -1.0), way];
    for two in turns.windows(2) {
        let (here, next) = (plus(middle, two[0]), plus(middle, two[1]));
        path.push(Segment::Curve(plus(here, times(two[1], HANDLE)), plus(next, times(two[0], HANDLE)), next));
    }
    path.push(Segment::Close);
    Some(path)
}

/// A closed curve without a corner.
fn round(points: &[Point], trust: Trust) -> Vec<Segment> {
    let many = points.len();
    let top = (0..many).min_by(|&one, &other| points[one].y.total_cmp(&points[other].y)).unwrap_or(0);
    let mut own: Vec<Point> = points[top..].iter().chain(&points[..=top]).copied().collect();
    let reach = (many / 12).clamp(2, 3 * trust.reach);
    let way = unit(minus(own[reach], own[many - reach]));
    let middle = times(plus(plus(own[0], own[1]), own[many - 1]), 1.0 / 3.0);
    if long(minus(middle, own[0])) < 0.3 {
        own[0] = middle;
        own[many] = middle;
    }
    let mut path = vec![Segment::Move(own[0])];
    fitted(&own, Some(way), Some(way), trust, &mut path);
    path.push(Segment::Close);
    path
}

fn on([from, one, other, to]: [Point; 4], part: f64) -> Point {
    let rest = 1.0 - part;
    let weights = [rest * rest * rest, 3.0 * rest * rest * part, 3.0 * rest * part * part, part * part * part];
    let x = from.x * weights[0] + one.x * weights[1] + other.x * weights[2] + to.x * weights[3];
    let y = from.y * weights[0] + one.y * weights[1] + other.y * weights[2] + to.y * weights[3];
    Point { x, y }
}

/// As few curves as stay near the points, after Philip Schneider's «An algorithm for automatically fitting digitized curves»
/// (1990). The ways at both ends are kept where they are known.
fn fitted(points: &[Point], begin: Option<Point>, finish: Option<Point>, trust: Trust, path: &mut Vec<Segment>) {
    let last = points.len() - 1;
    if last < 2 {
        path.push(Segment::Line(points[last]));
        return;
    }
    // One curve does not turn by much more than a quarter of a circle.
    let stride = trust.reach.min(last / 2).max(1);
    let ways: Vec<Point> =
        (0..=last).step_by(stride).map(|at| unit(minus(points[(at + stride).min(last)], points[at]))).collect();
    let mut turned = vec![0.0];
    for two in ways.windows(2).take(ways.len().saturating_sub(2)) {
        let turn = cross(two[0], two[1]).atan2(dot(two[0], two[1]));
        turned.push(turned[turned.len() - 1] + turn.abs());
    }
    const MOST: f64 = 1.75;
    let whole = turned[turned.len() - 1];
    let parts = (whole / MOST).ceil().max(1.0) as usize;
    let mut from = 0;
    let mut way = begin;
    for part in 1..=parts {
        let (to, next) = if part == parts {
            (last, finish)
        } else {
            let goal = whole * part as f64 / parts as f64;
            let at = turned.iter().position(|turned| *turned >= goal).unwrap_or(turned.len() - 1) * stride;
            if at < from + 3 || at + 3 > last {
                continue;
            }
            (at, Some(way_at(points, at, trust.reach)))
        };
        fit(&points[from..=to], way, next, trust, path);
        (from, way) = (to, next);
    }
}

/// The way of a curve at one of its points.
fn way_at(points: &[Point], at: usize, reach: usize) -> Point {
    let reach = reach.min(at).min(points.len() - 1 - at).max(1);
    let sum = (1..=reach).fold(Point { x: 0.0, y: 0.0 }, |sum, by| plus(sum, minus(points[at + by], points[at - by])));
    unit(sum)
}

fn fit(points: &[Point], begin: Option<Point>, finish: Option<Point>, trust: Trust, path: &mut Vec<Segment>) {
    let last = points.len() - 1;
    let (from, to) = (points[0], points[last]);
    let whole = long(minus(to, from));
    if last < 2 {
        path.push(Segment::Line(to));
        return;
    }
    // Where each point lies along the curve, at first by the way that was gone.
    let mut places = vec![0.0; points.len()];
    for at in 1..=last {
        places[at] = places[at - 1] + long(minus(points[at], points[at - 1]));
    }
    let gone = places[last].max(1e-9);
    places.iter_mut().for_each(|place| *place /= gone);
    let mut curve = [from; 4];
    let mut worst = (f64::INFINITY, last / 2);
    const ROUNDS: usize = 8;
    for _ in 0..ROUNDS {
        curve = nearest(points, &places, begin, finish, gone);
        worst = (0.0, last / 2);
        for (at, point) in points.iter().enumerate().take(last).skip(1) {
            let off = long(minus(on(curve, places[at]), *point));
            if off > worst.0 {
                worst = (off, at);
            }
        }
        if worst.0 <= trust.curve * 0.6 || worst.0 > trust.curve * 8.0 {
            break;
        }
        for (place, point) in places.iter_mut().zip(points).take(last).skip(1) {
            *place = nearer(curve, *point, *place);
        }
    }
    if worst.0 <= trust.curve || last < 5 || whole < 1.5 && gone < 3.0 {
        path.push(Segment::Curve(curve[1], curve[2], to));
        return;
    }
    let middle = worst.1.clamp(2, last - 2);
    let way = way_at(points, middle, trust.reach);
    fit(&points[..=middle], begin, Some(way), trust, path);
    fit(&points[middle..], Some(way), finish, trust, path);
}

/// The curve with the least squares. A known way leaves only its length open.
fn nearest(points: &[Point], places: &[f64], begin: Option<Point>, finish: Option<Point>, gone: f64) -> [Point; 4] {
    let last = points.len() - 1;
    let (from, to) = (points[0], points[last]);
    let zero = Point { x: 0.0, y: 0.0 };
    let mut sums = [0.0; 3];
    let mut rights = [zero; 2];
    for (point, &part) in points.iter().zip(places).take(last).skip(1) {
        let rest = 1.0 - part;
        let (one, other) = (3.0 * rest * rest * part, 3.0 * rest * part * part);
        let fixed = plus(times(from, rest * rest * rest + one), times(to, part * part * part + other));
        let off = minus(*point, fixed);
        sums = [sums[0] + one * one, sums[1] + one * other, sums[2] + other * other];
        rights = [plus(rights[0], times(off, one)), plus(rights[1], times(off, other))];
    }
    let [a, b, c] = sums;
    let third = gone / 3.0;
    let known = |way: Point| times(way, third);
    let (one, other) = match (begin, finish) {
        (Some(begin), Some(finish)) => {
            let turn = dot(begin, finish);
            let (right, left) = (dot(rights[0], begin), -dot(rights[1], finish));
            let whole = a * c - b * b * turn * turn;
            let (one, other) = ((right * c + left * b * turn) / whole, (left * a + right * b * turn) / whole);
            (times(begin, one), times(finish, -other))
        }
        (Some(begin), None) => {
            // The other handle is free: its best place for any length of this one.
            let one = (dot(rights[0], begin) - b * dot(rights[1], begin) / c) / (a - b * b / c);
            let first = times(begin, one);
            (first, times(minus(rights[1], times(first, b)), 1.0 / c))
        }
        (None, Some(finish)) => {
            let other = (dot(rights[1], finish) - b * dot(rights[0], finish) / a) / (c - b * b / a);
            let second = times(finish, other);
            (times(minus(rights[0], times(second, b)), 1.0 / a), second)
        }
        (None, None) => {
            let whole = a * c - b * b;
            let one = times(minus(times(rights[0], c), times(rights[1], b)), 1.0 / whole);
            (one, times(minus(times(rights[1], a), times(rights[0], b)), 1.0 / whole))
        }
    };
    // Few points can tell nothing sensible.
    let is_good = |handle: Point, way: Option<Point>, is_end: bool| {
        let sign = if is_end { -1.0 } else { 1.0 };
        let length = long(handle);
        length.is_finite() && length < 1.5 * gone && way.is_none_or(|way| dot(way, handle) * sign > 0.02 * gone)
    };
    let straight = unit(minus(to, from));
    let one = if is_good(one, begin, false) { one } else { known(begin.unwrap_or(straight)) };
    let other = if is_good(other, finish, true) { other } else { times(known(finish.unwrap_or(straight)), -1.0) };
    [from, plus(from, one), plus(to, other), to]
}

/// The place on the curve that is nearer to the point, by one step of Newton's.
fn nearer(curve: [Point; 4], point: Point, part: f64) -> f64 {
    let rest = 1.0 - part;
    let [from, one, other, to] = curve;
    let (a, b, c) = (minus(one, from), minus(other, one), minus(to, other));
    let first = times(plus(plus(times(a, rest * rest), times(b, 2.0 * rest * part)), times(c, part * part)), 3.0);
    let second = times(plus(times(minus(b, a), rest), times(minus(c, b), part)), 6.0);
    let off = minus(on(curve, part), point);
    let slope = dot(first, first) + dot(off, second);
    if slope.abs() < 1e-9 { part } else { (part - dot(off, first) / slope).clamp(0.0, 1.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ellipse(wide: f64, narrow: f64, angle: f64, shake: f64) -> Vec<Point> {
        // The border of a picture has a point for every dot, wherever it bends.
        let mut turns = vec![0.0_f64];
        while let Some(&turn) = turns.last().filter(|&&turn| turn < std::f64::consts::TAU) {
            turns.push(turn + 1.0 / (wide * turn.sin()).hypot(narrow * turn.cos()));
        }
        turns.pop();
        let place = |(at, turn): (usize, f64)| {
            let shaken = if at.is_multiple_of(2) { shake } else { -shake };
            let (x, y) = ((wide + shaken) * turn.cos(), (narrow + shaken) * turn.sin());
            Point { x: 300.0 + x * angle.cos() - y * angle.sin(), y: 200.0 + x * angle.sin() + y * angle.cos() }
        };
        turns.into_iter().enumerate().map(place).collect()
    }

    #[test]
    fn a_circle_and_an_ellipse_are_four_curves() {
        for (wide, narrow, angle) in [(80.0, 80.0, 0.0), (60.0, 20.0, 0.6), (5.0, 5.0, 0.0)] {
            for is_turned in [false, true] {
                let mut points = ellipse(wide, narrow, angle, 0.05);
                if is_turned {
                    points.reverse();
                }
                let path = around(&points, Trust::SOFT);
                assert_eq!(path.len(), 6, "{wide} {narrow}");
                let (made, meant) = (area_of(&path), area(points.iter().copied()));
                assert!((made / meant - 1.0).abs() < 0.01, "{made} {meant}");
            }
        }
    }

    #[test]
    fn what_is_only_nearly_an_ellipse_stays_what_it_is() {
        let mut points = ellipse(50.0, 50.0, 0.0, 0.0);
        for point in &mut points {
            point.y += ((point.x - 300.0) / 12.0).sin() * 1.5;
        }
        assert!(oval(&points, Trust::SOFT).is_none());
    }
}
