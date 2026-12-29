//! Bodies in three dimensions, for printers, for the screen and from scanners: STL, OBJ, PLY, GLB and 3MF, each into all others
//! and into a picture.

mod gltf;
mod obj;
mod ply;
mod seen;
mod stl;
mod threemf;

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use crate::document::Loss;
use crate::error::{Error, Result};
use crate::kind::Kind;
use crate::media::{self, Progress};
use crate::writing::Picture;

pub use gltf::is_scene;
pub use obj::is_one as is_obj;
pub use seen::draw;
pub use stl::is_one as is_stl;

type Triple = [f64; 3];

const COLOURS_LEFT: &str = "colours left out: this kind has none";
const PICTURES_LEFT: &str = "pictures on the surface left out: this kind keeps only the colours of points";
const MOVES: &str = "movement left out: the body stands as it does at rest";
const NO_PICTURE: &str = "picture of the surface not found";

/// Its colours run from 0 to 1 as a screen takes them.
#[derive(Clone, Debug, PartialEq)]
struct Look {
    name: String,
    colour: [f32; 4],
    /// Its place in the list of the body.
    picture: Option<usize>,
    metal: f32,
    rough: f32,
    has_two_sides: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self { name: String::new(), colour: PLAIN, picture: None, metal: 0.0, rough: 0.8, has_two_sides: false }
    }
}

/// What a body looks like of which nothing is told.
const PLAIN: [f32; 4] = [0.8, 0.8, 0.8, 1.0];

/// A surface of triangles. The lists beside `points` are empty or as long.
#[derive(Clone, Debug, Default)]
struct Part {
    name: String,
    points: Vec<Triple>,
    /// Where the surface looks to at each point.
    ways: Vec<[f32; 3]>,
    /// The place of each point on the picture, from its top left corner to 1 at the bottom right.
    places: Vec<[f32; 2]>,
    colours: Vec<[u8; 4]>,
    faces: Vec<[u32; 3]>,
    look: Option<usize>,
}

#[derive(Default)]
struct Body {
    name: String,
    parts: Vec<Part>,
    looks: Vec<Look>,
    pictures: Vec<Picture>,
    losses: Vec<Loss>,
}

impl Body {
    fn lose(&mut self, what: &str) {
        if !self.losses.iter().any(|loss| loss.what == what) {
            self.losses.push(Loss { layer: String::new(), what: what.to_owned() });
        }
    }

    fn look_of(&self, part: &Part) -> Look {
        part.look.and_then(|look| self.looks.get(look)).cloned().unwrap_or_default()
    }

    fn has_colours(&self) -> bool {
        self.parts.iter().any(|part| {
            let look = self.look_of(part);
            !part.colours.is_empty() || look.picture.is_some() || look.colour != PLAIN
        })
    }

    fn has_pictures(&self) -> bool {
        self.parts.iter().any(|part| !part.places.is_empty() && self.look_of(part).picture.is_some())
    }

    /// Adds a picture and tells its place, or finds that it is there already.
    fn add_picture(&mut self, picture: Picture) -> usize {
        let known = self.pictures.iter().position(|known| known.bytes == picture.bytes);
        known.unwrap_or_else(|| {
            self.pictures.push(picture);
            self.pictures.len() - 1
        })
    }

    /// Without what is no surface: faces of no size, points that are named and not there.
    fn cleaned(mut self) -> Result<Self> {
        for part in &mut self.parts {
            if !part.points.iter().flatten().all(|side| side.is_finite()) {
                return Err(Error::Damaged("a point lies nowhere".into()));
            }
            let points = &part.points;
            part.faces.retain(|face| {
                let [a, b, c] = face.map(|corner| points.get(corner as usize));
                a.is_some() && b.is_some() && c.is_some() && a != b && b != c && a != c
            });
        }
        self.parts.retain(|part| !part.faces.is_empty());
        if self.parts.is_empty() { Err(Error::Lacks("surface")) } else { Ok(self) }
    }

    /// Everything turned and made larger.
    fn moved(&mut self, by: impl Fn(Triple) -> Triple) {
        for part in &mut self.parts {
            part.points.iter_mut().for_each(|point| *point = by(*point));
            for way in &mut part.ways {
                *way = unit(by(way.map(f64::from))).map(|side| side as f32);
            }
        }
    }
}

/// Writes a film without losses of the body while it turns once, on white.
pub fn turn(path: &Path, kind: Kind, output: &Path, progress: Progress) -> Result<Vec<Loss>> {
    const LONGEST: usize = 1080;
    const SECONDS: usize = 8;
    const RATE: usize = 30;
    let body = seen::standing(path, kind)?;
    let (size, draw) = seen::turning(&body, LONGEST, SECONDS * RATE);
    media::film_of(size, RATE, SECONDS * RATE, &*draw, output, progress)?;
    drop(draw);
    Ok(body.losses)
}

pub fn is(kind: Kind) -> bool {
    matches!(kind, Kind::Stl | Kind::Obj | Kind::Ply | Kind::Glb | Kind::Gltf | Kind::ThreeMf)
}

pub fn can(from: Kind, to: Kind) -> bool {
    is(from) && is(to) && from != to && to != Kind::Gltf
}

fn read(path: &Path, kind: Kind) -> Result<Body> {
    let data = fs::read(path)?;
    let folder = path.parent().unwrap_or(Path::new(""));
    let mut body = match kind {
        Kind::Stl => stl::read(&data)?,
        Kind::Obj => obj::read(&data, folder)?,
        Kind::Ply => ply::read(&data, folder)?,
        Kind::Glb | Kind::Gltf => gltf::read(&data, folder)?,
        _ => threemf::read(data)?,
    };
    let is_cloud = body.parts.iter().all(|part| part.faces.is_empty()) && body.parts.iter().any(|part| !part.points.is_empty());
    if is_cloud {
        return Err(Error::Unsupported("clouds of points without a surface".into()));
    }
    if body.name.is_empty() {
        body.name = path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
    }
    body.cleaned()
}

/// A body on its way into another kind.
pub struct Opened {
    body: Body,
    to: Kind,
}

impl Opened {
    pub fn open(path: &Path, from: Kind, to: Kind) -> Result<Self> {
        const MILLIMETRES: f64 = 1000.0;
        let mut body = read(path, from)?;
        // A GLB stands on another side than what a printer builds, and counts metres.
        let is_print = |kind: Kind| matches!(kind, Kind::Stl | Kind::ThreeMf);
        match (from, to) {
            (Kind::Glb | Kind::Gltf, Kind::Ply) => body.moved(|[x, y, z]| [x, -z, y]),
            (Kind::Glb | Kind::Gltf, to) if is_print(to) => body.moved(|point| {
                let [x, y, z] = point.map(|side| side * MILLIMETRES);
                [x, -z, y]
            }),
            (Kind::Ply, Kind::Glb) => body.moved(|[x, y, z]| [x, z, -y]),
            (from, Kind::Glb) if is_print(from) => body.moved(|point| {
                let [x, y, z] = point.map(|side| side / MILLIMETRES);
                [x, z, -y]
            }),
            _ => {}
        }
        Ok(Self { body, to })
    }

    /// Whether one file cannot hold it: an OBJ names its looks and their pictures in others.
    pub fn is_folder(&self) -> bool {
        self.to == Kind::Obj && self.body.parts.iter().any(|part| part.look.is_some())
    }

    /// Writes the file `output`, or all that belongs together into the folder of that name.
    pub fn write(mut self, name: &str, output: &Path) -> Result<Vec<Loss>> {
        let is_folder = self.is_folder();
        let body = &mut self.body;
        match self.to {
            Kind::Stl => {
                if body.has_colours() {
                    body.lose(COLOURS_LEFT);
                }
                fs::write(output, stl::write(body))?;
            }
            Kind::Ply => {
                if body.has_pictures() {
                    body.lose(PICTURES_LEFT);
                }
                fs::write(output, ply::write(body))?;
            }
            Kind::Obj => obj::write(body, name, output, is_folder)?,
            Kind::Glb => fs::write(output, gltf::write(body)?)?,
            _ => threemf::write(body, output)?,
        }
        Ok(self.body.losses)
    }
}

fn minus(one: Triple, other: Triple) -> Triple {
    [one[0] - other[0], one[1] - other[1], one[2] - other[2]]
}

fn cross(one: Triple, other: Triple) -> Triple {
    [one[1] * other[2] - one[2] * other[1], one[2] * other[0] - one[0] * other[2], one[0] * other[1] - one[1] * other[0]]
}

fn dot(one: Triple, other: Triple) -> f64 {
    one[0] * other[0] + one[1] * other[1] + one[2] * other[2]
}

fn unit(way: Triple) -> Triple {
    let length = dot(way, way).sqrt();
    if length > 0.0 { way.map(|side| side / length) } else { [0.0, 0.0, 1.0] }
}

/// Where a triangle looks to, as long as twice its area.
fn way_of(part: &Part, face: &[u32; 3]) -> Triple {
    let [a, b, c] = face.map(|corner| part.points[corner as usize]);
    cross(minus(b, a), minus(c, a))
}

fn byte(part: f32) -> u8 {
    (part.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// From the numbers of light to those of a screen.
fn shown(light: f32) -> f32 {
    if light <= 0.003_130_8 { light * 12.92 } else { 1.055 * light.powf(1.0 / 2.4) - 0.055 }
}

fn light(shown: f32) -> f32 {
    if shown <= 0.040_45 { shown / 12.92 } else { ((shown + 0.055) / 1.055).powf(2.4) }
}

/// Gives each thing a number, the same one to equal things.
struct Numbers<T>(HashMap<T, u32>);

impl<T: std::hash::Hash + Eq> Numbers<T> {
    fn new() -> Self {
        Self(HashMap::new())
    }

    /// The number, and whether it is new.
    fn of(&mut self, thing: T) -> (u32, bool) {
        let next = self.0.len() as u32;
        let number = *self.0.entry(thing).or_insert(next);
        (number, number == next)
    }
}

fn key(point: Triple) -> [u64; 3] {
    // Both zeros are one.
    point.map(|side| (side + 0.0).to_bits())
}

/// A picture of a kind that few programs take on a surface.
fn as_png(picture: &Picture) -> Option<Picture> {
    let (width, _, dots) = media::colours_of(&picture.bytes, picture.kind, u32::MAX).ok()?;
    Picture::of(media::png_of(width, 4, &dots, 72.0)?)
}

/// The triangles of a flat face with any number of corners, also of one with a bay.
fn triangles(corners: &[Triple]) -> Vec<[usize; 3]> {
    const MOST: usize = 3000;
    let count = corners.len();
    let fan = || (1..count.saturating_sub(1)).map(|at| [0, at, at + 1]).collect();
    if !(4..=MOST).contains(&count) {
        return fan();
    }
    // Where all of it looks to.
    let mut way = [0.0; 3];
    for at in 0..count {
        let (a, b) = (corners[at], corners[(at + 1) % count]);
        way[0] += (a[1] - b[1]) * (a[2] + b[2]);
        way[1] += (a[2] - b[2]) * (a[0] + b[0]);
        way[2] += (a[0] - b[0]) * (a[1] + b[1]);
    }
    let turn = |a: usize, b: usize, c: usize| dot(cross(minus(corners[b], corners[a]), minus(corners[c], corners[b])), way);
    if (0..count).all(|at| turn(at, (at + 1) % count, (at + 2) % count) >= 0.0) {
        return fan();
    }
    let mut left: Vec<usize> = (0..count).collect();
    let mut made = Vec::with_capacity(count - 2);
    while left.len() > 3 {
        let here = left.len();
        let three = |at: usize| [left[(at + here - 1) % here], left[at], left[(at + 1) % here]];
        let ear = (0..here).find(|&at| {
            let [a, b, c] = three(at);
            let is_out = |other: usize| turn(a, b, other) < 0.0 || turn(b, c, other) < 0.0 || turn(c, a, other) < 0.0;
            turn(a, b, c) > 0.0 && left.iter().filter(|other| ![a, b, c].contains(other)).all(|&other| is_out(other))
        });
        let at = ear.unwrap_or(0);
        made.push(three(at));
        left.remove(at);
    }
    made.push([left[0], left[1], left[2]]);
    made
}

/// The dots of a picture of a surface: red, green, blue, and how solid it is.
struct Skin {
    width: usize,
    height: usize,
    dots: Vec<u8>,
}

impl Skin {
    fn of(picture: &Picture) -> Option<Self> {
        const LONGEST: u32 = 2048;
        let (width, height, dots) = media::colours_of(&picture.bytes, picture.kind, LONGEST).ok()?;
        Some(Self { width, height, dots })
    }

    /// Between the four dots around a place. Past an edge the picture begins again.
    fn at(&self, [across, down]: [f32; 2]) -> [f32; 4] {
        let turn = |place: f32, side: usize| (place - place.floor()) * side as f32 - 0.5;
        let (x, y) = (turn(across, self.width), turn(down, self.height));
        let (right, low) = (x - x.floor(), y - y.floor());
        let steps =
            [(0, 0, (1.0 - right) * (1.0 - low)), (1, 0, right * (1.0 - low)), (0, 1, (1.0 - right) * low), (1, 1, right * low)];
        let mut sum = [0.0; 4];
        for (step, fall, part) in steps {
            let column = (x.floor() as i64 + step).rem_euclid(self.width as i64) as usize;
            let row = (y.floor() as i64 + fall).rem_euclid(self.height as i64) as usize;
            let dot = &self.dots[(row * self.width + column) * 4..][..4];
            (0..4).for_each(|at| sum[at] += f32::from(dot[at]) / 255.0 * part);
        }
        sum
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box from 0 to the given sides.
    pub fn cube(sides: Triple) -> Part {
        let side = |at: usize, axis: usize| if at >> axis & 1 == 1 { sides[axis] } else { 0.0 };
        #[rustfmt::skip]
        let faces = vec![
            [0, 2, 1], [1, 2, 3], [4, 5, 6], [5, 7, 6], [0, 1, 4], [1, 5, 4],
            [2, 6, 3], [3, 6, 7], [0, 4, 2], [2, 4, 6], [1, 3, 5], [3, 7, 5],
        ];
        Part {
            name: "box".into(),
            points: (0..8).map(|at| [side(at, 0), side(at, 1), side(at, 2)]).collect(),
            faces,
            ..Part::default()
        }
    }

    pub fn volume(part: &Part) -> f64 {
        let of = |face: &[u32; 3]| {
            let [a, b, c] = face.map(|corner| part.points[corner as usize]);
            dot(a, cross(b, c)) / 6.0
        };
        part.faces.iter().map(of).sum()
    }

    #[test]
    fn a_box_looks_outwards() {
        assert!((volume(&cube([1.0, 2.0, 3.0])) - 6.0).abs() < 1e-12);
    }

    #[test]
    fn a_face_with_a_bay_is_filled_without_covering_the_bay() {
        let corners = [[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [4.0, 4.0, 0.0], [2.0, 1.0, 0.0], [0.0, 4.0, 0.0]];
        for turn in 0..corners.len() {
            let mut corners = corners.to_vec();
            corners.rotate_left(turn);
            let area: f64 = triangles(&corners)
                .iter()
                .map(|&[a, b, c]| cross(minus(corners[b], corners[a]), minus(corners[c], corners[a]))[2] / 2.0)
                .inspect(|area| assert!(*area > 0.0))
                .sum();
            assert!((area - 10.0).abs() < 1e-9, "{area}");
        }
    }

    #[test]
    fn every_kind_keeps_the_form() {
        let mut body = Body { name: "a".into(), parts: vec![cube([10.0, 20.0, 30.0])], ..Body::default() };
        body.looks.push(Look { name: "red".into(), colour: [1.0, 0.0, 0.0, 1.0], ..Look::default() });
        body.parts[0].look = Some(0);
        let folder = Path::new("");
        for read in [
            stl::read(&stl::write(&body)).unwrap(),
            ply::read(&ply::write(&body), folder).unwrap(),
            gltf::read(&gltf::write(&body).unwrap(), folder).unwrap(),
            obj::read(obj::text(&body, None).as_bytes(), folder).unwrap(),
        ] {
            let read = read.cleaned().unwrap();
            assert_eq!(read.parts.len(), 1);
            assert_eq!(read.parts[0].faces.len(), 12);
            assert!((volume(&read.parts[0]) - 6000.0).abs() < 1e-3);
        }
    }
}
