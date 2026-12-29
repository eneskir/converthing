//! Finds how the lines of text on a page are bent, and lays them level.
//!
//! The page is cut into narrow strips from top to bottom. How far the lines in one strip have to move to lie on those of the
//! next tells how steep they are there. One smooth bend is laid through all of these places.

use std::f64::consts::PI;
use std::thread;

use crate::reader::Grey;

/// The longer side of the picture that is looked at.
pub const LONGEST: usize = 1500;

const STRIPS: usize = 48;
/// How often the bend may turn from left to right, and how it may change from top to bottom.
const ACROSS: usize = 6;
const DOWN: usize = 2;
const PARTS: usize = ACROSS * (DOWN + 1);

/// How far each place moves down, as a sum of curves.
struct Bend([f64; PARTS]);

/// The bent lines of a page. The bends follow each other, each one finer.
pub struct Rows {
    bends: Vec<Bend>,
    /// Where the level page begins and ends, in parts of the picture, so that all of the bent one is on it.
    top: f64,
    bottom: f64,
}

/// How steep the lines are at a place, both from -1 to 1, and how sure that is.
struct Slope {
    x: f64,
    y: f64,
    slope: f64,
    trust: f64,
}

/// The curves of Legendre at a place, and how steep they are.
fn curves(at: f64) -> ([f64; ACROSS + 1], [f64; ACROSS + 1]) {
    let (mut heights, mut slopes) = ([0.0; ACROSS + 1], [0.0; ACROSS + 1]);
    (heights[0], heights[1], slopes[1]) = (1.0, at, 1.0);
    for step in 2..=ACROSS {
        let count = step as f64;
        heights[step] = ((2.0 * count - 1.0) * at * heights[step - 1] - (count - 1.0) * heights[step - 2]) / count;
        slopes[step] = slopes[step - 2] + (2.0 * count - 1.0) * heights[step - 1];
    }
    (heights, slopes)
}

impl Bend {
    /// For places from -1 to 1.
    fn at(&self, x: f64, y: f64) -> f64 {
        let ((heights, _), (middle, _), (down, _)) = (curves(x), curves(0.0), curves(y));
        let part = |place: usize| (heights[place / (DOWN + 1) + 1] - middle[place / (DOWN + 1) + 1]) * down[place % (DOWN + 1)];
        self.0.iter().enumerate().map(|(place, much)| much * part(place)).sum()
    }
}

/// Nothing where the lines are level, or where there are too few to tell.
pub fn find(page: &Grey) -> Option<Rows> {
    const TURNS: usize = 3;
    const FEWEST: usize = 200;
    /// This share of the places has to agree.
    const AGREED: f64 = 0.7;
    /// In parts of the height; less than this nobody sees.
    const LEAST: f64 = 0.004;
    const MOST: f64 = 0.15;
    /// How much clearer the lines have to stand apart from the space between them.
    const CLEARER: f64 = 1.04;
    let (width, height) = (page.width, page.height);
    if width < 200 || height < 200 {
        return None;
    }
    let ink = ink(page);
    let mut rows = Rows { bends: Vec::new(), top: 0.0, bottom: 1.0 };
    let mut level = ink.clone();
    for _ in 0..TURNS {
        let slopes = slopes(&level, width, height);
        if slopes.len() < FEWEST {
            return None;
        }
        let (mut bend, agreed) = fitted(&slopes)?;
        if agreed < AGREED {
            return None;
        }
        // From dots by dots to parts of the height, over a way that is 2 long.
        bend.0.iter_mut().for_each(|part| *part *= width as f64 / height as f64 / 2.0);
        rows.bends.push(bend);
        level = rows.level(&ink, width, height);
    }
    const STEPS: usize = 40;
    let places = (0..=STEPS).flat_map(|x| (0..=STEPS).map(move |y| (x as f64 / STEPS as f64, y as f64 / STEPS as f64)));
    let most = places.map(|(x, y)| (rows.at(x, y) - y).abs()).fold(0.0, f64::max);
    if !(LEAST..MOST).contains(&most) || clearness(&level, width) < CLEARER * clearness(&ink, width) {
        return None;
    }
    // Where the ends of the picture come to lie.
    let from = |x: f64, end: f64| (0..20).fold(end, |y, _| y + end - rows.at(x, y));
    let ends = |end: f64| (0..=STEPS).map(move |x| from(x as f64 / STEPS as f64, end));
    let (top, bottom) = (ends(0.0).fold(0.0, f64::min), ends(1.0).fold(1.0, f64::max));
    (rows.top, rows.bottom) = (top.max(-MOST), bottom.min(1.0 + MOST));
    Some(rows)
}

/// How dark each dot is against the paper round it, from 0 to 1.
fn ink(page: &Grey) -> Vec<f32> {
    const LEAST: f32 = 0.12;
    /// So large that a letter never fills one.
    const PART: usize = 36;
    let (width, height) = (page.width, page.height);
    let (wide, high) = (width.div_ceil(PART), height.div_ceil(PART));
    let mut paper = Vec::with_capacity(wide * high);
    for part in 0..wide * high {
        let (x, y) = (part % wide * PART, part / wide * PART);
        let rows = (y..(y + PART).min(height)).map(|row| &page.dots[row * width + x..row * width + (x + PART).min(width)]);
        let mut dots: Vec<u8> = rows.flatten().copied().collect();
        dots.sort_unstable();
        paper.push(f32::from(dots[dots.len() * 4 / 5]).max(1.0));
    }
    let place = |at: usize, count: usize| {
        let at = ((at as f32 + 0.5) / PART as f32 - 0.5).clamp(0.0, (count - 1) as f32);
        (at as usize, (at as usize + 1).min(count - 1), at.fract())
    };
    let columns: Vec<_> = (0..width).map(|x| place(x, wide)).collect();
    let mut out = Vec::with_capacity(width * height);
    for y in 0..height {
        let (upper, lower, down) = place(y, high);
        for (x, &(left, right, across)) in columns.iter().enumerate() {
            let on = |row: usize| paper[row * wide + left] * (1.0 - across) + paper[row * wide + right] * across;
            let dark = 1.0 - f32::from(page.dots[y * width + x]) / (on(upper) * (1.0 - down) + on(lower) * down);
            out.push(if dark < LEAST { 0.0 } else { dark });
        }
    }
    out
}

/// How much darker some rows are than others.
fn clearness(ink: &[f32], width: usize) -> f64 {
    let rows: Vec<f64> = ink.chunks(width).map(|row| f64::from(row.iter().sum::<f32>()) / width as f64).collect();
    let mean = rows.iter().sum::<f64>() / rows.len() as f64;
    rows.iter().map(|row| (row - mean).powi(2)).sum::<f64>() / rows.len() as f64
}

fn softened(row: &[f64], much: f64) -> Vec<f64> {
    let reach = (3.0 * much).ceil() as isize;
    let weights: Vec<f64> = (-reach..=reach).map(|away| (-(away as f64 / much).powi(2) / 2.0).exp()).collect();
    let whole: f64 = weights.iter().sum();
    let last = row.len() as isize - 1;
    let at = |place: isize| {
        let near = weights.iter().zip(-reach..).map(|(weight, away)| weight * row[(place + away).clamp(0, last) as usize]);
        near.sum::<f64>() / whole
    };
    (0..row.len() as isize).map(at).collect()
}

fn slopes(ink: &[f32], width: usize, height: usize) -> Vec<Slope> {
    const APART: usize = 3;
    const LEAST_INK: f64 = 2e-3;
    const ALIKE: f64 = 0.55;
    let high = height as f64;
    let wide = width as f64 / STRIPS as f64;
    let strips: Vec<Vec<f64>> = (0..STRIPS)
        .map(|strip| {
            let (from, to) = ((strip as f64 * wide).round() as usize, ((strip + 1) as f64 * wide).round() as usize);
            let dark = |row: &[f32]| f64::from(row[from..to].iter().sum::<f32>()) / (to - from) as f64;
            let rows = softened(&ink.chunks(width).map(dark).collect::<Vec<_>>(), (high / 900.0).max(1.0));
            // Pictures and shadows are darker over many lines.
            let ground = softened(&rows, high / 90.0);
            rows.iter().zip(ground).map(|(row, ground)| row - ground).collect()
        })
        .collect();
    let half = height / 28;
    let window: Vec<f64> = (0..=2 * half).map(|place| 0.5 - 0.5 * (PI * place as f64 / half as f64).cos()).collect();
    let look = |strip: usize, apart: usize, out: &mut Vec<Slope>| {
        let (one, other) = (&strips[strip], &strips[strip + apart]);
        let steepest = (0.45 * wide * apart as f64).round().clamp(4.0, (high / 75.0).max(4.0)) as usize;
        for middle in (half + steepest..height - half - steepest).step_by((half / 2).max(1)) {
            let part: Vec<f64> = one[middle - half..=middle + half].iter().zip(&window).map(|(row, near)| row * near).collect();
            let own: f64 = part.iter().map(|row| row * row).sum();
            if own < LEAST_INK {
                continue;
            }
            let alike = |move_down: usize| {
                let start = middle + move_down - steepest - half;
                let (mut both, mut all) = (0.0, 0.0);
                for ((row, near), part) in other[start..=start + 2 * half].iter().zip(&window).zip(&part) {
                    let row = row * near;
                    both += part * row;
                    all += row * row;
                }
                both / (own * all + 1e-12).sqrt()
            };
            let all: Vec<f64> = (0..=2 * steepest).map(alike).collect();
            let Some(best) = (0..all.len()).max_by(|one, other| all[*one].total_cmp(&all[*other])) else { continue };
            if all[best] < ALIKE || best == 0 || best == 2 * steepest {
                continue;
            }
            let (before, after) = (all[best - 1], all[best + 1]);
            let between = 0.5 * (before - after) / (before - 2.0 * all[best] + after).min(-1e-9);
            out.push(Slope {
                x: (2 * strip + apart + 1) as f64 / STRIPS as f64 - 1.0,
                y: 2.0 * middle as f64 / high - 1.0,
                slope: (best as f64 - steepest as f64 + between.clamp(-0.5, 0.5)) / (apart as f64 * wide),
                trust: all[best].powi(2) * own.sqrt(),
            });
        }
    };
    let strips = |hand: usize, hands: usize| {
        let mut out = Vec::new();
        for apart in 1..=APART {
            (0..STRIPS - apart).filter(|strip| strip % hands == hand).for_each(|strip| look(strip, apart, &mut out));
        }
        out
    };
    let hands = thread::available_parallelism().map_or(1, |count| count.get()).min(STRIPS);
    thread::scope(|scope| {
        let strips = &strips;
        let all: Vec<_> = (0..hands).map(|hand| scope.spawn(move || strips(hand, hands))).collect();
        all.into_iter().flat_map(|part| part.join().unwrap_or_default()).collect()
    })
}

/// The bend that is as steep as these places tell, and the share of them that agree with it.
fn fitted(slopes: &[Slope]) -> Option<(Bend, f64)> {
    const TURNS: usize = 12;
    const NEAR: f64 = 2.5;
    /// Lines of text agree far better; what is no text agrees with nothing.
    const FARTHEST: f64 = 0.1;
    let whole: f64 = slopes.iter().map(|slope| slope.trust).sum();
    let parts: Vec<[f64; PARTS]> = slopes
        .iter()
        .map(|slope| {
            let ((_, steep), (down, _)) = (curves(slope.x), curves(slope.y));
            std::array::from_fn(|place| steep[place / (DOWN + 1) + 1] * down[place % (DOWN + 1)])
        })
        .collect();
    let mut trust = vec![1.0; slopes.len()];
    let mut bend = [0.0; PARTS];
    let mut agreed = 0.0;
    for _ in 0..TURNS {
        let mut sums = [[0.0; PARTS + 1]; PARTS];
        let all: f64 = slopes.iter().zip(&trust).map(|(slope, trust)| slope.trust * trust).sum();
        for ((slope, trust), part) in slopes.iter().zip(&trust).zip(&parts) {
            let weight = slope.trust * trust / all;
            for row in 0..PARTS {
                for column in 0..PARTS {
                    sums[row][column] += weight * part[row] * part[column];
                }
                sums[row][PARTS] += weight * part[row] * slope.slope;
            }
        }
        // Where nothing is known the bend stays calm.
        for (place, row) in sums.iter_mut().enumerate() {
            let (across, down) = ((place / (DOWN + 1) + 1) as f64, (place % (DOWN + 1)) as f64);
            row[place] += 1e-5 * across.powi(4) * (1.0 + 3.0 * down);
        }
        bend = solved(sums)?;
        let off = |(slope, part): (&Slope, &[f64; PARTS])| {
            (slope.slope - part.iter().zip(&bend).map(|(part, much)| part * much).sum::<f64>()).abs()
        };
        let off: Vec<f64> = slopes.iter().zip(&parts).map(off).collect();
        let mut sorted = off.clone();
        sorted.sort_by(f64::total_cmp);
        let near = (NEAR * (1.5 * sorted[sorted.len() / 2]).max(1e-4)).min(FARTHEST);
        trust = off.iter().map(|off| (1.0 + (off / near).powi(2)).powi(-2)).collect();
        agreed = slopes.iter().zip(&off).filter(|(_, off)| **off < near).map(|(slope, _)| slope.trust).sum::<f64>() / whole;
    }
    Some((Bend(bend), agreed))
}

fn solved(mut rows: [[f64; PARTS + 1]; PARTS]) -> Option<[f64; PARTS]> {
    for place in 0..PARTS {
        let best = (place..PARTS).max_by(|one, other| rows[*one][place].abs().total_cmp(&rows[*other][place].abs()))?;
        rows.swap(place, best);
        let own = rows[place];
        if own[place].abs() < 1e-15 {
            return None;
        }
        for row in rows.iter_mut().skip(place + 1) {
            let part = row[place] / own[place];
            row.iter_mut().zip(own).for_each(|(number, own)| *number -= part * own);
        }
    }
    let mut out = [0.0; PARTS];
    for place in (0..PARTS).rev() {
        let known: f64 = (place + 1..PARTS).map(|other| rows[place][other] * out[other]).sum();
        out[place] = (rows[place][PARTS] - known) / rows[place][place];
    }
    Some(out)
}

impl Rows {
    /// Where the place of the level page is seen, all in parts of the picture.
    fn at(&self, x: f64, y: f64) -> f64 {
        self.bends.iter().rev().fold(y, |y, bend| y + bend.at(2.0 * x - 1.0, 2.0 * y.clamp(0.0, 1.0) - 1.0))
    }

    /// The bend changes slowly: between places that lie this near to each other a straight line does.
    fn places(&self, width: usize, from: f64, to: f64, height: usize) -> Net {
        const STEP: usize = 16;
        let (wide, high) = (width / STEP + 2, height / STEP + 2);
        let at = |place: usize| {
            let (x, y) = ((place % wide * STEP) as f64 / width as f64, (place / wide * STEP) as f64 / height as f64);
            self.at(x, from + (to - from) * y) as f32
        };
        Net { step: STEP, wide, heights: (0..wide * high).map(at).collect() }
    }

    fn level(&self, ink: &[f32], width: usize, height: usize) -> Vec<f32> {
        let net = self.places(width, 0.0, 1.0, height);
        let at = |place: usize| {
            let (x, y) = (place % width, place / width);
            let row = net.at(x, y) * height as f32 - 0.5;
            let upper = row.floor();
            let dot = |row: f32| if row < 0.0 || row >= height as f32 { 0.0 } else { ink[row as usize * width + x] };
            dot(upper) + (dot(upper + 1.0) - dot(upper)) * (row - upper)
        };
        (0..width * height).map(at).collect()
    }

    /// The dots of the level page and its height, out of those of the picture with three numbers each. It is white where the
    /// picture ended.
    pub fn draw(&self, dots: &[u8], width: usize, height: usize) -> (Vec<u8>, usize) {
        let tall = (((self.bottom - self.top) * height as f64).round() as usize).max(1);
        let net = self.places(width, self.top, self.bottom, tall);
        let row = |number: usize, out: &mut [u8]| {
            for (x, out) in out.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                let at = net.at(x, number) * height as f32 - 0.5;
                if at < -0.5 || at > height as f32 - 0.5 {
                    *out = [255; 3];
                    continue;
                }
                let upper = at.floor();
                let part = at - upper;
                let (square, cube) = (part * part, part * part * part);
                let weights = [
                    (-cube + 2.0 * square - part) / 2.0,
                    (3.0 * cube - 5.0 * square + 2.0) / 2.0,
                    (-3.0 * cube + 4.0 * square + part) / 2.0,
                    (cube - square) / 2.0,
                ];
                let mut sum = [0.5f32; 3];
                for (step, weight) in weights.into_iter().enumerate() {
                    let from = ((upper as isize + step as isize - 1).clamp(0, height as isize - 1) as usize * width + x) * 3;
                    sum.iter_mut().zip(&dots[from..from + 3]).for_each(|(sum, dot)| *sum += weight * f32::from(*dot));
                }
                *out = sum.map(|number| number as u8);
            }
        };
        let mut out = vec![0; width * tall * 3];
        let hands = thread::available_parallelism().map_or(1, |count| count.get());
        let rows = tall.div_ceil(hands);
        thread::scope(|scope| {
            for (part, out) in out.chunks_mut(rows * width * 3).enumerate() {
                let row = &row;
                scope.spawn(move || {
                    out.chunks_mut(width * 3).enumerate().for_each(|(number, out)| row(part * rows + number, out));
                });
            }
        });
        (out, tall)
    }
}

/// Places in the picture, known at every so many dots.
struct Net {
    step: usize,
    wide: usize,
    heights: Vec<f32>,
}

impl Net {
    fn at(&self, x: usize, y: usize) -> f32 {
        let (column, row) = (x / self.step, y / self.step);
        let part = |at: usize| ((at % self.step) as f32 + 0.5) / self.step as f32;
        let (across, down) = (part(x), part(y));
        let on = |row: usize| {
            let at = row * self.wide + column;
            self.heights[at] + (self.heights[at + 1] - self.heights[at]) * across
        };
        on(row) + (on(row + 1) - on(row)) * down
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: usize = 900;
    const HEIGHT: usize = 1200;

    /// Lines of short black bars, like words, on grey paper. `sunk` tells how many dots lower each place lies.
    fn page(sunk: impl Fn(f64, f64) -> f64) -> Grey {
        let is_ink = |x: usize, y: f64| {
            let (line, in_line) = ((y / 30.0) as usize, y % 30.0);
            let word = (x / 46 * 31 + line * 17) % 7;
            (2..38).contains(&line) && (60..840).contains(&x) && (8.0..18.0).contains(&in_line) && x % 46 < 30 + word
        };
        let dot = |at: usize| {
            let (x, y) = (at % WIDTH, at / WIDTH);
            let down = sunk(x as f64 / WIDTH as f64, y as f64 / HEIGHT as f64);
            let parts = [0.25, 0.75].iter().filter(|part| is_ink(x, (y as f64 + **part - down).max(0.0))).count();
            210 - 90 * parts as u8
        };
        Grey { width: WIDTH, height: HEIGHT, dots: (0..WIDTH * HEIGHT).map(dot).collect() }
    }

    #[test]
    fn bent_lines_become_level() {
        let sunk = |x: f64, y: f64| 34.0 * (1.0 - (2.0 * x - 1.0).powi(2)) * (y - 0.2);
        let rows = find(&page(sunk)).expect("bent lines");
        for (x, y) in [(0.1, 0.9), (0.9, 0.9), (0.3, 0.5), (0.75, 0.7), (0.2, 0.1)] {
            // Against the middle, which stays where it is.
            let moved = (rows.at(x, y) - y) * HEIGHT as f64;
            let wanted = sunk(x, y) - sunk(0.5, y);
            assert!((moved - wanted).abs() < 1.6, "{x} {y}: {moved} for {wanted}");
        }
        let dots: Vec<u8> = vec![90; WIDTH * HEIGHT * 3];
        let (level, tall) = rows.draw(&dots, WIDTH, HEIGHT);
        assert!(tall >= HEIGHT && level.len() == WIDTH * tall * 3);
        // Nothing of it is cut off: what is no longer paper is white.
        let kept = level.as_chunks::<3>().0.iter().filter(|dot| dot[0] < 100).count() as f64;
        assert!(kept > 0.97 * (WIDTH * HEIGHT) as f64);
    }

    #[test]
    fn what_is_level_or_no_text_stays() {
        assert!(find(&page(|_, _| 0.0)).is_none());
        // Mixed well: a simple sum makes a pattern with lines of its own.
        let noise = |at: usize| {
            let mixed = (at as u64 ^ (at as u64 >> 9)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            ((mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB) >> 56) as u8
        };
        assert!(find(&Grey { width: WIDTH, height: HEIGHT, dots: (0..WIDTH * HEIGHT).map(noise).collect() }).is_none());
        assert!(find(&Grey { width: WIDTH, height: HEIGHT, dots: vec![230; WIDTH * HEIGHT] }).is_none());
    }

    #[test]
    fn curves_are_as_steep_as_they_say() {
        for at in [-0.8, 0.0, 0.3, 0.95] {
            let ((before, _), (after, _), (_, steep)) = (curves(at - 1e-5), curves(at + 1e-5), curves(at));
            for place in 0..=ACROSS {
                assert!(((after[place] - before[place]) / 2e-5 - steep[place]).abs() < 1e-5);
            }
        }
    }
}
