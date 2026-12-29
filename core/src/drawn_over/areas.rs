//! Which colours a picture is made of, and which dot belongs to which. A dot on the border of two areas is a part of both, and
//! says how far each one reaches into it.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use crate::hands::fill;
use crate::media::{Colour, Counts};

/// What the picture is, as far as it matters here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    /// Even colours, as a program draws them.
    Clean,
    /// Even colours that were packed with losses.
    Packed,
    /// A photo, or what looks like one.
    Photo,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Dot {
    pub first: u8,
    pub second: u8,
    /// How much of the dot belongs to the second, of 255.
    pub share: u8,
}

impl Dot {
    fn of(only: usize) -> Self {
        Self { first: only as u8, second: only as u8, share: 0 }
    }

    pub fn main(self) -> u8 {
        if self.share > 127 { self.second } else { self.first }
    }
}

pub struct Areas {
    pub width: usize,
    pub height: usize,
    /// In the order in which they are painted. The first one is nothing at all.
    pub colours: Vec<Colour>,
    pub dots: Vec<Dot>,
    pub sort: Sort,
    /// Whether the picture has more colours than are here.
    pub is_joined: bool,
}

/// Red, green, blue as far as they are seen, and how much that is. A dot between two areas lies between them in here.
type Place = [f32; 4];

fn place([red, green, blue, there]: Colour) -> Place {
    let part = f32::from(there) / 255.0;
    [f32::from(red) * part, f32::from(green) * part, f32::from(blue) * part, f32::from(there)]
}

fn minus(one: &Place, other: &Place) -> Place {
    std::array::from_fn(|at| one[at] - other[at])
}

fn dot(one: &Place, other: &Place) -> f32 {
    one.iter().zip(other).map(|(one, other)| one * other).sum()
}

fn off(one: &Place, other: &Place) -> f32 {
    let way = minus(one, other);
    dot(&way, &way)
}

/// How far the place lies on the way from one to the other, and how far beside it, squared.
fn between(place: &Place, from: &Place, to: &Place) -> (f32, f32) {
    let (way, gone) = (minus(to, from), minus(place, from));
    let part = dot(&gone, &way) / dot(&way, &way).max(1e-6);
    let beside: Place = std::array::from_fn(|at| gone[at] - way[at] * part);
    (part, dot(&beside, &beside))
}

const MOST: usize = 64;
const NONE: u8 = u8::MAX;

/// `most` is how many colours are wanted at the most, if somebody says so.
pub fn of(width: usize, height: usize, bytes: &[u8], most: Option<usize>) -> Areas {
    let mut dots: Vec<Colour> = bytes.as_chunks::<4>().0.iter().map(|&dot| if dot[3] == 0 { [0; 4] } else { dot }).collect();
    let all = dots.len();
    /// Runs of colours without noise differ by less from dot to dot.
    const NEXT: u8 = 6;
    let count = |even: &[bool]| even.iter().filter(|even| **even).count();
    let mut even = evens(&dots, width, 0);
    let mut sort = Sort::Clean;
    if count(&even) * 2 < all || is_noisy(&dots, width) {
        const NOISE: u8 = 12;
        even = evens(&dots, width, NOISE);
        sort = if count(&even) * 10 < all * 7 { Sort::Photo } else { Sort::Packed };
    }
    let mut inside = insides(&even, width);
    let (mut colours, mut is_joined) = palette(&dots, width, &even, &inside, sort);
    if sort == Sort::Packed && count(&evens(&dots, width, NEXT)) * 2 < all && !steps(&dots, &inside, &colours).is_empty() {
        sort = Sort::Photo;
    }
    if sort == Sort::Photo {
        for _ in 0..2 {
            dots = calmed(&dots, width);
        }
        (colours, is_joined) = palette(&dots, width, &even, &inside, sort);
    }
    if is_joined && sort == Sort::Clean {
        // Many even colours: soft runs from one to another.
        sort = Sort::Packed;
        even = evens(&dots, width, NEXT);
        inside = insides(&even, width);
        (colours, is_joined) = palette(&dots, width, &even, &inside, sort);
    }
    let first = colours.len();
    if sort == Sort::Packed {
        const STEP: f32 = 9.0;
        for colour in steps(&dots, &inside, &colours) {
            if colours.len() < MOST && colours.iter().all(|known| off(&place(colour), &place(*known)) > STEP * STEP) {
                colours.push(colour);
                is_joined = true;
            }
        }
        if is_joined {
            let calm = calmed(&dots, width);
            (0..all).filter(|at| inside[*at]).for_each(|at| dots[at] = calm[at]);
        }
    }
    let runs = first..colours.len();
    let mut found = sorted(&dots, width, &even, (&colours, &runs), sort);
    if sort != Sort::Photo {
        // Thin lines have no even place that would tell their colour.
        const FEWEST: usize = 12;
        let mut loose = Counts::default();
        let mut many = 0;
        let is_loose = |dot: &Colour, found: &Dot| found.share == 0 && is_far(dot, colours[usize::from(found.first)], sort);
        let mut same: HashMap<Colour, usize> = HashMap::new();
        let evens = colours.clone();
        for (dot, _) in dots.iter().zip(&found).filter(|(dot, found)| is_loose(dot, found)) {
            many += 1;
            // A mixture is a colour of its own only when many dots have just this one.
            if sort == Sort::Packed && !is_apart(dot, &evens) {
                continue;
            }
            if is_mixed(dot, &evens) {
                *same.entry(*dot).or_default() += 1;
            } else {
                loose.add(*dot);
            }
        }
        if sort == Sort::Clean {
            const OFTEN: usize = 5;
            let mut same: Vec<_> = same.into_iter().filter(|(_, count)| *count > FEWEST && count * OFTEN > many).collect();
            same.sort_unstable_by_key(|&(colour, count)| (std::cmp::Reverse(count), colour));
            colours.extend(same.into_iter().map(|(colour, _)| colour).take(MOST - colours.len()));
        }
        const MORE: usize = 4;
        let mut has_new = colours.len() > evens.len();
        if many >= FEWEST {
            for colour in loose.best(MORE) {
                if colours.len() < MOST && colours.iter().all(|known| is_far(&colour, *known, Sort::Packed)) {
                    colours.push(colour);
                    has_new = true;
                }
            }
        }
        if has_new {
            found = sorted(&dots, width, &even, (&colours, &runs), sort);
        }
    }
    let fewest = match sort {
        Sort::Clean => 2,
        Sort::Packed => 4,
        Sort::Photo => (all / 30_000).max(12),
    };
    sweep(&mut found, width, fewest);
    if sort != Sort::Clean {
        colours = refined(&dots, &found, &colours);
    }
    if let Some(most) = most {
        fewer(&mut colours, &mut found, most.max(1));
        sweep(&mut found, width, fewest);
    }
    let (colours, dots) = in_order(&colours, found);
    Areas { width, height, colours, dots, sort, is_joined }
}

/// Whether most neighbours that differ at all differ by next to nothing.
fn is_noisy(dots: &[Colour], width: usize) -> bool {
    let (mut little, mut much) = (0_usize, 0_usize);
    for row in dots.chunks_exact(width) {
        for two in row.windows(2) {
            match two[0].iter().zip(&two[1]).map(|(one, other)| one.abs_diff(*other)).max() {
                Some(1..=5) => little += 1,
                Some(6..) => much += 1,
                _ => {}
            }
        }
    }
    little > much / 2
}

/// The steps of soft runs from one colour to another, where many places inside of even ones are none of the known colours.
fn steps(dots: &[Colour], inside: &[bool], colours: &[Colour]) -> Vec<Colour> {
    const FAR: f32 = 13.0;
    const PART: usize = 25;
    const STEPS: usize = 48;
    let known: Vec<Place> = colours.iter().map(|colour| place(*colour)).collect();
    let mut counts = Counts::default();
    let (mut all, mut far) = (0, 0);
    for (dot, _) in dots.iter().zip(inside).filter(|(_, inside)| **inside) {
        let here = place(*dot);
        all += 1;
        if off(&here, &known[nearest(&here, &known)]) > FAR * FAR {
            far += 1;
            counts.add(*dot);
        }
    }
    if far * PART > all { counts.best(STEPS) } else { Vec::new() }
}

/// Whether all dots around each one are even too.
fn insides(even: &[bool], width: usize) -> Vec<bool> {
    let height = even.len() / width;
    let mut inside = vec![false; even.len()];
    for y in 1..height.max(1) - 1 {
        for x in 1..width.max(1) - 1 {
            inside[y * width + x] = (y - 1..=y + 1).all(|y| even[y * width + x - 1..=y * width + x + 1].iter().all(|even| *even));
        }
    }
    inside
}

/// Takes the noise out of even places and leaves borders as they are: each dot becomes the mean of those around it that are like
/// it.
fn calmed(dots: &[Colour], width: usize) -> Vec<Colour> {
    const LIKE: i32 = 26;
    let height = dots.len() / width;
    let mut calm = vec![[0; 4]; dots.len()];
    fill(&mut calm, width, |y, row| {
        for (x, calm) in row.iter_mut().enumerate() {
            let own = dots[y * width + x].map(i32::from);
            let (mut sum, mut many) = ([0; 4], 0);
            for y in y.saturating_sub(2)..(y + 3).min(height) {
                for dot in &dots[y * width + x.saturating_sub(2)..y * width + (x + 3).min(width)] {
                    let dot = dot.map(i32::from);
                    if dot.iter().zip(&own).all(|(one, other)| (one - other).abs() <= LIKE) {
                        dot.iter().zip(&mut sum).for_each(|(value, sum)| *sum += value);
                        many += 1;
                    }
                }
            }
            *calm = sum.map(|sum| ((sum + many / 2) / many) as u8);
        }
    });
    calm
}

/// Whether each dot lies in a square of four that are the same.
fn evens(dots: &[Colour], width: usize, most: u8) -> Vec<bool> {
    let height = dots.len() / width;
    let near = |one: Colour, other: Colour| one.iter().zip(&other).all(|(one, other)| one.abs_diff(*other) <= most);
    let mut even = vec![false; dots.len()];
    if width < 2 || height < 2 {
        return even;
    }
    for y in 0..height - 1 {
        for x in 0..width - 1 {
            let at = y * width + x;
            let four = [at, at + 1, at + width, at + width + 1];
            if four[1..].iter().all(|&other| near(dots[at], dots[other])) {
                four.into_iter().for_each(|at| even[at] = true);
            }
        }
    }
    even
}

/// The colours, the first one for nothing at all, and whether there are more.
fn palette(dots: &[Colour], width: usize, even: &[bool], inside: &[bool], sort: Sort) -> (Vec<Colour>, bool) {
    let mut colours = vec![[0; 4]];
    let evens = dots.iter().zip(even).filter(|(_, even)| **even).map(|(dot, _)| *dot);
    if sort == Sort::Clean {
        let mut counts: HashMap<Colour, usize> = HashMap::new();
        evens.for_each(|dot| *counts.entry(dot).or_default() += 1);
        let mut counts: Vec<_> = counts.into_iter().collect();
        counts.sort_unstable_by_key(|&(colour, count)| (std::cmp::Reverse(count), colour));
        let placed = placed(dots, width);
        for (colour, _) in counts {
            if colours.iter().any(|known| !is_far(&colour, *known, sort))
                || !placed.contains(&colour) && is_mixed(&colour, &colours)
            {
                continue;
            }
            if colours.len() == MOST {
                return (colours, true);
            }
            colours.push(colour);
        }
        return (colours, false);
    }
    let mut counts = Counts::default();
    let most = if sort == Sort::Photo {
        dots.iter().for_each(|dot| counts.add(*dot));
        32
    } else {
        evens.for_each(|dot| counts.add(dot));
        24
    };
    let best: Vec<Colour> = counts.best(most).into_iter().filter(|colour| colour[3] > 0).collect();
    if sort == Sort::Photo {
        colours.extend(best);
        return (colours, true);
    }
    // How many dots each one has, and how many of these lie inside of an even place.
    let known: Vec<Place> = best.iter().map(|colour| place(*colour)).collect();
    let mut many = vec![(0_usize, 0_usize); best.len()];
    for (at, dot) in dots.iter().enumerate().filter(|(at, _)| even[*at]) {
        let count = &mut many[nearest(&place(*dot), &known)];
        *count = (count.0 + 1, count.1 + usize::from(inside[at]));
    }
    let mut order: Vec<usize> = (0..best.len()).collect();
    order.sort_by_key(|&at| std::cmp::Reverse(many[at].0));
    for at in order {
        const INSIDE: usize = 4;
        // Packing keeps less of colours than of light, which leaves dull seams.
        let is_border = many[at].1 * INSIDE < many[at].0 * 3 && is_mixed(&best[at], &colours);
        let is_seam = many[at].1 * INSIDE < many[at].0 && !is_apart(&best[at], &colours);
        if !is_border && !is_seam && colours.iter().all(|known| is_far(&best[at], *known, sort)) {
            colours.push(best[at]);
        }
    }
    (colours, false)
}

/// Whether the colour lies between two others, as that of a dot on a border does.
fn is_mixed(colour: &Colour, known: &[Colour]) -> bool {
    const BESIDE: f32 = 14.0;
    let here = place(*colour);
    let known: Vec<Place> = known.iter().map(|known| place(*known)).collect();
    known.iter().enumerate().any(|(at, one)| {
        known[at + 1..].iter().any(|other| {
            let (part, beside) = between(&here, one, other);
            (0.0..=1.0).contains(&part) && beside < BESIDE * BESIDE
        })
    })
}

/// The colours that fill a square of nine dots somewhere, or run along a line of one dot between twice the same.
fn placed(dots: &[Colour], width: usize) -> HashSet<Colour> {
    let height = dots.len() / width;
    let mut found = HashSet::new();
    let mut lines: HashMap<Colour, usize> = HashMap::new();
    if width < 3 || height < 3 {
        return found;
    }
    for y in 1..height - 1 {
        for x in 1..width - 1 {
            let at = y * width + x;
            let own = dots[at];
            let is_own = |other: usize| dots[other] == own;
            let is_along = |step: usize, across: usize| {
                let (one, other) = (dots[at - across], dots[at + across]);
                is_own(at - step)
                    && is_own(at + step)
                    && one == other
                    && one != own
                    && [one, other] == [dots[at - across + step], dots[at + across - step]]
            };
            let is_square = || {
                [at - width - 1, at - width, at - width + 1, at - 1, at + 1, at + width - 1, at + width, at + width + 1]
                    .into_iter()
                    .all(is_own)
            };
            if found.contains(&own) {
                continue;
            }
            if is_square() {
                found.insert(own);
            } else if is_along(1, width) || is_along(width, 1) {
                const LONG: usize = 8;
                let line = lines.entry(own).or_default();
                *line += 1;
                if *line >= LONG {
                    found.insert(own);
                }
            }
        }
    }
    found
}

/// Whether two colours are not just the same one with a fault.
fn is_far(one: &Colour, other: Colour, sort: Sort) -> bool {
    let most = if sort == Sort::Clean { 5.0 } else { 26.0 };
    off(&place(*one), &place(other)) > most * most
}

/// Whether nobody would take the colour for one of the others.
fn is_apart(colour: &Colour, known: &[Colour]) -> bool {
    const FAR: f32 = 95.0;
    known.iter().all(|known| off(&place(*colour), &place(*known)) > FAR * FAR)
}

fn nearest(place: &Place, known: &[Place]) -> usize {
    (0..known.len()).min_by(|&one, &other| off(place, &known[one]).total_cmp(&off(place, &known[other]))).unwrap_or(0)
}

/// A step of a soft run, one of `runs`, is only looked for beside where it is seen: any mixture is like one of them.
fn sorted(dots: &[Colour], width: usize, even: &[bool], (colours, runs): (&[Colour], &Range<usize>), sort: Sort) -> Vec<Dot> {
    let known: Vec<Place> = colours.iter().map(|colour| place(*colour)).collect();
    let mut near = vec![NONE; dots.len()];
    let is_photo = sort == Sort::Photo;
    fill(&mut near, width, |y, row| {
        let mut last = ([0; 4], 0);
        for (x, near) in row.iter_mut().enumerate() {
            let at = y * width + x;
            if is_photo || even[at] {
                if dots[at] != last.0 {
                    last = (dots[at], nearest(&place(dots[at]), &known));
                }
                *near = last.1 as u8;
            }
        }
    });
    let height = dots.len() / width;
    let around = |at: usize, reach: usize| {
        let (x, y) = (at % width, at / width);
        let (rows, columns) =
            (y.saturating_sub(reach)..(y + reach + 1).min(height), x.saturating_sub(reach)..(x + reach + 1).min(width));
        rows.flat_map(move |y| columns.clone().map(move |x| y * width + x))
    };
    let mut found = vec![Dot::default(); dots.len()];
    fill(&mut found, width, |y, row| {
        for (x, found) in row.iter_mut().enumerate() {
            let at = y * width + x;
            let here = place(dots[at]);
            if is_photo {
                *found = of_a_run(at, &here, &near, &known, around(at, 1));
                continue;
            }
            if near[at] != NONE {
                *found = Dot::of(usize::from(near[at]));
                continue;
            }
            let mut beside = [0_u8; 6];
            let mut many = 0;
            for near in around(at, 2).map(|at| near[at]).filter(|near| *near != NONE) {
                if many < beside.len() && !beside[..many].contains(&near) {
                    beside[many] = near;
                    many += 1;
                }
            }
            let beside = &beside[..many];
            let able = (0..known.len()).filter(|one| !runs.contains(one)).chain(beside.iter().map(|one| usize::from(*one)));
            let mut best = able
                .map(|one| (off(&here, &known[one]), Dot::of(one)))
                .fold((f32::MAX, Dot::default()), |best, one| if one.0 < best.0 { one } else { best });
            let exact = if sort == Sort::Clean { 5.0 } else { 18.0 };
            if best.0 > exact * exact {
                best = on_a_border(at, &here, beside, dots, (&known, runs), around(at, 1), best);
            }
            *found = best.1;
        }
    });
    found
}

/// A dot whose colour lies between those of two areas.
fn on_a_border(
    at: usize,
    here: &Place,
    beside: &[u8],
    dots: &[Colour],
    (known, runs): (&[Place], &Range<usize>),
    around: impl Iterator<Item = usize>,
    mut best: (f32, Dot),
) -> (f32, Dot) {
    const BESIDE: f32 = 45.0;
    let shared =
        |one: u8, other: u8, part: f32| Dot { first: one, second: other, share: (part.clamp(0.0, 1.0) * 255.0).round() as u8 };
    if let &[only] = beside {
        // A line so thin that no dot has all of its colour: the strongest one beside this tells which it is.
        let ground = &known[usize::from(only)];
        let strongest =
            around.chain([at]).map(|at| place(dots[at])).max_by(|one, other| off(one, ground).total_cmp(&off(other, ground)));
        let strongest = strongest.unwrap_or(*here);
        let mut reach = 0.0;
        for (other, line) in known.iter().enumerate().filter(|(other, _)| *other != usize::from(only) && !runs.contains(other)) {
            const OVER: f32 = 1.1;
            const FAINT: f32 = 0.12;
            let (whole, beside_whole) = between(&strongest, ground, line);
            let (part, beside) = between(here, ground, line);
            if (FAINT..=OVER).contains(&whole) && whole > reach && beside.max(beside_whole) < BESIDE * BESIDE && part > 0.0 {
                reach = whole;
                // Narrower than a dot: without this it would fall apart.
                const THIN: f32 = 0.66;
                best = (beside, shared(only, other as u8, part * (THIN / whole).max(1.0)));
            }
        }
        return best;
    }
    for (at, &one) in beside.iter().enumerate() {
        for &other in &beside[at + 1..] {
            let (part, beside) = between(here, &known[usize::from(one)], &known[usize::from(other)]);
            const OVER: f32 = 0.05;
            if beside < best.0.min(BESIDE * BESIDE) && (-OVER..=1.0 + OVER).contains(&part) {
                best = (beside, shared(one, other, part));
            }
        }
    }
    best
}

/// In a photo colours run into each other: how near the next one is tells where the border lies.
fn of_a_run(at: usize, here: &Place, near: &[u8], known: &[Place], around: impl Iterator<Item = usize>) -> Dot {
    let own = near[at];
    let mut most = Dot::of(usize::from(own));
    for other in around.map(|at| near[at]).filter(|other| *other != own) {
        const HALF: f32 = 0.49;
        let (part, _) = between(here, &known[usize::from(own)], &known[usize::from(other)]);
        let share = (part.clamp(0.0, HALF) * 255.0) as u8;
        if share > most.share {
            most = Dot { first: own, second: other, share };
        }
    }
    most
}

/// Gives what is too small to be meant to what lies around it.
fn sweep(dots: &mut [Dot], width: usize, fewest: usize) {
    let height = dots.len() / width;
    let mut seen = vec![false; dots.len()];
    let mut place = Vec::new();
    for start in 0..dots.len() {
        if seen[start] {
            continue;
        }
        let own = dots[start].main();
        let mut beside: HashMap<u8, usize> = HashMap::new();
        place.clear();
        place.push(start);
        seen[start] = true;
        let mut next = 0;
        while let Some(&at) = place.get(next) {
            next += 1;
            let (x, y) = (at % width, at / width);
            let sides = [
                (x > 0).then(|| at - 1),
                (x + 1 < width).then(|| at + 1),
                (y > 0).then(|| at - width),
                (y + 1 < height).then(|| at + width),
            ];
            for other in sides.into_iter().flatten() {
                if dots[other].main() != own {
                    if place.len() < fewest {
                        *beside.entry(dots[other].main()).or_default() += 1;
                    }
                } else if !seen[other] {
                    seen[other] = true;
                    place.push(other);
                }
            }
        }
        if place.len() < fewest
            && let Some((most, _)) = beside.into_iter().max_by_key(|&(colour, count)| (count, colour))
        {
            place.iter().for_each(|&at| dots[at] = Dot::of(usize::from(most)));
        }
    }
}

/// The mean of all dots that belong to one colour only.
fn refined(dots: &[Colour], found: &[Dot], colours: &[Colour]) -> Vec<Colour> {
    let mut sums = vec![[0_u64; 5]; colours.len()];
    for (dot, found) in dots.iter().zip(found).filter(|(_, found)| found.share == 0) {
        let sum = &mut sums[usize::from(found.first)];
        dot.iter().zip(sum.iter_mut()).for_each(|(value, sum)| *sum += u64::from(*value));
        sum[4] += 1;
    }
    let mean = |(sum, colour): (&[u64; 5], &Colour)| match sum[4] {
        0 => *colour,
        many => std::array::from_fn(|at| ((sum[at] + many / 2) / many) as u8),
    };
    let mut means: Vec<_> = sums.iter().zip(colours).map(mean).collect();
    means[0] = [0; 4];
    means
}

/// Joins the colours that are nearest to each other until no more than `most` are left, large areas later than small ones.
fn fewer(colours: &mut [Colour], dots: &mut [Dot], most: usize) {
    let mut counts = vec![0_usize; colours.len()];
    dots.iter().for_each(|dot| counts[usize::from(dot.main())] += 1);
    let mut left: Vec<usize> = (1..colours.len()).filter(|&at| counts[at] > 0).collect();
    let mut new: Vec<usize> = (0..colours.len()).collect();
    while left.len() > most {
        // Its root, for else a small thing in a colour of its own would go before two shades of the ground.
        let weight = |at: usize| (counts[at] as f32).sqrt();
        let price = |one: usize, other: usize| {
            let (a, b) = (weight(one), weight(other));
            a * b / (a + b) * off(&place(colours[one]), &place(colours[other]))
        };
        let pairs = left.iter().enumerate().flat_map(|(at, &one)| left[at + 1..].iter().map(move |&other| (one, other)));
        let Some((one, other)) = pairs.min_by(|a, b| price(a.0, a.1).total_cmp(&price(b.0, b.1))) else { break };
        let (stays, goes) = if counts[one] >= counts[other] { (one, other) } else { (other, one) };
        let (much, little) = (counts[stays], counts[goes]);
        // A colour that is nearly all of both stays just as it is.
        if little * 10 > much {
            let (kept, lost) = (colours[stays], colours[goes]);
            colours[stays] = std::array::from_fn(|at| {
                ((usize::from(kept[at]) * much + usize::from(lost[at]) * little) / (much + little)) as u8
            });
        }
        counts[stays] += little;
        left.retain(|&at| at != goes);
        new.iter_mut().filter(|to| **to == goes).for_each(|to| *to = stays);
    }
    for dot in dots {
        (dot.first, dot.second) = (new[usize::from(dot.first)] as u8, new[usize::from(dot.second)] as u8);
        if dot.first == dot.second {
            dot.share = 0;
        }
    }
}

/// The largest areas are painted first.
fn in_order(colours: &[Colour], mut dots: Vec<Dot>) -> (Vec<Colour>, Vec<Dot>) {
    let mut counts = vec![0_usize; colours.len()];
    dots.iter().for_each(|dot| counts[usize::from(dot.main())] += 1);
    let mut order: Vec<_> = (1..colours.len()).filter(|&at| counts[at] > 0).collect();
    order.sort_by_key(|&at| std::cmp::Reverse(counts[at]));
    order.insert(0, 0);
    let mut new = vec![NONE; colours.len()];
    order.iter().enumerate().for_each(|(to, &from)| new[from] = to as u8);
    for dot in &mut dots {
        let main = new[usize::from(dot.main())];
        *dot = Dot { first: new[usize::from(dot.first)], second: new[usize::from(dot.second)], share: dot.share };
        // A colour that has no dot of its own is not painted.
        if dot.first == NONE || dot.second == NONE {
            *dot = Dot { first: main, second: main, share: 0 };
        }
    }
    (order.into_iter().map(|at| colours[at]).collect(), dots)
}
