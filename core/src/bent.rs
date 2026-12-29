//! Finds a bent sheet of paper in a photo and lays it flat.
//!
//! Paper bends one way only: straight lines run across the bend, all in the same direction. In a photo they meet in one point,
//! where the two straight edges meet. All of them are as long as the sheet, so that they tell how far away each one is, and
//! that tells the way of the bent edges in space.

use std::thread;

use crate::corners::{Small, is_lighter_inside, slopes, snapped};
use crate::vector::Point;

/// The edges of a sheet, beginning with the upper one and going round to the right. Each begins where the last one ends. In
/// parts of the picture.
#[derive(Clone, Debug)]
pub struct Outline([Vec<Point>; 4]);

type Space = [f64; 3];

/// How many places of an edge are known.
const PLACES: usize = 65;

/// How the light grows from dot to dot.
struct Light {
    slopes: Vec<(f64, f64, f64)>,
    width: usize,
    height: usize,
}

impl Light {
    /// Across and down, between dots too.
    fn at(&self, at: Point) -> (f64, f64) {
        let place = |number: f64, count: usize| {
            let number = number.clamp(0.0, (count - 1) as f64);
            let whole = (number as usize).min(count - 2);
            (whole, number - whole as f64)
        };
        let ((x, right), (y, down)) = (place(at.x, self.width), place(at.y, self.height));
        let mut sum = (0.0, 0.0);
        for (step, part) in [
            (0, (1.0 - right) * (1.0 - down)),
            (1, right * (1.0 - down)),
            (self.width, (1.0 - right) * down),
            (self.width + 1, right * down),
        ] {
            let (_, across, down) = self.slopes[y * self.width + x + step];
            sum = (sum.0 + across * part, sum.1 + down * part);
        }
        sum
    }
}

/// A line from one corner to the next, and the way to the middle of the sheet.
#[derive(Clone, Copy)]
struct Chord {
    from: Point,
    way: (f64, f64),
    inward: (f64, f64),
    length: f64,
}

impl Chord {
    fn new(from: Point, to: Point, middle: Point) -> Self {
        let length = apart(from, to).max(1e-9);
        let way = ((to.x - from.x) / length, (to.y - from.y) / length);
        let inward = (-way.1, way.0);
        let is_inward = (middle.x - from.x) * inward.0 + (middle.y - from.y) * inward.1 > 0.0;
        Self { from, way, inward: if is_inward { inward } else { (way.1, -way.0) }, length }
    }

    /// How far along, in parts of it, and how far off.
    fn told(&self, at: Point) -> (f64, f64) {
        let (x, y) = (at.x - self.from.x, at.y - self.from.y);
        ((x * self.way.0 + y * self.way.1) / self.length, x * self.inward.0 + y * self.inward.1)
    }

    fn at(&self, along: f64, off: f64) -> Point {
        let along = along * self.length;
        Point {
            x: self.from.x + self.way.0 * along + self.inward.0 * off,
            y: self.from.y + self.way.1 * along + self.inward.1 * off,
        }
    }
}

fn apart(one: Point, other: Point) -> f64 {
    (one.x - other.x).hypot(one.y - other.y)
}

fn mix(one: Point, other: Point, share: f64) -> Point {
    Point { x: one.x + (other.x - one.x) * share, y: one.y + (other.y - one.y) * share }
}

fn middle_of(corners: &[Point; 4]) -> Point {
    mix(mix(corners[0], corners[2], 0.5), mix(corners[1], corners[3], 0.5), 0.5)
}

/// The place on a line of points, in parts of their number.
fn on(points: &[Point], share: f64) -> Point {
    let place = share.clamp(0.0, 1.0) * (points.len() - 1) as f64;
    let whole = (place as usize).min(points.len() - 2);
    mix(points[whole], points[whole + 1], place - whole as f64)
}

/// How far it leaves the straight line between its ends, in parts of that.
fn bow(points: &[Point]) -> f64 {
    let (from, to) = (points[0], points[points.len() - 1]);
    let chord = Chord::new(from, to, from);
    points.iter().map(|at| chord.told(*at).1.abs()).fold(0.0, f64::max) / chord.length
}

/// How much the middle half of an edge bends, in parts of the edge. A corner that was missed bends only an end of it.
fn middle_bow(points: &[Point]) -> f64 {
    let middle = &points[points.len() / 4..points.len() * 3 / 4];
    let count = middle.len() as f64;
    let (x, y) = middle.iter().fold((0.0, 0.0), |sum, at| (sum.0 + at.x / count, sum.1 + at.y / count));
    let (wide, high, both) = middle.iter().fold((0.0, 0.0, 0.0), |sum, at| {
        let (x, y) = (at.x - x, at.y - y);
        (sum.0 + x * x, sum.1 + y * y, sum.2 + x * y)
    });
    // The straight line that lies nearest to all of them.
    let turn = 0.5 * (2.0 * both).atan2(wide - high);
    let off = middle.iter().map(|at| (at.y - y) * turn.cos() - (at.x - x) * turn.sin());
    let (least, most) = off.fold((f64::MAX, f64::MIN), |ends, off| (ends.0.min(off), ends.1.max(off)));
    (most - least) / apart(points[0], points[points.len() - 1]).max(1e-9)
}

/// Nothing, unless all that is known of paper holds: a page that lost a part is worse than one that is bent.
pub fn find(picture: &Small) -> Option<Outline> {
    const LEVELS: [f64; 3] = [4.0, 7.0, 11.0];
    const LARGEST: usize = 4;
    const LEAST: f64 = 0.05;
    const MOST: f64 = 0.97;
    let (width, height) = (picture.width, picture.height);
    if width < 32 || height < 32 {
        return None;
    }
    let light = Light { slopes: slopes(picture), width, height };
    let field = Field { width, height };
    for level in LEVELS {
        let calm: Vec<bool> = light.slopes.iter().map(|slope| slope.0 < level).collect();
        for part in field.parts(&field.shrunk(calm, 1), LARGEST) {
            let whole = field.filled(field.grown(part, 2));
            let Some(whole) = field.parts(&field.grown(field.shrunk(whole, 5), 5), 1).pop() else { continue };
            let count = whole.iter().filter(|is| **is).count() as f64 / (width * height) as f64;
            if !(LEAST..MOST).contains(&count) {
                continue;
            }
            if let Some(edges) = edges(&field.border(&whole), &light).filter(|edges| is_sheet(edges, picture, &light)) {
                let part = |at: &Point| Point { x: (at.x + 0.5) / width as f64, y: (at.y + 0.5) / height as f64 };
                return Some(Outline(edges.map(|edge| edge.iter().map(part).collect())));
            }
        }
    }
    None
}

/// Dots of a picture that belong to something or not.
struct Field {
    width: usize,
    height: usize,
}

impl Field {
    /// The four beside a dot, as far as they are there.
    fn beside(&self, at: usize) -> impl Iterator<Item = usize> + use<> {
        let (x, y, width) = (at % self.width, at / self.width, self.width);
        let (has_right, has_lower) = (x + 1 < width, y + 1 < self.height);
        [(x > 0).then(|| at - 1), has_right.then_some(at + 1), (y > 0).then(|| at - width), has_lower.then_some(at + width)]
            .into_iter()
            .flatten()
    }

    fn grown(&self, mut dots: Vec<bool>, times: usize) -> Vec<bool> {
        for _ in 0..times {
            dots = (0..dots.len()).map(|at| dots[at] || self.beside(at).any(|at| dots[at])).collect();
        }
        dots
    }

    /// What lies beyond the picture counts as none of it.
    fn shrunk(&self, mut dots: Vec<bool>, times: usize) -> Vec<bool> {
        for _ in 0..times {
            dots = (0..dots.len()).map(|at| dots[at] && self.beside(at).filter(|at| dots[*at]).count() == 4).collect();
        }
        dots
    }

    /// The largest parts that hang together, the largest first.
    fn parts(&self, dots: &[bool], most: usize) -> Vec<Vec<bool>> {
        let mut left = dots.to_vec();
        let mut parts: Vec<Vec<usize>> = Vec::new();
        for start in 0..left.len() {
            if left[start] {
                parts.push(self.reached(&mut left, vec![start]));
            }
        }
        parts.sort_by_key(|part| std::cmp::Reverse(part.len()));
        parts.truncate(most);
        let drawn = |part: Vec<usize>| {
            let mut dots = vec![false; left.len()];
            part.into_iter().for_each(|at| dots[at] = true);
            dots
        };
        parts.into_iter().map(drawn).collect()
    }

    /// All that can be reached from there; it is taken out of `left`.
    fn reached(&self, left: &mut [bool], mut found: Vec<usize>) -> Vec<usize> {
        found.iter().for_each(|at| left[*at] = false);
        let mut next = 0;
        while let Some(&at) = found.get(next) {
            next += 1;
            for beside in self.beside(at) {
                if std::mem::take(&mut left[beside]) {
                    found.push(beside);
                }
            }
        }
        found
    }

    /// Without holes, such as those that letters make.
    fn filled(&self, dots: Vec<bool>) -> Vec<bool> {
        let mut left: Vec<bool> = dots.iter().map(|is| !is).collect();
        let is_at_the_end = |at: usize| {
            let (x, y) = (at % self.width, at / self.width);
            x == 0 || y == 0 || x + 1 == self.width || y + 1 == self.height
        };
        let start = (0..left.len()).filter(|at| left[*at] && is_at_the_end(*at)).collect();
        self.reached(&mut left, start);
        dots.iter().zip(left).map(|(is, is_hole)| *is || is_hole).collect()
    }

    fn border(&self, dots: &[bool]) -> Vec<Point> {
        let is_border = |at: &usize| dots[*at] && self.beside(*at).filter(|at| dots[*at]).count() < 4;
        (0..dots.len()).filter(is_border).map(|at| Point { x: (at % self.width) as f64, y: (at / self.width) as f64 }).collect()
    }
}

/// The largest shape with four corners in all these points: the first guess at the corners of the sheet, the upper left one
/// first and then round to the right.
fn four(points: &[Point]) -> Option<[Point; 4]> {
    let around = hull(points);
    let count = around.len();
    let off = |from: Point, to: Point, at: Point| (to.x - from.x) * (at.y - from.y) - (to.y - from.y) * (at.x - from.x);
    let mut best = (0.0, None);
    for one in 0..count {
        for other in one + 2..count {
            let farthest = |mut places: std::iter::Chain<std::ops::Range<usize>, std::ops::Range<usize>>| {
                places.try_fold((0.0, one), |best: (f64, usize), place| {
                    let off = off(around[one], around[other], around[place]).abs();
                    Some(if off > best.0 { (off, place) } else { best })
                })
            };
            let (near, next) = farthest((one + 1..other).chain(0..0))?;
            let (far, last) = farthest((other + 1..count).chain(0..one))?;
            if near > 0.0 && far > 0.0 && near + far > best.0 {
                best = (near + far, Some([one, next, other, last].map(|place| around[place])));
            }
        }
    }
    best.1.map(from_upper_left)
}

/// Round to the right, as seen on a screen.
fn from_upper_left(mut corners: [Point; 4]) -> [Point; 4] {
    let first = (0..4)
        .min_by(|one, other| (corners[*one].x + corners[*one].y).total_cmp(&(corners[*other].x + corners[*other].y)))
        .unwrap_or(0);
    corners.rotate_left(first);
    corners
}

/// The points that a string round all of them would touch, round to the right as seen on a screen.
fn hull(points: &[Point]) -> Vec<Point> {
    let mut points = points.to_vec();
    points.sort_by(|one, other| one.x.total_cmp(&other.x).then(one.y.total_cmp(&other.y)));
    let half = |points: &mut dyn Iterator<Item = Point>| {
        let mut out: Vec<Point> = Vec::new();
        for at in points {
            while let [.., before, last] = out[..]
                && (last.x - before.x) * (at.y - before.y) - (last.y - before.y) * (at.x - before.x) <= 0.0
            {
                out.pop();
            }
            out.push(at);
        }
        out.pop();
        out
    };
    let mut all = half(&mut points.iter().copied());
    all.extend(half(&mut points.iter().rev().copied()));
    all
}

/// The four edges in dots, with corners where they cross.
fn edges(border: &[Point], light: &Light) -> Option<[Vec<Point>; 4]> {
    const TURNS: usize = 4;
    let mut corners = four(border)?;
    let mut edges = traced(&corners, border, light)?;
    for _ in 1..TURNS {
        let next = [0, 1, 2, 3].map(|place| edges[place][0]);
        let moved = (0..4).map(|place| apart(corners[place], next[place])).fold(0.0, f64::max);
        corners = next;
        edges = traced(&corners, border, light)?;
        if moved < 1.0 {
            break;
        }
    }
    Some(edges)
}

fn traced(corners: &[Point; 4], border: &[Point], light: &Light) -> Option<[Vec<Point>; 4]> {
    /// In parts of the edge, so far round corners reach.
    const END: f64 = 0.02;
    const FARTHEST: f64 = 0.16;
    const REACH: i32 = 12;
    const LEAST_SLOPE: f64 = 2.0;
    const FEWEST: usize = 20;
    const SHOWN: f64 = 0.8;
    const STEPS: usize = 50;
    const COVERED: usize = 40;
    const ROUGHEST: f64 = 1.2;
    const BEYOND: usize = 12;
    let middle = middle_of(corners);
    let mut lines = Vec::new();
    for place in 0..4 {
        let chord = Chord::new(corners[place], corners[(place + 1) % 4], middle);
        let near = border.iter().map(|at| chord.told(*at));
        let near: Vec<_> =
            near.filter(|(along, off)| (END..1.0 - END).contains(along) && off.abs() < FARTHEST * chord.length).collect();
        // From each place to where it grows light the most.
        let steepest = |&(along, off): &(f64, f64)| {
            let steps = (-REACH..=REACH).map(|step| off + f64::from(step) / 2.0);
            let all = steps.map(|off| {
                let (across, down) = light.at(chord.at(along, off));
                (across * chord.inward.0 + down * chord.inward.1, off)
            });
            let (slope, off) = all.max_by(|one, other| one.0.total_cmp(&other.0))?;
            (slope >= LEAST_SLOPE).then_some((along, off))
        };
        let found: Vec<_> = near.iter().filter_map(steepest).collect();
        let mut covered = [false; STEPS];
        found.iter().for_each(|(along, _)| covered[((along * STEPS as f64) as usize).min(STEPS - 1)] = true);
        if near.len() < FEWEST
            || (found.len() as f64) < SHOWN * near.len() as f64
            || covered.iter().filter(|is| **is).count() < COVERED
        {
            return None;
        }
        let places: Vec<f64> = (0..=100 + 2 * BEYOND).map(|step| (step as f64 - BEYOND as f64) / 100.0).collect();
        let (offs, rough) = smooth(&found, &places, END + 0.01)?;
        if rough > ROUGHEST {
            return None;
        }
        lines.push(places.iter().zip(offs).map(|(along, off)| chord.at(*along, off)).collect::<Vec<_>>());
    }
    let mut meetings = Vec::new();
    for place in 0..4 {
        meetings.push(meeting(&lines[(place + 3) % 4], &lines[place], 2 * BEYOND + 3)?);
    }
    let edge = |place: usize| {
        let line = &lines[place];
        let (from, to) = (meetings[place].1, meetings[(place + 1) % 4].0);
        let last = (line.len() - 1) as f64;
        (0..PLACES).map(|step| on(line, (from + (to - from) * step as f64 / (PLACES - 1) as f64) / last)).collect()
    };
    Some([0, 1, 2, 3].map(edge))
}

/// How far off the line is at these places, and how far the points lie from it. Round each place a curve is laid through the
/// points near it; those that lie apart from the others count less. Before `end` and as far from the other end it goes on
/// straight.
fn smooth(points: &[(f64, f64)], places: &[f64], end: f64) -> Option<(Vec<f64>, f64)> {
    const WIDTH: f64 = 0.07;
    const TURNS: usize = 3;
    const LEAST_ROUGH: f64 = 0.25;
    let mut trust = vec![1.0; points.len()];
    let at = |place: f64, trust: &[f64]| {
        let inside = place.clamp(end, 1.0 - end);
        let mut sums = [0.0; 5];
        let mut wanted = [0.0; 3];
        for ((along, off), trust) in points.iter().zip(trust) {
            let away = (along - inside) / WIDTH;
            if away.abs() > 5.0 {
                continue;
            }
            let mut weight = (-away * away / 2.0).exp() * trust;
            for power in 0..5 {
                sums[power] += weight;
                if power < 3 {
                    wanted[power] += weight * off;
                }
                weight *= away;
            }
        }
        let [height, slope, _] = solved(sums, wanted)?;
        Some(height + slope * (place - inside) / WIDTH)
    };
    let mut rough = 0.0;
    for _ in 0..TURNS {
        let off: Option<Vec<f64>> = points.iter().map(|(along, off)| Some((off - at(*along, &trust)?).abs())).collect();
        let off = off?;
        let mut sorted = off.clone();
        sorted.sort_by(f64::total_cmp);
        rough = sorted[sorted.len() / 2];
        let near = 3.0 * (1.5 * rough).max(LEAST_ROUGH);
        trust = off.iter().map(|off| (1.0 + (off / near).powi(2)).powi(-2)).collect();
    }
    Some((places.iter().map(|place| at(*place, &trust)).collect::<Option<_>>()?, rough))
}

/// The curve of the second degree with these sums of powers.
fn solved(sums: [f64; 5], wanted: [f64; 3]) -> Option<[f64; 3]> {
    let [a, b, c, d, e] = sums;
    let columns = [[a, b, c], [b, c, d], [c, d, e]];
    let whole = volume(columns[0], columns[1], columns[2]);
    if whole.abs() < 1e-12 {
        return None;
    }
    Some([
        volume(wanted, columns[1], columns[2]) / whole,
        volume(columns[0], wanted, columns[2]) / whole,
        volume(columns[0], columns[1], wanted) / whole,
    ])
}

/// Where the end of one line crosses the beginning of the next, in steps of each.
fn meeting(one: &[Point], next: &[Point], reach: usize) -> Option<(f64, f64)> {
    let last = one.len() - 1;
    for end in (last - reach..last).rev() {
        for start in 0..reach {
            let (p, r) = (one[end], (one[end + 1].x - one[end].x, one[end + 1].y - one[end].y));
            let (q, s) = (next[start], (next[start + 1].x - next[start].x, next[start + 1].y - next[start].y));
            let area = r.0 * s.1 - r.1 * s.0;
            let (x, y) = (q.x - p.x, q.y - p.y);
            let (on_one, on_next) = ((x * s.1 - y * s.0) / area, (x * r.1 - y * r.0) / area);
            if [on_one, on_next].iter().all(|part| (-1e-3..=1.001).contains(part)) {
                return Some((end as f64 + on_one, start as f64 + on_next));
            }
        }
    }
    None
}

/// Whether paper can look like that, and whether it is bent: a straight sheet that was not found has a reason for it.
fn is_sheet(edges: &[Vec<Point>; 4], picture: &Small, light: &Light) -> bool {
    const LEAST: f64 = 0.005;
    const MOST: f64 = 0.15;
    /// In a round thing the edges run into one another.
    const LEAST_TURN: f64 = 0.75;
    /// Both edges across the bend together.
    const LEAST_IN_THE_MIDDLE: f64 = 0.006;
    let middle = [0, 1, 2, 3].map(|place| middle_bow(&edges[place]));
    if (middle[0] + middle[2]).max(middle[1] + middle[3]) < LEAST_IN_THE_MIDDLE {
        return false;
    }
    let bows = [0, 1, 2, 3].map(|place| bow(&edges[place]));
    let most = bows.iter().copied().fold(0.0, f64::max);
    if !(LEAST..MOST).contains(&most) {
        return false;
    }
    let has_corners = (0..4).all(|place| {
        let (before, next) = (&edges[(place + 3) % 4], &edges[place]);
        let way = |from: Point, to: Point| (to.y - from.y).atan2(to.x - from.x);
        let turn = way(next[0], next[4]) - way(before[PLACES - 5], before[PLACES - 1]);
        turn.sin() > 0.0 && turn.cos() < LEAST_TURN
    });
    let corners = [0, 1, 2, 3].map(|place| edges[place][0]);
    has_corners
        && !goes_on(edges, light)
        && is_lighter_inside(picture, middle_of(&corners), |place, share| on(&edges[place], share))
        && Unrolled::of(edges, (picture.width as f64, picture.height as f64)).is_some()
}

/// Whether the two edges beside another one go on beyond it: then that is not the end of the sheet but a dark band on it.
fn goes_on(edges: &[Vec<Point>; 4], light: &Light) -> bool {
    const FROM: usize = 3;
    const STEPS: usize = 12;
    const STRONG: f64 = 0.4;
    const SHOWN: usize = 8;
    let strength = |at: Point, way: (f64, f64)| {
        let across = |off: f64| light.at(Point { x: at.x - way.1 * off, y: at.y + way.0 * off });
        let steps = [-2.0, -1.0, 0.0, 1.0, 2.0].map(across);
        steps.iter().map(|(x, y)| (y * way.0 - x * way.1).abs()).fold(0.0, f64::max)
    };
    // In hundredths of the edge, from its end outwards.
    let beyond = |end: Point, before: Point, edge: &[Point]| {
        let length = apart(end, before).max(1e-9);
        let way = ((end.x - before.x) / length, (end.y - before.y) / length);
        let step = apart(edge[0], edge[PLACES - 1]) / 100.0;
        let mut own: Vec<_> = edge.iter().skip(4).step_by(4).map(|at| strength(*at, way)).collect();
        own.sort_by(f64::total_cmp);
        let least = STRONG * own[own.len() / 2];
        let places = (FROM..FROM + STEPS).map(|number| number as f64 * step);
        let shown = places
            .map(|far| Point { x: end.x + way.0 * far, y: end.y + way.1 * far })
            .filter(|at| at.x >= 0.0 && at.y >= 0.0 && at.x < light.width as f64 && at.y < light.height as f64)
            .filter(|at| strength(*at, way) >= least);
        shown.count() >= SHOWN
    };
    (0..4).any(|place| {
        let (before, next) = (&edges[(place + 3) % 4], &edges[(place + 1) % 4]);
        beyond(before[PLACES - 1], before[PLACES - 6], before) && beyond(next[0], next[5], next)
    })
}

impl Outline {
    pub fn around(&self, room: f64) -> (Point, Point) {
        let reach = |of: fn(&Point) -> f64| {
            let all = || self.0.iter().flatten().map(of);
            ((all().fold(1.0, f64::min) - room).max(0.0), (all().fold(0.0, f64::max) + room).min(1.0))
        };
        let ((left, right), (top, bottom)) = (reach(|at| at.x), reach(|at| at.y));
        (Point { x: left, y: top }, Point { x: right, y: bottom })
    }

    pub fn moved(self, of: impl Fn(Point) -> Point + Copy) -> Self {
        Self(self.0.map(|edge| edge.into_iter().map(of).collect()))
    }

    /// As it lies flat, for a picture of this size.
    pub fn unrolled(&self, width: f64, height: f64) -> Option<Unrolled> {
        let edges = [0, 1, 2, 3].map(|place| {
            let edge: &Vec<Point> = &self.0[place];
            edge.iter().map(|at| Point { x: at.x * width, y: at.y * height }).collect()
        });
        Unrolled::of(&edges, (width, height))
    }
}

/// The flat sheet: where each place of it is seen.
pub struct Unrolled {
    /// Along the bend, from one straight edge to the other: how far on the paper, and both ends of the straight line there.
    lines: Vec<(f64, Space, Space)>,
    /// How far the straight edges leave their straight line, at even steps along it.
    offs: [Vec<(f64, f64)>; 2],
    /// Whether the straight lines run from top to bottom.
    stands: bool,
    lens: f64,
    middle: (f64, f64),
    /// In dots of the picture, so that no edge has fewer than it has there.
    pub width: usize,
    pub height: usize,
    /// Height by width.
    pub shape: f64,
}

fn volume(a: Space, b: Space, c: Space) -> f64 {
    let across = cross(a, b);
    across[0] * c[0] + across[1] * c[1] + across[2] * c[2]
}

fn cross(a: Space, b: Space) -> Space {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn length(a: Space) -> f64 {
    a.iter().map(|part| part * part).sum::<f64>().sqrt()
}

fn minus(a: Space, b: Space) -> Space {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn between(a: Space, b: Space, share: f64) -> Space {
    [0, 1, 2].map(|place| a[place] + (b[place] - a[place]) * share)
}

impl Unrolled {
    fn of(edges: &[Vec<Point>; 4], (width, height): (f64, f64)) -> Option<Self> {
        /// Phones see about as wide as a lens of 26 mm on film of 36 mm.
        const USUAL: f64 = 0.72;
        /// The bent edges stand square on the straight lines; more than this and it is no sheet.
        const LEANS: f64 = 0.06;
        /// So far the edges beside the bend may be bent themselves.
        const MOST: f64 = 0.02;
        const TRIM: f64 = 0.003;
        let [top, right, bottom, left] = edges.each_ref().map(|edge| edge.as_slice());
        let turned = |edge: &[Point]| edge.iter().rev().copied().collect::<Vec<_>>();
        let (bottom, left) = (turned(bottom), turned(left));
        let stands = bow(top).max(bow(&bottom)) >= bow(right).max(bow(&left));
        let (from, to, first, last) = if stands {
            (top, bottom.as_slice(), left.as_slice(), right)
        } else {
            (left.as_slice(), right, top, bottom.as_slice())
        };
        if bow(first).max(bow(last)) > MOST {
            return None;
        }
        let lens = USUAL * width.max(height);
        let middle = (width / 2.0, height / 2.0);
        let seen = |at: &Point| [(at.x - middle.0) / lens, (at.y - middle.1) / lens, 1.0];
        let (from, to): (Vec<_>, Vec<_>) = (from.iter().map(seen).collect(), to.iter().map(seen).collect());
        // Where all the straight lines meet.
        let end = PLACES - 1;
        let meet = cross(cross(from[0], to[0]), cross(from[end], to[end]));
        let mut lines: Vec<(f64, Space, Space)> = Vec::new();
        for (place, &one) in from.iter().enumerate() {
            let other = match place {
                0 => to[0],
                _ if place == end => to[end],
                _ => {
                    let through = cross(one, meet);
                    let side = |at: &Space| at[0] * through[0] + at[1] * through[1] + at[2] * through[2];
                    let Some(at) = (0..end).find(|at| (side(&to[*at]) < 0.0) != (side(&to[at + 1]) < 0.0)) else { continue };
                    let (before, after) = (side(&to[at]), side(&to[at + 1]));
                    between(to[at], to[at + 1], before / (before - after))
                }
            };
            // How far away the ends are, when the line between them is 1 long.
            let ratio = length(cross(one, meet)) / length(cross(other, meet));
            let far = 1.0 / length(minus(other.map(|part| part * ratio), one));
            if !far.is_finite() || !ratio.is_finite() {
                return None;
            }
            lines.push((0.0, one.map(|part| part * far), other.map(|part| part * far * ratio)));
        }
        let ways: Vec<_> = lines.iter().map(|(_, one, other)| minus(*other, *one)).collect();
        let way = [0, 1, 2].map(|place| ways.iter().map(|way| way[place]).sum::<f64>());
        let way = way.map(|part| part / length(way));
        let (mut whole, mut leans, mut least, mut most) = (0.0, 0.0, 0.0f64, 0.0f64);
        for place in 1..lines.len() {
            let step = minus(lines[place].1, lines[place - 1].1);
            let along = step[0] * way[0] + step[1] * way[1] + step[2] * way[2];
            whole += (length(step).powi(2) - along * along).max(0.0).sqrt();
            leans += along;
            (least, most) = (least.min(leans), most.max(leans));
            lines[place].0 = whole;
        }
        if lines.len() < PLACES / 2 || most - least > LEANS || !(0.1..10.0).contains(&whole) {
            return None;
        }
        let shape = snapped(if stands { 1.0 / whole } else { whole });
        let long = |edge: &[Point]| edge.windows(2).map(|two| apart(two[0], two[1])).sum::<f64>();
        let (wide, high) = (long(top).max(long(&bottom)), long(&left).max(long(right)));
        let (wide, high) = if high < wide * shape { (wide, wide * shape) } else { (high / shape, high) };
        let offs = [first, last].map(|edge| {
            let chord = Chord::new(edge[0], edge[end], edge[0]);
            let told: Vec<_> = edge.iter().map(|at| chord.told(*at)).collect();
            let off = |share: f64| {
                let after = told.iter().position(|(along, _)| *along >= share).unwrap_or(end).max(1);
                let ((from, off), (to, next)) = (told[after - 1], told[after]);
                let off = off + (next - off) * ((share - from) / (to - from).max(1e-9)).clamp(0.0, 1.0);
                (chord.inward.0 * off, chord.inward.1 * off)
            };
            (0..PLACES).map(|step| off(step as f64 / end as f64)).collect()
        });
        // A little smaller, so that nothing of the table is on the page.
        let trimmed = |from: Space, to: Space| (between(from, to, TRIM), between(from, to, 1.0 - TRIM));
        for (along, one, other) in &mut lines {
            *along = *along / whole * (1.0 + 2.0 * TRIM) - TRIM;
            (*one, *other) = trimmed(*one, *other);
        }
        let (width, height) = (wide.round() as usize, high.round() as usize);
        Some(Self { lines, offs, stands, lens, middle, width: width.max(1), height: height.max(1), shape })
    }

    /// The straight line at a place along the bend, and its number.
    fn line(&self, along: f64) -> (Space, Space) {
        let after = self.lines.partition_point(|line| line.0 < along).clamp(1, self.lines.len() - 1);
        let ((from, one, other), (to, one_next, other_next)) = (self.lines[after - 1], self.lines[after]);
        let share = (along - from) / (to - from).max(1e-12);
        (between(one, one_next, share), between(other, other_next, share))
    }

    fn seen(&self, (one, other): (Space, Space), along: f64, down: f64) -> Point {
        let at = between(one, other, down);
        let off = |side: usize| {
            let place = down.clamp(0.0, 1.0) * (PLACES - 1) as f64;
            let whole = (place as usize).min(PLACES - 2);
            let (from, to, share) = (self.offs[side][whole], self.offs[side][whole + 1], place - whole as f64);
            (from.0 + (to.0 - from.0) * share, from.1 + (to.1 - from.1) * share)
        };
        let (first, last) = (off(0), off(1));
        Point {
            x: at[0] / at[2] * self.lens + self.middle.0 + first.0 + (last.0 - first.0) * along,
            y: at[1] / at[2] * self.lens + self.middle.1 + first.1 + (last.1 - first.1) * along,
        }
    }

    /// The dots of the flat sheet, out of those of the picture with three numbers each.
    pub fn draw(&self, dots: &[u8], width: usize, height: usize) -> Vec<u8> {
        let along: Vec<f64> = {
            let count = if self.stands { self.width } else { self.height };
            (0..count).map(|place| (place as f64 + 0.5) / count as f64).collect()
        };
        let lines: Vec<_> = along.iter().map(|along| self.line(*along)).collect();
        let row = |number: usize, out: &mut [u8]| {
            for (place, out) in out.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                let (at, down) = if self.stands {
                    (place, (number as f64 + 0.5) / self.height as f64)
                } else {
                    (number, (place as f64 + 0.5) / self.width as f64)
                };
                *out = sampled(dots, width, height, self.seen(lines[at], along[at], down));
            }
        };
        let mut out = vec![0; self.width * self.height * 3];
        let hands = thread::available_parallelism().map_or(1, |count| count.get());
        let rows = self.height.div_ceil(hands);
        thread::scope(|scope| {
            for (part, out) in out.chunks_mut(rows * self.width * 3).enumerate() {
                let row = &row;
                scope.spawn(move || {
                    out.chunks_mut(self.width * 3).enumerate().for_each(|(number, out)| row(part * rows + number, out));
                });
            }
        });
        out
    }
}

/// Between the dots, with a curve through the four that lie nearest each way.
fn sampled(dots: &[u8], width: usize, height: usize, at: Point) -> [u8; 3] {
    let weights = |number: f64| {
        let whole = number.floor();
        let part = (number - whole) as f32;
        let (square, cube) = (part * part, part * part * part);
        let weights = [
            (-cube + 2.0 * square - part) / 2.0,
            (3.0 * cube - 5.0 * square + 2.0) / 2.0,
            (-3.0 * cube + 4.0 * square + part) / 2.0,
            (cube - square) / 2.0,
        ];
        (whole as isize, weights)
    };
    let ((x, across), (y, down)) = (weights(at.x - 0.5), weights(at.y - 0.5));
    let mut sum = [0.0f32; 3];
    for (row, down) in down.iter().enumerate() {
        let row = (y + row as isize - 1).clamp(0, height as isize - 1) as usize * width;
        for (place, across) in across.iter().enumerate() {
            let from = (row + (x + place as isize - 1).clamp(0, width as isize - 1) as usize) * 3;
            for colour in 0..3 {
                sum[colour] += down * across * f32::from(dots[from + colour]);
            }
        }
    }
    sum.map(|number| (number + 0.5) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (usize, usize) = (384, 512);

    /// A light shape on a brown table.
    fn photo(is_paper: impl Fn(f64, f64) -> bool) -> Small {
        let (width, height) = SIZE;
        let dot = |at: usize| {
            let (x, y) = ((at % width) as f64, (at / width) as f64);
            let places = [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)];
            let part = places.iter().filter(|(right, down)| is_paper(x + right, y + down)).count() as f64 / 4.0;
            [(120.0, 235.0), (85.0, 232.0), (55.0, 225.0)].map(|(table, paper)| (table + (paper - table) * part) as u8)
        };
        Small { width, height, dots: (0..width * height).map(dot).collect() }
    }

    /// Bent upwards in the middle, seen from the front.
    fn is_on_arch(x: f64, y: f64) -> bool {
        let (across, down) = ((x - 192.0) / 130.0, y - 256.0);
        across.abs() <= 1.0 && down.abs() <= 184.0 * (1.0 + 0.08 * (1.0 - across * across))
    }

    #[test]
    fn a_bent_sheet_is_found_and_laid_flat() {
        let found = find(&photo(is_on_arch)).expect("a sheet");
        let Outline(edges) = &found;
        for (place, (x, y)) in [(62.0, 72.0), (322.0, 72.0), (322.0, 440.0), (62.0, 440.0)].into_iter().enumerate() {
            let corner = Point { x: edges[place][0].x * 384.0, y: edges[place][0].y * 512.0 };
            assert!(apart(corner, Point { x, y }) < 1.5, "{place}: {corner:?}");
        }
        let flat = found.unrolled(384.0, 512.0).expect("a flat sheet");
        assert!((flat.shape - 1.41).abs() < 0.05, "{}", flat.shape);
        let seen = |across: f64, down: f64| flat.seen(flat.line(across), across, down);
        // The upper edge follows the arch, and the middle line stays where it is.
        assert!((seen(0.5, 0.0).y - 57.3).abs() < 1.5 && (seen(0.0, 0.0).y - 72.0).abs() < 2.0);
        assert!((seen(0.5, 0.5).y - 256.0).abs() < 1.0 && (seen(0.5, 0.5).x - 192.0).abs() < 1.0);
    }

    #[test]
    fn what_is_no_bent_sheet_is_left_alone() {
        let plate = |x: f64, y: f64| (x - 192.0).hypot(y - 256.0) < 150.0;
        let straight = |x: f64, y: f64| (62.0..322.0).contains(&(x + y / 30.0)) && (72.0..440.0).contains(&(y - x / 20.0));
        let drop = |x: f64, y: f64| (x - 192.0).abs() < (y - 60.0) / 3.0 && (x - 192.0).hypot(y - 350.0) < 130.0;
        assert!(find(&photo(plate)).is_none());
        assert!(find(&photo(straight)).is_none());
        assert!(find(&photo(drop)).is_none());
        assert!(find(&photo(|_, _| false)).is_none());
    }

    #[test]
    fn a_missed_corner_is_no_bend() {
        let line = |off: fn(f64) -> f64| -> Vec<Point> {
            (0..PLACES).map(|at| at as f64 / 64.0).map(|at| Point { x: at * 200.0, y: at * 40.0 + off(at) }).collect()
        };
        assert!(middle_bow(&line(|_| 0.0)) < 1e-9);
        let missed = line(|at| (at - 0.8).max(0.0) * 100.0);
        assert!(bow(&missed) > 0.05 && middle_bow(&missed) < 1e-9);
        assert!(middle_bow(&line(|at| 40.0 * at * (1.0 - at))) > 0.01);
    }

    #[test]
    fn a_sheet_with_a_dark_band_is_not_cut() {
        let mut banded = photo(is_on_arch);
        for y in 0..512 {
            for x in 0..384 {
                let (across, down) = (x as f64 + 0.5, y as f64 + 0.5);
                // The upper fifth is printed black.
                if is_on_arch(across, down) && down < 72.0 + 74.0 {
                    banded.dots[y * 384 + x] = [30, 30, 34];
                }
            }
        }
        if let Some(Outline(edges)) = find(&banded) {
            assert!(edges[0][0].y * 512.0 < 80.0, "{:?}", edges[0][0]);
        }
    }

    #[test]
    fn dots_stay_what_they_are_between_equal_ones() {
        let dots = [40u8, 90, 200].repeat(64);
        assert_eq!(sampled(&dots, 8, 8, Point { x: 3.3, y: 4.8 }), [40, 90, 200]);
        assert_eq!(sampled(&dots, 8, 8, Point { x: -3.0, y: 40.0 }), [40, 90, 200]);
    }
}
