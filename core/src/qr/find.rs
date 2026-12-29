//! Finds QR codes in a picture: straight ones, and those of a photo that lie aslant, bent, in shadow or out of focus.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::reader::Grey;
use crate::vector::Point;

use super::clear::{self, clearer};
use super::shape::{self, Square};
use super::told::{self, Told};

/// Codes in the order of their places, from the top.
pub fn codes(picture: &Grey) -> Vec<Told> {
    /// Along the longer side. Small ones are fast and have less grain, large ones show small codes.
    const SIZES: [usize; 4] = [450, 900, 1800, 3600];
    let longest = picture.width.max(picture.height);
    if picture.width.min(picture.height) < 21 {
        return Vec::new();
    }
    let mut found: Vec<Found> = Vec::new();
    let tried = Rc::new(Cell::new(0));
    for (step, size) in SIZES.into_iter().enumerate() {
        // One that is hardly larger shows nothing more.
        let is_last = longest * 4 <= size * 5;
        // The largest one takes long, and only helps where nothing was found.
        if step == 3 && !found.is_empty() {
            break;
        }
        // Dots of a code that are hardly larger than those of the picture need room between them.
        let scale = if is_last && longest * 2 <= size { 2.0 } else { (size as f64 / longest as f64).min(1.0) };
        let scene = Scene { tried: Rc::clone(&tried), ..Scene::new(picture, scale, false) };
        let looks = [(8, 0.0, false), (24, 0.0, false), (8, 1.0, false), (24, 1.0, false), (12, 3.0, false), (8, 0.0, true)];
        for (number, (window, soft, is_light)) in looks.into_iter().enumerate() {
            if number < 2 || found.is_empty() {
                scene.search(Look { window, soft, is_light }, &mut found);
            }
        }
        // Squares of a code large enough to be in half a shadow are seen in the smaller pictures too.
        if found.is_empty() && step < 2 {
            scene.search_all(&scene, &mut found);
        }
        if found.is_empty() && step < 2 {
            // The dark side of a shadow and the light one are nearer to each other there.
            Scene { tried: Rc::clone(&tried), ..Scene::new(picture, scale, true) }.search_all(&scene, &mut found);
        }
        if is_last {
            break;
        }
    }
    found.sort_by(|one, other| one.middle.y.total_cmp(&other.middle.y));
    joined(found.into_iter().map(|found| found.told).collect())
}

/// Lays paper over the codes that are easy to find.
pub fn hide(picture: &mut Grey) {
    if picture.width.min(picture.height) < 21 {
        return;
    }
    let (width, height) = (picture.width as f64, picture.height as f64);
    let mut found = Vec::new();
    for size in [450.0, 900.0] {
        let scene = Scene::new(picture, (size / width.max(height)).min(1.0), false);
        for window in [8, 24] {
            scene.search(Look { window, soft: 0.0, is_light: false }, &mut found);
        }
    }
    let mut ends: Vec<_> = found.into_iter().map(|found| found.ends).collect();
    ends.extend(super::matrix::codes(picture, false).into_iter().map(|(_, ends)| ends));
    ends.into_iter().for_each(|ends| cover(picture, ends));
}

/// Lays paper over a code whose ends are told in parts of the picture.
pub fn cover(picture: &mut Grey, ends: [Point; 4]) {
    let (width, height) = (picture.width as f64, picture.height as f64);
    let ends = ends.map(|end| Point { x: end.x * width, y: end.y * height });
    let bound = |at: f64, most: usize| at.clamp(0.0, most as f64) as usize;
    let (left, right) = ends.iter().fold((width, 0.0_f64), |(least, most), end| (least.min(end.x), most.max(end.x)));
    let (top, bottom) = ends.iter().fold((height, 0.0_f64), |(least, most), end| (least.min(end.y), most.max(end.y)));
    // The ends lie on the light edge around the code.
    let paper =
        ends.iter().map(|end| picture.dots[bound(end.y, picture.height - 1) * picture.width + bound(end.x, picture.width - 1)]);
    let paper = paper.max().unwrap_or(255);
    for y in bound(top, picture.height)..bound(bottom + 1.0, picture.height) {
        for x in bound(left, picture.width)..bound(right + 1.0, picture.width) {
            let sides = (0..4).map(|at| {
                let (from, to) = (ends[at], ends[(at + 1) % 4]);
                (to.x - from.x) * (y as f64 + 0.5 - from.y) - (to.y - from.y) * (x as f64 + 0.5 - from.x)
            });
            let (least, most) = sides.fold((f64::MAX, f64::MIN), |(least, most), side| (least.min(side), most.max(side)));
            if least >= 0.0 || most <= 0.0 {
                picture.dots[y * picture.width + x] = paper;
            }
        }
    }
}

/// A text that lies in several codes is put together, if all of them are there.
pub fn joined(mut codes: Vec<Told>) -> Vec<Told> {
    let mut whole = Vec::new();
    while !codes.is_empty() {
        let first = codes.remove(0);
        let Some((_, count, sum)) = first.part else {
            whole.push(first);
            continue;
        };
        let (mut parts, others): (Vec<Told>, Vec<Told>) =
            codes.into_iter().partition(|told| told.part.is_some_and(|(_, other, of)| (other, of) == (count, sum)));
        codes = others;
        parts.push(first);
        parts.sort_by_key(|told| told.part);
        parts.dedup_by_key(|told| told.part);
        if parts.len() == usize::from(count) {
            whole.push(Told { text: parts.into_iter().map(|told| told.text).collect(), part: None });
        } else {
            whole.extend(parts);
        }
    }
    whole
}

/// How dark dots are told from light ones.
#[derive(Clone, Copy)]
pub struct Look {
    /// So many times what is around a dot goes into the picture.
    pub window: usize,
    /// How far the dots reach that count with each.
    pub soft: f64,
    /// Whether the code is lighter than its ground.
    pub is_light: bool,
}

struct Found {
    told: Told,
    /// In parts of the picture.
    middle: Point,
    reach: f64,
    /// Where it ends, with a little of the paper around it, one after the other around it.
    ends: [Point; 4],
}

/// How dark the dots of a picture are against what is around them, in squares that are filled once somebody looks there.
type Tiles = Rc<Vec<OnceCell<Vec<f32>>>>;

/// A picture with sums that say at once how light any field of it is.
pub struct Scene {
    pub width: usize,
    pub height: usize,
    dots: Vec<f32>,
    sums: Vec<f64>,
    squares: Vec<f64>,
    known: RefCell<HashMap<i32, Tiles>>,
    /// Where codes of a version were looked at for long, but could not be read.
    unread: RefCell<Vec<(Point, usize)>>,
    /// How many places of the whole picture looked like a code and were none.
    tried: Rc<Cell<usize>>,
}

/// One of the three large squares of a code.
#[derive(Clone, Copy, Debug)]
struct Corner {
    middle: Point,
    /// Of one dot of the code.
    size: f64,
    hits: usize,
    /// The corners of the square, one after the other around it.
    edges: Option<[Point; 4]>,
}

impl Corner {
    /// How large a dot is in the direction of a place. Rows of the picture that cross a square aslant are longer than it.
    fn size_to(&self, place: Point) -> f64 {
        let (x, y) = (place.x - self.middle.x, place.y - self.middle.y);
        let length = x.hypot(y).max(1.0);
        let (x, y) = (x / length, y / length);
        let across = |edges: [Point; 4]| {
            let (mut least, mut most) = (0.0_f64, 0.0_f64);
            for at in 0..4 {
                let (from, to) = (edges[at], edges[(at + 1) % 4]);
                let from = Point { x: from.x - self.middle.x, y: from.y - self.middle.y };
                let to = Point { x: to.x - self.middle.x, y: to.y - self.middle.y };
                let (one, other) = (x * from.y - y * from.x, x * to.y - y * to.x);
                if (one < 0.0) != (other < 0.0) {
                    let part = one / (one - other);
                    let along = (from.x + (to.x - from.x) * part) * x + (from.y + (to.y - from.y) * part) * y;
                    (least, most) = (least.min(along), most.max(along));
                }
            }
            (most - least) / 7.0
        };
        let straight = self.size * x.abs().max(y.abs());
        self.edges.map(across).filter(|size| (0.6..1.6).contains(&(size / straight))).unwrap_or(straight)
    }
}

impl Scene {
    /// With `is_even` light dots are brought nearer to each other, as the eye does.
    pub fn new(picture: &Grey, scale: f64, is_even: bool) -> Self {
        let side = |side: usize| ((side as f64 * scale).round() as usize).max(1);
        let (width, height) = (side(picture.width), side(picture.height));
        let at = |x: usize, y: usize| f64::from(picture.dots[y * picture.width + x]);
        let mut dots = Vec::with_capacity(width * height);
        let across = reaches(picture.width, width);
        for (top, parts) in reaches(picture.height, height) {
            for (left, columns) in &across {
                let mut sum = 0.0;
                for (row, high) in parts.iter().enumerate() {
                    for (column, wide) in columns.iter().enumerate() {
                        sum += at(left + column, top + row) * high * wide;
                    }
                }
                dots.push(if is_even { (sum * 255.0).sqrt() } else { sum } as f32);
            }
        }
        let row = width + 1;
        let (mut sums, mut squares) = (vec![0.0; row * (height + 1)], vec![0.0; row * (height + 1)]);
        for y in 0..height {
            let (mut sum, mut square) = (0.0, 0.0);
            for x in 0..width {
                let dot = f64::from(dots[y * width + x]);
                sum += dot;
                square += dot * dot;
                sums[(y + 1) * row + x + 1] = sums[y * row + x + 1] + sum;
                squares[(y + 1) * row + x + 1] = squares[y * row + x + 1] + square;
            }
        }
        Self { width, height, dots, sums, squares, known: RefCell::default(), unread: RefCell::default(), tried: Rc::default() }
    }

    /// How light it is on average around a place, and how much that changes there.
    fn around(&self, x: f64, y: f64, reach: f64) -> (f64, f64) {
        let bound = |at: f64, most: usize| at.clamp(0.0, most as f64) as usize;
        let (left, top) = (bound(x - reach, self.width - 1), bound(y - reach, self.height - 1));
        let (right, bottom) =
            (bound(x + reach + 1.0, self.width).max(left + 1), bound(y + reach + 1.0, self.height).max(top + 1));
        let row = self.width + 1;
        let of = |sums: &[f64]| {
            sums[bottom * row + right] - sums[top * row + right] - sums[bottom * row + left] + sums[top * row + left]
        };
        let count = ((right - left) * (bottom - top)) as f64;
        let mean = of(&self.sums) / count;
        (mean, (of(&self.squares) / count - mean * mean).max(0.0).sqrt())
    }

    /// How dark each dot is against what is near it, for a code with dots of about this size.
    pub fn shades(&self, size: f64, is_light: bool) -> Shades<'_> {
        // Sizes that differ little share theirs.
        let step = (size.max(1.0).log2() * 2.0).round();
        let count = self.width.div_ceil(TILE) * self.height.div_ceil(TILE);
        let empty = || Rc::new(vec![OnceCell::new(); count]);
        let tiles = Rc::clone(self.known.borrow_mut().entry(step as i32).or_insert_with(empty));
        Shades { scene: self, size: 2.0_f64.powf(step / 2.0), tiles, sign: if is_light { -1.0 } else { 1.0 } }
    }

    /// How light a dot is, together with those so near to it.
    fn soft(&self, x: usize, y: usize, reach: f64) -> f64 {
        if reach < 1.0 { f64::from(self.dots[y * self.width + x]) } else { self.around(x as f64, y as f64, reach.floor()).0 }
    }

    /// Dark dots against what is around them. With `is_light` the code is lighter than its ground.
    pub fn bits(&self, Look { window, soft, is_light }: Look) -> Bits {
        /// Paper has grain, and is no code.
        const LEAST: f64 = 6.0;
        let reach = (self.width.max(self.height) / window / 2).max(8) as f64;
        let mut dark = Vec::with_capacity(self.dots.len());
        for y in 0..self.height {
            for x in 0..self.width {
                let (mean, change) = self.around(x as f64, y as f64, reach);
                let below = mean - self.soft(x, y, soft);
                dark.push(change > LEAST && if is_light { below < 0.0 } else { below > 0.0 });
            }
        }
        Bits { width: self.width, height: self.height, dark }
    }

    fn search(&self, look: Look, found: &mut Vec<Found>) {
        self.search_with(self.bits(look).corners(), look.is_light, found);
    }

    /// Searches among the large squares that all looks together show, as a shadow hides others from each. The dots are read
    /// in `other`.
    fn search_all(&self, other: &Self, found: &mut Vec<Found>) {
        let mut all: Vec<Corner> = Vec::new();
        for (window, soft) in [(8, 1.0), (14, 0.0), (14, 1.0), (24, 1.0), (24, 2.0), (12, 3.0), (36, 1.0)] {
            for corner in self.bits(Look { window, soft, is_light: false }).corners() {
                match all.iter_mut().find(|known| far(known.middle, corner.middle) < known.size.max(corner.size) * 2.0) {
                    Some(known) if (known.edges.is_some(), known.hits) < (corner.edges.is_some(), corner.hits) => *known = corner,
                    Some(_) => {}
                    None => all.push(corner),
                }
            }
        }
        by_worth(&mut all);
        other.search_with(all, false, found);
    }

    fn search_with(&self, mut corners: Vec<Corner>, is_light: bool, found: &mut Vec<Found>) {
        const MOST: usize = 24;
        /// Grain and leaves look like codes everywhere, and each place takes long.
        const PATIENCE: usize = 1000;
        /// Those that fit best are enough, so that other ways to look have their turn too.
        const FIRST: usize = 100;
        corners.truncate(MOST);
        let mut threes = Vec::new();
        for one in 0..corners.len() {
            for other in 0..corners.len() {
                for third in other + 1..corners.len() {
                    if one != other && one != third {
                        threes.extend(
                            fit([corners[one], corners[other], corners[third]])
                                .map(|(fault, three)| (fault, [one, other, third], three)),
                        );
                    }
                }
            }
        }
        threes.sort_by(|one, other| one.0.total_cmp(&other.0));
        let sides = [self.width as f64, self.height as f64];
        let mut used = vec![false; corners.len()];
        for (_, places, three) in threes.into_iter().take(FIRST) {
            if places.iter().any(|&at| used[at]) {
                continue;
            }
            let middle = Point {
                x: f64::midpoint(three[1].middle.x, three[2].middle.x),
                y: f64::midpoint(three[1].middle.y, three[2].middle.y),
            };
            let reach = far(three[1].middle, three[2].middle) / 2.0;
            let place = Point { x: middle.x / sides[0], y: middle.y / sides[1] };
            let is_known = found.iter().any(|known| {
                let apart = Point { x: (known.middle.x - place.x) * sides[0], y: (known.middle.y - place.y) * sides[1] };
                apart.x.hypot(apart.y) < (known.reach * sides[0]).max(reach) * 0.5
            });
            if is_known {
                places.iter().for_each(|&at| used[at] = true);
                continue;
            }
            if self.tried.get() >= PATIENCE {
                return;
            }
            if let Some((told, view)) = self.read(&three, is_light) {
                places.iter().for_each(|&at| used[at] = true);
                let ends = view.ends(1.5).map(|end| Point { x: end.x / sides[0], y: end.y / sides[1] });
                found.push(Found { told, middle: place, reach: reach / sides[0], ends });
            } else {
                self.tried.set(self.tried.get() + 1);
            }
        }
    }

    /// Reads the code with these corners: the upper left one, the right one and the lower one.
    fn read(&self, three: &[Corner; 3], is_light: bool) -> Option<(Told, View)> {
        /// Anything less alike is no code.
        const LEAST: f64 = 0.25;
        /// Before it was moved to where it is most alike.
        const HOPE: f64 = 0.1;
        /// So much alike that it is worth a longer look.
        const SURE: f64 = 0.36;
        let [one, right, below] = three;
        // What lies between two squares, in dots as large as both have them in that direction, holds from any side.
        let size = |one: &Corner, other: &Corner| (one.size_to(other.middle) * other.size_to(one.middle)).sqrt();
        let (across, down) = (size(one, right), size(one, below));
        let sizes = (across * down).sqrt();
        let apart = f64::midpoint(far(one.middle, right.middle) / across, far(one.middle, below.middle) / down) + 7.0;
        let near = ((apart - 17.0) / 4.0).round().clamp(1.0, 40.0) as usize;
        let shades = self.shades(sizes, is_light);
        // The larger a code is, the less sure its size is.
        let slack = 1 + near / 6;
        let mut ways: Vec<(f64, usize, View)> = (near.saturating_sub(slack).max(1)..=(near + slack).min(40))
            .filter_map(|version| {
                let (like, view) = shades.begun(three, version, &marks(version))?;
                Some((like, version, view))
            })
            .collect();
        ways.retain(|(like, ..)| *like > HOPE);
        ways.sort_by(|one, other| other.0.total_cmp(&one.0));
        let mut tried = Vec::new();
        for (_, version, view) in ways.into_iter().take(3) {
            let mut version = version;
            // A code may correct what was thought of its size once.
            for _ in 0..2 {
                if tried.contains(&version) {
                    break;
                }
                tried.push(version);
                let marks = marks(version);
                let view = shades.begun(three, version, &marks).map_or(view, |(_, view)| view);
                let views = [shades.drawn_to_the_last(&view, version), Some(view)];
                let mut best = None;
                for view in views.into_iter().flatten() {
                    let (like, view) = shades.moved(view, &marks, sizes);
                    if like < LEAST {
                        continue;
                    }
                    let seen = shades.seen(&view, version);
                    let clearer = [0.0, 0.25, 0.6].into_iter().map(|part| told::told(&clearer(&seen, part)));
                    if let Some(told) = std::iter::once(told::told(&seen)).chain(clearer).flatten().next() {
                        return Some((told, view));
                    }
                    if like > SURE
                        && self.is_worth_long(&view, version, sizes)
                        && let Some(found) = self.read_unsharp(&shades, view, version, sizes)
                    {
                        return Some(found);
                    }
                    if best.as_ref().is_none_or(|(most, _)| like > *most) {
                        best = Some((like, seen));
                    }
                }
                match best.filter(|(_, seen)| seen.side > 41).and_then(|(_, seen)| told::version(&seen)) {
                    Some(own) => version = own,
                    None => break,
                }
            }
        }
        None
    }
}

impl Scene {
    /// Reads a code whose dots run into each other: by those that would look most like the picture. When most of them are
    /// known, all of them tell where the code lies.
    fn read_unsharp(&self, shades: &Shades, view: View, version: usize, size: f64) -> Option<(Told, View)> {
        let mut view = view;
        for _ in 0..2 {
            let guess = clearer(&shades.seen(&view, version), 0.25);
            let light = shades.sampled(&view, version, &|place| self.light(place));
            let mut dark = None;
            for blur in [0.4, 0.55, 0.7] {
                let seen = clear::likeliest(&light, &guess, version, clear::spread(blur));
                if let Some(told) = told::told(&seen) {
                    return Some((told, view));
                }
                dark = Some(seen);
            }
            let dark = dark?;
            let side = dark.side;
            let marks: Vec<Mark> =
                (0..side * side).map(|at| (at % side, at / side)).map(|(x, y)| (x, y, dark.get(x, y) > 0.0)).collect();
            view = shades.moved(view, &marks, size).1;
        }
        None
    }

    /// Every look finds the same squares again. A third try takes as long as the first and shows no more.
    fn is_worth_long(&self, view: &View, version: usize, size: f64) -> bool {
        const TRIES: usize = 2;
        let middle = view.place(view.side / 2.0, view.side / 2.0);
        let mut unread = self.unread.borrow_mut();
        let tries = unread.iter().filter(|(place, other)| *other == version && far(*place, middle) < size * 3.0).count();
        unread.push((middle, version));
        tries < TRIES
    }

    /// Also between the dots.
    pub fn light(&self, place: Point) -> f64 {
        between_dots(|x, y| self.dots[y * self.width + x], (self.width, self.height), place)
    }
}

/// The value at a place between four dots.
fn between_dots(dot: impl Fn(usize, usize) -> f32, (width, height): (usize, usize), place: Point) -> f64 {
    let inside = |at: f64, most: usize| (at - 0.5).clamp(0.0, most as f64 - 1.0);
    let (x, y) = (inside(place.x, width), inside(place.y, height));
    let (left, top) = (x as usize, y as usize);
    let (right, bottom) = ((left + 1).min(width - 1), (top + 1).min(height - 1));
    let (across, down) = (x - left as f64, y - top as f64);
    let dot = |x: usize, y: usize| f64::from(dot(x, y));
    let above = dot(left, top) * (1.0 - across) + dot(right, top) * across;
    let below = dot(left, bottom) * (1.0 - across) + dot(right, bottom) * across;
    above * (1.0 - down) + below * down
}

/// A dot of a code and whether it is dark.
type Mark = (usize, usize, bool);

/// What every code of this size has.
fn marks(version: usize) -> Vec<Mark> {
    let side = shape::side(version);
    let mut marks = Vec::new();
    for at in 8..side - 8 {
        marks.extend([(at, 6, at % 2 == 0), (6, at, at % 2 == 0)]);
    }
    for (left, top) in [(0, 0), (side - 7, 0), (0, side - 7)] {
        marks.push((left + 3, top + 3, true));
        for (reach, is_dark) in [(3, true), (2, false), (1, true)] {
            let (near, far) = (3 - reach, 3 + reach);
            for (x, y) in [(near, near), (3, near), (far, near), (far, 3), (far, far), (3, far), (near, far), (near, 3)] {
                marks.push((left + x, top + y, is_dark));
            }
        }
    }
    let places = shape::aligned(version);
    for &y in &places {
        for &x in places.iter().filter(|&&x| shape::has_square(version, x, y)) {
            marks.push((x, y, true));
            marks.extend([(0, 1), (2, 1), (1, 0), (1, 2)].map(|(across, down)| (x + across - 1, y + down - 1, false)));
        }
    }
    marks
}

/// A picture, each dot as dark as it is against what is near it, from -1 to 1.
pub struct Shades<'a> {
    scene: &'a Scene,
    /// Of a dot of the code.
    size: f64,
    tiles: Tiles,
    /// Below zero for a code that is lighter than its ground.
    sign: f64,
}

/// How wide and high a square of `Tiles` is.
const TILE: usize = 64;

impl Shades<'_> {
    /// Also between the dots.
    pub fn dark(&self, place: Point) -> f64 {
        let across = self.scene.width.div_ceil(TILE);
        let dot = |x: usize, y: usize| {
            let (column, row) = (x / TILE, y / TILE);
            self.tiles[row * across + column].get_or_init(|| self.tile(column, row))[y % TILE * TILE + x % TILE]
        };
        between_dots(dot, (self.scene.width, self.scene.height), place) * self.sign
    }

    fn tile(&self, column: usize, row: usize) -> Vec<f32> {
        let places = (0..TILE).flat_map(|y| (0..TILE).map(move |x| (column * TILE + x, row * TILE + y)));
        let dark = |(x, y): (usize, usize)| {
            if x >= self.scene.width || y >= self.scene.height {
                return 0.0;
            }
            let (mean, change) = self.scene.around(x as f64, y as f64, self.size * 5.0);
            // The grain of a photo goes when the dots near it count too.
            ((mean - self.scene.soft(x, y, self.size * 0.2)) / change.max(1.0)).clamp(-1.0, 1.0) as f32
        };
        places.map(dark).collect()
    }

    /// How much of what a code has there is in the picture, from -1 to 1.
    fn likeness(&self, view: &View, marks: &[Mark]) -> f64 {
        let dark = |&(x, y, is_dark): &Mark| {
            let dark = self.dark(view.place(x as f64 + 0.5, y as f64 + 0.5));
            if is_dark { dark } else { -dark }
        };
        marks.iter().map(dark).sum::<f64>() / marks.len() as f64
    }

    /// The view that these squares let one think of, or the one that is more alike when the far end lies elsewhere: the paper
    /// may lean away.
    fn begun(&self, three: &[Corner; 3], version: usize, marks: &[Mark]) -> Option<(f64, View)> {
        const LEANS: [f64; 7] = [-0.36, -0.24, -0.12, 0.0, 0.12, 0.24, 0.36];
        let side = shape::side(version);
        let leaned = LEANS.iter().flat_map(|&x| LEANS.map(|y| (x, y))).filter_map(|lean| View::flat(three, side, lean));
        let views = View::of(three, side).into_iter().chain(leaned);
        let mut best: Option<(f64, View)> = None;
        for view in views {
            let like = self.likeness(&view, marks);
            // The first one is the likeliest.
            if best.as_ref().is_none_or(|(most, _)| like > most + 0.02) {
                best = Some((like, view));
            }
        }
        Some(self.bent(best?.1, marks))
    }

    /// The view with the bend of the paper that makes it most alike.
    fn bent(&self, view: View, marks: &[Mark]) -> (f64, View) {
        const BENDS: [f64; 5] = [0.0, 0.8, -0.8, 1.6, -1.6];
        /// By so much has it to be more alike.
        const BENT: f64 = 0.01;
        let mut best = (self.likeness(&view, marks), view);
        for x in BENDS {
            for y in BENDS {
                let view = View { bend: (x, y), ..view };
                let like = self.likeness(&view, marks) - BENT;
                if like > best.0 {
                    best = (like, view);
                }
            }
        }
        best
    }

    /// The view that has the last small square, the one farthest from the large ones, where a square is seen.
    fn drawn_to_the_last(&self, view: &View, version: usize) -> Option<View> {
        const STEP: f64 = 0.5;
        /// So sure has it to be there.
        const LEAST: f64 = 0.45;
        if version < 2 {
            return None;
        }
        let side = shape::side(version) as f64;
        let place = side - 6.5;
        let reach = ((side / 8.0).max(3.0) / STEP) as i32;
        let mut best = (LEAST, None);
        for down in -reach..=reach {
            for across in -reach..=reach {
                let bend = (f64::from(across) * STEP, f64::from(down) * STEP);
                let like = self.squared(view, (place, place), bend) - 0.01 * bend.0.hypot(bend.1);
                if like > best.0 {
                    best = (like, Some(bend));
                }
            }
        }
        let bend = best.1?;
        let flat = View { bend: (0.0, 0.0), ..*view };
        let ends = [(0.0, 0.0), (side, 0.0), (0.0, side)].map(|(x, y)| ((x, y), flat.place(x, y)));
        let last = ((place, place), view.place(place + bend.0, place + bend.1));
        let pairs: Vec<_> = ends.into_iter().chain([last]).collect();
        Some(View { bend: view.bend, ..View::through(&pairs, side)? })
    }

    /// Moves the corners of a code and the bend of its paper by small steps, as long as it becomes more alike.
    fn moved(&self, view: View, marks: &[Mark], size: f64) -> (f64, View) {
        let side = view.side;
        let ends = [(0.0, 0.0), (side, 0.0), (side, side), (0.0, side)];
        let flat = View { bend: (0.0, 0.0), ..view };
        let begin = ends.map(|(x, y)| flat.place(x, y));
        // Where nothing tells how a sheet leans or bends, it lies flat.
        let worth = |view: &View, places: &[Point; 4]| {
            let moved: f64 = begin.iter().zip(places).map(|(from, to)| far(*from, *to) / size).sum();
            self.likeness(view, marks) - 0.003 * moved - 0.006 * view.bend.0.hypot(view.bend.1)
        };
        let mut places = begin;
        let mut best = (worth(&view, &places), view);
        let mut step = size * 2.0;
        while step > size * 0.06 {
            let mut is_better = false;
            // The corner that has no large square is the least sure one.
            for corner in [2, 1, 3, 0] {
                for (x, y) in [(step, 0.0), (-step, 0.0), (0.0, step), (0.0, -step)] {
                    let mut other = places;
                    other[corner].x += x;
                    other[corner].y += y;
                    let pairs: Vec<_> = ends.iter().copied().zip(other).collect();
                    let Some(view) = View::through(&pairs, side) else { continue };
                    let view = View { bend: best.1.bend, ..view };
                    let like = worth(&view, &other);
                    if like > best.0 {
                        best = (like, view);
                        places = other;
                        is_better = true;
                    }
                }
            }
            let part = step / size / 2.0;
            for (x, y) in [(part, 0.0), (-part, 0.0), (0.0, part), (0.0, -part)] {
                let bend = best.1.bend;
                let view = View { bend: (bend.0 + x, bend.1 + y), ..best.1 };
                let like = worth(&view, &places);
                if like > best.0 {
                    best = (like, view);
                    is_better = true;
                }
            }
            if !is_better {
                step /= 2.0;
            }
        }
        (self.likeness(&best.1, marks), best.1)
    }

    /// How dark each dot of the code is. Where the paper is bent, the small squares tell by how much.
    fn seen(&self, view: &View, version: usize) -> Square<f32> {
        self.sampled(view, version, &|place| self.dark(place))
    }

    /// What `value` says of each dot of the code.
    fn sampled(&self, view: &View, version: usize, value: &dyn Fn(Point) -> f64) -> Square<f32> {
        let side = shape::side(version);
        let places = shape::aligned(version);
        let mut bends = vec![vec![(0.0, 0.0); places.len()]; places.len()];
        for (row, &y) in places.iter().enumerate() {
            for (column, &x) in places.iter().enumerate().filter(|&(_, &x)| shape::has_square(version, x, y)) {
                // It bends little from one square to the next.
                let near = if column > 0 {
                    bends[row][column - 1]
                } else if row > 0 {
                    bends[row - 1][column]
                } else {
                    (0.0, 0.0)
                };
                bends[row][column] = self.bend(view, (x as f64 + 0.5, y as f64 + 0.5), near);
            }
        }
        let mut seen = Square::new(side, 0.0);
        for y in 0..side {
            for x in 0..side {
                let (middle, down) = (x as f64 + 0.5, y as f64 + 0.5);
                let bend = if version < 2 { (0.0, 0.0) } else { between(&places, &bends, middle, down) };
                let mut sum = 0.0;
                for (across, below, weight) in
                    [(0.0, 0.0, 2.0), (-0.22, 0.0, 1.0), (0.22, 0.0, 1.0), (0.0, -0.22, 1.0), (0.0, 0.22, 1.0)]
                {
                    sum += weight * value(view.place(middle + bend.0 + across, down + bend.1 + below));
                }
                seen.set(x, y, (sum / 6.0) as f32);
            }
        }
        seen
    }

    /// How much is like a small square that lies so far from where it should.
    fn squared(&self, view: &View, (x, y): (f64, f64), bend: (f64, f64)) -> f64 {
        let mut sum = 0.0;
        for down in -2..=2_i32 {
            for across in -2..=2_i32 {
                let place = view.place(x + bend.0 + f64::from(across), y + bend.1 + f64::from(down));
                let dark = self.dark(place);
                sum += if across.abs().max(down.abs()) == 1 { -dark * 2.0 } else { dark };
            }
        }
        sum / 33.0
    }

    /// How far a small square lies from where it should, in dots of the code.
    fn bend(&self, view: &View, middle: (f64, f64), near: (f64, f64)) -> (f64, f64) {
        const STEP: f64 = 0.25;
        const REACH: i32 = 7;
        let like = |bend: (f64, f64)| self.squared(view, middle, bend);
        let mut best = (like(near) + 0.02, near);
        for down in -REACH..=REACH {
            for across in -REACH..=REACH {
                let bend = (near.0 + f64::from(across) * STEP, near.1 + f64::from(down) * STEP);
                // The nearer one is the likelier one.
                let like = like(bend) - 0.01 * bend.0.hypot(bend.1);
                if like > best.0 {
                    best = (like, bend);
                }
            }
        }
        if best.0 > 0.35 { best.1 } else { near }
    }
}

/// For each new dot the first old one that it covers, and how much of the new one each covers.
fn reaches(before: usize, after: usize) -> Vec<(usize, Vec<f64>)> {
    let step = before as f64 / after as f64;
    let last = before as f64;
    (0..after)
        .map(|at| {
            if step < 1.0 {
                let place = ((at as f64 + 0.5) * step - 0.5).clamp(0.0, last - 1.0);
                let part = place.fract();
                return (place as usize, if part > 0.0 { vec![1.0 - part, part] } else { vec![1.0] });
            }
            let (from, to) = (at as f64 * step, ((at + 1) as f64 * step).min(last));
            let first = from as usize;
            let parts = first..(to.ceil() as usize).max(first + 1).min(before);
            let covered = parts.map(|dot| ((dot + 1) as f64).min(to) - (dot as f64).max(from));
            let covered: Vec<f64> = covered.collect();
            let sum: f64 = covered.iter().sum();
            (first, covered.into_iter().map(|part| part / sum).collect())
        })
        .collect()
}

/// The bend between the small squares around a place; beyond the last ones it stays as it is.
fn between(places: &[usize], bends: &[Vec<(f64, f64)>], x: f64, y: f64) -> (f64, f64) {
    let part = |at: f64| {
        let next = places.iter().position(|&place| place as f64 + 0.5 > at).unwrap_or(places.len() - 1).max(1);
        let (from, to) = (places[next - 1] as f64 + 0.5, places[next] as f64 + 0.5);
        (next, ((at - from) / (to - from)).clamp(0.0, 1.0))
    };
    let ((column, across), (row, down)) = (part(x), part(y));
    let mix =
        |one: (f64, f64), other: (f64, f64), part: f64| (one.0 + (other.0 - one.0) * part, one.1 + (other.1 - one.1) * part);
    let above = mix(bends[row - 1][column - 1], bends[row - 1][column], across);
    let below = mix(bends[row][column - 1], bends[row][column], across);
    mix(above, below, down)
}

fn far(one: Point, other: Point) -> f64 {
    (one.x - other.x).hypot(one.y - other.y)
}

/// Whether three squares may be those of one code: how little they are like it, and in their order.
fn fit([one, right, below]: [Corner; 3]) -> Option<(f64, [Corner; 3])> {
    let to = |other: Corner| Point { x: other.middle.x - one.middle.x, y: other.middle.y - one.middle.y };
    let (across, down) = (to(right), to(below));
    let (wide, high) = (across.x.hypot(across.y), down.x.hypot(down.y));
    let sizes = [one.size, right.size, below.size];
    let (least, most) = sizes.iter().fold((f64::MAX, 0.0_f64), |(least, most), &size| (least.min(size), most.max(size)));
    if most > least * 2.2 || wide < most * 8.5 || high < most * 8.5 || wide > high * 2.5 || high > wide * 2.5 {
        return None;
    }
    let slant = (across.x * down.x + across.y * down.y) / wide / high;
    if slant.abs() > 0.65 {
        return None;
    }
    let fault = slant.abs() + (wide / high).ln().abs() + (most / least).ln() + (wide + high) / most / 1000.0;
    let is_turned = across.x * down.y - across.y * down.x < 0.0;
    Some((fault, if is_turned { [one, below, right] } else { [one, right, below] }))
}

/// Where the dots of a code lie in the picture, seen from any side.
#[derive(Clone, Copy, Debug)]
pub struct View {
    parts: [f64; 8],
    side: f64,
    /// How far the middle of the paper is bent to the right and down, in dots of the code.
    bend: (f64, f64),
}

impl View {
    pub fn place(&self, x: f64, y: f64) -> Point {
        let [a, b, c, d, e, f, g, h] = self.parts;
        let arc = |at: f64| 4.0 * at / self.side * (1.0 - at / self.side);
        let (x, y) = (x + self.bend.0 * arc(y), y + self.bend.1 * arc(x));
        let deep = g * x + h * y + 1.0;
        Point { x: (a * x + b * y + c) / deep, y: (d * x + e * y + f) / deep }
    }

    /// The ends of the code, so many dots further out.
    pub fn ends(&self, more: f64) -> [Point; 4] {
        let last = self.side + more;
        [(-more, -more), (last, -more), (last, last), (-more, last)].map(|(x, y)| self.place(x, y))
    }

    fn of(three: &[Corner; 3], side: usize) -> Option<Self> {
        let far = side as f64 - 7.0;
        let lefts = [(0.0, 0.0), (far, 0.0), (0.0, far)];
        let to = |other: Corner| Point { x: other.middle.x - three[0].middle.x, y: other.middle.y - three[0].middle.y };
        let (across, down) = (to(three[1]), to(three[2]));
        let area = across.x * down.y - across.y * down.x;
        let mut pairs = Vec::new();
        for (corner, (left, top)) in three.iter().zip(lefts) {
            if let Some(edges) = corner.edges {
                for (x, y) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
                    // How far to the right and down each edge of the square lies.
                    let like = |edge: &Point| {
                        let (dx, dy) = (edge.x - corner.middle.x, edge.y - corner.middle.y);
                        let (right, below) = ((dx * down.y - dy * down.x) / area, (across.x * dy - across.y * dx) / area);
                        right * (2.0 * x - 1.0) + below * (2.0 * y - 1.0)
                    };
                    let edge = edges.iter().max_by(|one, other| like(one).total_cmp(&like(other)))?;
                    pairs.push(((left + 7.0 * x, top + 7.0 * y), *edge));
                }
            }
        }
        let is_likely = |view: &Self| far_enough(view.place(side as f64, side as f64), three);
        if pairs.len() == 12
            && let Some(view) = Self::through(&pairs, side as f64).filter(is_likely)
        {
            return Some(view);
        }
        Self::flat(three, side, (0.0, 0.0))
    }

    /// As if the paper lay flat, but for its far end, which lies by such parts of the code further to the right and down.
    fn flat(three: &[Corner; 3], side: usize, (right, below): (f64, f64)) -> Option<Self> {
        let far = side as f64 - 3.5;
        let [one, other, third] = three.map(|corner| corner.middle);
        let along = |from: f64, to: f64, last: f64| to + last - from + (to - from) * right + (last - from) * below;
        let end = Point { x: along(one.x, other.x, third.x), y: along(one.y, other.y, third.y) };
        let pairs = [((3.5, 3.5), one), ((far, 3.5), other), ((3.5, far), third), ((far, far), end)];
        Self::through(&pairs, side as f64)
    }

    /// The view that brings the first place of each pair nearest to the second one.
    pub fn through(pairs: &[((f64, f64), Point)], side: f64) -> Option<Self> {
        let mut sums = [[0.0_f64; 9]; 8];
        for &((x, y), to) in pairs {
            for (row, value) in [
                ([x, y, 1.0, 0.0, 0.0, 0.0, -x * to.x, -y * to.x], to.x),
                ([0.0, 0.0, 0.0, x, y, 1.0, -x * to.y, -y * to.y], to.y),
            ] {
                for (sums, one) in sums.iter_mut().zip(row) {
                    for (sum, other) in sums.iter_mut().zip(row.iter().chain([&value])) {
                        *sum += one * other;
                    }
                }
            }
        }
        for at in 0..8 {
            let most = (at..8).max_by(|&one, &other| sums[one][at].abs().total_cmp(&sums[other][at].abs()))?;
            sums.swap(at, most);
            let lead = sums[at];
            if lead[at].abs() < 1e-12 {
                return None;
            }
            for (_, sums) in sums.iter_mut().enumerate().filter(|(row, _)| *row != at) {
                let factor = sums[at] / lead[at];
                for (sum, lead) in sums.iter_mut().zip(lead) {
                    *sum -= factor * lead;
                }
            }
        }
        let parts: [f64; 8] = std::array::from_fn(|at| sums[at][8] / sums[at][at]);
        parts.iter().all(|part| part.is_finite()).then_some(Self { parts, side, bend: (0.0, 0.0) })
    }
}

/// Whether the fourth end of a code lies about where the others let it.
fn far_enough(end: Point, three: &[Corner; 3]) -> bool {
    let [one, right, below] = three.map(|corner| corner.middle);
    let flat = Point { x: right.x + below.x - one.x, y: right.y + below.y - one.y };
    far(end, flat) < far(right, below)
}

/// Whether each dot is dark.
pub struct Bits {
    pub width: usize,
    pub height: usize,
    pub dark: Vec<bool>,
}

impl Bits {
    pub fn get(&self, x: isize, y: isize) -> bool {
        let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y)) else { return false };
        x < self.width && y < self.height && self.dark[y * self.width + x]
    }

    /// All that look like the large squares of a code, those first that did so most often.
    fn corners(&self) -> Vec<Corner> {
        /// Far more than a code or a page of codes has.
        const MOST: usize = 1000;
        let mut heap = Heap::default();
        for y in 0..self.height {
            let row = &self.dark[y * self.width..][..self.width];
            let mut runs: Vec<(usize, usize)> = Vec::new();
            let mut from = 0;
            for run in row.chunk_by(|one, next| one == next) {
                runs.push((from, run.len()));
                from += run.len();
            }
            for some in runs.windows(5).filter(|some| row[some[0].0]) {
                let lengths: [f64; 5] = std::array::from_fn(|at| some[at].1 as f64);
                if !is_square(lengths) {
                    continue;
                }
                let x = some[2].0 as f64 + lengths[2] / 2.0;
                self.cross(x, y as f64 + 0.5, lengths.iter().sum::<f64>()).into_iter().for_each(|corner| heap.add(corner));
            }
        }
        let mut found = heap.corners;
        found.retain(|corner| corner.hits > 1);
        by_worth(&mut found);
        found.truncate(MOST);
        for corner in &mut found {
            corner.edges = self.edges(corner);
        }
        found
    }

    /// Looks down and across again from a place that looked like a middle.
    fn cross(&self, x: f64, y: f64, wide: f64) -> Option<Corner> {
        let (down, high) = self.along(x, y, (0, 1))?;
        if high > wide * 2.5 || wide > high * 2.5 {
            return None;
        }
        let (right, wide) = self.along(x, down, (1, 0))?;
        Some(Corner { middle: Point { x: right, y: down }, size: (wide + high) / 14.0, hits: 1, edges: None })
    }

    /// The middle of a square along a line, and its length there.
    fn along(&self, x: f64, y: f64, (right, down): (isize, isize)) -> Option<(f64, f64)> {
        let (x, y) = (x as isize, y as isize);
        let most = self.width.max(self.height) as isize;
        if !self.get(x, y) {
            return None;
        }
        let mut lengths = [0.0; 5];
        let mut ends = [0_isize; 2];
        for (end, way) in ends.iter_mut().zip([-1, 1]) {
            let mut step: isize = way;
            for ring in 0..3_isize {
                let start = step;
                while step.abs() < most
                    && self.get(x + right * step, y + down * step) == (ring != 1)
                    && self.is_in(x + right * step, y + down * step)
                {
                    step += way;
                }
                lengths[(2 + ring * way) as usize] += (step - start).abs() as f64;
                if ring == 0 {
                    *end = step;
                }
            }
        }
        lengths[2] += 1.0;
        let middle = (ends[0] + ends[1]) as f64 / 2.0;
        let from = if right == 1 { x } else { y };
        is_square(lengths).then(|| (from as f64 + 0.5 + middle, lengths.iter().sum()))
    }

    fn is_in(&self, x: isize, y: isize) -> bool {
        x >= 0 && y >= 0 && x < self.width as isize && y < self.height as isize
    }

    /// The corners of the dark ring around a middle.
    fn edges(&self, corner: &Corner) -> Option<[Point; 4]> {
        let (x, y) = (corner.middle.x as isize, corner.middle.y as isize);
        let most = (corner.size * 14.0) as isize;
        let mut from = x;
        for wanted in [true, false] {
            while self.get(from, y) == wanted {
                from -= 1;
                if x - from > most {
                    return None;
                }
            }
        }
        // All that hangs together with it.
        let mut ring = vec![(from, y)];
        let mut taken = HashSet::from([(from, y)]);
        let limit = (corner.size * corner.size * 24.0 * 2.5) as usize + 60;
        let mut at = 0;
        while let Some(&(x, y)) = ring.get(at) {
            at += 1;
            for next in [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)] {
                if self.get(next.0, next.1) && taken.insert(next) {
                    ring.push(next);
                }
            }
            if ring.len() > limit {
                return None;
            }
        }
        let ring: Vec<Point> = ring.into_iter().map(|(x, y)| Point { x: x as f64 + 0.5, y: y as f64 + 0.5 }).collect();
        let most = |worth: &dyn Fn(&Point) -> f64| ring.iter().copied().max_by(|one, other| worth(one).total_cmp(&worth(other)));
        let first = most(&|point| far(*point, corner.middle))?;
        let second = most(&|point| far(*point, first))?;
        let aside = |point: &Point| (second.x - first.x) * (point.y - first.y) - (second.y - first.y) * (point.x - first.x);
        let (third, fourth) = (most(&|point| aside(point))?, most(&|point| -aside(point))?);
        // To the outer edge of the last dot.
        let outward = |point: Point| {
            let length = far(point, corner.middle).max(1.0);
            let grown = (length + 0.6) / length;
            Point {
                x: corner.middle.x + (point.x - corner.middle.x) * grown,
                y: corner.middle.y + (point.y - corner.middle.y) * grown,
            }
        };
        Some([first, third, second, fourth].map(outward))
    }
}

/// Whether dark and light follow each other as across the middle of a large square: 1, 1, 3, 1, 1.
fn is_square(lengths: [f64; 5]) -> bool {
    let size = lengths.iter().sum::<f64>() / 7.0;
    let near = |length: f64, count: f64| (length - count * size).abs() < size * 0.55 * count.sqrt() + 0.8;
    size >= 1.0
        && lengths.iter().all(|&length| length > 0.0)
        && near(lengths[2], 3.0)
        && [0, 1, 3, 4].iter().all(|&at| near(lengths[at], 1.0))
}

/// Three rows for each dot go through the middle of a square, and grain makes many small ones.
fn by_worth(corners: &mut [Corner]) {
    let worth = |corner: &Corner| (corner.hits as f64 / corner.size).min(2.0) * corner.size.sqrt();
    corners.sort_by(|one, other| worth(other).total_cmp(&worth(one)));
}

/// Corners that were found, with a list of those in each field of the picture: grain makes thousands.
#[derive(Default)]
struct Heap {
    corners: Vec<Corner>,
    small: HashMap<(i32, i32), Vec<usize>>,
    large: Vec<usize>,
}

impl Heap {
    /// Small ones reach no further than into the next field.
    const FIELD: f64 = 16.0;

    fn add(&mut self, corner: Corner) {
        let is_same = |at: &usize| {
            let known = &self.corners[*at];
            far(known.middle, corner.middle) < known.size.max(corner.size) * 2.0
        };
        let is_small = corner.size * 2.0 < Self::FIELD;
        let (x, y) = ((corner.middle.x / Self::FIELD) as i32, (corner.middle.y / Self::FIELD) as i32);
        let near = if is_small {
            let fields = (y - 1..=y + 1).flat_map(|y| (x - 1..=x + 1).map(move |x| (x, y)));
            let small = fields.filter_map(|field| self.small.get(&field)).flatten();
            small.chain(&self.large).copied().filter(is_same).min()
        } else {
            (0..self.corners.len()).find(is_same)
        };
        if let Some(at) = near {
            return add(&mut self.corners[at], corner);
        }
        let at = self.corners.len();
        if is_small {
            self.small.entry((x, y)).or_default().push(at)
        } else {
            self.large.push(at)
        }
        self.corners.push(corner);
    }
}

fn add(known: &mut Corner, corner: Corner) {
    let hits = known.hits as f64;
    let mix = |one: f64, other: f64| (one * hits + other) / (hits + 1.0);
    known.middle = Point { x: mix(known.middle.x, corner.middle.x), y: mix(known.middle.y, corner.middle.y) };
    known.size = mix(known.size, corner.size);
    known.hits += 1;
}
