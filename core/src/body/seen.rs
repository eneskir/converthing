//! A picture of a body: from the front, the right and above, in soft light, on nothing.

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use super::{Body, Look, Numbers, Part, Skin, Triple, dot, key, light, minus, read, shown, unit, way_of};
use crate::document::Loss;
use crate::error::{Error, Result};
use crate::kind::Kind;
use crate::media;

/// Each dot is the mean of so many in each direction.
const FINE: usize = 2;
/// So many rows of the picture are drawn at once.
const BAND: usize = 32;
/// So much of the picture stays free at each side.
const EDGE: f64 = 0.04;

/// The body as a PNG, its longer side as given.
pub fn draw(path: &Path, kind: Kind, longest: usize) -> Result<(Vec<u8>, Vec<Loss>)> {
    let body = standing(path, kind)?;
    let (width, dots) = picture(&body, longest);
    const DOTS_AN_INCH: f64 = 300.0;
    Ok((media::png_of(width, 4, &dots, DOTS_AN_INCH).ok_or(Error::Broken)?, body.losses))
}

/// How wide and high a film is, and what draws each of its pictures in red, green and blue.
pub type Film<'a> = ((usize, usize), Box<dyn Fn(usize) -> Vec<u8> + Sync + 'a>);

/// So many pictures of a body while it turns once, on white.
pub fn turning(body: &Body, longest: usize, count: usize) -> Film<'_> {
    const LOOKS: usize = 36;
    let scene = Scene::of(body);
    let views = (0..LOOKS).map(|at| View::turned(at as f64 / LOOKS as f64));
    let areas: Vec<_> = views.map(|view| scene.area(&view)).collect();
    // The middle stays where it is, so that nothing jumps.
    let reach = |side: usize| areas.iter().flat_map(|(least, most)| [-least[side], most[side]]).fold(0.0, f64::max);
    let sides = [0, 1].map(reach);
    let (low, high) = areas
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), (least, most)| (low.min(least[1]), high.max(most[1])));
    let area = ([-sides[0], low], [sides[0], high]);
    let mut frame = Frame::of(area, longest);
    // Most films need an even number of dots each way.
    (frame.width, frame.height) = (frame.width / 2 * 2, frame.height / 2 * 2);
    let size = (frame.width, frame.height);
    let draw = move |at: usize| {
        let dots = scene.drawn(&View::turned(at as f64 / count as f64), &frame);
        let on_white = |dot: &[u8; 4], side: usize| {
            let there = u32::from(dot[3]);
            ((u32::from(dot[side]) * there + 255 * (255 - there) + 127) / 255) as u8
        };
        dots.as_chunks::<4>().0.iter().flat_map(|dot| [0, 1, 2].map(|side| on_white(dot, side))).collect()
    };
    (size, Box::new(draw))
}

/// A body from a file, standing as people who draw it see it.
pub fn standing(path: &Path, kind: Kind) -> Result<Body> {
    let mut body = read(path, kind)?;
    if matches!(kind, Kind::Glb | Kind::Gltf | Kind::Obj) {
        body.moved(|[x, y, z]| [x, -z, y]);
    }
    Ok(body)
}

/// A point as the picture has it: how far right and down, and one over its distance.
#[derive(Clone, Copy)]
struct Spot {
    x: f32,
    y: f32,
    near: f32,
}

/// Where the camera stands: what is right, up and towards it.
struct View([Triple; 3]);

impl View {
    fn usual() -> Self {
        Self::turned(0.0)
    }

    /// After this part of a whole turn, the side coming to the front that was at the right.
    fn turned(part: f64) -> Self {
        let (turn, rise) = (32_f64.to_radians() + part * std::f64::consts::TAU, 24_f64.to_radians());
        let near = [turn.sin() * rise.cos(), -turn.cos() * rise.cos(), rise.sin()];
        let right = unit(super::cross([0.0, 0.0, 1.0], near));
        Self([right, super::cross(near, right), near])
    }

    fn seen(&self, way: Triple) -> Triple {
        self.0.map(|axis| dot(axis, way))
    }
}

/// Faces that meet in a point, so that round bodies made of flat faces look round.
struct Round {
    /// The place of each point among those that differ.
    places: Vec<u32>,
    /// Where the faces of each place begin in the list.
    begins: Vec<u32>,
    faces: Vec<u32>,
}

impl Round {
    fn of(part: &Part) -> Option<Self> {
        /// Smaller faces than dots.
        const MOST: usize = 3_000_000;
        if !part.ways.is_empty() || part.faces.len() > MOST {
            return None;
        }
        let mut numbers = Numbers::new();
        let places: Vec<u32> = part.points.iter().map(|point| numbers.of(key(*point)).0).collect();
        let mut begins = vec![0; numbers.0.len() + 1];
        for corner in part.faces.iter().flatten() {
            begins[places[*corner as usize] as usize + 1] += 1;
        }
        (1..begins.len()).for_each(|at| begins[at] += begins[at - 1]);
        let mut next = begins.clone();
        let mut faces = vec![0; part.faces.len() * 3];
        for (at, face) in part.faces.iter().enumerate() {
            for corner in face {
                let place = &mut next[places[*corner as usize] as usize];
                faces[*place as usize] = at as u32;
                *place += 1;
            }
        }
        Some(Self { places, begins, faces })
    }

    /// Where the surface looks to at a corner: the mean of the faces that go on without an edge.
    fn way(&self, corner: u32, own: Triple, ways: &[[f32; 3]]) -> Triple {
        const EDGE: f64 = 0.8;
        let place = self.places[corner as usize] as usize;
        let mut sum = [0.0; 3];
        for face in &self.faces[self.begins[place] as usize..self.begins[place + 1] as usize] {
            let way = ways[*face as usize].map(f64::from);
            if dot(unit(way), own) > EDGE {
                (0..3).for_each(|side| sum[side] += way[side]);
            }
        }
        if sum == [0.0; 3] { own } else { unit(sum) }
    }
}

/// What is the same from wherever one looks.
struct Scene<'a> {
    body: &'a Body,
    skins: Vec<Option<Skin>>,
    /// Of each part: the way each face looks, as long as twice its area, and where it is round.
    shapes: Vec<(Vec<[f32; 3]>, Option<Round>)>,
    middle: Triple,
    reach: f64,
}

/// Where in the picture everything goes.
struct Frame {
    width: usize,
    height: usize,
    scale: f64,
    centre: [f64; 2],
}

impl Frame {
    /// Holds this area, the longer side as given.
    fn of((least, most): ([f64; 2], [f64; 2]), longest: usize) -> Self {
        let sides = [most[0] - least[0], most[1] - least[1]].map(|side| side.max(1e-9));
        let inner = longest as f64 * (1.0 - 2.0 * EDGE);
        let scale = inner / sides[0].max(sides[1]);
        // Even a needle gets a picture that can be looked at.
        let [width, height] =
            sides.map(|side| ((side * scale + longest as f64 * 2.0 * EDGE).round() as usize).clamp(longest / 4, longest));
        Self { width, height, scale, centre: [0, 1].map(|side| f64::midpoint(least[side], most[side])) }
    }
}

struct Seen<'a> {
    part: &'a Part,
    look: Look,
    skin: Option<&'a Skin>,
    spots: Vec<Spot>,
    /// Of each face, as long as twice its area.
    ways: &'a [[f32; 3]],
    round: Option<&'a Round>,
    is_clear: bool,
}

/// How wide it is, and its dots with how solid each is.
fn picture(body: &Body, longest: usize) -> (usize, Vec<u8>) {
    let (scene, view) = (Scene::of(body), View::usual());
    let frame = Frame::of(scene.area(&view), longest);
    (frame.width, scene.drawn(&view, &frame))
}

impl<'a> Scene<'a> {
    fn of(body: &'a Body) -> Self {
        let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for point in points(body) {
            (0..3).for_each(|side| (low[side], high[side]) = (low[side].min(point[side]), high[side].max(point[side])));
        }
        let shape = |part: &Part| {
            let ways = part.faces.iter().map(|face| way_of(part, face).map(|side| side as f32)).collect();
            (ways, Round::of(part))
        };
        Self {
            body,
            skins: body.pictures.iter().map(Skin::of).collect(),
            shapes: body.parts.iter().map(shape).collect(),
            middle: std::array::from_fn(|side| f64::midpoint(low[side], high[side])),
            reach: (dot(minus(high, low), minus(high, low)).sqrt() / 2.0).max(f64::MIN_POSITIVE),
        }
    }

    /// How far right and up a point is seen, and one over its distance.
    fn spot(&self, view: &View, point: Triple) -> [f64; 3] {
        // Far enough away that nothing looks bent, and near enough that it does not look like a plan.
        const FAR: f64 = 5.0;
        let [x, y, near] = view.seen(minus(point, self.middle)).map(|side| side / self.reach);
        [x / (FAR - near), y / (FAR - near), 1.0 / (FAR - near)]
    }

    /// From where to where it is seen.
    fn area(&self, view: &View) -> ([f64; 2], [f64; 2]) {
        let (mut least, mut most) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for point in points(self.body) {
            let place = self.spot(view, point);
            (0..2).for_each(|side| (least[side], most[side]) = (least[side].min(place[side]), most[side].max(place[side])));
        }
        (least, most)
    }

    /// Its dots with how solid each is.
    fn drawn(&self, view: &View, &Frame { width, height, scale, centre }: &Frame) -> Vec<u8> {
        let body = self.body;
        let fine = FINE as f64;
        let place = |point: Triple| {
            let [x, y, near] = self.spot(view, point);
            Spot {
                x: (((x - centre[0]) * scale + width as f64 / 2.0) * fine) as f32,
                y: ((height as f64 / 2.0 - (y - centre[1]) * scale) * fine) as f32,
                near: near as f32,
            }
        };
        let parts: Vec<Seen> = body
            .parts
            .iter()
            .zip(&self.shapes)
            .map(|(part, (ways, round))| {
                let mut look = body.look_of(part);
                if part.look.is_none() && !part.colours.is_empty() {
                    look.colour = [1.0; 4];
                }
                Seen {
                    skin: look.picture.and_then(|at| self.skins.get(at)?.as_ref()).filter(|_| !part.places.is_empty()),
                    spots: part.points.iter().map(|point| place(*point)).collect(),
                    ways,
                    round: round.as_ref(),
                    is_clear: look.colour[3] < 1.0 || part.colours.iter().any(|colour| colour[3] < 255),
                    look,
                    part,
                }
            })
            .collect();

        // The faces that each band of rows shows; what one can look through comes last, the farthest first.
        let bands = height.div_ceil(BAND);
        let mut of_bands: Vec<Vec<(u32, u32)>> = vec![Vec::new(); bands];
        let rows = |spots: [Spot; 3]| {
            let [a, b, c] = spots.map(|spot| spot.y);
            let (first, last) = (a.min(b).min(c), a.max(b).max(c));
            let band = |y: f32| (y.max(0.0) as usize / (BAND * FINE)).min(bands - 1);
            band(first)..=band(last)
        };
        let mut clear = Vec::new();
        for (at, seen) in parts.iter().enumerate() {
            for (number, face) in seen.part.faces.iter().enumerate() {
                let spots = face.map(|corner| seen.spots[corner as usize]);
                if seen.is_clear {
                    clear.push((spots[0].near + spots[1].near + spots[2].near, at as u32, number as u32));
                } else {
                    rows(spots).for_each(|band| of_bands[band].push((at as u32, number as u32)));
                }
            }
        }
        clear.sort_by(|one, other| one.0.total_cmp(&other.0));
        for (_, at, number) in clear {
            let seen = &parts[at as usize];
            let spots = seen.part.faces[number as usize].map(|corner| seen.spots[corner as usize]);
            rows(spots).for_each(|band| of_bands[band].push((at, number)));
        }

        let mut dots = vec![0; width * height * 4];
        let next = AtomicUsize::new(0);
        let rows: Vec<Mutex<&mut [u8]>> = dots.chunks_mut(width * BAND * 4).map(Mutex::new).collect();
        let hands = thread::available_parallelism().map_or(1, usize::from).min(rows.len());
        thread::scope(|scope| {
            for _ in 0..hands {
                scope.spawn(|| {
                    loop {
                        let band = next.fetch_add(1, Ordering::Relaxed);
                        let Some(Ok(mut rows)) = rows.get(band).map(Mutex::lock) else { break };
                        Band::drawn(&parts, &of_bands[band], view, band, width, &mut rows);
                    }
                });
            }
        });
        dots
    }
}

fn points(body: &Body) -> impl Iterator<Item = Triple> {
    body.parts.iter().flat_map(|part| part.faces.iter().flatten().map(|corner| part.points[*corner as usize]))
}

/// Some rows of the picture, in light, each colour as strong as it is solid.
struct Band {
    top: usize,
    width: usize,
    height: usize,
    near: Vec<f32>,
    light: Vec<[f32; 4]>,
}

impl Band {
    fn drawn(parts: &[Seen], faces: &[(u32, u32)], view: &View, band: usize, width: usize, rows: &mut [u8]) {
        let (wide, high) = (width * FINE, rows.len() / (width * 4) * FINE);
        let mut here = Self {
            top: band * BAND * FINE,
            width: wide,
            height: high,
            near: vec![0.0; wide * high],
            light: vec![[0.0; 4]; wide * high],
        };
        for &(at, number) in faces {
            here.face(&parts[at as usize], number as usize, view);
        }
        for (at, dot) in rows.chunks_exact_mut(4).enumerate() {
            let (x, y) = (at % width * FINE, at / width * FINE);
            let mut sum = [0.0; 4];
            for place in (0..FINE * FINE).map(|step| (y + step / FINE) * wide + x + step % FINE) {
                (0..4).for_each(|side| sum[side] += here.light[place][side]);
            }
            if sum[3] > 0.0 {
                let colour = [0, 1, 2].map(|side| super::byte(shown(sum[side] / sum[3])));
                dot[..3].copy_from_slice(&colour);
                dot[3] = super::byte(sum[3] / (FINE * FINE) as f32);
            }
        }
    }

    fn face(&mut self, seen: &Seen, number: usize, view: &View) {
        let corners = seen.part.faces[number];
        let [a, b, c] = corners.map(|corner| seen.spots[corner as usize]);
        let area = f64::from(b.x - a.x) * f64::from(c.y - a.y) - f64::from(c.x - a.x) * f64::from(b.y - a.y);
        if area == 0.0 {
            return;
        }
        let (top, right, low) = (self.top as f32, self.width as f32, (self.top + self.height) as f32);
        let edge = |least: f32, most: f32, from: f32, to: f32| {
            ((least.max(from) - 0.5).ceil().max(from) as usize, (most.min(to) - 0.5).floor())
        };
        let (left, last) = edge(a.x.min(b.x).min(c.x), a.x.max(b.x).max(c.x), 0.0, right);
        let (first, lowest) = edge(a.y.min(b.y).min(c.y), a.y.max(b.y).max(c.y), top, low);
        if last < left as f32 || lowest < first as f32 {
            return;
        }
        let own = unit(seen.ways[number].map(f64::from));
        let ways = corners.map(|corner| {
            let way = match (&seen.round, seen.part.ways.get(corner as usize)) {
                (_, Some(way)) if *way != [0.0; 3] => way.map(f64::from),
                (Some(round), _) => round.way(corner, own, seen.ways),
                _ => own,
            };
            view.seen(way).map(|side| side as f32)
        });
        let colours = corners.map(|corner| {
            let own =
                seen.part.colours.get(corner as usize).map_or([1.0; 4], |colour| colour.map(|part| f32::from(part) / 255.0));
            std::array::from_fn::<f32, 4, _>(|side| own[side] * seen.look.colour[side])
        });
        let turn = 1.0 / area;
        // How much of the first two corners is in a dot, and how that changes along a row.
        let part = |one: Spot, other: Spot, x: f64, y: f64| {
            (f64::from(other.x - one.x) * (y - f64::from(one.y)) - f64::from(other.y - one.y) * (x - f64::from(one.x))) * turn
        };
        for y in first..=lowest as usize {
            let down = y as f64 + 0.5;
            for x in left..=last as usize {
                let across = x as f64 + 0.5;
                let (of_a, of_b) = (part(b, c, across, down) as f32, part(c, a, across, down) as f32);
                let of_c = 1.0 - of_a - of_b;
                if of_a < 0.0 || of_b < 0.0 || of_c < 0.0 {
                    continue;
                }
                let near = of_a * a.near + of_b * b.near + of_c * c.near;
                let place = (y - self.top) * self.width + x;
                if near <= self.near[place] {
                    continue;
                }
                let parts = [of_a * a.near / near, of_b * b.near / near, of_c * c.near / near];
                let mix = |list: [f32; 3]| parts[0] * list[0] + parts[1] * list[1] + parts[2] * list[2];
                let way = [0, 1, 2].map(|side| mix([ways[0][side], ways[1][side], ways[2][side]]));
                let mut colour: [f32; 4] =
                    std::array::from_fn(|side| mix([colours[0][side], colours[1][side], colours[2][side]]));
                if let Some(skin) = seen.skin {
                    let places = corners.map(|corner| seen.part.places[corner as usize]);
                    let found = skin.at([0, 1].map(|side| mix([places[0][side], places[1][side], places[2][side]])));
                    (0..4).for_each(|side| colour[side] *= found[side]);
                }
                let solid = if seen.is_clear { colour[3].clamp(0.0, 1.0) } else { 1.0 };
                if solid <= 0.0 {
                    continue;
                }
                let lit = lit(way, [0, 1, 2].map(|side| light(colour[side])), &seen.look);
                let under = self.light[place];
                self.light[place] = std::array::from_fn(|side| {
                    let over = if side == 3 { solid } else { lit[side] * solid };
                    over + under[side] * (1.0 - solid)
                });
                if solid > 0.99 {
                    self.near[place] = near;
                }
            }
        }
    }
}

/// The light that comes back from a surface: from a lamp at the upper left, a weak one at the right, and all around.
fn lit(way: [f32; 3], colour: [f32; 3], look: &Look) -> [f32; 3] {
    const LAMP: [f32; 3] = [-0.42, 0.66, 0.62];
    const HELP: [f32; 3] = [0.83, 0.05, 0.55];
    /// Halfway between the lamp and the camera.
    const SHINE: [f32; 3] = [-0.233, 0.367, 0.9];
    let length = (way[0] * way[0] + way[1] * way[1] + way[2] * way[2]).sqrt().max(1e-6);
    // The back of a face is lit as its front is.
    let turn = if way[2] < 0.0 { -length } else { length };
    let way = way.map(|side| side / turn);
    let on = |lamp: [f32; 3]| (way[0] * lamp[0] + way[1] * lamp[1] + way[2] * lamp[2]).max(0.0);
    let around = 0.30 + 0.14 * way[1];
    let strength = around + 0.78 * on(LAMP) + 0.16 * on(HELP);
    let smooth = 1.0 - look.rough.clamp(0.0, 1.0);
    let shine = on(SHINE).powf(8.0 + 120.0 * smooth * smooth) * (0.05 + 0.35 * smooth);
    colour.map(|part| {
        let back = shine * (1.0 + (part - 1.0) * look.metal.clamp(0.0, 1.0));
        (part * strength + back).min(1.0)
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::cube;
    use super::*;

    #[test]
    fn a_box_shows_three_sides_and_a_clear_ground() {
        let body = Body { parts: vec![cube([1.0; 3])], ..Body::default() };
        let (width, dots) = picture(&body, 200);
        let height = dots.len() / 4 / width;
        assert!(width.max(height) == 200 && width.min(height) > 150);
        let at = |x: usize, y: usize| &dots[(y * width + x) * 4..][..4];
        assert_eq!(at(0, 0)[3], 0);
        let (top, left, right) = (at(width / 2, height / 5), at(width / 3, height * 3 / 5), at(width * 5 / 6, height * 3 / 5));
        assert!([top, left, right].iter().all(|dot| dot[3] == 255));
        assert!(top[0] != left[0] && left[0] != right[0] && top[0] > right[0], "{top:?} {left:?} {right:?}");
    }

    #[test]
    fn a_body_turns_once_and_stays_in_the_picture() {
        let body = Body { parts: vec![cube([4.0, 1.0, 1.0])], ..Body::default() };
        let ((width, height), draw) = turning(&body, 120, 8);
        assert!(width.max(height) == 120 && width % 2 == 0 && height % 2 == 0);
        let films: Vec<_> = (0..=8).map(&*draw).collect();
        assert!(films[0] == films[8] && films[0] != films[2]);
        for film in &films {
            let is_white = |at: usize| film[at * 3..][..3] == [255; 3];
            assert!((0..width).all(|x| is_white(x) && is_white((height - 1) * width + x)));
            assert!((0..height).all(|y| is_white(y * width) && is_white(y * width + width - 1)));
            assert!(!is_white(height / 2 * width + width / 2));
        }
    }

    #[test]
    fn what_is_in_front_hides_what_is_behind() {
        let mut far = cube([1.0; 3]);
        far.points.iter_mut().for_each(|point| point[1] += 3.0);
        far.colours = vec![[255, 0, 0, 255]; 8];
        let mut near = cube([1.0; 3]);
        near.colours = vec![[0, 0, 255, 255]; 8];
        for parts in [vec![far.clone(), near.clone()], vec![near.clone(), far.clone()]] {
            let (_, dots) = picture(&Body { parts, ..Body::default() }, 100);
            let count = |side: usize| {
                dots.as_chunks::<4>().0.iter().filter(|dot| dot[3] == 255 && dot[side] > 60 && dot[2 - side] < 20).count()
            };
            assert!(count(2) > count(0) && count(0) > 100, "{} {}", count(2), count(0));
        }
    }
}
