//! Finds the sheet of paper in a photo.

use std::f64::consts::{PI, TAU};

use crate::vector::Point;

/// A small picture in red, green and blue.
pub struct Small {
    pub width: usize,
    pub height: usize,
    pub dots: Vec<[u8; 3]>,
}

/// The longer side of the picture that is looked at. More dots show the lines of the text, not the paper.
pub const LONGEST: usize = 512;

/// The corners of a sheet, beginning with the upper left one and going round to the right, in parts of the picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Corners(pub [Point; 4]);

/// How far from its line a dot of an edge may lie: paper is never quite flat, and no lens draws quite straight.
const NEAR: f64 = 2.5;

/// A dot where it grows light, and the way it does.
struct Edge {
    at: Point,
    angle: f64,
    /// How much lighter it grows from one dot to the next.
    strength: f64,
}

/// A line with the light on the side that its normal shows to: `x * cos + y * sin = distance`.
#[derive(Clone, Copy)]
struct Line {
    angle: f64,
    distance: f64,
}

impl Line {
    fn normal(self) -> (f64, f64) {
        let (sin, cos) = self.angle.sin_cos();
        (cos, sin)
    }

    fn off(self, at: Point) -> f64 {
        let (x, y) = self.normal();
        at.x * x + at.y * y - self.distance
    }

    /// The place on the line, counted along it.
    fn along(self, at: Point) -> f64 {
        let (x, y) = self.normal();
        at.y * x - at.x * y
    }

    fn meets(self, other: Self) -> Option<Point> {
        let ((a, b), (c, d)) = (self.normal(), other.normal());
        let area = a * d - b * c;
        let point =
            Point { x: (self.distance * d - other.distance * b) / area, y: (other.distance * a - self.distance * c) / area };
        (area.abs() > 1e-6).then_some(point)
    }
}

/// A line with what there is of an edge on it.
struct Side {
    line: Line,
    /// How many steps before each one lie on an edge.
    counts: Vec<u32>,
    /// The same with edges that are light on the other side.
    either: Vec<u32>,
    /// The place of the first step.
    start: f64,
}

impl Side {
    fn new(line: Line, edges: &[Edge], reach: f64) -> Self {
        let back = Line { angle: line.angle + PI, distance: -line.distance };
        let steps = (2.0 * reach) as usize + 3;
        let (mut is_edge, mut is_either) = (vec![false; steps], vec![false; steps]);
        for edge in edges {
            let is_on_it = is_on(line, edge);
            if is_on_it || is_on(back, edge) {
                let place = (line.along(edge.at) + reach) as usize;
                // Dots of a leaning line lie more than one step apart.
                let around = place.saturating_sub(1)..=(place + 1).min(steps - 1);
                is_either[around.clone()].fill(true);
                if is_on_it {
                    is_edge[around].fill(true);
                }
            }
        }
        Self { line, counts: counted(&is_edge), either: counted(&is_either), start: -reach }
    }

    fn part(&self, counts: &[u32], from: Point, to: Point) -> f64 {
        let step = |at: Point| ((self.line.along(at) - self.start).max(0.0) as usize).min(counts.len() - 1);
        let (from, to) = (step(from).min(step(to)), step(from).max(step(to)));
        f64::from(counts[to] - counts[from]) / (to - from).max(1) as f64
    }

    /// The share of an edge between two places.
    fn share(&self, from: Point, to: Point) -> f64 {
        self.part(&self.counts, from, to)
    }

    fn share_of_either(&self, from: Point, to: Point) -> f64 {
        self.part(&self.either, from, to)
    }
}

fn counted(is_edge: &[bool]) -> Vec<u32> {
    let sum = |sum: &mut u32, is_edge: &bool| {
        *sum += u32::from(*is_edge);
        Some(*sum)
    };
    [0].into_iter().chain(is_edge.iter().scan(0, sum)).collect()
}

fn turn_between(one: f64, other: f64) -> f64 {
    let turn = (one - other).rem_euclid(TAU);
    turn.min(TAU - turn)
}

fn is_on(line: Line, edge: &Edge) -> bool {
    const ALIKE: f64 = 0.3;
    line.off(edge.at).abs() <= NEAR && turn_between(line.angle, edge.angle) <= ALIKE
}

/// Nothing, unless all four sides are certain: a page that lost a part is worse than one that leans.
pub fn find(picture: &Small) -> Option<Corners> {
    let (width, height) = (picture.width as f64, picture.height as f64);
    let mut edges = edges(picture);
    let reach = width.hypot(height);
    let sides_of = |edges: &[Edge]| lines(edges, width, height).into_iter().map(|line| Side::new(line, edges, reach)).collect();
    let sides: Vec<Side> = sides_of(&edges);
    let mut best: Option<(f64, [&Side; 4], [Point; 4])> = None;
    let is_next = |one: &Side, next: &Side| (0.9..2.24).contains(&(next.line.angle - one.line.angle).rem_euclid(TAU));
    // The normals of the four sides turn once round the sheet; the first is the one of least number.
    for (first, one) in sides.iter().enumerate() {
        for two in sides[first + 1..].iter().filter(|two| is_next(one, two)) {
            for three in sides[first + 1..].iter().filter(|three| is_next(two, three)) {
                for four in sides[first + 1..].iter().filter(|four| is_next(three, four) && is_next(four, one)) {
                    let all = [one, two, three, four];
                    let Some((score, corners)) = rated(all, width, height) else { continue };
                    let on = |place: usize, share: f64| mix(corners[place], corners[(place + 1) % 4], share);
                    let middle = mix(mix(corners[0], corners[2], 0.5), mix(corners[1], corners[3], 0.5), 0.5);
                    if best.is_none_or(|(most, ..)| score > most) && is_lighter_inside(picture, middle, on) {
                        best = Some((score, all, corners));
                    }
                }
            }
        }
    }
    let (_, all, corners) = best?;
    edges.iter_mut().for_each(|edge| edge.angle += PI);
    let corners = with_its_band(all, corners, &sides_of(&edges));
    if is_square(&corners) {
        return None;
    }
    let first =
        (0..4).min_by(|&one, &other| (corners[one].x + corners[one].y).total_cmp(&(corners[other].x + corners[other].y)))?;
    Some(Corners([0, 1, 2, 3].map(|place| {
        let corner = corners[(first + place) % 4];
        Point { x: corner.x / width, y: corner.y / height }
    })))
}

/// Whether its sides lie just as those of the picture. No hand holds a phone like that: it is a part of a picture of a screen.
fn is_square(corners: &[Point; 4]) -> bool {
    /// In parts of its length, about a third of a degree.
    const SAME: f64 = 0.006;
    (0..4).all(|place| {
        let (one, next) = (corners[place], corners[(place + 1) % 4]);
        let (wide, high) = ((one.x - next.x).abs(), (one.y - next.y).abs());
        wide.min(high) < (SAME * wide.max(high)).max(1.0)
    })
}

/// The corners of the whole sheet when it has a dark band along one side. The light part ends there, but the sides beside it
/// go on to the end of the band.
fn with_its_band(sides: [&Side; 4], corners: [Point; 4], dark: &[Side]) -> [Point; 4] {
    const WIDEST: f64 = 0.5;
    const ALIKE: f64 = 0.15;
    const SURE: f64 = 0.85;
    let mut best = (NEAR, corners);
    for place in 0..4 {
        let (before, next) = ((place + 3) % 4, (place + 1) % 4);
        let long = (corners[before].x - corners[place].x).hypot(corners[before].y - corners[place].y);
        for end in dark.iter().filter(|end| turn_between(end.line.angle, sides[place].line.angle) < ALIKE) {
            let (Some(one), Some(other)) = (sides[before].line.meets(end.line), end.line.meets(sides[next].line)) else {
                continue;
            };
            let away = -sides[place].line.off(one).max(sides[place].line.off(other));
            let goes_on =
                sides[before].share_of_either(corners[place], one).min(sides[next].share_of_either(corners[next], other));
            if away > best.0 && away < WIDEST * long && goes_on >= SURE && end.share(one, other) >= SURE {
                let mut whole = corners;
                (whole[place], whole[next]) = (one, other);
                best = (away, whole);
            }
        }
    }
    best.1
}

/// The corners that four sides make, and how well edges show them.
fn rated(sides: [&Side; 4], width: f64, height: f64) -> Option<(f64, [Point; 4])> {
    const LEAST_AREA: f64 = 0.05;
    const OUTSIDE: f64 = 0.02;
    const LEAST_OF_A_SIDE: f64 = 0.7;
    const LEAST_OF_ALL: f64 = 0.85;
    /// At its ends a side has to meet the next one: a line of the table lies a little away from there.
    const END: f64 = 0.07;
    const LEAST_OF_AN_END: f64 = 0.5;
    let mut corners = [Point { x: 0.0, y: 0.0 }; 4];
    for place in 0..4 {
        // Between the last side and this one.
        let corner = sides[(place + 3) % 4].line.meets(sides[place].line)?;
        let is_there = |at: f64, length: f64| (-OUTSIDE * length..=(1.0 + OUTSIDE) * length).contains(&at);
        if !is_there(corner.x, width) || !is_there(corner.y, height) {
            return None;
        }
        corners[place] = corner;
    }
    if area(&corners) < LEAST_AREA * width * height {
        return None;
    }
    let (mut all, mut shown) = (0.0, 0.0);
    for place in 0..4 {
        let side = sides[place];
        let (from, to) = (corners[place], corners[(place + 1) % 4]);
        let length = (to.x - from.x).hypot(to.y - from.y);
        let share = side.share(from, to);
        let end = (END * length).max(6.0) / length;
        let ends = side.share(from, mix(from, to, end)).min(side.share(mix(to, from, end), to));
        if share < LEAST_OF_A_SIDE || ends < LEAST_OF_AN_END {
            return None;
        }
        all += length;
        shown += length * share;
    }
    (shown >= LEAST_OF_ALL * all).then_some((3.0 * shown - 2.0 * all, corners))
}

fn area(corners: &[Point; 4]) -> f64 {
    let part = |place: usize| {
        let (one, next) = (corners[place], corners[(place + 1) % 4]);
        one.x * next.y - next.x * one.y
    };
    (0..4).map(part).sum::<f64>().abs() / 2.0
}

fn mix(one: Point, other: Point, share: f64) -> Point {
    Point { x: one.x + (other.x - one.x) * share, y: one.y + (other.y - one.y) * share }
}

/// Whether all around the sheet it is darker than on it, and not only on its edge: a printed frame has paper on both sides.
/// `on` leads to a place on one of the four sides, in parts of it.
pub fn is_lighter_inside(picture: &Small, middle: Point, on: impl Fn(usize, f64) -> Point) -> bool {
    const STEPS: usize = 24;
    const LIGHTER: i32 = 12;
    const ENOUGH: f64 = 0.7;
    let light = |at: Point| {
        let is_there = at.x >= 0.0 && at.y >= 0.0 && at.x < picture.width as f64 && at.y < picture.height as f64;
        is_there.then(|| picture.dots[at.y as usize * picture.width + at.x as usize].map(i32::from))
    };
    let longest = picture.width.max(picture.height) as f64;
    (0..4).all(|place| {
        let (mut seen, mut lighter) = (0, 0);
        for step in 0..STEPS {
            let at = on(place, (step as f64 + 0.5) / STEPS as f64);
            let away = (at.x - middle.x).hypot(at.y - middle.y);
            // The lightest dot of a few: there may be letters.
            let inside = [0.012, 0.02, 0.03].iter().filter_map(|part| light(mix(at, middle, part * longest / away)));
            let Some(inside) = inside.max_by_key(|dot| dot.iter().sum::<i32>()) else { continue };
            for part in [0.015, 0.03, 0.045] {
                if let Some(outside) = light(mix(at, middle, -part * longest / away)) {
                    seen += 1;
                    lighter += usize::from((0..3).any(|colour| inside[colour] - outside[colour] >= LIGHTER));
                }
            }
        }
        // Where the sheet touches the end of the picture nothing can be said.
        seen < STEPS / 2 || lighter as f64 >= ENOUGH * seen as f64
    })
}

/// How much the colour that grows most from each dot to the next does so, and how much of that across and down.
pub fn slopes(picture: &Small) -> Vec<(f64, f64, f64)> {
    let (width, height) = (picture.width, picture.height);
    let mut slopes = vec![(0.0f64, 0.0f64, 0.0f64); width * height];
    for colour in 0..3 {
        let light: Vec<f64> = picture.dots.iter().map(|dot| f64::from(dot[colour])).collect();
        let light = softened(&softened(&light, width), width);
        for y in 1..height - 1 {
            for x in 1..width - 1 {
                let at = |right: isize, down: isize| light[((y as isize + down) * width as isize + x as isize + right) as usize];
                let across = (at(1, -1) + 2.0 * at(1, 0) + at(1, 1) - at(-1, -1) - 2.0 * at(-1, 0) - at(-1, 1)) / 8.0;
                let down = (at(-1, 1) + 2.0 * at(0, 1) + at(1, 1) - at(-1, -1) - 2.0 * at(0, -1) - at(1, -1)) / 8.0;
                let strength = across.hypot(down);
                if strength > slopes[y * width + x].0 {
                    slopes[y * width + x] = (strength, across, down);
                }
            }
        }
    }
    slopes
}

/// The dots where a colour grows most, thinned to the middle of each edge.
fn edges(picture: &Small) -> Vec<Edge> {
    const LEAST: f64 = 5.0;
    let (width, height) = (picture.width, picture.height);
    if width < 8 || height < 8 {
        return Vec::new();
    }
    let slopes = slopes(picture);
    let mut edges = Vec::new();
    for y in 2..height - 2 {
        for x in 2..width - 2 {
            let (strength, across, down) = slopes[y * width + x];
            if strength < LEAST / 2.0 {
                continue;
            }
            let near = |way: f64| {
                let (right, down) = ((way * across / strength).round() as isize, (way * down / strength).round() as isize);
                slopes[((y as isize + down) * width as isize + x as isize + right) as usize].0
            };
            if strength > near(-1.0) && strength >= near(1.0) {
                edges.push(Edge { at: Point { x: x as f64 + 0.5, y: y as f64 + 0.5 }, angle: down.atan2(across), strength });
            }
        }
    }
    edges
}

/// Each dot becomes the mean of itself, twice, and its neighbours, first across and then down.
fn softened(light: &[f64], width: usize) -> Vec<f64> {
    let blend = |light: &[f64], step: usize| -> Vec<f64> {
        let at = |place: usize, other: Option<usize>| other.and_then(|other| light.get(other)).copied().unwrap_or(light[place]);
        (0..light.len())
            .map(|place| (at(place, place.checked_sub(step)) + 2.0 * light[place] + at(place, Some(place + step))) / 4.0)
            .collect()
    };
    blend(&blend(light, 1), width)
}

/// The lines on which most edges lie.
fn lines(edges: &[Edge], width: f64, height: f64) -> Vec<Line> {
    const WAYS: usize = 360;
    /// How many degrees the way of an edge may be off.
    const OFF: isize = 4;
    const STEP: f64 = 1.5;
    const MOST: usize = 64;
    const LEAST: f64 = 0.4;
    /// Paper stands out more than the grain of wood, but a black table must not count for more than a brown one.
    const STRONG: f64 = 20.0;
    let reach = width.hypot(height);
    let steps = (2.0 * reach / STEP) as usize + 2;
    let ways: Vec<_> = (0..WAYS).map(|way| (way as f64 * TAU / WAYS as f64).sin_cos()).collect();
    let mut votes = vec![0u32; WAYS * steps];
    for edge in edges {
        let nearest = (edge.angle.rem_euclid(TAU) * WAYS as f64 / TAU).round() as isize;
        for way in nearest - OFF..=nearest + OFF {
            let way = way.rem_euclid(WAYS as isize) as usize;
            let (sin, cos) = ways[way];
            votes[way * steps + ((edge.at.x * cos + edge.at.y * sin + reach) / STEP) as usize] +=
                edge.strength.min(STRONG) as u32;
        }
    }
    let least = (LEAST * width.min(height)) as u32;
    let mut peaks: Vec<_> =
        votes.iter().enumerate().filter(|(_, votes)| **votes >= least).map(|(place, votes)| (*votes, place)).collect();
    peaks.sort_unstable_by(|one, other| other.cmp(one));
    let mut found: Vec<Line> = Vec::new();
    let middle = Point { x: width / 2.0, y: height / 2.0 };
    let is_known = |found: &[Line], line: Line| {
        let is_same = |known: &Line| {
            turn_between(known.angle, line.angle) < 0.07 && (known.off(middle) - line.off(middle)).abs() < 2.0 * NEAR
        };
        found.iter().any(is_same)
    };
    for (_, place) in peaks {
        let angle = (place / steps) as f64 * TAU / WAYS as f64;
        let line = Line { angle, distance: ((place % steps) as f64 + 0.5) * STEP - reach };
        if is_known(&found, line) {
            continue;
        }
        let line = fitted(fitted(line, edges), edges);
        if !is_known(&found, line) {
            found.push(line);
            if found.len() == MOST {
                break;
            }
        }
    }
    found
}

/// The line that lies nearest to all the edges on this one.
fn fitted(line: Line, edges: &[Edge]) -> Line {
    let on: Vec<_> = edges.iter().filter(|edge| is_on(line, edge)).map(|edge| edge.at).collect();
    if on.len() < 8 {
        return line;
    }
    let count = on.len() as f64;
    let middle = Point { x: on.iter().map(|at| at.x).sum::<f64>() / count, y: on.iter().map(|at| at.y).sum::<f64>() / count };
    let sum = |of: &dyn Fn(f64, f64) -> f64| on.iter().map(|at| of(at.x - middle.x, at.y - middle.y)).sum::<f64>();
    let (wide, high, both) = (sum(&|x, _| x * x), sum(&|_, y| y * y), sum(&|x, y| x * y));
    // The way in which they spread most; the normal stands across it, on the side it was.
    let along = (2.0 * both).atan2(wide - high) / 2.0;
    let angle = [along + PI / 2.0, along - PI / 2.0]
        .into_iter()
        .min_by(|one, other| turn_between(*one, line.angle).total_cmp(&turn_between(*other, line.angle)));
    let angle = angle.unwrap_or(line.angle);
    let (sin, cos) = angle.sin_cos();
    Line { angle, distance: middle.x * cos + middle.y * sin }
}

impl Corners {
    /// The part of a picture of this size that stands upright when it leans by so many degrees.
    pub fn leaning(degrees: f64, width: f64, height: f64) -> Self {
        let (sin, cos) = degrees.to_radians().sin_cos();
        Self([(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)].map(|(x, y)| {
            let (x, y) = (x * width, y * height);
            Point { x: 0.5 + (x * cos - y * sin) / width, y: 0.5 + (x * sin + y * cos) / height }
        }))
    }

    /// The upper left and the lower right corner of the part of the picture that holds it, with some room.
    pub fn around(self, room: f64) -> (Point, Point) {
        let reach = |of: fn(&Point) -> f64| {
            let all = || self.0.iter().map(of);
            ((all().fold(1.0, f64::min) - room).max(0.0), (all().fold(0.0, f64::max) + room).min(1.0))
        };
        let ((left, right), (top, bottom)) = (reach(|corner| corner.x), reach(|corner| corner.y));
        (Point { x: left, y: top }, Point { x: right, y: bottom })
    }

    /// A little smaller, so that nothing of the table is on the page.
    pub fn trimmed(self, part: f64) -> Self {
        let all = self.0;
        let middle = mix(mix(all[0], all[2], 0.5), mix(all[1], all[3], 0.5), 0.5);
        Self(all.map(|corner| mix(corner, middle, part)))
    }

    /// The size of the sheet in the dots of a picture of this size: no side has fewer than it has there. The shape comes
    /// from how the sides run together, as in Zhang and He, «Whiteboard scanning and image enhancement» (2007).
    pub fn size(self, width: f64, height: f64) -> (f64, f64) {
        /// Phones see about as wide as a lens of 26 mm on film of 36 mm.
        const USUAL: f64 = 0.72;
        /// The sides have to run together both ways to tell the lens. With less than this a dot more or less decides.
        const TELLING: f64 = 0.04;
        let longest = width.max(height);
        let dots = self.0.map(|corner| Point { x: corner.x * width, y: corner.y * height });
        let seen = dots.map(|dot| [(dot.x - width / 2.0) / longest, (dot.y - height / 2.0) / longest, 1.0]);
        let [upper_left, upper_right, lower_right, lower_left] = seen;
        let volume = |a: [f64; 3], b: [f64; 3], c: [f64; 3]| {
            (a[1] * b[2] - a[2] * b[1]) * c[0] + (a[2] * b[0] - a[0] * b[2]) * c[1] + (a[0] * b[1] - a[1] * b[0]) * c[2]
        };
        let right = volume(upper_left, lower_right, lower_left) / volume(upper_right, lower_right, lower_left);
        let down = volume(upper_left, lower_right, upper_right) / volume(lower_left, lower_right, upper_right);
        let from_first = |part: f64, to: [f64; 3]| [0, 1, 2].map(|place| part * to[place] - upper_left[place]);
        let (across, down) = (from_first(right, upper_right), from_first(down, lower_left));
        let telling = across[2] * down[2];
        let lens = (-(across[0] * down[0] + across[1] * down[1]) / telling).sqrt();
        let lens = if telling.abs() >= TELLING && (0.5..2.5).contains(&lens) { lens } else { USUAL };
        let length = |way: [f64; 3]| (way[0] / lens).hypot(way[1] / lens).hypot(way[2]);
        let shape = snapped(length(down) / length(across));

        let side = |one: usize, other: usize| (dots[one].x - dots[other].x).hypot(dots[one].y - dots[other].y);
        let (wide, high) = (side(0, 1).max(side(3, 2)), side(0, 3).max(side(1, 2)));
        if high < wide * shape { (wide, wide * shape) } else { (high / shape, high) }
    }
}

/// Height by width of the paper it nearly is, upright or lying.
pub fn snapped(shape: f64) -> f64 {
    const NEARLY: f64 = 0.03;
    let papers = [A4, 11.0 / 8.5].into_iter().flat_map(|paper| [paper, 1.0 / paper]);
    papers.into_iter().find(|paper| (shape / paper - 1.0).abs() <= NEARLY).unwrap_or(shape)
}

pub const A4: f64 = 297.0 / 210.0;

#[cfg(test)]
mod tests {
    use super::*;

    /// A sheet on a table, with some lines of text on it.
    fn photo(corners: [(f64, f64); 4], paper: [u8; 3], table: [u8; 3]) -> Small {
        let (width, height) = (400, 300);
        let is_inside = |x: f64, y: f64| {
            (0..4).all(|place| {
                let ((a, b), (c, d)) = (corners[place], corners[(place + 1) % 4]);
                (c - a) * (y - b) - (d - b) * (x - a) >= 0.0
            })
        };
        let dot = |place: usize| {
            let (x, y) = ((place % width) as f64 + 0.5, (place / width) as f64 + 0.5);
            let grain = ((place * 7919) % 11) as u8;
            let is_text =
                (place / width) % 12 < 3 && (120..260).contains(&(place % width)) && (90..200).contains(&(place / width));
            if is_inside(x, y) {
                if is_text { [40; 3] } else { paper.map(|light| light - grain / 3) }
            } else {
                table.map(|light| light + grain)
            }
        };
        Small { width, height, dots: (0..width * height).map(dot).collect() }
    }

    #[test]
    fn a_sheet_is_found_to_the_dot() {
        let corners = [(90.0, 40.0), (300.0, 60.0), (330.0, 260.0), (60.0, 240.0)];
        for (paper, table) in
            [([230, 230, 225], [120, 80, 50]), ([200, 200, 200], [30, 30, 35]), ([240, 238, 235], [205, 190, 160])]
        {
            let Corners(found) = find(&photo(corners, paper, table)).expect("a sheet");
            for (found, (x, y)) in found.iter().zip(corners) {
                let off = (found.x * 400.0 - x).hypot(found.y * 300.0 - y);
                assert!(off < 1.5, "{table:?}: {off}");
            }
        }
    }

    #[test]
    fn a_dark_band_along_a_side_stays_on_the_sheet() {
        let corners = [(90.0, 40.0), (300.0, 60.0), (330.0, 260.0), (60.0, 240.0)];
        let mut picture = photo(corners, [230; 3], [130, 90, 50]);
        for y in 0..300 {
            for x in 0..400 {
                // Along the upper side, as far as the paper reaches.
                let depth = y as f64 + 0.5 - 40.0 - (x as f64 + 0.5 - 90.0) * 20.0 / 210.0;
                if (0.0..14.0).contains(&depth) && picture.dots[y * 400 + x][0] > 200 {
                    picture.dots[y * 400 + x] = [30, 50, 120];
                }
            }
        }
        let Corners(found) = find(&picture).expect("a sheet");
        assert!((found[0].y * 300.0 - 40.0).abs() < 2.0 && (found[1].y * 300.0 - 60.0).abs() < 2.0, "{found:?}");
    }

    #[test]
    fn no_sheet_is_made_up() {
        let everywhere = [(-9.0, -9.0), (409.0, -9.0), (409.0, 309.0), (-9.0, 309.0)];
        assert_eq!(find(&photo(everywhere, [230; 3], [100; 3])), None, "a scan");
        let cut_off = [(90.0, 40.0), (300.0, 60.0), (330.0, 360.0), (60.0, 340.0)];
        assert_eq!(find(&photo(cut_off, [230; 3], [100; 3])), None, "its lower side is not in the picture");
        // A frame on paper: dark, with the same light on both sides.
        let mut framed = photo(everywhere, [230; 3], [100; 3]);
        for y in 50..250 {
            for x in 60..340 {
                if !(53..247).contains(&y) || !(63..337).contains(&x) {
                    framed.dots[y * 400 + x] = [20; 3];
                }
            }
        }
        assert_eq!(find(&framed), None, "a frame");
        let square = [(90.0, 40.0), (300.0, 40.0), (300.0, 240.0), (90.0, 240.0)];
        assert_eq!(find(&photo(square, [230; 3], [100; 3])), None, "a window on a screen");
    }

    #[test]
    fn the_shape_of_paper_comes_back() {
        // An A4 sheet seen from the side by a phone: turned about both axes, then drawn through its lens.
        for (tilt, turn) in [(0.0f64, 0.0f64), (0.5, 0.0), (0.8, 0.03), (0.4, 0.3), (-0.3, 0.5)] {
            let seen = [(-105.0, -148.5), (105.0, -148.5), (105.0, 148.5), (-105.0, 148.5)].map(|(x, y): (f64, f64)| {
                let (x, away) = (x * turn.cos(), x * turn.sin());
                let (y, away) = (y * tilt.cos() - away * tilt.sin(), y * tilt.sin() + away * tilt.cos() + 420.0);
                Point { x: 0.5 + 0.72 * x / away * 4.0 / 3.0, y: 0.5 + 0.72 * y / away }
            });
            // Half a dot of the small picture off, as far as corners are found.
            for off in [0.0, 0.001, -0.001] {
                let mut seen = seen;
                seen[1].x += off;
                seen[2].y += off;
                let (width, height) = Corners(seen).size(3000.0, 4000.0);
                assert!((height / width / A4 - 1.0).abs() < 1e-6, "{tilt} {turn} {off}: {}", height / width);
            }
        }
    }
}
