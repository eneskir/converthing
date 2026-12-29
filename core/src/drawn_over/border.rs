//! Walks around the areas of one colour. Each step crosses from a dot inside to one outside, and the border lies where their
//! shares say, much finer than a dot.

use super::areas::{Areas, Dot, Sort};
use crate::vector::Point;

/// How far one colour reaches in each dot, from 0 to 1.
pub struct Field {
    /// Where it begins in the picture: beyond it there is nothing of the colour.
    left: usize,
    top: usize,
    width: usize,
    height: usize,
    reach: Vec<f32>,
    is_run: bool,
}

pub struct Border {
    pub points: Vec<Point>,
    /// Whether the dots along it tell where it runs, and not only on which side of it they lie.
    pub is_soft: bool,
}

impl Field {
    /// What is painted for one colour. Where a later one covers it, it goes on a little below that, so that no gap shows
    /// between them; with `is_exact` each one ends where the other begins.
    pub fn of(areas: &Areas, colour: usize, is_exact: bool) -> Self {
        let own = colour as u8;
        // The first colour of a picture without clear places lies under all others, so that nothing shines through.
        let is_whole = || {
            areas.colours[1..].iter().all(|colour| colour[3] == u8::MAX)
                && !areas.dots.iter().any(|dot| dot.first == 0 || dot.second == 0)
        };
        if own == 1 && !is_exact && is_whole() {
            let (width, height) = (areas.width, areas.height);
            let reach = vec![1.0; areas.dots.len()];
            return Self { left: 0, top: 0, width, height, reach, is_run: areas.sort == Sort::Photo };
        }
        let Some((left, top, width, height)) = room(areas, own) else {
            return Self { left: 0, top: 0, width: 0, height: 0, reach: Vec::new(), is_run: areas.sort == Sort::Photo };
        };
        let dots: Vec<Dot> = (top..top + height).flat_map(|y| &areas.dots[y * areas.width + left..][..width]).copied().collect();
        // Dots at the end of the picture are at the end of the room as well, and what lies around the colour reaches both.
        let is_later = |other: u8| other > own && areas.colours[usize::from(other)][3] == u8::MAX;
        let share = |at: usize, of: &dyn Fn(u8) -> bool| {
            let dot = dots[at];
            let second = f32::from(dot.share) / 255.0;
            f32::from(u8::from(of(dot.first))) * (1.0 - second) + f32::from(u8::from(of(dot.second))) * second
        };
        let mut reach: Vec<f32> = (0..dots.len()).map(|at| share(at, &|one| one == own)).collect();
        if !is_exact {
            let is_own: Vec<bool> = dots.iter().map(|dot| dot.main() == own).collect();
            let is_beside = |at: usize| {
                let (x, y) = (at % width, at / width);
                let rows = y.saturating_sub(1)..(y + 2).min(height);
                rows.clone().any(|y| is_own[y * width + x.saturating_sub(1)..y * width + (x + 2).min(width)].contains(&true))
            };
            for (at, reach) in reach.iter_mut().enumerate() {
                let later = share(at, &is_later);
                if later > 0.0 && is_beside(at) {
                    *reach += later;
                }
            }
            fill_holes((&dots, width, height), &is_own, &is_later, &mut reach);
        }
        Self { left, top, width, height, reach, is_run: areas.sort == Sort::Photo }
    }

    fn at(&self, x: isize, y: isize) -> f32 {
        let is_inside = x >= 0 && y >= 0 && (x as usize) < self.width && (y as usize) < self.height;
        if is_inside { self.reach[y as usize * self.width + x as usize] } else { 0.0 }
    }

    /// The borders, with the inside to their left where y grows downwards, that is, against the clock around an area.
    pub fn borders(&self) -> Vec<Border> {
        const HALF: f32 = 0.5;
        // Right, down, left, up.
        const WAYS: [(isize, isize); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];
        /// The dot to the left and the one to the right of a step that begins at a corner of dots.
        const LEFT: [(isize, isize); 4] = [(0, -1), (0, 0), (-1, 0), (-1, -1)];
        const RIGHT: [(isize, isize); 4] = [(0, 0), (-1, 0), (-1, -1), (0, -1)];
        let is_in = |(x, y): (isize, isize)| self.at(x, y) >= HALF;
        let mut walked = vec![false; self.width * self.height];
        let mut borders = Vec::new();
        for start in 0..walked.len() {
            // Steps down have their inside to the right on the screen: the dot at (x, y) itself.
            let (x, y) = ((start % self.width) as isize, (start / self.width) as isize);
            if walked[start] || !is_in((x, y)) || is_in((x - 1, y)) {
                continue;
            }
            let (mut corner, mut way) = ((x, y), 1);
            let mut points = Vec::new();
            let mut across = Vec::new();
            let (mut turns, mut soft) = (0, 0);
            let mut before = way;
            loop {
                let shift = |by: (isize, isize)| (corner.0 + by.0, corner.1 + by.1);
                let (inside, outside) = (shift(LEFT[way]), shift(RIGHT[way]));
                if way == 1 {
                    let at = inside.1 as usize * self.width + inside.0 as usize;
                    if walked[at] {
                        break;
                    }
                    walked[at] = true;
                }
                let point = self.crossing(inside, outside);
                points.push(point);
                if self.is_run || self.is_across(inside, outside) {
                    across.push(point);
                }
                if way != before {
                    let is_part = |at: (isize, isize)| (0.04..=0.96).contains(&self.at(at.0, at.1));
                    turns += 1;
                    soft += usize::from(is_part(inside) || is_part(outside));
                }
                before = way;
                corner = (corner.0 + WAYS[way].0, corner.1 + WAYS[way].1);
                let next = |by: (isize, isize)| (corner.0 + by.0, corner.1 + by.1);
                let (left, right) = (next(LEFT[way]), next(RIGHT[way]));
                way = match (is_in(left), is_in(right)) {
                    (true, false) => way,
                    (true, true) => (way + 1) % 4,
                    (false, false) => (way + 3) % 4,
                    // Two dots that meet at a corner only.
                    (false, true) => {
                        let four = self.at(left.0, left.1)
                            + self.at(right.0, right.1)
                            + self.at(inside.0, inside.1)
                            + self.at(outside.0, outside.1);
                        if four >= 2.0 { (way + 1) % 4 } else { (way + 3) % 4 }
                    }
                };
            }
            const FEWEST: usize = 9;
            let is_soft = self.is_run || soft * 2 > turns;
            borders.push(Border { points: if !is_soft || across.len() < FEWEST { points } else { across }, is_soft });
        }
        borders
    }

    /// Whether the step goes over the border and not nearly along it, where it could not tell much.
    fn is_across(&self, inside: (isize, isize), outside: (isize, isize)) -> bool {
        let way = (outside.0 - inside.0, outside.1 - inside.1);
        let side = (way.1, way.0);
        let shift = |from: (isize, isize), by: isize| self.at(from.0 + side.0 * by, from.1 + side.1 * by);
        let over = (-1..=1).map(|by| shift(inside, by) - shift(outside, by)).sum::<f32>() / 3.0;
        let along = (shift(inside, 1) - shift(inside, -1) + shift(outside, 1) - shift(outside, -1)).abs() / 4.0;
        const NEARLY: f32 = 0.8;
        over >= along * NEARLY
    }

    fn crossing(&self, inside: (isize, isize), outside: (isize, isize)) -> Point {
        let way = (outside.0 - inside.0, outside.1 - inside.1);
        let (here, there) = (self.at(inside.0, inside.1), self.at(outside.0, outside.1));
        let before = self.at(inside.0 - way.0, inside.1 - way.1);
        let after = self.at(outside.0 + way.0, outside.1 + way.1);
        // The shares of four dots in a row tell exactly how far a straight border reaches, whatever its slope. In a photo they
        // are heights on a slope.
        let part = if !self.is_run && before >= here && after <= there {
            before + here + there + after - 1.5
        } else {
            (here - 0.5) / (here - there).max(1e-6)
        };
        let part = f64::from(part.clamp(0.0, 1.0));
        let (x, y) = (inside.0 + self.left as isize, inside.1 + self.top as isize);
        Point { x: x as f64 + 0.5 + way.0 as f64 * part, y: y as f64 + 0.5 + way.1 as f64 * part }
    }
}

/// Where a colour lies: left, top, width and height, with a little around it.
fn room(areas: &Areas, own: u8) -> Option<(usize, usize, usize, usize)> {
    const AROUND: usize = 2;
    let (mut left, mut right, mut top, mut bottom) = (usize::MAX, 0, usize::MAX, 0);
    for (y, row) in areas.dots.chunks_exact(areas.width.max(1)).enumerate() {
        let is_own = |dot: &Dot| dot.first == own || dot.second == own;
        let Some(first) = row.iter().position(is_own) else { continue };
        let last = row.iter().rposition(is_own).unwrap_or(first);
        (left, right) = (left.min(first), right.max(last));
        (top, bottom) = (top.min(y), y);
    }
    if left == usize::MAX {
        return None;
    }
    let (left, top) = (left.saturating_sub(AROUND), top.saturating_sub(AROUND));
    let (right, bottom) = ((right + AROUND + 1).min(areas.width), (bottom + AROUND + 1).min(areas.height));
    Some((left, top, right - left, bottom - top))
}

/// A hole that only later colours fill is no hole.
fn fill_holes((dots, width, height): (&[Dot], usize, usize), is_own: &[bool], is_later: &dyn Fn(u8) -> bool, reach: &mut [f32]) {
    let mut seen = is_own.to_vec();
    let mut hole = Vec::new();
    for start in 0..seen.len() {
        if seen[start] {
            continue;
        }
        hole.clear();
        hole.push(start);
        seen[start] = true;
        let (mut next, mut is_covered) = (0, true);
        while let Some(&at) = hole.get(next) {
            next += 1;
            let (x, y) = (at % width, at / width);
            let is_at_the_edge = x == 0 || y == 0 || x + 1 == width || y + 1 == height;
            is_covered &= !is_at_the_edge && is_later(dots[at].main());
            let sides = [
                (x > 0).then(|| at - 1),
                (x + 1 < width).then(|| at + 1),
                (y > 0).then(|| at - width),
                (y + 1 < height).then(|| at + width),
            ];
            for other in sides.into_iter().flatten() {
                if !seen[other] {
                    seen[other] = true;
                    hole.push(other);
                }
            }
        }
        if is_covered {
            hole.iter().for_each(|&at| reach[at] = 1.0);
        }
    }
}
