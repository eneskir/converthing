//! Finds Data Matrix codes in a picture: two of their sides are whole dark lines that meet in a corner, and the others are
//! broken into dots.

use crate::reader::Grey;
use crate::vector::Point;

use super::super::find::{Bits, Look, Scene, Shades, View};
use super::super::told::Told;
use super::shape::{SIZES, Size};
use super::told::told;

/// Codes in the order of their places, from the top, with their ends in parts of the picture. Not thorough: only those that
/// are easy to find.
pub fn codes(picture: &Grey, is_thorough: bool) -> Vec<(Told, [Point; 4])> {
    /// Along the longer side.
    const SIZES: [usize; 4] = [450, 900, 1800, 3600];
    const LEAST: usize = 10;
    if picture.width.min(picture.height) < LEAST {
        return Vec::new();
    }
    let longest = picture.width.max(picture.height);
    let mut found: Vec<Found> = Vec::new();
    for (step, size) in SIZES.into_iter().enumerate() {
        let is_last = longest * 4 <= size * 5;
        if step == 3 && (!found.is_empty() || !is_thorough) {
            break;
        }
        // Dots of a code that are hardly larger than those of the picture need room between them.
        let scale = if is_last && longest * 2 <= size { 2.0 } else { (size as f64 / longest as f64).min(1.0) };
        let scene = Scene::new(picture, scale, false);
        let looks = [(8, 0.0, false), (24, 0.0, false), (12, 1.0, false), (12, 0.0, true), (24, 2.0, false)];
        for (number, (window, soft, is_light)) in looks.into_iter().enumerate() {
            if number < 2 || found.is_empty() && is_thorough {
                search(&scene, Look { window, soft, is_light }, &mut found);
            }
        }
        if is_last {
            break;
        }
    }
    found.sort_by(|one, other| one.middle.y.total_cmp(&other.middle.y));
    found.into_iter().map(|found| (found.told, found.ends)).collect()
}

struct Found {
    told: Told,
    /// In parts of the picture.
    middle: Point,
    reach: f64,
    /// Where it ends, with a little of the paper around it.
    ends: [Point; 4],
}

fn search(scene: &Scene, look: Look, found: &mut Vec<Found>) {
    let bits = scene.bits(look);
    let (wide, high) = (scene.width as f64, scene.height as f64);
    for hull in hulls(&bits) {
        let within = |found: &Found| {
            let is_near = |at: &Point| (at.x / wide - found.middle.x).hypot(at.y / high - found.middle.y) < found.reach;
            hull.iter().all(is_near)
        };
        if found.iter().any(within) {
            continue;
        }
        let Some((told, view)) = read(scene, &bits, &hull, look.is_light) else { continue };
        let ends = view.ends(0.0);
        let middle = Point {
            x: ends.iter().map(|end| end.x).sum::<f64>() / 4.0 / wide,
            y: ends.iter().map(|end| end.y).sum::<f64>() / 4.0 / high,
        };
        let reach = ends.iter().map(|end| (end.x / wide - middle.x).hypot(end.y / high - middle.y)).fold(0.0, f64::max) * 1.1;
        let ends = view.ends(1.0).map(|end| Point { x: end.x / wide, y: end.y / high });
        found.push(Found { told, middle, reach, ends });
    }
}

/// The outlines, without hollows, of all dark parts that are large enough for a code. They run around to the right.
fn hulls(bits: &Bits) -> Vec<Vec<Point>> {
    /// Of the smallest code, in dots of the picture.
    const LEAST: usize = 12;
    /// Of what is within the hull. More is a letter or a blot.
    const MOST_DARK: f64 = 0.88;
    let (width, height) = (bits.width, bits.height);
    let mut seen = vec![false; width * height];
    let mut hulls = Vec::new();
    let mut waiting = Vec::new();
    for first in 0..seen.len() {
        if seen[first] || !bits.dark[first] {
            continue;
        }
        seen[first] = true;
        waiting.push(first);
        let (mut left, mut right, mut bottom, mut count) = (width, 0, 0, 0);
        let mut edge = Vec::new();
        while let Some(at) = waiting.pop() {
            let (x, y) = (at % width, at / width);
            (left, right, bottom, count) = (left.min(x), right.max(x), bottom.max(y), count + 1);
            let is_dark = |x: usize, y: usize| x < width && y < height && bits.dark[y * width + x];
            if !(is_dark(x.wrapping_sub(1), y) && is_dark(x + 1, y) && is_dark(x, y.wrapping_sub(1)) && is_dark(x, y + 1)) {
                edge.push((x, y));
            }
            for y in y.saturating_sub(1)..(y + 2).min(height) {
                for x in x.saturating_sub(1)..(x + 2).min(width) {
                    let at = y * width + x;
                    if bits.dark[at] && !seen[at] {
                        seen[at] = true;
                        waiting.push(at);
                    }
                }
            }
        }
        let top = first / width;
        let (across, down) = (right + 1 - left.min(right), bottom + 1 - top);
        // Two whole lines alone are a tenth of the largest code, and a code is never all dark.
        let is_likely = across.min(down) >= LEAST / 2 && across.max(down) >= LEAST && count * 50 > across.max(down) * 40;
        if is_likely {
            let hull = hull(&edge);
            if (count as f64) < area(&hull) * MOST_DARK {
                hulls.push(hull);
            }
        }
    }
    hulls
}

/// The hull of dots, with their corners.
fn hull(dots: &[(usize, usize)]) -> Vec<Point> {
    let mut rows = std::collections::BTreeMap::new();
    for &(x, y) in dots {
        for y in [y, y + 1] {
            let (left, right) = rows.entry(y).or_insert((x, x + 1));
            (*left, *right) = ((*left).min(x), (*right).max(x + 1));
        }
    }
    let point = |x: usize, y: usize| Point { x: x as f64, y: y as f64 };
    let down = rows.iter().map(|(&y, &(_, right))| point(right, y));
    let up = rows.iter().rev().map(|(&y, &(left, _))| point(left, y));
    let side = |line: &mut dyn Iterator<Item = Point>| {
        let mut side: Vec<Point> = Vec::new();
        for next in line {
            while side.len() > 1 && turn(side[side.len() - 2], side[side.len() - 1], next) <= 0.0 {
                side.pop();
            }
            side.push(next);
        }
        side
    };
    let mut hull = side(&mut { down });
    hull.extend(side(&mut { up }));
    hull
}

fn area(hull: &[Point]) -> f64 {
    let Some((&first, rest)) = hull.split_first() else { return 0.0 };
    rest.windows(2).map(|pair| turn(first, pair[0], pair[1]).abs() / 2.0).sum()
}

/// Above zero if the way over these three places turns to the right.
fn turn(one: Point, other: Point, third: Point) -> f64 {
    (other.x - one.x) * (third.y - other.y) - (other.y - one.y) * (third.x - other.x)
}

fn far(one: Point, other: Point) -> f64 {
    (one.x - other.x).hypot(one.y - other.y)
}

fn between(one: Point, other: Point, part: f64) -> Point {
    Point { x: one.x + (other.x - one.x) * part, y: one.y + (other.y - one.y) * part }
}

/// The two ends that lie furthest apart, and on each side of them the place furthest away, in their order around the hull.
fn four(hull: &[Point]) -> Option<[Point; 4]> {
    let pairs = (0..hull.len()).flat_map(|one| (one + 1..hull.len()).map(move |other| (one, other)));
    let (one, other) = pairs.max_by(|a, b| far(hull[a.0], hull[a.1]).total_cmp(&far(hull[b.0], hull[b.1])))?;
    let (from, to) = (hull[one], hull[other]);
    let away = |at: &Point| turn(from, to, *at).abs();
    let furthest = |part: &mut dyn Iterator<Item = &Point>| part.max_by(|a, b| away(a).total_cmp(&away(b))).copied();
    let first = furthest(&mut hull[one + 1..other].iter()).unwrap_or(from);
    let last = furthest(&mut hull[other + 1..].iter().chain(&hull[..one])).unwrap_or(to);
    Some([from, first, to, last])
}

fn read(scene: &Scene, bits: &Bits, hull: &[Point], is_light: bool) -> Option<(Told, View)> {
    let ends = four(hull)?;
    // The corner where both lines meet, the end of the one that goes up and of the one that goes to the right.
    let mut corners: Vec<(f64, [Point; 3])> = (0..4)
        .map(|at| [ends[at], ends[(at + 1) % 4], ends[(at + 3) % 4]])
        .filter_map(|[corner, up, right]| {
            let (one, other) = (whole(bits, corner, up, right), whole(bits, corner, right, up));
            let area = turn(up, corner, right).abs();
            let is_wide = area > 0.2 * far(corner, up) * far(corner, right);
            (is_wide && one.min(other) > 0.8).then_some((one + other, [corner, up, right]))
        })
        .collect();
    corners.sort_by(|one, other| other.0.total_cmp(&one.0));
    corners.into_iter().take(2).find_map(|(_, [corner, up, right])| {
        let [corner, up, right] = sharpened(scene, [corner, up, right], is_light);
        // A code that is seen from behind has its sides the other way round. The lines around a square one look the same then.
        seen(scene, hull, [up, corner, right], is_light, false).or_else(|| seen(scene, hull, [right, corner, up], is_light, true))
    })
}

/// How much of a line right inside a side of a dark part is dark.
fn whole(bits: &Bits, from: Point, to: Point, third: Point) -> f64 {
    const PLACES: usize = 64;
    /// How far inside, in dots of the picture.
    const INSIDE: f64 = 1.2;
    let count = |more: f64| {
        let is_dark = |at: usize| {
            let along = between(from, to, (at as f64 + 0.5) / PLACES as f64);
            let place = between(
                along,
                Point { x: along.x + third.x - from.x, y: along.y + third.y - from.y },
                more / far(from, third).max(1.0),
            );
            bits.get(place.x.floor() as isize, place.y.floor() as isize)
        };
        (0..PLACES).filter(|&at| is_dark(at)).count() as f64 / PLACES as f64
    };
    count(INSIDE).max(count(INSIDE * 2.0))
}

/// Lays the two whole sides exactly where dark and light meet.
fn sharpened(scene: &Scene, three: [Point; 3], is_light: bool) -> [Point; 3] {
    const PLACES: usize = 48;
    let [corner, up, right] = three;
    // The line through most of the places where a side is crossed: a place on it, and its direction.
    let line = |from: Point, to: Point, inside: Point| -> Option<(Point, Point)> {
        let long = far(from, to);
        let mut out = Point { x: (to.y - from.y) / long, y: (from.x - to.x) / long };
        if out.x * (inside.x - from.x) + out.y * (inside.y - from.y) > 0.0 {
            out = Point { x: -out.x, y: -out.y };
        }
        let reach = (long / 20.0).clamp(1.5, 6.0);
        let steps = (reach * 4.0) as i32;
        let crossed = |at: usize| {
            let base = between(from, to, 0.06 + 0.88 * at as f64 / (PLACES - 1) as f64);
            let place =
                |step: i32| Point { x: base.x + out.x * f64::from(step) / 4.0, y: base.y + out.y * f64::from(step) / 4.0 };
            let light: Vec<f64> =
                (-steps..=steps).map(|step| scene.light(place(step)) * if is_light { -1.0 } else { 1.0 }).collect();
            let (least, most) = light.iter().fold((f64::MAX, f64::MIN), |(least, most), &at| (least.min(at), most.max(at)));
            let half = (least + most) / 2.0;
            let last = light.iter().rposition(|&at| at < half)?;
            let next = light.get(last + 1)?;
            let part = (half - light[last]) / (next - light[last]).max(1e-6);
            Some(place(0)).map(|_| {
                let step = (last as f64 + part - f64::from(steps)) / 4.0;
                Point { x: base.x + out.x * step, y: base.y + out.y * step }
            })
        };
        let mut places: Vec<Point> = (0..PLACES).filter_map(crossed).collect();
        let mut line = fitted(&places)?;
        for _ in 0..2 {
            let away = |place: &Point, (on, way): (Point, Point)| ((place.x - on.x) * way.y - (place.y - on.y) * way.x).abs();
            let mut aways: Vec<f64> = places.iter().map(|place| away(place, line)).collect();
            aways.sort_by(f64::total_cmp);
            let most = (aways.get(aways.len() / 2)? * 2.5).max(0.3);
            places.retain(|place| away(place, line) <= most);
            line = fitted(&places)?;
        }
        Some(line)
    };
    let sides = (line(corner, up, right), line(corner, right, up));
    let (Some(one), Some(other)) = sides else { return three };
    let Some(met) = crossing(one, other).filter(|met| far(*met, corner) < far(corner, up).min(far(corner, right)) * 0.15) else {
        return three;
    };
    // The ends of the lines are where the hull ends, only moved onto them.
    let onto = |place: Point, (on, way): (Point, Point)| {
        let along = (place.x - on.x) * way.x + (place.y - on.y) * way.y;
        Point { x: on.x + way.x * along, y: on.y + way.y * along }
    };
    [met, onto(up, one), onto(right, other)]
}

/// The line nearest to all places: their middle, and its direction.
fn fitted(places: &[Point]) -> Option<(Point, Point)> {
    if places.len() < 6 {
        return None;
    }
    let count = places.len() as f64;
    let middle =
        Point { x: places.iter().map(|at| at.x).sum::<f64>() / count, y: places.iter().map(|at| at.y).sum::<f64>() / count };
    let sum = |of: &dyn Fn(f64, f64) -> f64| places.iter().map(|at| of(at.x - middle.x, at.y - middle.y)).sum::<f64>();
    let (xx, yy, xy) = (sum(&|x, _| x * x), sum(&|_, y| y * y), sum(&|x, y| x * y));
    let angle = 0.5 * (2.0 * xy).atan2(xx - yy);
    Some((middle, Point { x: angle.cos(), y: angle.sin() }))
}

fn crossing((one, a): (Point, Point), (other, b): (Point, Point)) -> Option<Point> {
    let area = a.x * b.y - a.y * b.x;
    if area.abs() < 1e-6 {
        return None;
    }
    let along = ((other.x - one.x) * b.y - (other.y - one.y) * b.x) / area;
    Some(Point { x: one.x + a.x * along, y: one.y + a.y * along })
}

/// How a code of some size lies over the picture. The four ends run around it from the upper left one, against the clock.
#[derive(Clone, Copy)]
struct Guess {
    ends: [Point; 4],
    size: Size,
    likeness: f64,
}

impl Guess {
    fn view(ends: [Point; 4], size: Size) -> Option<View> {
        let (wide, high) = (size.wide as f64, size.high as f64);
        let places = [(0.0, 0.0), (0.0, high), (wide, high), (wide, 0.0)];
        let pairs: [_; 4] = std::array::from_fn(|at| (places[at], ends[at]));
        View::through(&pairs, wide)
    }

    /// Of how many dots of the picture one of the code is.
    fn dot(ends: [Point; 4], size: Size) -> f64 {
        (far(ends[0], ends[1]) / size.high as f64).min(far(ends[1], ends[2]) / size.wide as f64)
    }
}

/// Reads the code whose upper left, lower left and lower right end are known. `is_again` leaves square codes out, which are
/// read from both sides at once.
fn seen(scene: &Scene, hull: &[Point], three: [Point; 3], is_light: bool, is_again: bool) -> Option<(Told, View)> {
    /// So much of the lines around a code has to be there at first sight, and at last.
    const HINT: f64 = 0.35;
    const SURE: f64 = 0.55;
    const TRIED: usize = 5;
    /// So much shorter does a side become when a code is seen from aside.
    const ASIDE: f64 = 2.0;
    let [up, corner, right] = three;
    let last = Point { x: up.x + right.x - corner.x, y: up.y + right.y - corner.y };
    let mut lasts = vec![last];
    lasts.extend(far_end(hull, three).filter(|end| far(*end, last) < far(up, right) * 0.4));
    let mut guesses: Vec<Guess> = Vec::new();
    let long = far(corner, right) / far(corner, up).max(1e-6);
    let fits = |size: &Size| {
        let turned = long * size.high as f64 / size.wide as f64;
        !(is_again && size.wide == size.high) && (1.0 / ASIDE..=ASIDE).contains(&turned)
    };
    for size in SIZES.into_iter().filter(fits) {
        for &last in &lasts {
            let ends = [up, corner, right, last];
            let dot = Guess::dot(ends, size);
            if dot < 1.3 {
                continue;
            }
            let shades = scene.shades(dot, is_light);
            let lines = size.lines();
            let first = Guess { ends, size, likeness: likeness(&shades, ends, size, &lines) };
            // Seen from aside, the far end lies elsewhere.
            let moved = (-3..=3).flat_map(|x| (-3..=3).map(move |y| (x, y))).map(|(x, y)| {
                let (x, y) = (f64::from(x) * 0.03, f64::from(y) * 0.03);
                let last = Point {
                    x: last.x + (right.x - corner.x) * x + (up.x - corner.x) * y,
                    y: last.y + (right.y - corner.y) * x + (up.y - corner.y) * y,
                };
                let ends = [up, corner, right, last];
                Guess { ends, size, likeness: likeness(&shades, ends, size, &lines) }
            });
            let is_clear = first.likeness > SURE;
            guesses.push(if is_clear { first } else { moved.fold(first, better) });
        }
    }
    guesses.retain(|guess| guess.likeness > HINT);
    guesses.sort_by(|one, other| other.likeness.total_cmp(&one.likeness));
    guesses.into_iter().take(TRIED).find_map(|guess| {
        let shades = scene.shades(Guess::dot(guess.ends, guess.size), is_light);
        let guess = climbed(&shades, guess);
        if guess.likeness < SURE {
            return None;
        }
        let [up, corner, right, last] = guess.ends;
        let is_square = guess.size.wide == guess.size.high;
        let sides = [Some(guess.ends), is_square.then_some([right, corner, up, last])];
        sides.into_iter().flatten().find_map(|ends| {
            let view = Guess::view(ends, guess.size)?;
            let dots: Vec<f32> = (0..guess.size.high)
                .flat_map(|y| (0..guess.size.wide).map(move |x| (x, y)))
                .map(|(x, y)| shades.dark(view.place(x as f64 + 0.5, y as f64 + 0.5)) as f32)
                .collect();
            told(&dots, &guess.size).map(|told| (told, view))
        })
    })
}

fn better(one: Guess, other: Guess) -> Guess {
    if other.likeness > one.likeness { other } else { one }
}

/// Where the two broken sides would meet, by the straight parts of the hull that begin at the ends of the whole ones.
fn far_end(hull: &[Point], [up, corner, right]: [Point; 3]) -> Option<Point> {
    let long = far(up, corner).max(far(right, corner));
    // The hull touches such a side at two dots at least: the second one lies far from its end, and furthest out.
    let side = |from: Point, back: Point| {
        let away = |at: &&Point| far(**at, from) > long * 0.3 && far(**at, back) > long * 0.3 && far(**at, corner) > long * 0.5;
        let slope = |at: &Point| {
            let (x, y) = (at.x - from.x, at.y - from.y);
            let (left, down) = (from.x - corner.x, from.y - corner.y);
            (x * left + y * down) / x.hypot(y) / left.hypot(down)
        };
        let next = hull.iter().filter(away).max_by(|one, other| slope(one).total_cmp(&slope(other)))?;
        let length = far(from, *next);
        Some((from, Point { x: (next.x - from.x) / length, y: (next.y - from.y) / length }))
    };
    crossing(side(up, right)?, side(right, up)?)
}

/// How well the lines around a code are there: one if all are, and zero for anything.
fn likeness(shades: &Shades, ends: [Point; 4], size: Size, lines: &[(usize, usize, bool)]) -> f64 {
    let Some(view) = Guess::view(ends, size) else { return 0.0 };
    let (mut whole, mut broken, mut wholes, mut brokens) = (0.0, 0.0, 0.0_f64, 0.0_f64);
    for &(x, y, is_dark) in lines {
        let shade = shades.dark(view.place(x as f64 + 0.5, y as f64 + 0.5));
        // The sides with light dots tell where a code lies; whole ones look the same for each size.
        if x == 0 || y + 1 == size.high {
            (whole, wholes) = (whole + shade, wholes + 1.0);
        } else {
            (broken, brokens) = (broken + if is_dark { shade } else { -shade }, brokens + 1.0);
        }
    }
    (broken / brokens.max(1.0)).min(whole / wholes.max(1.0) + 0.2)
}

/// Moves the ends until nothing fits better.
fn climbed(shades: &Shades, mut best: Guess) -> Guess {
    let lines = best.size.lines();
    for part in [1.0, 0.5, 0.25, 0.12] {
        for _ in 0..6 {
            let before = best.likeness;
            // The far end first, of which least is known.
            for end in [3, 0, 2, 1] {
                let step = Guess::dot(best.ends, best.size) * part;
                for (x, y) in
                    [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0), (0.7, 0.7), (-0.7, 0.7), (0.7, -0.7), (-0.7, -0.7)]
                {
                    let mut ends = best.ends;
                    ends[end] = Point { x: ends[end].x + x * step, y: ends[end].y + y * step };
                    let likeness = likeness(shades, ends, best.size, &lines);
                    best = better(best, Guess { ends, size: best.size, likeness });
                }
            }
            if best.likeness <= before + 1e-4 {
                break;
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::super::write::of;
    use super::*;

    /// A code of dots of this size, turned by so many degrees, with light around it.
    fn picture(text: &str, dot: f64, degrees: f64, is_mirrored: bool) -> Grey {
        let code = of(text).unwrap();
        let side = (code.side as f64 * dot * 1.6) as usize + 20;
        let (sine, cosine) = degrees.to_radians().sin_cos();
        let middle = side as f64 / 2.0;
        let dark = |x: f64, y: f64| {
            let (x, y) = (x - middle, y - middle);
            let place = |at: f64| at / dot + code.side as f64 / 2.0;
            let (x, y) = (place(x * cosine + y * sine), place(y * cosine - x * sine));
            let x = if is_mirrored { code.side as f64 - x } else { x };
            let is_in = |at: f64| (0.0..code.side as f64).contains(&at);
            is_in(x) && is_in(y) && code.get(x as usize, y as usize)
        };
        let of = |at: usize| {
            let places = (0..16)
                .map(|part| ((at % side) as f64 + f64::from(part % 4) / 4.0, (at / side) as f64 + f64::from(part / 4) / 4.0));
            235 - places.filter(|&(x, y)| dark(x, y)).count() as u8 * 13
        };
        Grey { width: side, height: side, dots: (0..side * side).map(of).collect() }
    }

    #[test]
    fn a_code_is_found_however_it_lies() {
        let long = "https://example.com/list?of=things&and=more ".repeat(6);
        for text in ["12", "A1B2C3", "https://example.com/a", &long] {
            for (dot, degrees, is_mirrored) in
                [(4.0, 0.0, false), (5.0, 90.0, false), (6.3, 17.0, false), (5.5, 215.0, false), (6.0, 0.0, true)]
            {
                let found: Vec<String> =
                    codes(&picture(text, dot, degrees, is_mirrored), true).into_iter().map(|(told, _)| told.text).collect();
                assert_eq!(found, [text], "{dot} {degrees} {is_mirrored}");
            }
        }
        assert!(codes(&Grey { width: 300, height: 200, dots: vec![200; 60_000] }, true).is_empty());
    }
}
