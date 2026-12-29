//! 3MF: a package for 3D printers, with sizes in millimetres and colours that a printer can take.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use super::{Body, Look, NO_PICTURE, Numbers, Part, Triple, byte, key};
use crate::error::{Error, Result, damaged};
use crate::kind::Kind;
use crate::parts::Parts;
use crate::writing::Picture;
use crate::xml::{Event, Reader, Tag, escaped};
use crate::zip::Writer;

const MODEL: &str = "3D/3dmodel.model";
const DEEPEST: usize = 40;
/// A small file can name one body very often.
const MOST: usize = 50_000_000;

/// Three rows of three and one of where it stands, as the file has them.
type Matrix = [f64; 12];
const SAME: Matrix = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];

/// A body that stands in another one or on the plate: the file that has it, its number, and where it stands.
struct Stands {
    file: Option<String>,
    number: String,
    matrix: Matrix,
}

/// The list that tells the colours of three corners, and the places in it.
type Tint = (u32, [u32; 3]);

#[derive(Default)]
struct Thing {
    name: String,
    points: Vec<Triple>,
    faces: Vec<([u32; 3], Option<Tint>)>,
    inside: Vec<Stands>,
    group: Option<(u32, u32)>,
}

enum Group {
    /// Names and colours.
    Bases(Vec<(String, [u8; 4])>),
    Colours(Vec<[u8; 4]>),
    /// The picture, and places on it.
    Places(u32, Vec<[f32; 2]>),
}

#[derive(Default)]
struct Model {
    /// So many millimetres is one of its units.
    unit: f64,
    things: HashMap<String, Thing>,
    groups: HashMap<u32, Group>,
    pictures: HashMap<u32, String>,
    plate: Vec<Stands>,
}

fn matrix_of(tag: &Tag) -> Matrix {
    let told = tag.get("transform").unwrap_or_default();
    let numbers: Vec<f64> = told.split_whitespace().filter_map(|number| number.parse().ok()).collect();
    numbers.try_into().unwrap_or(SAME)
}

fn moved(matrix: &Matrix, point: Triple) -> Triple {
    std::array::from_fn(|side| (0..3).map(|at| point[at] * matrix[at * 3 + side]).sum::<f64>() + matrix[9 + side])
}

fn times(first: &Matrix, then: &Matrix) -> Matrix {
    let origin = moved(then, [0.0; 3]);
    std::array::from_fn(|at| {
        let row = [first[at / 3 * 3], first[at / 3 * 3 + 1], first[at / 3 * 3 + 2]];
        moved(then, row)[at % 3] - if at < 9 { origin[at % 3] } else { 0.0 }
    })
}

fn is_mirrored(matrix: &Matrix) -> bool {
    let row = |at: usize| [matrix[at * 3], matrix[at * 3 + 1], matrix[at * 3 + 2]];
    super::dot(row(0), super::cross(row(1), row(2))) < 0.0
}

fn colour(text: &str) -> [u8; 4] {
    let digits = text.trim().trim_start_matches('#');
    let part = |at: usize| digits.get(at..at + 2).and_then(|two| u8::from_str_radix(two, 16).ok());
    [part(0).unwrap_or(204), part(2).unwrap_or(204), part(4).unwrap_or(204), part(6).unwrap_or(255)]
}

fn read_model(text: &str) -> Result<Model> {
    let mut model = Model { unit: 1.0, ..Model::default() };
    let mut reader = Reader::new(text);
    let mut thing = (String::new(), Thing::default());
    let mut group: Option<(u32, Group)> = None;
    while let Some(event) = reader.turn()? {
        let tag = match event {
            Event::Begin(tag) => tag,
            Event::End(name) => {
                match crate::xml::local(name) {
                    "object" => {
                        let (number, thing) = std::mem::take(&mut thing);
                        model.things.insert(number, thing);
                    }
                    "basematerials" | "colorgroup" | "texture2dgroup" => model.groups.extend(group.take()),
                    _ => {}
                }
                continue;
            }
            _ => continue,
        };
        let number = |name: &str| tag.get(name).and_then(|told| told.trim().parse::<f64>().ok());
        let place = |name: &str| tag.get(name).and_then(|told| told.trim().parse::<u32>().ok());
        let stands = || Stands {
            file: tag.get("path").map(|path| path.trim_start_matches('/').to_owned()),
            number: tag.get("objectid").unwrap_or_default().into_owned(),
            matrix: matrix_of(&tag),
        };
        match tag.local() {
            "model" => {
                model.unit = match tag.get("unit").as_deref() {
                    Some("micron") => 0.001,
                    Some("centimeter") => 10.0,
                    Some("inch") => 25.4,
                    Some("foot") => 304.8,
                    Some("meter") => 1000.0,
                    _ => 1.0,
                }
            }
            "object" => {
                thing.0 = tag.get("id").unwrap_or_default().into_owned();
                thing.1.name = tag.get("name").unwrap_or_default().into_owned();
                thing.1.group = place("pid").map(|group| (group, place("pindex").unwrap_or(0)));
            }
            "vertex" => {
                let (Some(x), Some(y), Some(z)) = (number("x"), number("y"), number("z")) else {
                    return damaged("a corner has no place");
                };
                thing.1.points.push([x, y, z]);
            }
            "triangle" => {
                let (Some(a), Some(b), Some(c)) = (place("v1"), place("v2"), place("v3")) else {
                    return damaged("a triangle has no corners");
                };
                let group = place("pid").or(thing.1.group.map(|(group, _)| group));
                let first = place("p1");
                let told = group
                    .zip(first)
                    .map(|(group, first)| (group, [first, place("p2").unwrap_or(first), place("p3").unwrap_or(first)]));
                let usual = thing.1.group.map(|(group, at)| (group, [at; 3]));
                thing.1.faces.push(([a, b, c], told.or(usual)));
            }
            "component" => thing.1.inside.push(stands()),
            "item" => model.plate.push(stands()),
            "texture2d" => {
                if let Some((number, path)) = place("id").zip(tag.get("path")) {
                    model.pictures.insert(number, path.trim_start_matches('/').to_owned());
                }
            }
            "basematerials" => group = place("id").map(|number| (number, Group::Bases(Vec::new()))),
            "colorgroup" => group = place("id").map(|number| (number, Group::Colours(Vec::new()))),
            "texture2dgroup" => {
                group = place("id").map(|number| (number, Group::Places(place("texid").unwrap_or(0), Vec::new())));
            }
            "base" => {
                if let Some((_, Group::Bases(list))) = &mut group {
                    let name = tag.get("name").unwrap_or_default().into_owned();
                    list.push((name, colour(&tag.get("displaycolor").unwrap_or_default())));
                }
            }
            "color" => {
                if let Some((_, Group::Colours(list))) = &mut group {
                    list.push(colour(&tag.get("color").unwrap_or_default()));
                }
            }
            "tex2coord" => {
                if let Some((_, Group::Places(_, list))) = &mut group {
                    list.push([number("u").unwrap_or(0.0) as f32, 1.0 - number("v").unwrap_or(0.0) as f32]);
                }
            }
            _ => {}
        }
    }
    Ok(model)
}

struct Package {
    parts: Parts,
    models: HashMap<String, Model>,
    /// The looks that are in the body: the file, the list in it and the place there.
    looks: HashMap<(String, u32, u32), usize>,
    count: usize,
}

pub fn read(data: Vec<u8>) -> Result<Body> {
    let parts = Parts::open(data)?;
    let main = parts.ties("")?.into_iter().find(|tie| tie.kind == "3dmodel").map(|tie| tie.target);
    let Some(main) = main.filter(|name| parts.has(name)).or_else(|| parts.has(MODEL).then(|| MODEL.to_owned())) else {
        return Err(Error::Lacks("surface"));
    };
    let mut package = Package { parts, models: HashMap::new(), looks: HashMap::new(), count: 0 };
    package.load(&main)?;
    let plate = std::mem::take(&mut package.models.get_mut(&main).ok_or(Error::Lacks("surface"))?.plate);
    let mut body = Body::default();
    for stands in &plate {
        package.add(&main, stands, &SAME, 0, "", &mut body)?;
    }
    Ok(body)
}

impl Package {
    fn load(&mut self, file: &str) -> Result<()> {
        if !self.models.contains_key(file) {
            let model = read_model(&self.parts.text(file)?)?;
            self.models.insert(file.to_owned(), model);
        }
        Ok(())
    }

    fn add(&mut self, file: &str, stands: &Stands, around: &Matrix, depth: usize, name: &str, body: &mut Body) -> Result<()> {
        let file = stands.file.as_deref().unwrap_or(file).to_owned();
        if depth > DEEPEST || !self.parts.has(&file) {
            return Ok(());
        }
        self.load(&file)?;
        let matrix = times(&stands.matrix, around);
        // Taken out while it is worked on, so that nothing can stand in itself.
        let Some(model) = self.models.get_mut(&file) else { return Ok(()) };
        let Some(thing) = model.things.remove(&stands.number) else { return Ok(()) };
        let unit = model.unit;
        let name = if thing.name.is_empty() { name } else { &thing.name };
        self.count += thing.faces.len() + 1;
        if self.count > MOST {
            return Err(Error::Unsupported("3MF files with more than 50 million triangles".into()));
        }
        if !thing.faces.is_empty() {
            self.surface(&file, &thing, &matrix, unit, name, body);
        }
        for inside in &thing.inside {
            self.add(&file, inside, &matrix, depth + 1, name, body)?;
        }
        if let Some(model) = self.models.get_mut(&file) {
            model.things.insert(stands.number.clone(), thing);
        }
        Ok(())
    }

    /// The faces of one body, those of each look in a part of their own.
    fn surface(&mut self, file: &str, thing: &Thing, matrix: &Matrix, unit: f64, name: &str, body: &mut Body) {
        let turns = is_mirrored(matrix);
        let first = body.parts.len();
        let mut parts: HashMap<Option<(u32, u32)>, usize> = HashMap::new();
        let mut known: HashMap<(usize, u32, u32), u32> = HashMap::new();
        for (corners, told) in &thing.faces {
            let group = told.and_then(|(group, at)| Some((group, self.models.get(file)?.groups.get(&group)?, at)));
            // A list of materials holds one for each face, the others something for each corner.
            let look = group.map(|(number, group, at)| (number, if matches!(group, Group::Bases(_)) { at[0] } else { 0 }));
            let at = *parts.entry(look).or_insert_with(|| {
                body.parts.push(Part { name: name.to_owned(), ..Part::default() });
                body.parts.len() - 1
            });
            let mut face = [0; 3];
            for side in 0..3 {
                let corner = corners[side];
                let Some(point) = thing.points.get(corner as usize) else { continue };
                let which = group.map_or(0, |(_, group, at)| if matches!(group, Group::Bases(_)) { 0 } else { at[side] });
                let part = &mut body.parts[at];
                let next = part.points.len() as u32;
                face[side] = *known.entry((at, corner, which)).or_insert(next);
                if face[side] == next {
                    part.points.push(moved(matrix, *point).map(|side| side * unit));
                    match group {
                        Some((_, Group::Colours(list), _)) => {
                            part.colours.push(list.get(which as usize).copied().unwrap_or([255; 4]))
                        }
                        Some((_, Group::Places(_, list), _)) => {
                            part.places.push(list.get(which as usize).copied().unwrap_or_default())
                        }
                        _ => {}
                    }
                }
            }
            if turns {
                face.swap(1, 2);
            }
            body.parts[at].faces.push(face);
        }
        for (look, at) in parts {
            body.parts[at].look = look.and_then(|(group, place)| self.look(file, group, place, body));
        }
        // In the order of the file, whatever the lists of colours say.
        body.parts[first..].sort_by_key(|part| part.look);
    }

    fn look(&mut self, file: &str, group: u32, place: u32, body: &mut Body) -> Option<usize> {
        let told = (file.to_owned(), group, place);
        if let Some(&known) = self.looks.get(&told) {
            return Some(known);
        }
        let model = self.models.get(file)?;
        let look = match model.groups.get(&group)? {
            Group::Colours(_) => return None,
            Group::Bases(list) => {
                let (name, colour) = list.get(place as usize)?;
                Look { name: name.clone(), colour: colour.map(|part| f32::from(part) / 255.0), ..Look::default() }
            }
            Group::Places(picture, _) => {
                let found = model.pictures.get(picture).and_then(|path| Picture::of(self.parts.bytes(path).ok()?));
                if found.is_none() {
                    body.lose(NO_PICTURE);
                }
                let picture = found.map(|found| body.add_picture(found));
                Look { name: format!("picture {group}"), colour: [1.0; 4], picture, ..Look::default() }
            }
        };
        body.looks.push(look);
        self.looks.insert(told, body.looks.len() - 1);
        Some(body.looks.len() - 1)
    }
}

const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";

pub fn write(body: &mut Body, output: &Path) -> Result<()> {
    let hex = |[red, green, blue, solid]: [u8; 4]| format!("#{red:02X}{green:02X}{blue:02X}{solid:02X}");
    let mut text = String::from(HEAD);
    text += "<model unit=\"millimeter\" xml:lang=\"en-US\" xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\" \
             xmlns:m=\"http://schemas.microsoft.com/3dmanufacturing/material/2015/02\">\n";
    _ = writeln!(text, "<metadata name=\"Title\">{}</metadata>\n<resources>", escaped(&body.name));
    // Only these two may be in it.
    let mut pictures: Vec<(String, Vec<u8>)> = Vec::new();
    let mut next = 1;
    let mut of_pictures: HashMap<usize, usize> = HashMap::new();
    let used: Vec<usize> =
        body.parts.iter().filter(|part| !part.places.is_empty()).filter_map(|part| body.look_of(part).picture).collect();
    for at in used {
        if of_pictures.contains_key(&at) {
            continue;
        }
        let Some(picture) = body.pictures.get(at) else { continue };
        let picture = if matches!(picture.kind, Kind::Png | Kind::Jpeg) { Some(picture.clone()) } else { super::as_png(picture) };
        let Some(picture) = picture else {
            body.lose(NO_PICTURE);
            continue;
        };
        let path = format!("3D/Textures/{}.{}", at + 1, picture.ending());
        _ = writeln!(text, "<m:texture2d id=\"{next}\" path=\"/{path}\" contenttype=\"{}\"/>", picture.name());
        pictures.push((path, picture.bytes));
        of_pictures.insert(at, next);
        next += 1;
    }
    let mut bases = None;
    if !body.looks.is_empty() {
        _ = write!(text, "<basematerials id=\"{next}\">");
        for (at, look) in body.looks.iter().enumerate() {
            let name = if look.name.is_empty() { format!("{}", at + 1) } else { escaped(&look.name).into_owned() };
            _ = write!(text, "<base name=\"{}\" displaycolor=\"{}\"/>", name.replace('"', "&quot;"), hex(look.colour.map(byte)));
        }
        text += "</basematerials>\n";
        bases = Some(next);
        next += 1;
    }
    let mut things = Vec::new();
    for part in &body.parts {
        // Points in one place are one point, or the body would fall apart along the edges.
        let mut numbers = Numbers::new();
        let mut points = Vec::new();
        let places: Vec<u32> = part
            .points
            .iter()
            .map(|point| {
                let short = point.map(|side| side as f32);
                let (number, is_new) = numbers.of(key(short.map(f64::from)));
                points.extend(is_new.then_some(short));
                number
            })
            .collect();
        let look = body.look_of(part);
        let picture = look.picture.and_then(|at| of_pictures.get(&at)).filter(|_| !part.places.is_empty());
        let mut told: Option<(usize, Vec<u32>)> = None;
        if let Some(picture) = picture {
            let mut known = Numbers::new();
            _ = write!(text, "<m:texture2dgroup id=\"{next}\" texid=\"{picture}\">");
            let list = part.places.iter().map(|&[across, down]| {
                let (number, is_new) = known.of([across.to_bits(), down.to_bits()]);
                if is_new {
                    _ = write!(text, "<m:tex2coord u=\"{across}\" v=\"{}\"/>", 1.0 - down);
                }
                number
            });
            told = Some((next, list.collect()));
            text += "</m:texture2dgroup>\n";
        } else if !part.colours.is_empty() {
            let mut known = Numbers::new();
            _ = write!(text, "<m:colorgroup id=\"{next}\">");
            let list = part.colours.iter().map(|&colour| {
                let (number, is_new) = known.of(colour);
                if is_new {
                    _ = write!(text, "<m:color color=\"{}\"/>", hex(colour));
                }
                number
            });
            told = Some((next, list.collect()));
            text += "</m:colorgroup>\n";
        }
        next += usize::from(told.is_some());
        let name = escaped(if part.name.is_empty() { &body.name } else { &part.name }).replace('"', "&quot;");
        let group = match (&told, bases.zip(part.look)) {
            (Some((group, _)), _) => format!(" pid=\"{group}\" pindex=\"0\""),
            (None, Some((group, look))) => format!(" pid=\"{group}\" pindex=\"{look}\""),
            (None, None) => String::new(),
        };
        _ = writeln!(text, "<object id=\"{next}\" type=\"model\" name=\"{name}\"{group}><mesh><vertices>");
        things.push(next);
        next += 1;
        for [x, y, z] in points {
            _ = writeln!(text, "<vertex x=\"{x}\" y=\"{y}\" z=\"{z}\"/>");
        }
        text += "</vertices><triangles>\n";
        for face in &part.faces {
            let [a, b, c] = face.map(|corner| places[corner as usize]);
            if a == b || b == c || a == c {
                continue;
            }
            _ = write!(text, "<triangle v1=\"{a}\" v2=\"{b}\" v3=\"{c}\"");
            if let Some((group, list)) = &told {
                let [one, two, three] = face.map(|corner| list[corner as usize]);
                _ = write!(text, " pid=\"{group}\" p1=\"{one}\" p2=\"{two}\" p3=\"{three}\"");
            }
            text += "/>\n";
        }
        text += "</triangles></mesh></object>\n";
    }
    // Parts that belong together stay together on the plate.
    let mut whole = things[0];
    if things.len() > 1 {
        whole = next;
        let name = escaped(&body.name).replace('"', "&quot;");
        _ = write!(text, "<object id=\"{next}\" type=\"model\" name=\"{name}\"><components>");
        things.iter().for_each(|thing| _ = write!(text, "<component objectid=\"{thing}\"/>"));
        text += "</components></object>\n";
    }
    _ = write!(text, "</resources>\n<build><item objectid=\"{whole}\"/></build>\n</model>\n");

    let relation =
        |target: &str, kind: &str, at: usize| format!("<Relationship Target=\"/{target}\" Id=\"rel{at}\" Type=\"{kind}\"/>");
    let ties = |inside: &str| {
        format!(
            "{HEAD}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{inside}</Relationships>"
        )
    };
    let mut zip = Writer::new(BufWriter::new(File::create(output)?));
    let kinds = "<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
                 <Default Extension=\"model\" ContentType=\"application/vnd.ms-package.3dmanufacturing-3dmodel+xml\"/>\
                 <Default Extension=\"png\" ContentType=\"image/png\"/><Default Extension=\"jpg\" ContentType=\"image/jpeg\"/>";
    let kinds = format!("{HEAD}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">{kinds}</Types>");
    zip.pack_all("[Content_Types].xml", kinds.as_bytes())?;
    let main = relation(MODEL, "http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel", 1);
    zip.pack_all("_rels/.rels", ties(&main).as_bytes())?;
    zip.pack_all(MODEL, text.as_bytes())?;
    if !pictures.is_empty() {
        const PICTURE: &str = "http://schemas.microsoft.com/3dmanufacturing/2013/01/3dtexture";
        let list: String = pictures.iter().enumerate().map(|(at, (path, _))| relation(path, PICTURE, at + 1)).collect();
        zip.pack_all("3D/_rels/3dmodel.model.rels", ties(&list).as_bytes())?;
        for (path, bytes) in &pictures {
            zip.store(path, bytes)?;
        }
    }
    zip.finish()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::volume;
    use super::*;

    #[test]
    fn inches_parts_that_stand_in_others_and_mirrored_ones() {
        let text = "<model unit=\"inch\" xmlns=\"x\"><resources><basematerials id=\"5\"><base name=\"red\" displaycolor=\"#FF0000\"/></basematerials>\
                    <object id=\"1\" name=\"a\" pid=\"5\" pindex=\"0\"><mesh><vertices><vertex x=\"0\" y=\"0\" z=\"0\"/><vertex x=\"1\" y=\"0\" z=\"0\"/>\
                    <vertex x=\"0\" y=\"1\" z=\"0\"/><vertex x=\"0\" y=\"0\" z=\"1\"/></vertices><triangles><triangle v1=\"0\" v2=\"2\" v3=\"1\"/>\
                    <triangle v1=\"0\" v2=\"1\" v3=\"3\"/><triangle v1=\"0\" v2=\"3\" v3=\"2\"/><triangle v1=\"1\" v2=\"2\" v3=\"3\"/></triangles></mesh></object>\
                    <object id=\"2\"><components><component objectid=\"1\"/><component objectid=\"1\" transform=\"-1 0 0 0 1 0 0 0 1 5 0 0\"/>\
                    <component objectid=\"2\"/></components></object></resources><build><item objectid=\"2\" transform=\"2 0 0 0 1 0 0 0 1 0 0 0\"/></build></model>";
        let mut zip = Writer::new(std::io::Cursor::new(Vec::new()));
        zip.pack_all(MODEL, text.as_bytes()).unwrap();
        let body = read(zip.finish().unwrap().into_inner()).unwrap();
        assert_eq!((body.parts.len(), body.looks.len(), body.looks[0].colour), (2, 1, [1.0, 0.0, 0.0, 1.0]));
        let one = 25.4_f64.powi(3) * 2.0 / 6.0;
        assert!(body.parts.iter().all(|part| (volume(part) - one).abs() < 1e-6));
        let right = body.parts[1].points.iter().map(|point| point[0]).fold(f64::MIN, f64::max);
        assert!((right - 254.0).abs() < 1e-9);
    }
}
