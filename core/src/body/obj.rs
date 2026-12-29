//! OBJ: a body as words, with its looks in a second file and their pictures in more.

use std::collections::HashMap;
use std::fmt::Write;
use std::fs;
use std::path::{MAIN_SEPARATOR, Path, PathBuf};

use super::{Body, COLOURS_LEFT, Look, NO_PICTURE, Numbers, PLAIN, Part, Triple, byte, triangles};
use crate::error::Result;
use crate::kind::Kind;
use crate::writing::Picture;

pub fn is_one(start: &str) -> bool {
    const WORDS: [&str; 9] = ["v", "vn", "vt", "f", "o", "g", "s", "mtllib", "usemtl"];
    let first = |line: &str| line.split_whitespace().next().unwrap_or_default().to_owned();
    // The last line may be cut off.
    let whole = start.rsplit_once('\n').map_or(start, |(whole, _)| whole);
    // A line may go on in the next one.
    let whole = whole.replace("\\\r\n", " ").replace("\\\n", " ");
    let lines: Vec<String> =
        whole.lines().map(first).filter(|word| !word.is_empty() && !word.starts_with('#')).take(12).collect();
    lines.iter().all(|word| WORDS.contains(&word.as_str())) && lines.iter().any(|word| word == "v")
}

/// The numbers after the first word.
fn numbers(line: &str) -> Vec<f64> {
    line.split_whitespace().skip(1).map_while(|word| word.parse().ok()).collect()
}

/// What is read of the parts, and what the next one gets.
#[derive(Default)]
struct Reading {
    parts: Vec<Part>,
    part: Part,
    corners: HashMap<(usize, Option<usize>, Option<usize>), u32>,
    /// Whether a corner lacks its place on the picture or its way.
    lacks: (bool, bool),
}

impl Reading {
    fn end(&mut self) {
        let mut done = std::mem::take(&mut self.part);
        // What only some points have is of no use.
        if self.lacks.0 {
            done.places.clear();
        }
        if self.lacks.1 {
            done.ways.clear();
        }
        self.lacks = (false, false);
        self.corners.clear();
        if !done.faces.is_empty() {
            self.parts.push(done);
        }
    }
}

pub fn read(data: &[u8], folder: &Path) -> Result<Body> {
    let text = String::from_utf8_lossy(data);
    // A line that ends so goes on in the next one.
    let text = if text.contains("\\\n") || text.contains("\\\r") {
        text.replace("\\\r\n", " ").replace("\\\n", " ").into()
    } else {
        text
    };
    let mut body = Body::default();
    let (mut points, mut colours) = (Vec::<Triple>::new(), Vec::<[u8; 4]>::new());
    let (mut places, mut ways) = (Vec::<[f32; 2]>::new(), Vec::<[f32; 3]>::new());
    let mut reading = Reading::default();
    let (mut object, mut group) = (String::new(), String::new());
    let mut look = None;
    let mut libraries = Vec::new();
    let mut names = Numbers::new();
    let mut wanted: Vec<String> = Vec::new();
    for line in text.lines().map(str::trim) {
        let word = line.split_whitespace().next().unwrap_or_default();
        let rest = line[word.len()..].trim();
        let told = if matches!(word, "v" | "vt" | "vn") { numbers(line) } else { Vec::new() };
        let side = |at: usize| told.get(at).copied().unwrap_or(0.0);
        match word {
            "v" => {
                points.push([side(0), side(1), side(2)]);
                if told.len() >= 6 {
                    colours.resize(points.len() - 1, PLAIN.map(byte));
                    colours.push([byte(side(3) as f32), byte(side(4) as f32), byte(side(5) as f32), 255]);
                }
            }
            "vt" => places.push([side(0) as f32, 1.0 - side(1) as f32]),
            "vn" => ways.push([side(0) as f32, side(1) as f32, side(2) as f32]),
            "f" => {
                let at = |told: Option<&str>, count: usize| {
                    let number: i64 = told?.parse().ok()?;
                    let place = if number < 0 { count as i64 + number } else { number - 1 };
                    usize::try_from(place).ok().filter(|place| *place < count)
                };
                let part = &mut reading.part;
                let mut face = Vec::new();
                for told in rest.split_whitespace() {
                    let mut told = told.split('/');
                    let Some(point) = at(told.next(), points.len()) else { continue };
                    let (place, way) = (at(told.next(), places.len()), at(told.next(), ways.len()));
                    let next = part.points.len() as u32;
                    let corner = *reading.corners.entry((point, place, way)).or_insert(next);
                    if corner == next {
                        part.points.push(points[point]);
                        part.places.push(place.map_or([0.0; 2], |place| places[place]));
                        part.ways.push(way.map_or([0.0; 3], |way| ways[way]));
                        if !colours.is_empty() {
                            part.colours.push(colours.get(point).copied().unwrap_or(PLAIN.map(byte)));
                        }
                        reading.lacks = (reading.lacks.0 || place.is_none(), reading.lacks.1 || way.is_none());
                    }
                    face.push(corner);
                }
                let sides: Vec<Triple> = face.iter().map(|corner| part.points[*corner as usize]).collect();
                part.faces.extend(triangles(&sides).into_iter().map(|three| three.map(|at| face[at])));
                if part.name.is_empty() {
                    part.name = if object.is_empty() { group.clone() } else { object.clone() };
                }
                part.look = look;
            }
            "o" => {
                reading.end();
                rest.clone_into(&mut object);
            }
            "g" if object.is_empty() && group != rest => {
                reading.end();
                rest.clone_into(&mut group);
            }
            "usemtl" => {
                let (number, is_new) = names.of(rest.to_owned());
                if is_new {
                    wanted.push(rest.to_owned());
                }
                if look != Some(number as usize) {
                    reading.end();
                }
                look = Some(number as usize);
            }
            "mtllib" => libraries.push(rest),
            _ => {}
        }
    }
    reading.end();
    body.parts = reading.parts;
    // Colours that come only after the first bodies hold for those as well.
    for part in &mut body.parts {
        if !part.colours.is_empty() {
            part.colours.resize(part.points.len(), PLAIN.map(byte));
        }
    }
    let mut known = HashMap::new();
    for library in libraries {
        if let Some(text) = beside(folder, library).and_then(|path| fs::read(path).ok()) {
            read_looks(&String::from_utf8_lossy(&text), folder, &mut body, &mut known);
        }
    }
    let of_name = |name: String| known.remove(&name).unwrap_or_else(|| Look { name, ..Look::default() });
    body.looks = wanted.into_iter().map(of_name).collect();
    Ok(body)
}

/// A file in the same folder. Of a way that leads elsewhere only the name counts: it is that of another computer.
fn beside(folder: &Path, told: &str) -> Option<PathBuf> {
    let name = told.rsplit(['/', MAIN_SEPARATOR]).next()?.trim();
    (!name.is_empty() && name != "..").then(|| folder.join(name)).filter(|path| path.is_file())
}

fn read_looks(text: &str, folder: &Path, body: &mut Body, known: &mut HashMap<String, Look>) {
    let mut look: Option<Look> = None;
    for line in text.lines().map(str::trim).chain(["newmtl"]) {
        let word = line.split_whitespace().next().unwrap_or_default();
        let rest = line[word.len()..].trim();
        if word.eq_ignore_ascii_case("newmtl") {
            let next = Look { name: rest.to_owned(), ..Look::default() };
            if let Some(done) = look.replace(next) {
                known.insert(done.name.clone(), done);
            }
            continue;
        }
        let Some(look) = &mut look else { continue };
        let told = numbers(line);
        let first = told.first().map(|told| *told as f32);
        match word.to_ascii_lowercase().as_str() {
            "kd" if told.len() >= 3 && look.picture.is_none() => (0..3).for_each(|at| look.colour[at] = told[at] as f32),
            "d" => look.colour[3] = first.unwrap_or(1.0),
            "tr" => look.colour[3] = 1.0 - first.unwrap_or(0.0),
            "pr" => look.rough = first.unwrap_or(0.8),
            "pm" => look.metal = first.unwrap_or(0.0),
            // How sharp the shine is, as older programs count it.
            "ns" => look.rough = (2.0 / (first.unwrap_or(0.0).max(0.0) + 2.0)).powf(0.25),
            "map_kd" => match picture(folder, rest) {
                Some(picture) => {
                    // The colour of the look would tint it.
                    look.colour = [1.0, 1.0, 1.0, look.colour[3]];
                    look.picture = Some(body.add_picture(picture));
                }
                None => body.lose(NO_PICTURE),
            },
            _ => {}
        }
    }
}

/// The picture that a line names. Options may stand before the name, and the name may have spaces in it.
fn picture(folder: &Path, told: &str) -> Option<Picture> {
    let words = told.split_whitespace().map(|word| word.as_ptr().addr() - told.as_ptr().addr());
    words.map(|from| told[from..].replace(MAIN_SEPARATOR, "/")).find_map(|name| {
        let near = || Picture::of(fs::read(beside(folder, &name)?).ok()?);
        Picture::beside(folder, &name).or_else(near)
    })
}

/// The body as words. `library` is the file with its looks.
pub fn text(body: &Body, library: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(library) = library {
        _ = writeln!(out, "mtllib {library}");
    }
    let (mut points, mut places, mut ways) = (1, 1, 1);
    for (at, part) in body.parts.iter().enumerate() {
        let name = joined(&part.name);
        _ = writeln!(out, "o {}", if name.is_empty() { format!("part{}", at + 1) } else { name });
        for (at, [x, y, z]) in part.points.iter().enumerate() {
            _ = write!(out, "v {x} {y} {z}");
            if let Some([red, green, blue, _]) = part.colours.get(at).map(|colour| colour.map(|part| f64::from(part) / 255.0)) {
                _ = write!(out, " {red:.4} {green:.4} {blue:.4}");
            }
            out.push('\n');
        }
        for [across, down] in &part.places {
            _ = writeln!(out, "vt {across} {}", 1.0 - down);
        }
        for [x, y, z] in &part.ways {
            _ = writeln!(out, "vn {x} {y} {z}");
        }
        if let Some(look) = part.look.filter(|_| library.is_some()) {
            _ = writeln!(out, "usemtl {}", look_name(body, look));
        }
        for face in &part.faces {
            out.push('f');
            for corner in face {
                _ = write!(out, " {}", corner + points);
                if !part.places.is_empty() {
                    _ = write!(out, "/{}", corner + places);
                }
                if !part.ways.is_empty() {
                    _ = write!(out, "{}{}", if part.places.is_empty() { "//" } else { "/" }, corner + ways);
                }
            }
            out.push('\n');
        }
        points += part.points.len() as u32;
        places += part.places.len() as u32;
        ways += part.ways.len() as u32;
    }
    out
}

fn joined(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join("_")
}

fn look_name(body: &Body, at: usize) -> String {
    let name = body.looks.get(at).map(|look| joined(&look.name)).unwrap_or_default();
    let is_shared = body.looks.iter().filter(|look| joined(&look.name) == name).count() > 1;
    if name.is_empty() || is_shared { format!("look{}", at + 1) } else { name }
}

pub fn write(body: &mut Body, name: &str, output: &Path, is_folder: bool) -> Result<()> {
    if !is_folder {
        if body.has_colours() && body.parts.iter().all(|part| part.colours.is_empty()) {
            body.lose(COLOURS_LEFT);
        }
        return Ok(fs::write(output, text(body, None))?);
    }
    let name = joined(name);
    let library = format!("{name}.mtl");
    fs::write(output.join(format!("{name}.obj")), text(body, Some(&library)))?;
    let file = |at: usize, picture: &Picture| {
        let ending = if picture.kind == Kind::Jpeg { "jpg" } else { picture.ending() };
        format!("{name}-{}.{ending}", at + 1)
    };
    let mut looks = String::new();
    for (at, look) in body.looks.iter().enumerate() {
        let [red, green, blue, solid] = look.colour;
        let (called, rough, metal) = (look_name(body, at), look.rough, look.metal);
        _ = writeln!(looks, "newmtl {called}\nKd {red} {green} {blue}\nd {solid}\nPr {rough}\nPm {metal}");
        if let Some((at, picture)) = look.picture.and_then(|at| Some((at, body.pictures.get(at)?))) {
            _ = writeln!(looks, "map_Kd {}", file(at, picture));
        }
        looks.push('\n');
    }
    fs::write(output.join(library), looks)?;
    for (at, picture) in body.pictures.iter().enumerate() {
        fs::write(output.join(file(at, picture)), &picture.bytes)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faces_of_many_corners_and_numbers_from_the_end() {
        let text = "# a\nv 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0 1 0 0\nvt 0 0\nvt 1 0\nvt 1 1\nvt 0 1\no first\nf 1/1 2/2 \\\n3/3 4/4\n\
                    o second\nusemtl red\nf -4 -3 -2\n";
        assert!(is_one(text));
        let body = read(text.as_bytes(), Path::new("")).unwrap();
        let parts: Vec<_> = body.parts.iter().map(|part| (part.name.as_str(), part.faces.len())).collect();
        assert_eq!(parts, [("first", 2), ("second", 1)]);
        assert_eq!(body.parts[0].places[0], [0.0, 1.0]);
        assert_eq!(body.parts[0].colours[3], [255, 0, 0, 255]);
        assert_eq!((body.parts[1].look, body.looks[0].name.as_str()), (Some(0), "red"));
        assert!(!is_one("various words\nfor you\n"));
    }
}
