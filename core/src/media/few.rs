//! Says a picture with few colours, for a GIF or a small PNG: chooses those that are nearest to what the eye sees of it, and
//! mixes dots of them where a colour between them is needed.

use std::collections::HashMap;

use super::dots::Dots;
use crate::hands::beside;

/// Red, green, blue, and how much of it can be seen.
pub type Colour = [u8; 4];
/// As the eye sees it: how light, two ways from grey, and how much can be seen. What cannot be seen has no colour.
type Seen = [f32; 4];

fn seen([red, green, blue, there]: [f32; 4]) -> Seen {
    let light = |value: f32| {
        let value = value.clamp(0.0, 255.0) / 255.0;
        if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
    };
    let (red, green, blue) = (light(red), light(green), light(blue));
    let long = (0.412_221_46 * red + 0.536_332_55 * green + 0.051_445_995 * blue).cbrt();
    let middle = (0.211_903_5 * red + 0.680_699_5 * green + 0.107_396_96 * blue).cbrt();
    let short = (0.088_302_46 * red + 0.281_718_85 * green + 0.629_978_7 * blue).cbrt();
    let there = there / 255.0;
    [
        (0.210_454_26 * long + 0.793_617_8 * middle - 0.004_072_047 * short) * there,
        (1.977_998_5 * long - 2.428_592_2 * middle + 0.450_593_7 * short) * there,
        (0.025_904_037 * long + 0.782_771_77 * middle - 0.808_675_77 * short) * there,
        there,
    ]
}

fn off(one: &Seen, other: &Seen) -> f32 {
    one.iter().zip(other).map(|(one, other)| (one - other) * (one - other)).sum()
}

/// How different two pictures of the same width look, 0 for the same: how light and colours lie in small squares is compared,
/// from near and from two and four times as far.
pub fn apart(one: &[[u8; 3]], other: &[[u8; 3]], width: usize) -> f32 {
    const SQUARE: usize = 8;
    const LOOKS: usize = 3;
    /// Of light and the two ways of colour: how much it counts, and how much may change within a square before it is seen.
    const PARTS: [(f32, f32); 3] = [(0.8, 0.03), (0.1, 0.011), (0.1, 0.011)];
    /// How much a whole square may be off before it is seen.
    const EVEN: f32 = 0.01;
    // One square high from the furthest.
    let part = (SQUARE << (LOOKS - 1)) * width;
    let whole = |&[red, green, blue]: &[u8; 3]| {
        let [light, one, other, _] = seen([red, green, blue, u8::MAX].map(f32::from));
        [light, one, other]
    };
    let far = |number: usize| -> [(f32, f32); LOOKS] {
        let dots = [one, other].map(|dots| &dots[number * part..dots.len().min((number + 1) * part)]);
        let mut views = dots.map(|dots| dots.iter().map(whole).collect::<Vec<_>>());
        let mut wide = width;
        [(); LOOKS].map(|()| {
            let mut far = (0.0, 0.0);
            let high = views[0].len() / wide;
            for (top, left) in (0..high).step_by(SQUARE).flat_map(|y| (0..wide).step_by(SQUARE).map(move |x| (y, x))) {
                let places =
                    (top..high.min(top + SQUARE)).flat_map(|y| (left..wide.min(left + SQUARE)).map(move |x| y * wide + x));
                let mut sums = [[0.0_f32; 5]; 3];
                let mut count = 0.0;
                for at in places {
                    count += 1.0;
                    for (part, sums) in sums.iter_mut().enumerate() {
                        let (a, b) = (views[0][at][part], views[1][at][part]);
                        sums.iter_mut().zip([a, b, a * a, b * b, a * b]).for_each(|(sum, value)| *sum += value);
                    }
                }
                for ([a, b, aa, bb, ab], (weight, within)) in sums.map(|sums| sums.map(|sum| sum / count)).into_iter().zip(PARTS)
                {
                    let (even, within) = (EVEN * EVEN, within * within);
                    let middle = (2.0 * a * b + even) / (a * a + b * b + even);
                    let shape = (2.0 * (ab - a * b) + within) / (aa - a * a + bb - b * b + within);
                    far.0 += weight * (1.0 - middle * shape) * count;
                }
                far.1 += count;
            }
            views = [&views[0], &views[1]].map(|view| halved(view, wide));
            wide = wide.div_ceil(2);
            far
        })
    };
    let far = beside(one.len().div_ceil(part), far);
    let look = |look: usize| {
        let (far, count) = far.iter().fold((0.0, 0.0), |all, part| (all.0 + part[look].0, all.1 + part[look].1));
        far / f32::max(count, 1.0)
    };
    (0..LOOKS).map(look).sum::<f32>() / LOOKS as f32
}

/// As from twice as far away.
fn halved(view: &[[f32; 3]], wide: usize) -> Vec<[f32; 3]> {
    let high = view.len() / wide;
    let middle = |(x, y): (usize, usize)| {
        let four = [(x, y), (wide.min(x + 2) - 1, y), (x, high.min(y + 2) - 1), (wide.min(x + 2) - 1, high.min(y + 2) - 1)];
        [0, 1, 2].map(|part| four.iter().map(|(x, y)| view[y * wide + x][part]).sum::<f32>() / 4.0)
    };
    (0..high).step_by(2).flat_map(|y| (0..wide).step_by(2).map(move |x| (x, y))).map(middle).collect()
}

fn nearest(colours: &[Seen], seen: &Seen) -> usize {
    let mut best = (0, f32::MAX);
    for (place, colour) in colours.iter().enumerate() {
        let off = off(colour, seen);
        if off < best.1 {
            best = (place, off);
        }
    }
    best.0
}

/// How often each colour is there, those that are almost the same counted as one.
#[derive(Default)]
pub struct Counts {
    /// For each step of how much can be seen. Most pictures have only one step.
    steps: [Vec<Cell>; 1 << BITS],
}

/// Colours that are almost the same.
#[derive(Clone, Copy, Default)]
struct Cell {
    sums: [u64; 4],
    count: u64,
    /// What more than half of them are, if there is such a colour, and how many more they are than the others at least.
    usual: Colour,
    lead: u64,
}

const BITS: u32 = 5;

impl Counts {
    pub fn add(&mut self, colour: Colour) {
        let [red, green, blue, there] = colour.map(|value| usize::from(value >> (8 - BITS)));
        let step = &mut self.steps[there];
        if step.is_empty() {
            step.resize(1 << (3 * BITS), Cell::default());
        }
        let cell = &mut step[(red << (2 * BITS)) | (green << BITS) | blue];
        for (sum, value) in cell.sums.iter_mut().zip(colour) {
            *sum += u64::from(value);
        }
        cell.count += 1;
        if cell.lead == 0 {
            cell.usual = colour;
        }
        if cell.usual == colour { cell.lead += 1 } else { cell.lead -= 1 }
    }

    /// The colours that say it best, at most so many, the clear ones first.
    pub fn best(&self, most: usize) -> Vec<Colour> {
        const ROUNDS: usize = 4;
        let points: Vec<Point> = self.steps.iter().flatten().filter(|cell| cell.count > 0).map(Point::of).collect();
        let mut groups = vec![Group::of(points.iter().collect())];
        // The group with the largest fault is parted, again and again.
        while groups.len() < most.min(points.len()) {
            let Some(widest) = (0..groups.len()).max_by(|&one, &other| groups[one].fault.total_cmp(&groups[other].fault)) else {
                break;
            };
            if groups[widest].fault <= 0.0 {
                break;
            }
            let [one, other] = groups.swap_remove(widest).parted();
            groups.extend([Group::of(one), Group::of(other)]);
        }
        let mut colours: Vec<Seen> = groups.iter().map(|group| group.middle).collect();
        let mut belongs = Vec::new();
        for _ in 0..ROUNDS {
            belongs = points.iter().map(|point| nearest(&colours, &point.seen)).collect::<Vec<_>>();
            let mut sums = vec![([0.0; 4], 0.0); colours.len()];
            for (point, place) in points.iter().zip(&belongs) {
                let (sum, weight) = &mut sums[*place];
                sum.iter_mut().zip(point.seen).for_each(|(sum, value)| *sum += value * point.weight);
                *weight += point.weight;
            }
            for (colour, (sum, weight)) in colours.iter_mut().zip(sums).filter(|(_, (_, weight))| *weight > 0.0) {
                *colour = sum.map(|sum| sum / weight);
            }
        }
        // The colour of a large even part stays exactly what it is.
        let mut largest: Vec<(f32, Option<&Point>)> = vec![(0.0, None); colours.len()];
        let mut sums = vec![([0.0; 4], (0.0, 0.0)); colours.len()];
        for (point, place) in points.iter().zip(&belongs) {
            let (sum, weight) = &mut sums[*place];
            // What is hardly there counts little for how it looks.
            let there = point.weight * (point.colour[3] + 1.0);
            for (sum, value) in sum.iter_mut().zip(point.colour).take(3) {
                *sum += value * there;
            }
            sum[3] += point.colour[3] * point.weight;
            weight.0 += there;
            weight.1 += point.weight;
            let (all, one) = &mut largest[*place];
            *all += point.count;
            if one.is_none_or(|one| one.count < point.count) {
                *one = Some(point);
            }
        }
        let round = |sum: f32, weight: f32| (sum / weight).round().clamp(0.0, 255.0) as u8;
        let used = sums.into_iter().zip(largest).filter(|((_, weight), _)| weight.1 > 0.0);
        let mut colours: Vec<Colour> = used
            .map(|(([red, green, blue, seen], (there, weight)), (all, one))| {
                let exact = one.filter(|one| one.count * 2.0 >= all).and_then(|one| one.exact);
                exact.unwrap_or([round(red, there), round(green, there), round(blue, there), round(seen, weight)])
            })
            .collect();
        colours.sort_unstable_by_key(|&[red, green, blue, seen]| {
            (seen, 299 * u32::from(red) + 587 * u32::from(green) + 114 * u32::from(blue), red, green)
        });
        colours.dedup();
        colours
    }
}

struct Point {
    colour: [f32; 4],
    seen: Seen,
    weight: f32,
    count: f32,
    /// Where most of it is one colour.
    exact: Option<Colour>,
}

impl Point {
    fn of(cell: &Cell) -> Self {
        /// Small things in a colour of their own count for more than their size.
        const POWER: f32 = 0.8;
        let count = cell.count as f32;
        let colour = cell.sums.map(|sum| sum as f32 / count);
        let exact = Some(cell.usual).filter(|_| cell.lead * 2 >= cell.count);
        Self { colour, seen: seen(colour), weight: count.powf(POWER), count, exact }
    }
}

struct Group<'a> {
    points: Vec<&'a Point>,
    middle: Seen,
    fault: f32,
}

impl<'a> Group<'a> {
    fn of(points: Vec<&'a Point>) -> Self {
        let weight: f32 = points.iter().map(|point| point.weight).sum();
        let middle = [0, 1, 2, 3].map(|way| points.iter().map(|point| point.seen[way] * point.weight).sum::<f32>() / weight);
        let fault =
            if points.len() < 2 { 0.0 } else { points.iter().map(|point| off(&point.seen, &middle) * point.weight).sum() };
        Self { points, middle, fault }
    }

    /// On both sides of its middle, across the way it is widest.
    fn parted(self) -> [Vec<&'a Point>; 2] {
        let wide =
            |way: usize| self.points.iter().map(|point| (point.seen[way] - self.middle[way]).powi(2) * point.weight).sum::<f32>();
        let widths = [0, 1, 2, 3].map(wide);
        let way = (0..4).max_by(|&one, &other| widths[one].total_cmp(&widths[other])).unwrap_or(0);
        let (one, other): (Vec<_>, Vec<_>) = self.points.into_iter().partition(|point| point.seen[way] <= self.middle[way]);
        [one, other]
    }
}

/// The colours that say this picture best, and which of them each dot gets: the nearest one, and no mixture. A mixture looks
/// better in a photo only, and takes several times the bytes in a drawing.
pub fn of(dots: Dots, most: usize) -> (Vec<Colour>, Vec<u8>) {
    let dot = |at: usize| full(&dots.bytes[at * dots.depth..][..dots.depth]);
    const LINES: usize = 64;
    let all = dots.width * dots.height;
    let mut counts = Counts::default();
    (0..all).for_each(|at| counts.add(dot(at)));
    let colours = counts.best(most);
    let known: Vec<Seen> = colours.iter().map(|colour| seen(colour.map(f32::from))).collect();
    let part = |y: usize| -> Vec<u8> {
        let mut found = HashMap::new();
        let mut before = None;
        let dots = (y * LINES * dots.width..all.min((y + 1) * LINES * dots.width)).map(dot);
        let place = |colour: Colour| match before {
            Some((same, place)) if same == colour => place,
            _ => {
                let place = *found.entry(colour).or_insert_with(|| nearest(&known, &seen(colour.map(f32::from))) as u8);
                before = Some((colour, place));
                place
            }
        };
        dots.map(place).collect()
    };
    let places = beside(dots.height.div_ceil(LINES), part).concat();
    (colours, places)
}

fn full(dot: &[u8]) -> Colour {
    match *dot {
        [grey] => [grey, grey, grey, 255],
        [grey, there] => [grey, grey, grey, there],
        [red, green, blue] => [red, green, blue, 255],
        [red, green, blue, there, ..] => [red, green, blue, there],
        [] => [0; 4],
    }
}

/// Which of the colours each dot gets that `dot` has something for. What it is off goes on to those beside and below it, in one
/// line to the right and in the next to the left.
pub fn painted(colours: &[Colour], (width, height): (usize, usize), dot: impl Fn(usize) -> Option<Colour>) -> Vec<u8> {
    /// All of it would let a fault wander far.
    const PASSED: f32 = 0.94;
    let exact: HashMap<Colour, u8> = colours.iter().copied().zip(0..=u8::MAX).collect();
    let mut near = Near::of(colours);
    let mut places = vec![0; width * height];
    let (mut now, mut next) = (vec![[0.0_f32; 3]; width + 2], vec![[0.0_f32; 3]; width + 2]);
    for y in 0..height {
        let to_right = y % 2 == 0;
        for step in 0..width {
            let x = if to_right { step } else { width - 1 - step };
            let Some(colour) = dot(y * width + x) else { continue };
            // An even part stays even, whatever is beside it.
            if let Some(&place) = exact.get(&colour) {
                places[y * width + x] = place;
                continue;
            }
            let there = colour[3];
            let wanted = [0, 1, 2].map(|part| (f32::from(colour[part]) + now[x + 1][part] * PASSED).clamp(0.0, 255.0));
            let place = near.place([wanted[0], wanted[1], wanted[2], f32::from(there)]);
            places[y * width + x] = place as u8;
            if there == 0 {
                continue;
            }
            let off = [0, 1, 2].map(|part| wanted[part] - f32::from(colours[place][part]));
            let (ahead, behind) = if to_right { (x + 2, x) } else { (x, x + 2) };
            for part in 0..3 {
                now[ahead][part] += off[part] * (7.0 / 16.0);
                next[behind][part] += off[part] * (3.0 / 16.0);
                next[x + 1][part] += off[part] * (5.0 / 16.0);
                next[ahead][part] += off[part] * (1.0 / 16.0);
            }
        }
        std::mem::swap(&mut now, &mut next);
        next.fill([0.0; 3]);
    }
    places
}

/// Finds the nearest of a few colours for many dots.
struct Near {
    known: Vec<Seen>,
    /// For each cube of colours which of them can be the nearest there.
    cubes: Vec<Option<Box<[u8]>>>,
    has_clear: bool,
}

impl Near {
    const SIDE: usize = 1 << (8 - BITS);

    fn of(colours: &[Colour]) -> Self {
        let has_clear = colours.iter().any(|colour| colour[3] < 255);
        let cubes = vec![None; 1 << (BITS * if has_clear { 4 } else { 3 })];
        Self { known: colours.iter().map(|colour| seen(colour.map(f32::from))).collect(), cubes, has_clear }
    }

    fn place(&mut self, colour: [f32; 4]) -> usize {
        let ways = if self.has_clear { 4 } else { 3 };
        let cube = colour.map(|value| value as usize / Self::SIDE);
        let number = cube[..ways].iter().fold(0, |number, step| (number << BITS) | step);
        let known = &self.known;
        let near = self.cubes[number].get_or_insert_with(|| Self::near(known, cube, ways));
        if let [only] = **near {
            return only.into();
        }
        let seen = seen(colour);
        let nearest = near
            .iter()
            .min_by(|&&one, &&other| off(&known[usize::from(one)], &seen).total_cmp(&off(&known[usize::from(other)], &seen)));
        nearest.map_or(0, |&place| place.into())
    }

    /// Whatever is further from the middle than the nearest by the whole width of the cube is the nearest nowhere in it.
    fn near(known: &[Seen], cube: [usize; 4], ways: usize) -> Box<[u8]> {
        let at = |share: [f32; 4]| {
            let value = |way: usize| if way < ways { (cube[way] as f32 + share[way]) * Self::SIDE as f32 } else { 255.0 };
            seen([0, 1, 2, 3].map(value))
        };
        let middle = at([0.5; 4]);
        let corners = (0..1 << ways).map(|corner| at([0, 1, 2, 3].map(|way| (corner >> way & 1) as f32)));
        let half = corners.map(|corner| off(&corner, &middle)).fold(0.0, f32::max).sqrt();
        let far: Vec<f32> = known.iter().map(|colour| off(colour, &middle).sqrt()).collect();
        let most = far.iter().copied().fold(f32::MAX, f32::min) + 2.0 * half;
        (0..=u8::MAX).zip(far).filter(|&(_, far)| far <= most).map(|(place, _)| place).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_is_not_apart_and_what_looks_worse_is_further() {
        const WIDE: usize = 101;
        let picture = |dot: &dyn Fn(usize, usize) -> [u8; 3]| -> Vec<[u8; 3]> {
            (0..WIDE * 77).map(|at| dot(at % WIDE, at / WIDE)).collect()
        };
        let lines = picture(&|x, _| if x % 4 < 2 { [40; 3] } else { [200; 3] });
        let far = |other: &[[u8; 3]]| apart(&lines, other, WIDE);
        assert_eq!(far(&lines), 0.0);
        let tinted = far(&picture(&|x, _| if x % 4 < 2 { [44, 40, 40] } else { [200, 200, 196] }));
        let washed_out = far(&picture(&|_, _| [120; 3]));
        assert!(0.0 < tinted && tinted * 10.0 < washed_out, "{tinted}, {washed_out}");
        assert!((0.3..1.0).contains(&washed_out), "{washed_out}");
    }

    #[test]
    fn few_colours_stay_as_they_are() {
        let bytes = [[0, 0, 0, 0], [250, 0, 0, 255], [0, 250, 0, 255], [0, 0, 250, 128]].concat();
        let (colours, places) = of(Dots { width: 2, height: 2, depth: 4, bytes: &bytes }, 256);
        assert_eq!(colours, [[0, 0, 0, 0], [0, 0, 250, 128], [250, 0, 0, 255], [0, 250, 0, 255]]);
        assert_eq!(places, [0, 2, 3, 1]);
    }

    /// Seen from a little way off, a slow change of colour is still one, though only eight colours are there.
    #[test]
    fn a_large_even_part_keeps_its_colour() {
        let mut dots = vec![[255, 255, 0]; 4000];
        dots.extend((0..1000_u32).map(|at| [250 + (at % 6) as u8, 255 - (at / 6 % 60) as u8, (at % 90) as u8]));
        let (colours, places) = of(Dots { width: 100, height: 50, depth: 3, bytes: dots.as_flattened() }, 8);
        assert!(places[..4000].iter().all(|&place| colours[usize::from(place)] == [255, 255, 0, 255]));
        let dot = |at: usize| Some(full(&dots[at]));
        let places = painted(&colours, (100, 50), dot);
        assert!(places[..4000].iter().all(|&place| colours[usize::from(place)] == [255, 255, 0, 255]));
    }

    #[test]
    fn the_nearest_is_found_wherever_it_is() {
        let some = |seed: u32| (0..300_u32).map(move |at| (at * 7919 + seed).wrapping_mul(2_654_435_761).to_be_bytes());
        for clear in [false, true] {
            let fit = |[red, green, blue, there]: Colour| [red, green, blue, if clear { there } else { 255 }];
            let colours: Vec<Colour> = some(1).take(200).map(fit).collect();
            let known: Vec<Seen> = colours.iter().map(|colour| seen(colour.map(f32::from))).collect();
            let mut near = Near::of(&colours);
            for colour in some(5).map(fit) {
                let colour = colour.map(f32::from);
                let far = |place: usize| off(&known[place], &seen(colour));
                assert_eq!(far(near.place(colour)), far(nearest(&known, &seen(colour))));
            }
        }
    }

    #[test]
    fn colours_between_them_are_mixed() {
        const SIDE: usize = 128;
        const PART: usize = 16;
        let bytes: Vec<u8> = (0..SIDE * SIDE).flat_map(|at| [(at % SIDE * 2) as u8, 90, (at / SIDE * 2) as u8]).collect();
        let dot = |at: usize| full(&bytes[at * 3..][..3]);
        let mut counts = Counts::default();
        (0..SIDE * SIDE).for_each(|at| counts.add(dot(at)));
        let colours = counts.best(8);
        assert_eq!(colours.len(), 8);
        let places = painted(&colours, (SIDE, SIDE), |at| Some(dot(at)));
        for (left, top) in [(24, 24), (56, 56), (88, 40), (40, 88)] {
            let mean = |value: &dyn Fn(usize) -> u8| {
                let part = (top..top + PART).flat_map(|y| (left..left + PART).map(move |x| y * SIDE + x));
                part.map(|at| f32::from(value(at))).sum::<f32>() / (PART * PART) as f32
            };
            for part in 0..3 {
                let wanted = mean(&|at| bytes[at * 3 + part]);
                let made = mean(&|at| colours[usize::from(places[at])][part]);
                assert!((wanted - made).abs() < 12.0, "{part} at {left}, {top}: {made}, not {wanted}");
            }
        }
    }
}
