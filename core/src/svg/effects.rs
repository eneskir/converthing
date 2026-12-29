//! The single steps of an effect, on dots. Every dot has its red, green and blue, each times how solid it is, and how
//! solid it is.

use crate::document::Blend;
use crate::hands::fill;
use crate::photoshop::blend::mix;
use crate::photoshop::blur::{bell, turned};
use crate::profile::{light, on_screen};

pub type Dot = [f32; 4];

pub const CLEAR: Dot = [0.0; 4];

#[derive(Clone)]
pub struct Dots {
    pub width: usize,
    pub height: usize,
    pub all: Vec<Dot>,
    /// Whether the numbers count light, and not the steps of a screen.
    pub is_light: bool,
}

/// The colour of a dot as if it were solid.
pub fn whole([r, g, b, a]: Dot) -> [f32; 3] {
    if a > 0.0 { [r / a, g / a, b / a] } else { [0.0; 3] }
}

pub fn thinned([r, g, b]: [f32; 3], a: f32) -> Dot {
    let (part, a) = (|part: f32| part.clamp(0.0, 1.0) * a.clamp(0.0, 1.0), a.clamp(0.0, 1.0));
    [part(r), part(g), part(b), a]
}

fn over(below: Dot, above: Dot) -> Dot {
    std::array::from_fn(|at| above[at] + below[at] * (1.0 - above[3]))
}

impl Dots {
    pub fn new(width: usize, height: usize, is_light: bool, dot: Dot) -> Self {
        Self { width, height, all: vec![dot; width * height], is_light }
    }

    pub fn is_clear(&self) -> bool {
        self.all.iter().all(|dot| dot[3] < 0.5 / 255.0)
    }

    /// The same with each dot made anew from its place.
    pub fn made(&self, make: impl Fn(usize, usize, Dot) -> Dot + Sync) -> Self {
        let mut made = self.clone();
        fill(&mut made.all, self.width, |y, row| {
            row.iter_mut().enumerate().for_each(|(x, dot)| *dot = make(x, y, *dot));
        });
        made
    }

    pub fn counted(&self, is_light: bool) -> Self {
        if self.is_light == is_light {
            return self.clone();
        }
        let mut made = self.made(|_, _, dot| thinned(whole(dot).map(if is_light { light } else { on_screen }), dot[3]));
        made.is_light = is_light;
        made
    }

    pub fn at(&self, x: isize, y: isize) -> Dot {
        let is_inside = x >= 0 && y >= 0 && (x as usize) < self.width && (y as usize) < self.height;
        if is_inside { self.all[y as usize * self.width + x as usize] } else { CLEAR }
    }

    /// Outside, the last dots go on.
    fn near(&self, x: isize, y: isize) -> Dot {
        self.at(x.clamp(0, self.width as isize - 1), y.clamp(0, self.height as isize - 1))
    }

    pub fn alone(&self) -> Self {
        self.made(|_, _, dot| [0.0, 0.0, 0.0, dot[3]])
    }

    /// Nothing outside of this box of dots.
    pub fn cut(&self, [left, top, right, bottom]: [f64; 4]) -> Self {
        self.made(|x, y, dot| {
            let (x, y) = (x as f64 + 0.5, y as f64 + 0.5);
            if x >= left && x < right && y >= top && y < bottom { dot } else { CLEAR }
        })
    }

    pub fn moved(&self, across: f64, down: f64) -> Self {
        let (across, down) = (across.round() as isize, down.round() as isize);
        self.made(|x, y, _| self.at(x as isize - across, y as isize - down))
    }

    pub fn soft(&self, across: f64, down: f64) -> Self {
        let mut made = self.clone();
        for (sigma, length) in [(across, self.width), (down, self.height)] {
            if sigma > 0.0 {
                let reaches = bell(sigma as f32);
                fill(&mut made.all, length, |_, row| {
                    for reach in reaches {
                        average(row, reach);
                    }
                });
            }
            made.all = turned(&made.all, length);
        }
        made
    }

    /// The most or the least of what lies around each dot.
    pub fn grown(&self, across: f64, down: f64, is_wider: bool) -> Self {
        let mut made = self.clone();
        for (reach, length) in [(across, self.width), (down, self.height)] {
            let reach = (reach.round().max(0.0) as usize).min(length);
            fill(&mut made.all, length, |_, row| {
                let before = row.to_vec();
                for part in 0..4 {
                    let number = |at: isize| usize::try_from(at).ok().and_then(|at| before.get(at)).map_or(0.0, |dot| dot[part]);
                    extremes(row.len(), reach, &number, is_wider, |at, value| row[at][part] = value);
                }
            });
            made.all = turned(&made.all, length);
        }
        // The colour of one dot and the solidity of another may not fit.
        made.made(|_, _, [r, g, b, a]| [r.min(a), g.min(a), b.min(a), a])
    }

    pub fn with(&self, other: &Self, make: impl Fn(Dot, Dot) -> Dot + Sync) -> Self {
        self.made(|x, y, dot| make(dot, other.all[y * other.width + x]))
    }

    pub fn under(&self, above: &Self) -> Self {
        self.with(above, over)
    }

    pub fn blended(&self, above: &Self, blend: Blend) -> Self {
        self.with(above, |below, above| {
            let mut mixed = [0.0; 3];
            mix(blend, &whole(below), &whole(above), &mut mixed);
            let (b, a) = (below[3], above[3]);
            let part = |at: usize| above[at] * (1.0 - b) + below[at] * (1.0 - a) + mixed[at].clamp(0.0, 1.0) * a * b;
            [part(0), part(1), part(2), a + b - a * b]
        })
    }

    /// Puts `self` onto `below` in the way that Porter and Duff name.
    pub fn composed(&self, below: &Self, how: &str, k: [f64; 4]) -> Self {
        let k = k.map(|k| k as f32);
        self.with(below, |one, other| {
            let shares = |own: f32, its: f32| std::array::from_fn(|at| (one[at] * own + other[at] * its).min(1.0));
            let (a, b) = (one[3], other[3]);
            match how {
                "in" => shares(b, 0.0),
                "out" => shares(1.0 - b, 0.0),
                "atop" => shares(b, 1.0 - a),
                "xor" => shares(1.0 - b, 1.0 - a),
                "lighter" => shares(1.0, 1.0),
                "arithmetic" => {
                    let part =
                        |at: usize| (k[0] * one[at] * other[at] + k[1] * one[at] + k[2] * other[at] + k[3]).clamp(0.0, 1.0);
                    let a = part(3);
                    [part(0).min(a), part(1).min(a), part(2).min(a), a]
                }
                _ => shares(1.0, 1.0 - a),
            }
        })
    }

    /// Five numbers for each of the four parts of a dot.
    pub fn turned_over(&self, table: &[f64; 20]) -> Self {
        let table = table.map(|number| number as f32);
        self.made(|_, _, dot| {
            let [r, g, b] = whole(dot);
            let part = |row: usize| {
                let of = &table[row * 5..][..5];
                of[0] * r + of[1] * g + of[2] * b + of[3] * dot[3] + of[4]
            };
            thinned([part(0), part(1), part(2)], part(3))
        })
    }

    pub fn led(&self, ways: &[Lead; 4]) -> Self {
        self.made(|_, _, dot| {
            let [r, g, b] = whole(dot);
            thinned([ways[0].of(r), ways[1].of(g), ways[2].of(b)], ways[3].of(dot[3]))
        })
    }

    /// Repeats a box of the dots over all of them.
    pub fn tiled(&self, [left, top, right, bottom]: [f64; 4]) -> Self {
        let (left, top) = (left.round() as isize, top.round() as isize);
        let (width, height) = (right.round() as isize - left, bottom.round() as isize - top);
        if width < 1 || height < 1 {
            return Self::new(self.width, self.height, self.is_light, CLEAR);
        }
        self.made(|x, y, _| self.at(left + (x as isize - left).rem_euclid(width), top + (y as isize - top).rem_euclid(height)))
    }

    /// Takes every dot from a place that the colours of `by` tell.
    pub fn shoved(&self, by: &Self, (across, down): (f64, f64), [x_part, y_part]: [usize; 2]) -> Self {
        self.made(|x, y, _| {
            let dot = by.all[y * by.width + x];
            let [r, g, b] = whole(dot);
            let parts = [r, g, b, dot[3]].map(|part| f64::from(part) - 0.5);
            let place = (x as f64 + across * parts[x_part], y as f64 + down * parts[y_part]);
            self.at(place.0.round() as isize, place.1.round() as isize)
        })
    }

    /// Mixes each dot with those around it that lie `step` apart.
    pub fn woven(&self, weave: &Weave, step: f64) -> Self {
        let Weave { columns, rows, numbers, divisor, bias, target, edge, keeps_alpha } = weave;
        self.made(|x, y, own| {
            let mut sum = [0.0; 4];
            for (at, number) in numbers.iter().rev().enumerate() {
                let (column, row) = ((at % columns) as f64 - target.0, (at / columns) as f64 - target.1);
                let (x, y) = (x as isize + (column * step).round() as isize, y as isize + (row * step).round() as isize);
                let dot = match edge {
                    Edge::Last => self.near(x, y),
                    Edge::Round => self.at(x.rem_euclid(self.width as isize), y.rem_euclid(self.height as isize)),
                    Edge::Clear => self.at(x, y),
                };
                let dot = if *keeps_alpha {
                    let [r, g, b] = whole(dot);
                    [r, g, b, 0.0]
                } else {
                    dot
                };
                (0..4).for_each(|part| sum[part] += dot[part] * *number as f32);
            }
            debug_assert_eq!(numbers.len(), columns * rows);
            let [r, g, b, a] = sum.map(|part| part / *divisor as f32 + *bias as f32);
            if *keeps_alpha {
                return thinned([r, g, b], own[3]);
            }
            let a = a.clamp(0.0, 1.0);
            [r.clamp(0.0, a), g.clamp(0.0, a), b.clamp(0.0, a), a]
        })
    }

    /// Light on a ground that is as high as it is solid. `place` leads from a dot to the numbers of the drawing.
    pub fn lit(
        &self,
        lamp: &Lamp,
        shine: Shine,
        colour: [f32; 3],
        high: f64,
        place: impl Fn(f64, f64) -> [f64; 2] + Sync,
        step: f64,
    ) -> Self {
        let reach = (step.round() as isize).max(1);
        // Half of how far apart the two looked at are, in the numbers of the drawing: the ground counts as twice as steep.
        let apart = reach as f64 / step;
        self.made(|x, y, _| {
            let (x, y) = (x as isize, y as isize);
            let rise = |across: isize, down: isize| f64::from(self.near(x + across * reach, y + down * reach)[3]);
            let slope =
                |one: [f64; 3], other: [f64; 3]| (other[0] - one[0] + 2.0 * (other[1] - one[1]) + other[2] - one[2]) / 4.0;
            let across = slope([rise(-1, -1), rise(-1, 0), rise(-1, 1)], [rise(1, -1), rise(1, 0), rise(1, 1)]);
            let down = slope([rise(-1, -1), rise(0, -1), rise(1, -1)], [rise(-1, 1), rise(0, 1), rise(1, 1)]);
            let normal = unit([-high * across / apart, -high * down / apart, 1.0]);
            let [left, top] = place(x as f64 + 0.5, y as f64 + 0.5);
            let (way, strength) = lamp.at([left, top, high * rise(0, 0)]);
            let (share, is_solid) = match shine {
                Shine::Dull(share) => (share * dot(normal, way).max(0.0), true),
                Shine::Bright(share, power) => {
                    let half = unit([way[0], way[1], way[2] + 1.0]);
                    (share * dot(normal, half).max(0.0).powf(power), false)
                }
            };
            let [r, g, b] = colour.map(|part| (f64::from(part) * share * strength).clamp(0.0, 1.0) as f32);
            [r, g, b, if is_solid { 1.0 } else { r.max(g).max(b) }]
        })
    }
}

fn dot(one: [f64; 3], other: [f64; 3]) -> f64 {
    one.iter().zip(other).map(|(one, other)| one * other).sum()
}

fn unit(way: [f64; 3]) -> [f64; 3] {
    let length = dot(way, way).sqrt();
    if length > 0.0 { way.map(|part| part / length) } else { way }
}

#[derive(Clone, Copy)]
pub enum Shine {
    Dull(f64),
    Bright(f64, f64),
}

pub enum Lamp {
    /// So far away that its light comes from one direction.
    Sun([f64; 3]),
    Bulb([f64; 3]),
    /// Where it hangs, where it looks, how narrow it is, and the cosine of where it ends.
    Spot([f64; 3], [f64; 3], f64, Option<f64>),
}

impl Lamp {
    pub fn sun(azimuth: f64, elevation: f64) -> Self {
        let (azimuth, elevation) = (azimuth.to_radians(), elevation.to_radians());
        Self::Sun([azimuth.cos() * elevation.cos(), azimuth.sin() * elevation.cos(), elevation.sin()])
    }

    /// The way to the lamp, and how much of its light comes here.
    fn at(&self, place: [f64; 3]) -> ([f64; 3], f64) {
        let to = |lamp: &[f64; 3]| unit(std::array::from_fn(|at| lamp[at] - place[at]));
        match self {
            Self::Sun(way) => (*way, 1.0),
            Self::Bulb(lamp) => (to(lamp), 1.0),
            Self::Spot(lamp, aim, power, least) => {
                let way = to(lamp);
                let looks = unit(std::array::from_fn(|at| aim[at] - lamp[at]));
                let share = -dot(way, looks);
                let is_dark = share <= 0.0 || least.is_some_and(|least| share < least);
                (way, if is_dark { 0.0 } else { share.powf(*power) })
            }
        }
    }
}

pub enum Edge {
    Last,
    Round,
    Clear,
}

pub struct Weave {
    pub columns: usize,
    pub rows: usize,
    pub numbers: Vec<f64>,
    pub divisor: f64,
    pub bias: f64,
    pub target: (f64, f64),
    pub edge: Edge,
    pub keeps_alpha: bool,
}

/// How one part of a dot leads to a new one.
pub enum Lead {
    Same,
    Table(Vec<f64>),
    Steps(Vec<f64>),
    Line(f64, f64),
    Power(f64, f64, f64),
}

impl Lead {
    fn of(&self, number: f32) -> f32 {
        let at = f64::from(number).clamp(0.0, 1.0);
        let new = match self {
            Self::Same => at,
            Self::Table(values) => {
                let place = at * (values.len() - 1) as f64;
                let first = (place as usize).min(values.len().saturating_sub(2));
                let next = values.get(first + 1).unwrap_or(&values[first]);
                values[first] + (next - values[first]) * (place - first as f64)
            }
            Self::Steps(values) => values[((at * values.len() as f64) as usize).min(values.len() - 1)],
            Self::Line(slope, start) => slope * at + start,
            Self::Power(high, power, start) => high * at.powf(*power) + start,
        };
        new.clamp(0.0, 1.0) as f32
    }
}

/// The mean of each dot and those around it. Beyond the row there is nothing.
fn average(row: &mut [Dot], reach: f32) {
    let from = row.to_vec();
    let (whole, part) = (reach as isize, f64::from(reach.fract()));
    let at = |place: isize| usize::try_from(place).ok().and_then(|place| from.get(place)).copied().unwrap_or(CLEAR);
    let all = 1.0 / (2.0 * f64::from(reach) + 1.0);
    let mut sum = [0.0_f64; 4];
    for place in 0..=whole.min(from.len() as isize) {
        let dot = at(place);
        (0..4).for_each(|at| sum[at] += f64::from(dot[at]));
    }
    for (place, to) in (0_isize..).zip(row) {
        let (before, after, last) = (at(place - whole - 1), at(place + whole + 1), at(place - whole));
        for of in 0..4 {
            let ends = f64::from(before[of]) + f64::from(after[of]);
            to[of] = ((sum[of] + ends * part) * all).clamp(0.0, 1.0) as f32;
            sum[of] += f64::from(after[of]) - f64::from(last[of]);
        }
    }
}

/// The largest or smallest number within reach of each place.
fn extremes(count: usize, reach: usize, number: &dyn Fn(isize) -> f32, is_most: bool, mut put: impl FnMut(usize, f32)) {
    let mut best: std::collections::VecDeque<(isize, f32)> = std::collections::VecDeque::new();
    let reach = reach as isize;
    for next in -reach..count as isize + reach {
        let value = number(next);
        while best.back().is_some_and(|(_, last)| if is_most { *last <= value } else { *last >= value }) {
            best.pop_back();
        }
        best.push_back((next, value));
        let place = next - reach;
        while best.front().is_some_and(|(at, _)| *at < place - reach) {
            best.pop_front();
        }
        if let (Ok(place), Some((_, value))) = (usize::try_from(place), best.front()) {
            put(place, *value);
        }
    }
}

/// The clouds of Ken Perlin, as the rules for SVG write them down.
pub struct Clouds {
    order: Vec<usize>,
    ways: [Vec<[f64; 2]>; 4],
}

const SIZE: usize = 256;

impl Clouds {
    pub fn new(seed: f64) -> Self {
        const MOST: i64 = 2_147_483_647;
        let mut seed = seed.trunc() as i64;
        if seed <= 0 {
            seed = -(seed % (MOST - 1)) + 1;
        }
        seed = seed.min(MOST - 1);
        let mut next = || {
            seed = 16_807 * (seed % 127_773) - 2_836 * (seed / 127_773);
            if seed <= 0 {
                seed += MOST;
            }
            seed
        };
        let whole = SIZE as i64;
        let mut ways: [Vec<[f64; 2]>; 4] = Default::default();
        for ways in &mut ways {
            for _ in 0..SIZE {
                let mut part = || ((next() % (2 * whole)) - whole) as f64 / whole as f64;
                let (x, y) = (part(), part());
                let length = x.hypot(y);
                ways.push([x / length, y / length]);
            }
        }
        let mut order: Vec<usize> = (0..SIZE).collect();
        for at in (1..SIZE).rev() {
            order.swap(at, (next() % whole) as usize);
        }
        order.extend_from_within(..);
        order.extend([order[0], order[1]]);
        for ways in &mut ways {
            ways.extend_from_within(..);
            ways.extend([ways[0], ways[1]]);
        }
        Self { order, ways }
    }

    fn noise(&self, part: usize, [x, y]: [f64; 2], stitch: Option<[i64; 4]>) -> f64 {
        const FAR: f64 = 4096.0;
        let (x, y) = (x + FAR, y + FAR);
        let (mut left, mut top) = (x.floor() as i64, y.floor() as i64);
        let (mut right, mut bottom) = (left + 1, top + 1);
        let (across, down) = (x - x.floor(), y - y.floor());
        if let Some([width, height, most_x, most_y]) = stitch {
            for (at, side, most) in [
                (&mut left, width, most_x),
                (&mut right, width, most_x),
                (&mut top, height, most_y),
                (&mut bottom, height, most_y),
            ] {
                if *at >= most {
                    *at -= side;
                }
            }
        }
        let bound = |at: i64| (at & (SIZE as i64 - 1)) as usize;
        let (i, j) = (self.order[bound(left)], self.order[bound(right)]);
        let of = |from: usize, row: i64, x: f64, y: f64| {
            let [a, b] = self.ways[part][self.order[from + bound(row)]];
            x * a + y * b
        };
        let curve = |t: f64| t * t * (3.0 - 2.0 * t);
        let mixed = |share: f64, one: f64, other: f64| one + share * (other - one);
        let (sx, sy) = (curve(across), curve(down));
        let above = mixed(sx, of(i, top, across, down), of(j, top, across - 1.0, down));
        let below = mixed(sx, of(i, bottom, across, down - 1.0), of(j, bottom, across - 1.0, down - 1.0));
        mixed(sy, above, below)
    }

    /// `tile` is the box whose edges have to fit together, if they have to.
    pub fn dot(&self, place: [f64; 2], frequency: [f64; 2], octaves: usize, is_fractal: bool, tile: Option<[f64; 4]>) -> Dot {
        const FAR: f64 = 4096.0;
        let mut frequency = frequency;
        let mut stitch = None;
        if let Some([x, y, width, height]) = tile {
            for (frequency, side) in frequency.iter_mut().zip([width, height]) {
                if *frequency != 0.0 {
                    let (low, high) = ((side * *frequency).floor() / side, (side * *frequency).ceil() / side);
                    *frequency = if low > 0.0 && *frequency / low < high / *frequency { low } else { high };
                }
            }
            let (across, down) = ((width * frequency[0] + 0.5) as i64, (height * frequency[1] + 0.5) as i64);
            let most = |start: f64, frequency: f64, side: i64| (start * frequency + FAR) as i64 + side;
            stitch = Some([across, down, most(x, frequency[0], across), most(y, frequency[1], down)]);
        }
        let parts: [f64; 4] = std::array::from_fn(|part| {
            let (mut sum, mut share, mut stitch) = (0.0, 1.0, stitch);
            let mut at = [place[0] * frequency[0], place[1] * frequency[1]];
            for _ in 0..octaves {
                let noise = self.noise(part, at, stitch);
                sum += if is_fractal { noise } else { noise.abs() } / share;
                at = at.map(|at| at * 2.0);
                share *= 2.0;
                if let Some([width, height, x, y]) = &mut stitch {
                    *x = 2 * *x - FAR as i64;
                    *y = 2 * *y - FAR as i64;
                    *width *= 2;
                    *height *= 2;
                }
            }
            if is_fractal { (sum + 1.0) / 2.0 } else { sum }
        });
        let [r, g, b, a] = parts.map(|part| part as f32);
        thinned([r, g, b], a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blur_spreads_a_dot_evenly_and_ends_at_nothing() {
        let mut dots = Dots::new(41, 41, false, CLEAR);
        dots.all[20 * 41 + 20] = [0.5, 0.0, 0.0, 1.0];
        let soft = dots.soft(2.0, 3.0);
        let sum: f32 = soft.all.iter().map(|dot| dot[3]).sum();
        assert!((sum - 1.0).abs() < 1e-3, "{sum}");
        let wide = |of: &dyn Fn(usize, usize) -> f32| {
            let all = (0..41).flat_map(|y| (0..41).map(move |x| (x, y)));
            all.map(|(x, y)| soft.all[y * 41 + x][3] * of(x, y).powi(2)).sum::<f32>().sqrt()
        };
        assert!((wide(&|x, _| x as f32 - 20.0) - 2.0).abs() < 0.2 && (wide(&|_, y| y as f32 - 20.0) - 3.0).abs() < 0.2);
        assert!(soft.all.iter().all(|dot| (dot[0] - dot[3] / 2.0).abs() < 1e-6));
    }

    #[test]
    fn shapes_grow_and_shrink_by_their_reach() {
        let mut dots = Dots::new(9, 9, false, CLEAR);
        (3..6).for_each(|y| (3..6).for_each(|x| dots.all[y * 9 + x] = [1.0; 4]));
        let count = |dots: &Dots| dots.all.iter().filter(|dot| dot[3] > 0.5).count();
        assert_eq!(count(&dots.grown(1.0, 2.0, true)), 5 * 7);
        assert_eq!(count(&dots.grown(1.0, 1.0, false)), 1);
    }

    #[test]
    fn clouds_are_those_of_the_rules() {
        // The first ways and places that the program in the rules makes from the seed 0.
        let clouds = Clouds::new(0.0);
        assert_eq!(clouds.order.len(), 2 * SIZE + 2);
        let mut seen: Vec<usize> = clouds.order[..SIZE].to_vec();
        seen.sort_unstable();
        assert!(seen.iter().enumerate().all(|(at, value)| at == *value));
        let dot = clouds.dot([10.5, 20.25], [0.05, 0.05], 2, true, None);
        assert!(dot[3] > 0.2 && dot[3] < 0.8, "{dot:?}");
    }
}
