//! PLY: what scanners write, points and faces with any properties, as words or as bytes.

use std::fs;
use std::path::Path;

use super::{Body, Look, NO_PICTURE, Part, Skin, Triple, byte, triangles};
use crate::error::{Result, damaged};
use crate::writing::Picture;

#[derive(Clone, Copy, PartialEq)]
enum Number {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
}

impl Number {
    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "char" | "int8" => Self::I8,
            "uchar" | "uint8" => Self::U8,
            "short" | "int16" => Self::I16,
            "ushort" | "uint16" => Self::U16,
            "int" | "int32" => Self::I32,
            "uint" | "uint32" => Self::U32,
            "float" | "float32" => Self::F32,
            "double" | "float64" => Self::F64,
            _ => return None,
        })
    }

    fn size(self) -> usize {
        match self {
            Self::I8 | Self::U8 => 1,
            Self::I16 | Self::U16 => 2,
            Self::I32 | Self::U32 | Self::F32 => 4,
            Self::F64 => 8,
        }
    }

    /// What stands for a full colour.
    fn full(self) -> f64 {
        match self {
            Self::I8 | Self::U8 => 255.0,
            Self::I16 | Self::U16 => 65535.0,
            _ => 1.0,
        }
    }
}

struct Property {
    name: String,
    kind: Number,
    /// How the number of values is written, where it has many.
    count: Option<Number>,
}

struct Thing {
    name: String,
    count: usize,
    properties: Vec<Property>,
}

/// Takes one number after the other.
struct Source<'a> {
    rest: &'a [u8],
    order: Order,
}

#[derive(Clone, Copy, PartialEq)]
enum Order {
    Words,
    LowFirst,
    HighFirst,
}

impl Source<'_> {
    fn next(&mut self, kind: Number) -> Result<f64> {
        const END: &str = "the PLY ends too early";
        if self.order == Order::Words {
            let from = self.rest.iter().position(|sign| !sign.is_ascii_whitespace()).unwrap_or(self.rest.len());
            let word = &self.rest[from..];
            let length = word.iter().position(u8::is_ascii_whitespace).unwrap_or(word.len());
            self.rest = &word[length..];
            let number = std::str::from_utf8(&word[..length]).ok().and_then(|word| word.parse().ok());
            return number.map_or_else(|| damaged(END), Ok);
        }
        let Some((bytes, rest)) = self.rest.split_at_checked(kind.size()) else { return damaged(END) };
        self.rest = rest;
        let mut low = [0; 8];
        low[..bytes.len()].copy_from_slice(bytes);
        if self.order == Order::HighFirst {
            low[..bytes.len()].reverse();
        }
        let four = [low[0], low[1], low[2], low[3]];
        Ok(match kind {
            Number::I8 => f64::from(low[0] as i8),
            Number::U8 => f64::from(low[0]),
            Number::I16 => f64::from(i16::from_le_bytes([low[0], low[1]])),
            Number::U16 => f64::from(u16::from_le_bytes([low[0], low[1]])),
            Number::I32 => f64::from(i32::from_le_bytes(four)),
            Number::U32 => f64::from(u32::from_le_bytes(four)),
            Number::F32 => f64::from(f32::from_le_bytes(four)),
            Number::F64 => f64::from_le_bytes(low),
        })
    }
}

pub fn read(data: &[u8], folder: &Path) -> Result<Body> {
    const LONGEST_HEAD: usize = 1 << 20;
    let mut order = None;
    let mut things: Vec<Thing> = Vec::new();
    let mut picture = None;
    let mut at = 0;
    loop {
        let line = &data[at..data.len().min(at + LONGEST_HEAD)];
        let Some(length) = line.iter().position(|sign| matches!(sign, b'\n' | b'\r')) else {
            return damaged("the PLY has no head");
        };
        at += length + if line[length..].starts_with(b"\r\n") { 2 } else { 1 };
        let line = String::from_utf8_lossy(&line[..length]);
        let words: Vec<&str> = line.split_whitespace().collect();
        match words[..] {
            ["format", format, ..] => {
                order = Some(match format {
                    "ascii" => Order::Words,
                    "binary_little_endian" => Order::LowFirst,
                    "binary_big_endian" => Order::HighFirst,
                    _ => return damaged("the PLY is of no known form"),
                });
            }
            ["element", name, count] => {
                things.push(Thing { name: name.to_owned(), count: count.parse().unwrap_or(0), properties: Vec::new() });
            }
            ["property", ref told @ ..] => {
                let (count, kind, name) = match told[..] {
                    ["list", count, kind, name] => (Number::named(count), Number::named(kind), name),
                    [kind, name] => (None, Number::named(kind), name),
                    _ => return damaged("a property of the PLY is not whole"),
                };
                let Some((kind, thing)) = kind.zip(things.last_mut()) else {
                    return damaged("a property of the PLY is not known");
                };
                thing.properties.push(Property { name: name.to_owned(), kind, count });
            }
            ["comment", "TextureFile", ..] => picture = Some(line["comment TextureFile".len()..].trim().to_owned()),
            ["end_header"] => break,
            _ => {}
        }
    }
    let Some(order) = order else { return damaged("the PLY does not tell its form") };
    let mut source = Source { rest: &data[at..], order };
    let mut body = Body::default();
    let mut part = Part::default();
    // Places on the picture that belong to corners of faces and not to points.
    let mut corners: Vec<[[f32; 2]; 3]> = Vec::new();
    let mut of_faces: Vec<[u8; 4]> = Vec::new();
    for thing in &things {
        // A file cannot hold more things than bytes.
        if thing.count > data.len() {
            return damaged("the PLY ends too early");
        }
        if thing.name == "vertex" {
            read_points(thing, &mut source, &mut part)?;
            continue;
        }
        for _ in 0..thing.count {
            let mut face: Vec<u32> = Vec::new();
            let mut places: Vec<f64> = Vec::new();
            let mut colour = [f64::NAN, f64::NAN, f64::NAN, 1.0];
            for Property { name, kind, count } in &thing.properties {
                let Some(count) = count else {
                    let value = source.next(*kind)?;
                    if let Some(side) = side_of(name) {
                        colour[side] = value / kind.full();
                    }
                    continue;
                };
                let count = source.next(*count)? as usize;
                if count > source.rest.len() {
                    return damaged("the PLY ends too early");
                }
                let values: Result<Vec<f64>> = (0..count).map(|_| source.next(*kind)).collect();
                match name.as_str() {
                    "vertex_indices" | "vertex_index" if thing.name == "tristrips" => strips(&values?, &mut part.faces),
                    "vertex_indices" | "vertex_index" => face = values?.into_iter().map(|corner| corner as u32).collect(),
                    "texcoord" => places = values?,
                    _ => _ = values?,
                }
            }
            if thing.name != "face" || face.iter().any(|corner| *corner as usize >= part.points.len()) {
                continue;
            }
            let sides: Vec<Triple> = face.iter().map(|corner| part.points[*corner as usize]).collect();
            for three in triangles(&sides) {
                part.faces.push(three.map(|at| face[at]));
                if places.len() == face.len() * 2 {
                    corners.push(three.map(|at| [places[at * 2] as f32, 1.0 - places[at * 2 + 1] as f32]));
                }
                if !colour[0].is_nan() {
                    of_faces.push(colour.map(|side| if side.is_nan() { 0 } else { byte(side as f32) }));
                }
            }
        }
    }
    if corners.len() == part.faces.len() && !corners.is_empty() {
        part = parted(&part, |face, corner, part| {
            part.places.push(corners[face][corner]);
            corners[face][corner].map(f32::to_bits)
        });
    }
    if of_faces.len() == part.faces.len() && !of_faces.is_empty() && part.colours.is_empty() {
        part = parted(&part, |face, _, part| {
            part.colours.push(of_faces[face]);
            [u32::from_le_bytes(of_faces[face]), 0]
        });
    }
    if let Some(name) = picture.filter(|_| !part.places.is_empty()) {
        let found =
            Picture::beside(folder, &name).or_else(|| Picture::of(fs::read(folder.join(Path::new(&name).file_name()?)).ok()?));
        match found {
            Some(found) => {
                body.pictures.push(found);
                body.looks.push(Look { name: "surface".into(), colour: [1.0; 4], picture: Some(0), ..Look::default() });
                part.look = Some(0);
            }
            None => body.lose(NO_PICTURE),
        }
    }
    body.parts.push(part);
    Ok(body)
}

fn side_of(name: &str) -> Option<usize> {
    Some(match name {
        "red" | "diffuse_red" | "r" => 0,
        "green" | "diffuse_green" | "g" => 1,
        "blue" | "diffuse_blue" | "b" => 2,
        "alpha" | "diffuse_alpha" | "a" => 3,
        _ => return None,
    })
}

fn read_points(thing: &Thing, source: &mut Source, part: &mut Part) -> Result<()> {
    let has = |wanted: &[&str]| thing.properties.iter().any(|property| wanted.contains(&property.name.as_str()));
    let (has_ways, has_colours) = (has(&["nx"]), has(&["red", "diffuse_red", "r"]));
    let has_places = has(&["s", "u", "texture_u"]);
    for _ in 0..thing.count {
        let (mut point, mut way, mut place) = ([0.0; 3], [0.0; 3], [0.0; 2]);
        let mut colour = [0, 0, 0, 255];
        for Property { name, kind, count } in &thing.properties {
            if let Some(count) = count {
                for _ in 0..source.next(*count)? as usize {
                    source.next(*kind)?;
                }
                continue;
            }
            let value = source.next(*kind)?;
            match name.as_str() {
                "x" => point[0] = value,
                "y" => point[1] = value,
                "z" => point[2] = value,
                "nx" => way[0] = value as f32,
                "ny" => way[1] = value as f32,
                "nz" => way[2] = value as f32,
                "s" | "u" | "texture_u" => place[0] = value as f32,
                "t" | "v" | "texture_v" => place[1] = 1.0 - value as f32,
                name => {
                    if let Some(side) = side_of(name) {
                        colour[side] = byte((value / kind.full()) as f32);
                    }
                }
            }
        }
        part.points.push(point);
        part.ways.extend(has_ways.then_some(way));
        part.colours.extend(has_colours.then_some(colour));
        part.places.extend(has_places.then_some(place));
    }
    Ok(())
}

/// Bands of triangles, each with two corners of the one before; -1 ends a band.
fn strips(values: &[f64], faces: &mut Vec<[u32; 3]>) {
    for band in values.split(|corner| *corner < 0.0) {
        for (at, three) in band.windows(3).enumerate() {
            let [a, b, c] = [three[0], three[1], three[2]].map(|corner| corner as u32);
            faces.push(if at % 2 == 0 { [a, b, c] } else { [b, a, c] });
        }
    }
}

/// The part with a point of its own wherever faces that meet there say different things of it.
fn parted(part: &Part, mut add: impl FnMut(usize, usize, &mut Part) -> [u32; 2]) -> Part {
    let mut made = Part { name: part.name.clone(), look: part.look, ..Part::default() };
    let mut known = std::collections::HashMap::new();
    for (at, face) in part.faces.iter().enumerate() {
        let mut corners = [0; 3];
        for (side, &corner) in face.iter().enumerate() {
            let old = corner as usize;
            let before = (made.places.len(), made.colours.len());
            let told = add(at, side, &mut made);
            let next = made.points.len() as u32;
            corners[side] = *known.entry((corner, told)).or_insert(next);
            if corners[side] != next {
                made.places.truncate(before.0);
                made.colours.truncate(before.1);
                continue;
            }
            made.points.push(part.points[old]);
            made.ways.extend(part.ways.get(old));
            if made.places.len() == before.0 {
                made.places.extend(part.places.get(old));
            }
            if made.colours.len() == before.1 {
                made.colours.extend(part.colours.get(old));
            }
        }
        made.faces.push(corners);
    }
    made
}

/// The colours of all points, out of all that is told about the surface.
fn colours_of(body: &Body) -> Vec<[u8; 4]> {
    let skins: Vec<Option<Skin>> = body.pictures.iter().map(Skin::of).collect();
    let mut all = Vec::new();
    for part in &body.parts {
        let look = body.look_of(part);
        let skin = look.picture.and_then(|at| skins.get(at)?.as_ref()).filter(|_| !part.places.is_empty());
        for at in 0..part.points.len() {
            let mut colour = if part.look.is_none() && !part.colours.is_empty() { [1.0; 4] } else { look.colour };
            if let Some(own) = part.colours.get(at) {
                (0..4).for_each(|side| colour[side] *= f32::from(own[side]) / 255.0);
            }
            if let Some(seen) = skin.map(|skin| skin.at(part.places[at])) {
                (0..4).for_each(|side| colour[side] *= seen[side]);
            }
            all.push(colour.map(byte));
        }
    }
    all
}

pub fn write(body: &Body) -> Vec<u8> {
    let count: usize = body.parts.iter().map(|part| part.points.len()).sum();
    let faces: usize = body.parts.iter().map(|part| part.faces.len()).sum();
    let has_ways = body.parts.iter().all(|part| !part.ways.is_empty());
    let colours = if body.has_colours() { colours_of(body) } else { Vec::new() };
    // Places on the earth need more digits than a short number has.
    let is_fine = body
        .parts
        .iter()
        .flat_map(|part| &part.points)
        .flatten()
        .any(|side| f64::from(*side as f32) != *side && side.abs() > 1e4);
    let kind = if is_fine { "double" } else { "float" };
    let mut head = format!("ply\nformat binary_little_endian 1.0\nelement vertex {count}\n");
    for side in ["x", "y", "z"] {
        head += &format!("property {kind} {side}\n");
    }
    if has_ways {
        head += "property float nx\nproperty float ny\nproperty float nz\n";
    }
    if !colours.is_empty() {
        head += "property uchar red\nproperty uchar green\nproperty uchar blue\nproperty uchar alpha\n";
    }
    head += &format!("element face {faces}\nproperty list uchar int vertex_indices\nend_header\n");
    let mut out = head.into_bytes();
    let mut colours = colours.iter();
    for part in &body.parts {
        for (at, point) in part.points.iter().enumerate() {
            for side in point {
                if is_fine { out.extend(side.to_le_bytes()) } else { out.extend((*side as f32).to_le_bytes()) }
            }
            if has_ways {
                part.ways[at].iter().for_each(|side| out.extend(side.to_le_bytes()));
            }
            out.extend(colours.next().into_iter().flatten());
        }
    }
    let mut first = 0;
    for part in &body.parts {
        for face in &part.faces {
            out.push(3);
            face.iter().for_each(|corner| out.extend((corner + first).to_le_bytes()));
        }
        first += part.points.len() as u32;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::tests::{cube, volume};
    use super::*;

    const WORDS: &str = "ply\nformat ascii 1.0\ncomment a\nelement vertex 4\nproperty float x\nproperty float y\nproperty float z\n\
                         property uchar red\nproperty uchar green\nproperty uchar blue\nelement face 1\n\
                         property list uchar int vertex_indices\nend_header\n0 0 0 255 0 0\n1 0 0 0 255 0\n1 1 0 0 0 255\n0 1 0 9 9 9\n4 0 1 2 3\n";

    #[test]
    fn words_with_colours() {
        let part = read(WORDS.as_bytes(), Path::new("")).unwrap().parts.remove(0);
        assert_eq!((part.points.len(), part.faces.len()), (4, 2));
        assert_eq!(part.colours[3], [9, 9, 9, 255]);
        let cut = &WORDS[..WORDS.len() - 4];
        assert!(read(cut.as_bytes(), Path::new("")).is_err());
    }

    #[test]
    fn high_bytes_first_and_colours_of_faces() {
        let head = "ply\nformat binary_big_endian 1.0\nelement vertex 3\nproperty double x\nproperty double y\nproperty double z\n\
                    element face 2\nproperty list uchar int vertex_index\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nend_header\n";
        let mut data = head.as_bytes().to_vec();
        for side in [0.0_f64, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 2.0, 0.0] {
            data.extend(side.to_be_bytes());
        }
        for (face, colour) in [([0_i32, 1, 2], [255, 0, 0]), ([2, 1, 0], [0, 0, 255])] {
            data.push(3);
            face.iter().for_each(|corner| data.extend(corner.to_be_bytes()));
            data.extend(colour);
        }
        let part = read(&data, Path::new("")).unwrap().parts.remove(0);
        assert_eq!((part.points.len(), part.faces.len()), (6, 2));
        assert_eq!((part.points[1], part.colours[0], part.colours[5]), ([2.0, 0.0, 0.0], [255, 0, 0, 255], [0, 0, 255, 255]));
    }

    #[test]
    fn two_parts_become_one() {
        let mut other = cube([1.0; 3]);
        other.colours = vec![[1, 2, 3, 4]; 8];
        let body = Body { parts: vec![cube([1.0; 3]), other], ..Body::default() };
        let part = read(&write(&body), Path::new("")).unwrap().parts.remove(0);
        assert!((volume(&part) - 2.0).abs() < 1e-9);
        assert_eq!((part.colours[0], part.colours[15]), ([204, 204, 204, 255], [1, 2, 3, 4]));
    }
}
