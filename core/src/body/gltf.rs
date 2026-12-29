//! glTF: a scene of bodies for the screen, as one file (GLB) or as JSON with other files beside it.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::Path;

use super::{Body, Look, MOVES, NO_PICTURE, Part, Triple, byte, light, shown};
use crate::data::{Data, read_json, write_json_short};
use crate::error::{Error, Result, damaged};
use crate::kind::Kind;
use crate::writing::{Picture, bytes_of_address};

const MAGIC: &[u8] = b"glTF";
const JSON: u32 = 0x4E4F_534A;
const BYTES: u32 = 0x004E_4942;

const DEEPEST: usize = 200;
/// More than any computer that opens it could show.
const MOST: usize = if cfg!(test) { 2_000_000 } else { 200_000_000 };

const LINES: &str = "lines and single points left out: only surfaces are taken";
const RELIEF: &str = "relief, gloss and glow of the surface left out: only its colours are taken";

type Matrix = [f64; 16];
const SAME: Matrix = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

impl Data {
    fn part(&self, name: &str) -> Option<&Self> {
        let Self::Map(map) = self else { return None };
        map.iter().find(|(known, _)| &**known == name).map(|(_, value)| value)
    }

    /// A value deeper in it, with a stop between the names.
    fn deep(&self, names: &str) -> Option<&Self> {
        names.split('.').try_fold(self, |data, name| data.part(name))
    }

    fn number(&self, names: &str) -> Option<f64> {
        self.deep(names)?.value()
    }

    fn value(&self) -> Option<f64> {
        if let Self::Number(number) = self { number.parse().ok() } else { None }
    }

    fn place(&self, names: &str) -> Option<usize> {
        self.number(names).filter(|number| *number >= 0.0).map(|number| number as usize)
    }

    fn word(&self, names: &str) -> Option<&str> {
        if let Self::Text(text) = self.deep(names)? { Some(text) } else { None }
    }

    fn list(&self, names: &str) -> &[Self] {
        if let Some(Self::List(list)) = self.deep(names) { list } else { &[] }
    }

    fn numbers<const N: usize>(&self, names: &str) -> Option<[f64; N]> {
        self.list(names).iter().filter_map(Self::value).collect::<Vec<_>>().try_into().ok()
    }
}

fn times(one: &Matrix, other: &Matrix) -> Matrix {
    std::array::from_fn(|at| (0..4).map(|step| one[step * 4 + at % 4] * other[at / 4 * 4 + step]).sum())
}

fn turned(matrix: &Matrix, way: Triple) -> Triple {
    std::array::from_fn(|row| (0..3).map(|at| matrix[at * 4 + row] * way[at]).sum())
}

fn moved(matrix: &Matrix, point: Triple) -> Triple {
    let way = turned(matrix, point);
    std::array::from_fn(|row| way[row] + matrix[12 + row])
}

/// How a surface's way turns where a matrix makes the body larger to one side.
fn for_ways(matrix: &Matrix) -> Matrix {
    let column = |at: usize| [matrix[at * 4], matrix[at * 4 + 1], matrix[at * 4 + 2]];
    let sides = [super::cross(column(1), column(2)), super::cross(column(2), column(0)), super::cross(column(0), column(1))];
    let turn = size_of(matrix).signum();
    let mut out = SAME;
    (0..9).for_each(|at| out[at / 3 * 4 + at % 3] = sides[at / 3][at % 3] * turn);
    out
}

/// Below 0 where the matrix mirrors.
fn size_of(matrix: &Matrix) -> f64 {
    let column = |at: usize| [matrix[at * 4], matrix[at * 4 + 1], matrix[at * 4 + 2]];
    super::dot(column(0), super::cross(column(1), column(2)))
}

fn matrix_of(node: &Data) -> Matrix {
    if let Some(matrix) = node.numbers("matrix") {
        return matrix;
    }
    let [x, y, z, w] = node.numbers("rotation").unwrap_or([0.0, 0.0, 0.0, 1.0]);
    let scale = node.numbers("scale").unwrap_or([1.0; 3]);
    let [right, up, near] = node.numbers("translation").unwrap_or([0.0; 3]);
    let columns = [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + z * w), 2.0 * (x * z - y * w)],
        [2.0 * (x * y - z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z + x * w)],
        [2.0 * (x * z + y * w), 2.0 * (y * z - x * w), 1.0 - 2.0 * (x * x + y * y)],
    ];
    let mut out = SAME;
    (0..9).for_each(|at| out[at / 3 * 4 + at % 3] = columns[at / 3][at % 3] * scale[at / 3]);
    out[12..15].copy_from_slice(&[right, up, near]);
    out
}

struct Scene<'a> {
    tree: Data,
    buffers: Vec<Vec<u8>>,
    folder: &'a Path,
    body: Body,
    /// The looks and pictures of the file that are in the body.
    looks: HashMap<usize, usize>,
    /// How many numbers were read for it.
    taken: Cell<usize>,
}

fn whole(data: &[u8]) -> Result<(String, Option<Vec<u8>>)> {
    if !data.starts_with(MAGIC) {
        return Ok((String::from_utf8_lossy(data).trim_start_matches('\u{feff}').to_owned(), None));
    }
    let number = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
    if number(4) != Some(2) {
        return Err(Error::Unsupported("GLB files of the first version".into()));
    }
    let (mut text, mut bytes) = (None, None);
    let mut at = 12;
    while let (Some(length), Some(kind)) = (number(at), number(at + 4)) {
        let Some(chunk) = data.get(at + 8..(at + 8).saturating_add(length as usize)) else {
            return damaged("the GLB is cut off");
        };
        match kind {
            JSON if text.is_none() => text = Some(String::from_utf8_lossy(chunk).into_owned()),
            BYTES if bytes.is_none() => bytes = Some(chunk.to_vec()),
            _ => {}
        }
        at += 8 + (length as usize).next_multiple_of(4);
    }
    match text {
        Some(text) => Ok((text, bytes)),
        None => damaged("the GLB holds no scene"),
    }
}

/// The bytes at an address of the file: in itself, or in a file beside it.
fn bytes_at(folder: &Path, address: &str) -> Option<Vec<u8>> {
    const LARGEST: u64 = 2 << 30;
    if let Some(bytes) = bytes_of_address(address) {
        return Some(bytes);
    }
    let path = Picture::way_beside(folder, address, LARGEST)?;
    std::fs::read(path).ok()
}

pub fn read(data: &[u8], folder: &Path) -> Result<Body> {
    let (text, own) = whole(data)?;
    let tree = read_json(&text)?.data;
    let packed = ["KHR_draco_mesh_compression", "EXT_meshopt_compression", "KHR_meshopt_compression"];
    let needed =
        tree.list("extensionsRequired").iter().filter_map(|name| if let Data::Text(name) = name { Some(&**name) } else { None });
    if let Some(name) = needed.clone().find(|name| packed.contains(name)) {
        return Err(Error::Unsupported(format!("bodies packed with {name}")));
    }
    let mut buffers = Vec::new();
    let mut own = own;
    for buffer in tree.list("buffers") {
        let bytes = match buffer.word("uri") {
            Some(address) => bytes_at(folder, address).ok_or_else(|| {
                let name = if address.starts_with("data:") { "its data" } else { address };
                Error::Damaged(format!("{name} is not beside it"))
            })?,
            None => own.take().unwrap_or_default(),
        };
        buffers.push(bytes);
    }
    let mut scene = Scene { tree, buffers, folder, body: Body::default(), looks: HashMap::new(), taken: Cell::new(0) };
    if !scene.tree.list("animations").is_empty() {
        scene.body.lose(MOVES);
    }
    let shown = scene.tree.place("scene").unwrap_or(0);
    let tops: Vec<usize> = match scene.tree.list("scenes").get(shown) {
        Some(shown) => shown.list("nodes").iter().filter_map(Data::value).map(|at| at as usize).collect(),
        None => (0..scene.tree.list("nodes").len()).collect(),
    };
    let places = scene.places(&tops);
    for &(node, matrix) in &places {
        scene.node(node, &matrix, &places)?;
    }
    if places.is_empty() {
        // Some name only the bodies.
        for mesh in 0..scene.tree.list("meshes").len() {
            scene.mesh(mesh, &SAME, None, &[], "")?;
        }
    }
    if let Some(name) = scene.tree.list("scenes").get(shown).and_then(|scene| scene.word("name")) {
        name.clone_into(&mut scene.body.name);
    }
    Ok(scene.body)
}

impl Scene<'_> {
    /// Every node of the scene with where it stands, each once.
    fn places(&self, tops: &[usize]) -> Vec<(usize, Matrix)> {
        let nodes = self.tree.list("nodes");
        let mut seen = vec![false; nodes.len()];
        let mut found = Vec::new();
        let mut open: Vec<(usize, Matrix, usize)> = tops.iter().rev().map(|&top| (top, SAME, 0)).collect();
        while let Some((at, above, depth)) = open.pop() {
            let Some(node) = nodes.get(at).filter(|_| !seen[at] && depth < DEEPEST) else { continue };
            seen[at] = true;
            let matrix = times(&above, &matrix_of(node));
            found.push((at, matrix));
            let children = node.list("children").iter().rev().filter_map(Data::value);
            open.extend(children.map(|child| (child as usize, matrix, depth + 1)));
        }
        found
    }

    fn node(&mut self, at: usize, matrix: &Matrix, places: &[(usize, Matrix)]) -> Result<()> {
        let node = &self.tree.list("nodes")[at];
        let Some(mesh) = node.place("mesh") else { return Ok(()) };
        let name = node.word("name").unwrap_or_default().to_owned();
        let weights: Vec<f64> = node.list("weights").iter().filter_map(Data::value).collect();
        // What hangs on bones stands where these stand.
        let bones = node.place("skin").and_then(|skin| self.tree.list("skins").get(skin)).map(|skin| {
            let back = skin.place("inverseBindMatrices").and_then(|at| self.numbers(at, 16).ok()).unwrap_or_default();
            let joints = skin.list("joints").iter().filter_map(Data::value).enumerate();
            let bone = |(at, joint): (usize, f64)| {
                let place = places.iter().find(|(node, _)| *node == joint as usize).map_or(SAME, |(_, matrix)| *matrix);
                let back = back.get(at * 16..at * 16 + 16).map_or(SAME, |back| std::array::from_fn(|at| back[at]));
                times(&place, &back)
            };
            joints.map(bone).collect::<Vec<_>>()
        });
        self.mesh(mesh, matrix, bones.as_deref(), &weights, &name)
    }

    fn mesh(&mut self, at: usize, matrix: &Matrix, bones: Option<&[Matrix]>, weights: &[f64], name: &str) -> Result<()> {
        let count = self.tree.list("meshes").get(at).map_or(0, |mesh| mesh.list("primitives").len());
        for number in 0..count {
            let mesh = &self.tree.list("meshes")[at];
            let shape = &mesh.list("primitives")[number];
            if shape.deep("extensions.KHR_draco_mesh_compression").is_some() && shape.place("attributes.POSITION").is_none() {
                return Err(Error::Unsupported("bodies packed with KHR_draco_mesh_compression".into()));
            }
            let mode = shape.place("mode").unwrap_or(4);
            let Some(points) = shape.place("attributes.POSITION") else { continue };
            if !(4..=6).contains(&mode) {
                self.body.lose(LINES);
                continue;
            }
            let of_mesh: Vec<f64> = mesh.list("weights").iter().filter_map(Data::value).collect();
            let weights = if weights.is_empty() { &of_mesh } else { weights };
            let mut points = self.numbers(points, 3)?;
            let mut ways = shape.place("attributes.NORMAL").map(|at| self.numbers(at, 3)).transpose()?.unwrap_or_default();
            for (target, weight) in shape.list("targets").iter().zip(weights).filter(|(_, weight)| **weight != 0.0) {
                for (name, sum) in [("POSITION", &mut points), ("NORMAL", &mut ways)] {
                    let Some(at) = target.place(name) else { continue };
                    sum.iter_mut().zip(self.numbers(at, 3)?).for_each(|(sum, step)| *sum += step * weight);
                }
            }
            let mut part = Part { name: name.to_owned(), ..Part::default() };
            if part.name.is_empty() {
                mesh.word("name").unwrap_or_default().clone_into(&mut part.name);
            }
            let three = |numbers: &[f64]| [numbers[0], numbers[1], numbers[2]];
            let held = bones.zip(shape.place("attributes.JOINTS_0").zip(shape.place("attributes.WEIGHTS_0")));
            let mut is_mirrored = size_of(matrix) < 0.0;
            if let Some((bones, (joints, holds))) = held {
                let (joints, holds) = (self.numbers(joints, 4)?, self.numbers(holds, 4)?);
                is_mirrored = bones.first().is_some_and(|bone| size_of(bone) < 0.0);
                let turns: Vec<Matrix> = bones.iter().map(for_ways).collect();
                let blend = |at: usize, of: &dyn Fn(usize) -> Triple| {
                    let mut sum = [0.0; 3];
                    for corner in at * 4..at * 4 + 4 {
                        let (joint, hold) =
                            (joints.get(corner).copied().unwrap_or(0.0) as usize, holds.get(corner).copied().unwrap_or(0.0));
                        if hold > 0.0 && joint < bones.len() {
                            let point = of(joint);
                            (0..3).for_each(|side| sum[side] += point[side] * hold);
                        }
                    }
                    sum
                };
                let place = |(at, point): (usize, &[f64])| blend(at, &|bone| moved(&bones[bone], three(point)));
                part.points = points.chunks_exact(3).enumerate().map(place).collect();
                let way = |(at, way): (usize, &[f64])| super::unit(blend(at, &|bone| turned(&turns[bone], three(way))));
                part.ways = ways.chunks_exact(3).enumerate().map(way).map(|way| way.map(|side| side as f32)).collect();
            } else {
                let turn = for_ways(matrix);
                part.points = points.chunks_exact(3).map(|point| moved(matrix, three(point))).collect();
                let way = |way: &[f64]| super::unit(turned(&turn, three(way))).map(|side| side as f32);
                part.ways = ways.chunks_exact(3).map(way).collect();
            }
            let count = part.points.len();
            let corners: Vec<u32> = match shape.place("indices") {
                Some(at) => self.numbers(at, 1)?.into_iter().map(|corner| corner as u32).collect(),
                None => (0..count as u32).collect(),
            };
            part.faces = match mode {
                5 => (0..corners.len().saturating_sub(2))
                    .map(|at| [corners[at], corners[at + 1 + at % 2], corners[at + 2 - at % 2]])
                    .collect(),
                6 => corners.windows(2).skip(1).map(|two| [corners[0], two[0], two[1]]).collect(),
                _ => corners.as_chunks::<3>().0.to_vec(),
            };
            if is_mirrored {
                part.faces.iter_mut().for_each(|face| face.swap(1, 2));
            }
            if let Some(at) = shape.place("attributes.COLOR_0") {
                let wide =
                    if self.tree.list("accessors").get(at).and_then(|told| told.word("type")) == Some("VEC4") { 4 } else { 3 };
                let colour = |told: &[f64]| {
                    let [red, green, blue] = [0, 1, 2].map(|at| byte(shown(told[at] as f32)));
                    [red, green, blue, told.get(3).map_or(255, |solid| byte(*solid as f32))]
                };
                part.colours = self.numbers(at, wide)?.chunks_exact(wide).map(colour).collect();
            }
            let look = shape.place("material");
            let (picture, turn) = look.and_then(|look| self.skin_of(look)).unwrap_or_default();
            if let Some(at) = picture.and_then(|which| shape.place(&format!("attributes.TEXCOORD_{which}"))) {
                let [across, down, wide, high, angle] = turn;
                let (sine, cosine) = angle.sin_cos();
                let place = |told: &[f64]| {
                    let (x, y) = (told[0] * wide, told[1] * high);
                    [(x * cosine + y * sine + across) as f32, (y * cosine - x * sine + down) as f32]
                };
                part.places = self.numbers(at, 2)?.chunks_exact(2).map(place).collect();
            }
            part.ways.truncate(if part.ways.len() < count { 0 } else { count });
            part.places.truncate(if part.places.len() < count { 0 } else { count });
            part.colours.truncate(if part.colours.len() < count { 0 } else { count });
            part.look = look.map(|look| self.look(look));
            self.body.parts.push(part);
        }
        Ok(())
    }

    /// Which list of places the picture of a look uses, and how they are moved: right, down, wide, high, turned.
    fn skin_of(&self, look: usize) -> Option<(Option<usize>, [f64; 5])> {
        let look = self.tree.list("materials").get(look)?;
        let told = look
            .deep("pbrMetallicRoughness.baseColorTexture")
            .or_else(|| look.deep("extensions.KHR_materials_pbrSpecularGlossiness.diffuseTexture"))?;
        let turn = told.deep("extensions.KHR_texture_transform");
        let which = turn.and_then(|turn| turn.place("texCoord")).or_else(|| told.place("texCoord")).unwrap_or(0);
        let [across, down] = turn.and_then(|turn| turn.numbers("offset")).unwrap_or([0.0; 2]);
        let [wide, high] = turn.and_then(|turn| turn.numbers("scale")).unwrap_or([1.0; 2]);
        let angle = turn.and_then(|turn| turn.number("rotation")).unwrap_or(0.0);
        Some((Some(which), [across, down, wide, high, angle]))
    }

    fn look(&mut self, at: usize) -> usize {
        if let Some(&known) = self.looks.get(&at) {
            return known;
        }
        let mut look = Look { rough: 1.0, metal: 1.0, colour: [1.0; 4], ..Look::default() };
        let mut told = None;
        let mut has_relief = false;
        if let Some(material) = self.tree.list("materials").get(at) {
            material.word("name").unwrap_or_default().clone_into(&mut look.name);
            look.has_two_sides = material.deep("doubleSided") == Some(&Data::Truth(true));
            let older = material.deep("extensions.KHR_materials_pbrSpecularGlossiness");
            let plain = material.deep("pbrMetallicRoughness");
            let colour = plain.and_then(|plain| plain.numbers::<4>("baseColorFactor"));
            let colour = colour.or_else(|| older.and_then(|older| older.numbers("diffuseFactor"))).unwrap_or([1.0; 4]);
            look.colour = [shown(colour[0] as f32), shown(colour[1] as f32), shown(colour[2] as f32), colour[3] as f32];
            if material.word("alphaMode").unwrap_or("OPAQUE") == "OPAQUE" {
                look.colour[3] = 1.0;
            }
            look.metal = plain.and_then(|plain| plain.number("metallicFactor")).unwrap_or(1.0) as f32;
            look.rough = plain.and_then(|plain| plain.number("roughnessFactor")).unwrap_or(1.0) as f32;
            if older.is_some() {
                look.metal = 0.0;
            }
            let picture = plain.and_then(|plain| plain.place("baseColorTexture.index"));
            told = picture.or_else(|| older.and_then(|older| older.place("diffuseTexture.index")));
            let finer = ["normalTexture", "occlusionTexture", "emissiveTexture", "pbrMetallicRoughness.metallicRoughnessTexture"];
            has_relief = finer.iter().any(|name| material.deep(name).is_some())
                || material.numbers::<3>("emissiveFactor").is_some_and(|glow| glow != [0.0; 3]);
        }
        if has_relief {
            self.body.lose(RELIEF);
        }
        if let Some(texture) = told {
            match self.picture(texture) {
                Some(picture) => look.picture = Some(self.body.add_picture(picture)),
                None => self.body.lose(NO_PICTURE),
            }
        }
        self.body.looks.push(look);
        self.looks.insert(at, self.body.looks.len() - 1);
        self.body.looks.len() - 1
    }

    fn picture(&self, texture: usize) -> Option<Picture> {
        let texture = self.tree.list("textures").get(texture)?;
        let sources = ["source", "extensions.EXT_texture_webp.source"];
        sources.iter().filter_map(|name| texture.place(name)).find_map(|at| {
            let image = self.tree.list("images").get(at)?;
            let bytes = match image.word("uri") {
                Some(address) => bytes_at(self.folder, address)?,
                None => self.view(image.place("bufferView")?)?.0.to_vec(),
            };
            Picture::of(bytes)
        })
    }

    /// The bytes of a stretch and how far its things are apart.
    fn view(&self, at: usize) -> Option<(&[u8], Option<usize>)> {
        let view = self.tree.list("bufferViews").get(at)?;
        let buffer = self.buffers.get(view.place("buffer")?)?;
        let begin = view.place("byteOffset").unwrap_or(0);
        Some((
            buffer.get(begin..begin.checked_add(view.place("byteLength")?)?)?,
            view.place("byteStride").filter(|step| *step > 0),
        ))
    }

    /// The numbers of a list of things with so many each.
    fn numbers(&self, at: usize, wide: usize) -> Result<Vec<f64>> {
        let broken = || Error::Damaged(format!("list {at} of its numbers is not whole"));
        let told = self.tree.list("accessors").get(at).ok_or_else(broken)?;
        let sides = match told.word("type") {
            Some("SCALAR") => 1,
            Some("VEC2") => 2,
            Some("VEC3") => 3,
            Some("VEC4") => 4,
            Some("MAT4") => 16,
            _ => return Err(broken()),
        };
        let count = told.place("count").unwrap_or(0);
        // Many bodies can point to one list, and one without bytes can be of any length: it is all zeros.
        let weight = if told.place("bufferView").is_some() { 1 } else { 16 };
        self.taken.set(self.taken.get().saturating_add(count.saturating_mul(sides * weight)));
        if sides != wide || self.taken.get() > MOST {
            return Err(broken());
        }
        let kind = told.place("componentType").unwrap_or(5126);
        let is_part = told.deep("normalized") == Some(&Data::Truth(true));
        let list = |view: usize, begin: usize, kind: usize, wide: usize, count: usize, is_part: bool| {
            let size = match kind {
                5120 | 5121 => 1,
                5122 | 5123 => 2,
                _ => 4,
            };
            let (bytes, step) = self.view(view)?;
            let bytes = bytes.get(begin..)?;
            let step = step.unwrap_or(size * wide);
            if count > 0 && (count - 1).checked_mul(step)?.checked_add(size * wide)? > bytes.len() {
                return None;
            }
            let number = |at: usize| {
                let bytes = &bytes[at..at + size];
                match kind {
                    5120 if is_part => (f64::from(bytes[0] as i8) / 127.0).max(-1.0),
                    5120 => f64::from(bytes[0] as i8),
                    5121 if is_part => f64::from(bytes[0]) / 255.0,
                    5121 => f64::from(bytes[0]),
                    5122 if is_part => (f64::from(i16::from_le_bytes([bytes[0], bytes[1]])) / 32767.0).max(-1.0),
                    5122 => f64::from(i16::from_le_bytes([bytes[0], bytes[1]])),
                    5123 if is_part => f64::from(u16::from_le_bytes([bytes[0], bytes[1]])) / 65535.0,
                    5123 => f64::from(u16::from_le_bytes([bytes[0], bytes[1]])),
                    5125 => f64::from(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
                    _ => f64::from(f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
                }
            };
            Some(
                (0..count)
                    .flat_map(|thing| (0..wide).map(move |side| thing * step + side * size))
                    .map(number)
                    .collect::<Vec<_>>(),
            )
        };
        let begin = told.place("byteOffset").unwrap_or(0);
        let mut numbers = match told.place("bufferView") {
            Some(view) => list(view, begin, kind, wide, count, is_part).ok_or_else(broken)?,
            None => vec![0.0; count * wide],
        };
        // Some of them are told anew.
        if let Some(few) = told.deep("sparse") {
            let many = few.place("count").unwrap_or(0).min(count);
            let of = |name: &str, kind: usize, wide: usize, is_part: bool| {
                let part = few.deep(name)?;
                list(part.place("bufferView")?, part.place("byteOffset").unwrap_or(0), kind, wide, many, is_part)
            };
            let kind_of_places = few.place("indices.componentType").unwrap_or(5125);
            let places = of("indices", kind_of_places, 1, false).ok_or_else(broken)?;
            let values = of("values", kind, wide, is_part).ok_or_else(broken)?;
            for (place, value) in places.iter().zip(values.chunks_exact(wide)) {
                let at = *place as usize * wide;
                numbers.get_mut(at..at + wide).ok_or_else(broken)?.copy_from_slice(value);
            }
        }
        Ok(numbers)
    }
}

pub fn is_scene(text: &str) -> bool {
    let start = text.trim_start_matches('\u{feff}').trim_start();
    start.starts_with('{')
        && start.contains("\"asset\"")
        && ["\"meshes\"", "\"scenes\"", "\"accessors\""].iter().any(|name| start.contains(name))
}

/// The bytes of a GLB in the making, and what tells of them.
#[derive(Default)]
struct Store {
    bytes: Vec<u8>,
    views: Vec<String>,
    lists: Vec<String>,
}

impl Store {
    fn view(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        self.bytes.resize(self.bytes.len().next_multiple_of(4), 0);
        let target = target.map_or(String::new(), |target| format!(",\"target\":{target}"));
        self.views.push(format!("{{\"buffer\":0,\"byteOffset\":{},\"byteLength\":{}{target}}}", self.bytes.len(), bytes.len()));
        self.bytes.extend_from_slice(bytes);
        self.views.len() - 1
    }

    fn list(&mut self, bytes: &[u8], target: u32, told: &str) -> usize {
        let view = self.view(bytes, Some(target));
        self.lists.push(format!("{{\"bufferView\":{view},{told}}}"));
        self.lists.len() - 1
    }
}

fn quoted(text: &str) -> String {
    write_json_short(&Data::text(text))
}

pub fn write(body: &Body) -> Result<Vec<u8>> {
    const CORNERS: u32 = 34963;
    const POINTS: u32 = 34962;
    let mut store = Store::default();
    let (mut meshes, mut nodes) = (Vec::new(), Vec::new());
    for part in &body.parts {
        let count = part.points.len();
        let bytes: Vec<u8> = part.points.iter().flatten().flat_map(|side| (*side as f32).to_le_bytes()).collect();
        let edge = |pick: fn(f32, f32) -> f32, from: f32| {
            let sides: [f32; 3] = std::array::from_fn(|at| part.points.iter().map(|point| point[at] as f32).fold(from, pick));
            format!("[{},{},{}]", sides[0], sides[1], sides[2])
        };
        let (least, most) = (edge(f32::min, f32::INFINITY), edge(f32::max, f32::NEG_INFINITY));
        let told = format!("\"componentType\":5126,\"count\":{count},\"type\":\"VEC3\",\"min\":{least},\"max\":{most}");
        let mut lists = format!("\"POSITION\":{}", store.list(&bytes, POINTS, &told));
        if !part.ways.is_empty() {
            let bytes: Vec<u8> = part.ways.iter().flatten().flat_map(|side| side.to_le_bytes()).collect();
            let told = format!("\"componentType\":5126,\"count\":{count},\"type\":\"VEC3\"");
            lists += &format!(",\"NORMAL\":{}", store.list(&bytes, POINTS, &told));
        }
        if !part.places.is_empty() {
            let bytes: Vec<u8> = part.places.iter().flatten().flat_map(|side| side.to_le_bytes()).collect();
            let told = format!("\"componentType\":5126,\"count\":{count},\"type\":\"VEC2\"");
            lists += &format!(",\"TEXCOORD_0\":{}", store.list(&bytes, POINTS, &told));
        }
        if !part.colours.is_empty() {
            // In light, eight bits would not tell the dark ones apart.
            let fine = |part: f32| ((part * 65535.0).round() as u16).to_le_bytes();
            let colour = |[red, green, blue, solid]: &[u8; 4]| {
                let part = |part: &u8| fine(light(f32::from(*part) / 255.0));
                [part(red), part(green), part(blue), fine(f32::from(*solid) / 255.0)].concat()
            };
            let bytes: Vec<u8> = part.colours.iter().flat_map(colour).collect();
            let told = format!("\"componentType\":5123,\"normalized\":true,\"count\":{count},\"type\":\"VEC4\"");
            lists += &format!(",\"COLOR_0\":{}", store.list(&bytes, POINTS, &told));
        }
        // The last number of a kind means something else.
        let (kind, bytes): (u32, Vec<u8>) = if count < usize::from(u16::MAX) {
            (5123, part.faces.iter().flatten().flat_map(|corner| (*corner as u16).to_le_bytes()).collect())
        } else {
            (5125, part.faces.iter().flatten().flat_map(|corner| corner.to_le_bytes()).collect())
        };
        let told = format!("\"componentType\":{kind},\"count\":{},\"type\":\"SCALAR\"", part.faces.len() * 3);
        let corners = store.list(&bytes, CORNERS, &told);
        // A plain body shows its colours without a tint.
        let look = part.look.unwrap_or(body.looks.len());
        let name = if part.name.is_empty() { &body.name } else { &part.name };
        nodes.push(format!("{{\"mesh\":{},\"name\":{}}}", meshes.len(), quoted(name)));
        meshes.push(format!(
            "{{\"name\":{},\"primitives\":[{{\"attributes\":{{{lists}}},\"indices\":{corners},\"material\":{look}}}]}}",
            quoted(name)
        ));
    }
    let mut looks: Vec<String> = Vec::new();
    let is_clear = |look: usize| {
        let parts = body.parts.iter().filter(|part| part.look == Some(look));
        parts.flat_map(|part| &part.colours).any(|colour| colour[3] < 255)
    };
    for (at, look) in body.looks.iter().enumerate() {
        let picture = look.picture.map_or(String::new(), |at| format!(",\"baseColorTexture\":{{\"index\":{at}}}"));
        let is_clear = look.colour[3] < 1.0 || is_clear(at);
        looks.push(look_text(look, &picture, is_clear));
    }
    if body.parts.iter().any(|part| part.look.is_none()) {
        let has_colours = body.parts.iter().any(|part| part.look.is_none() && !part.colours.is_empty());
        let colour = if has_colours { [1.0; 4] } else { super::PLAIN };
        looks.push(look_text(&Look { colour, ..Look::default() }, "", false));
    }
    let mut extra = "";
    let (mut images, mut textures) = (Vec::new(), Vec::new());
    for picture in &body.pictures {
        let is_new = picture.kind == Kind::WebP;
        let known = if matches!(picture.kind, Kind::Png | Kind::Jpeg | Kind::WebP) {
            Some(picture.clone())
        } else {
            super::as_png(picture)
        };
        let Some(known) = known else { return Err(Error::Lacks("picture")) };
        let view = store.view(&known.bytes, None);
        let at = images.len();
        images.push(format!("{{\"bufferView\":{view},\"mimeType\":\"{}\"}}", known.name()));
        textures.push(if is_new {
            extra = ",\"extensionsUsed\":[\"EXT_texture_webp\"],\"extensionsRequired\":[\"EXT_texture_webp\"]";
            format!("{{\"extensions\":{{\"EXT_texture_webp\":{{\"source\":{at}}}}}}}")
        } else {
            format!("{{\"source\":{at}}}")
        });
    }
    let list = |name: &str, things: &[String]| {
        if things.is_empty() { String::new() } else { format!(",\"{name}\":[{}]", things.join(",")) }
    };
    let every: Vec<String> = (0..nodes.len()).map(|at| at.to_string()).collect();
    store.bytes.resize(store.bytes.len().next_multiple_of(4), 0);
    let mut text = format!(
        "{{\"asset\":{{\"version\":\"2.0\",\"generator\":\"Converthing\"}},\"scene\":0,\"scenes\":[{{\"name\":{},\"nodes\":[{}]}}]{}{}{}{}{}{}{}{extra},\
         \"buffers\":[{{\"byteLength\":{}}}]}}",
        quoted(&body.name),
        every.join(","),
        list("nodes", &nodes),
        list("meshes", &meshes),
        list("materials", &looks),
        list("textures", &textures),
        list("images", &images),
        list("accessors", &store.lists),
        list("bufferViews", &store.views),
        store.bytes.len()
    );
    while !text.len().is_multiple_of(4) {
        text.push(' ');
    }
    let length = 12 + 8 + text.len() + 8 + store.bytes.len();
    let Ok(length) = u32::try_from(length) else { return Err(Error::Unsupported("bodies of more than 4 GB as GLB".into())) };
    let mut out = MAGIC.to_vec();
    out.extend([2_u32.to_le_bytes(), length.to_le_bytes(), (text.len() as u32).to_le_bytes(), JSON.to_le_bytes()].concat());
    out.extend(text.as_bytes());
    out.extend([(store.bytes.len() as u32).to_le_bytes(), BYTES.to_le_bytes()].concat());
    out.extend(store.bytes);
    Ok(out)
}

fn look_text(look: &Look, picture: &str, is_clear: bool) -> String {
    let [red, green, blue, solid] = look.colour;
    let clear = if is_clear { ",\"alphaMode\":\"BLEND\"" } else { "" };
    // Bodies from printers and scanners are not always closed.
    let sides = if look.has_two_sides || look.name.is_empty() { ",\"doubleSided\":true" } else { "" };
    let name = if look.name.is_empty() { String::new() } else { format!("\"name\":{},", quoted(&look.name)) };
    format!(
        "{{{name}\"pbrMetallicRoughness\":{{\"baseColorFactor\":[{},{},{},{solid}]{picture},\"metallicFactor\":{},\"roughnessFactor\":{}}}{clear}{sides}}}",
        light(red),
        light(green),
        light(blue),
        look.metal,
        look.rough
    )
}

/// The scene in one JSON with all of it inside, as tests need it.
#[cfg(test)]
fn as_text(glb: &[u8]) -> String {
    let (text, bytes) = whole(glb).unwrap();
    let bytes = crate::writing::base64(&bytes.unwrap());
    let address = format!("\"buffers\":[{{\"uri\":\"data:application/octet-stream;base64,{bytes}\",");
    text.replace("\"buffers\":[{", &address)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{cube, volume};
    use super::*;

    #[test]
    fn a_scene_as_text_a_turned_node_and_a_mirrored_one() {
        let body = Body { name: "a \"b\"".into(), parts: vec![cube([1.0, 2.0, 3.0])], ..Body::default() };
        let glb = write(&body).unwrap();
        assert_eq!((glb.len() % 4, &glb[..4]), (0, MAGIC));
        let text = as_text(&glb);
        assert!(is_scene(&text));
        let read_again = read(text.as_bytes(), Path::new("")).unwrap();
        assert_eq!((read_again.name.as_str(), read_again.parts[0].name.as_str()), ("a \"b\"", "box"));
        let turned =
            text.replace("\"mesh\":0,", "\"mesh\":0,\"rotation\":[0,0,0.70710678118,0.70710678118],\"translation\":[5,0,0],");
        let part = read(turned.as_bytes(), Path::new("")).unwrap().parts.remove(0);
        let right = part.points.iter().map(|point| point[0]).fold(f64::MIN, f64::max);
        assert!((right - 5.0).abs() < 1e-6 && (volume(&part) - 6.0).abs() < 1e-6);
        let mirrored = text.replace("\"mesh\":0,", "\"mesh\":0,\"scale\":[-1,1,2],");
        let part = read(mirrored.as_bytes(), Path::new("")).unwrap().parts.remove(0);
        assert!((volume(&part) - 12.0).abs() < 1e-6);
    }

    #[test]
    fn a_list_without_bytes_cannot_fill_the_memory() {
        let text = |shapes: usize| {
            let shapes = vec![r#"{"attributes":{"POSITION":0}}"#; shapes].join(",");
            let lists = r#"[{"componentType":5126,"count":20000,"type":"VEC3"}]"#;
            format!(r#"{{"accessors":{lists},"meshes":[{{"primitives":[{shapes}]}}]}}"#)
        };
        assert!(read(text(2).as_bytes(), Path::new("")).is_ok());
        assert!(read(text(3).as_bytes(), Path::new("")).is_err());
    }

    #[test]
    fn colours_stay_what_they_were() {
        let mut part = cube([1.0; 3]);
        part.colours = (0..8).map(|at| [at * 3, 100 + at, 250, 255]).collect();
        let look = Look { name: "skin".into(), colour: [0.2, 0.4, 0.6, 0.5], metal: 0.25, rough: 0.5, ..Look::default() };
        part.look = Some(0);
        let body = Body { parts: vec![part.clone()], looks: vec![look], ..Body::default() };
        let again = read(&write(&body).unwrap(), Path::new("")).unwrap();
        assert_eq!(again.parts[0].colours, part.colours);
        assert!(again.looks[0].colour.iter().zip([0.2, 0.4, 0.6, 0.5]).all(|(one, other)| (one - other).abs() < 1e-4));
        assert_eq!((again.looks[0].metal, again.looks[0].rough), (0.25, 0.5));
    }

    #[test]
    fn what_is_cut_off_is_told() {
        let glb = write(&Body { parts: vec![cube([1.0; 3])], ..Body::default() }).unwrap();
        assert!(read(&glb[..glb.len() - 8], Path::new("")).is_err());
        assert!(read(b"{\"asset\":{}}", Path::new("")).unwrap().parts.is_empty());
    }
}
