//! Drawings of CAD programs and for cutting machines (DXF): reads them, seen from above, as an SVG in millimetres, and writes
//! them.

pub mod curve;
mod draw;
mod hatch;
mod tags;
mod text;
mod way;
mod write;

use std::collections::HashMap;

use crate::charset::Charset;
use crate::error::{Error, Result};
use crate::vector::Color;
use tags::{Entity, PACKED, Tag};
pub use write::write;

/// Whether a file begins like one, as text or packed.
pub fn is_one(head: &[u8]) -> bool {
    if head.starts_with(PACKED) {
        return true;
    }
    let text = String::from_utf8_lossy(&head[..head.len().min(4096)]);
    let mut lines = text.trim_start_matches('\u{FEFF}').lines().map(str::trim);
    // Words aside may stand first.
    let mut next = || loop {
        let (code, value) = (lines.next()?, lines.next()?);
        if code != "999" {
            return Some((code, value));
        }
    };
    next() == Some(("0", "SECTION")) && matches!(next(), Some(("2", _)))
}

/// The drawing as an SVG, and what is missing in it.
pub fn as_svg(data: &[u8]) -> Result<(String, Vec<String>)> {
    if data.starts_with(PACKED) {
        // What it says of its letters is needed to read them.
        let tags = tags::of_bytes(data, None);
        let head = File::read(&tags);
        let is_new = head.told("$ACADVER").is_some_and(|version| version >= "AC1021");
        let page = head.told("$DWGCODEPAGE").map(|page| page.to_ascii_lowercase().replace("ansi_", "windows-"));
        let charset = page.filter(|_| !is_new).and_then(|page| Charset::named(&page));
        let tags = if charset.is_some() { tags::of_bytes(data, charset) } else { tags };
        return draw::whole(&File::read(&tags));
    }
    let text = tags::text(data);
    let tags = tags::of_text(&text)?;
    let file = File::read(&tags);
    if file.entities.is_empty() && file.blocks.is_empty() { Err(Error::Lacks("drawing")) } else { draw::whole(&file) }
}

/// How many objects of each kind it has, those in its blocks among them.
pub fn counted(data: &[u8]) -> Result<HashMap<String, usize>> {
    let text;
    let tags = if data.starts_with(PACKED) {
        tags::of_bytes(data, None)
    } else {
        text = tags::text(data);
        tags::of_text(&text)?
    };
    let file = File::read(&tags);
    let mut counts = HashMap::new();
    for entity in file.entities.iter().chain(file.blocks.values().flat_map(|block| &block.entities)) {
        *counts.entry(entity.kind.to_owned()).or_default() += 1;
    }
    Ok(counts)
}

struct File<'a> {
    /// The values of the head by their names.
    head: HashMap<&'a str, &'a [Tag<'a>]>,
    layers: HashMap<String, Layer>,
    lines: HashMap<String, Vec<f64>>,
    styles: HashMap<String, Style>,
    blocks: HashMap<String, Block<'a>>,
    entities: Vec<Entity<'a>>,
}

struct Block<'a> {
    start: crate::vector::Point,
    entities: Vec<Entity<'a>>,
}

#[derive(Clone, Debug)]
struct Layer {
    name: String,
    color: Color,
    is_hidden: bool,
    is_locked: bool,
    lines: String,
    /// In hundredths of a millimetre.
    weight: i64,
}

#[derive(Clone, Debug)]
pub struct Style {
    family: String,
    is_bold: bool,
    is_slanted: bool,
    wide: f64,
    /// Whether its letters are lines, as only CAD programs have them.
    is_own: bool,
}

impl Default for Style {
    fn default() -> Self {
        Self { family: "Arial".into(), is_bold: false, is_slanted: false, wide: 1.0, is_own: false }
    }
}

impl<'a> File<'a> {
    fn read(tags: &'a [Tag<'a>]) -> Self {
        let mut file = Self {
            head: HashMap::new(),
            layers: HashMap::new(),
            lines: HashMap::new(),
            styles: HashMap::new(),
            blocks: HashMap::new(),
            entities: Vec::new(),
        };
        let all = Entity::all(tags);
        let mut section = "";
        let mut block: Option<(&str, Block)> = None;
        for entity in all {
            match (section, entity.kind) {
                (_, "SECTION") => {
                    section = entity.text(2).unwrap_or_default().trim();
                    if section == "HEADER" {
                        file.read_head(entity.tags);
                    }
                }
                (_, "ENDSEC") => section = "",
                ("TABLES", kind) => file.read_table(kind, entity),
                ("BLOCKS", "BLOCK") => {
                    let start = entity.point(10).unwrap_or(crate::vector::Point { x: 0.0, y: 0.0 });
                    block = Some((entity.text(2).unwrap_or_default(), Block { start, entities: Vec::new() }));
                }
                ("BLOCKS", "ENDBLK") => {
                    if let Some((name, block)) = block.take() {
                        file.blocks.insert(name.trim().to_lowercase(), block);
                    }
                }
                ("BLOCKS", _) => block.iter_mut().for_each(|(_, block)| block.entities.push(entity)),
                // The oldest files have nothing but these.
                ("ENTITIES", _) => file.entities.push(entity),
                _ => {}
            }
        }
        file
    }

    fn read_head(&mut self, tags: &'a [Tag<'a>]) {
        let names: Vec<usize> = (0..tags.len()).filter(|&at| tags[at].code == 9).collect();
        let ends = names.iter().skip(1).copied().chain([tags.len()]);
        for (&from, to) in names.iter().zip(ends) {
            self.head.insert(tags[from].value.trim(), &tags[from + 1..to]);
        }
    }

    fn read_table(&mut self, kind: &str, entity: Entity) {
        let Some(name) = entity.text(2).map(|name| name.trim().to_owned()) else { return };
        let key = name.to_lowercase();
        match kind {
            "LAYER" => {
                let index = entity.whole(62);
                // Those are for the measures of the program and are never printed.
                let is_aside = key == "defpoints" || entity.number(290) == Some(0.0);
                let layer = Layer {
                    name: text::numbered(&name),
                    color: color(entity.number(420), index.abs()).unwrap_or(BLACK),
                    is_hidden: index < 0 || entity.whole(70) & 1 != 0 || is_aside,
                    is_locked: entity.whole(70) & 4 != 0,
                    lines: entity.text(6).unwrap_or_default().trim().to_lowercase(),
                    weight: entity.or(370, -3.0) as i64,
                };
                self.layers.insert(key, layer);
            }
            "LTYPE" => {
                self.lines.insert(key, entity.numbers(49));
            }
            "STYLE" => {
                let file = entity.text(3).unwrap_or_default().trim().to_lowercase();
                // The name of the font itself, with marks for a bold and a slanted one.
                let family = entity.tags.iter().skip_while(|tag| tag.code != 1001 || tag.value.trim() != "ACAD");
                let family = family.clone().find(|tag| tag.code == 1000).map(|tag| tag.value.trim().to_owned());
                let marks = entity.whole(1071);
                let stem = file.rsplit(['/', std::path::MAIN_SEPARATOR]).next().unwrap_or_default();
                let is_own = family.as_ref().is_none_or(String::is_empty) && !stem.ends_with(".ttf") && !stem.ends_with(".otf");
                let is_marked = |mark: &str| stem.trim_end_matches(".ttf").ends_with(mark);
                let style = Style {
                    is_bold: marks & 0x0200_0000 != 0 || is_marked("bd") || is_marked("bi"),
                    is_slanted: marks & 0x0100_0000 != 0
                        || is_marked("i") && ["arial", "times", "cour"].iter().any(|own| stem.starts_with(own))
                        || is_marked("bi"),
                    family: family.filter(|family| !family.is_empty()).unwrap_or_else(|| family_of(stem)),
                    wide: entity.or(41, 1.0).clamp(0.1, 10.0),
                    is_own: is_own && !stem.is_empty(),
                };
                self.styles.insert(key, style);
            }
            _ => {}
        }
    }

    fn told(&self, name: &str) -> Option<&'a str> {
        self.head.get(name)?.first().map(|tag| tag.value.trim())
    }

    fn number(&self, name: &str) -> Option<f64> {
        self.head.get(name)?.first()?.number()
    }
}

/// The file in which Windows keeps a font, as far as it is known. Programs that know fonts by name do not look at it.
pub fn file_of(family: &str, is_bold: bool, is_slanted: bool) -> String {
    const LONG: [&str; 4] = ["", "bd", "i", "bi"];
    const SHORT: [&str; 4] = ["", "b", "i", "z"];
    let (start, marks) = match family {
        "Arial" => ("arial", LONG),
        "Times New Roman" => ("times", LONG),
        "Courier New" => ("cour", LONG),
        "Calibri" => ("calibri", SHORT),
        "Verdana" => ("verdana", SHORT),
        "Georgia" => ("georgia", SHORT),
        "Tahoma" => ("tahoma", ["", "bd", "", "bd"]),
        other => return format!("{other}.ttf"),
    };
    format!("{start}{}.ttf", marks[usize::from(is_bold) + 2 * usize::from(is_slanted)])
}

/// The family that a file of a font holds.
pub fn family_of(file: &str) -> String {
    let stem = file.trim().trim_end_matches(".ttf").trim_end_matches(".TTF");
    let small = stem.to_lowercase();
    let known = [
        ("arialn", "Arial Narrow"),
        ("ariblk", "Arial Black"),
        ("arial", "Arial"),
        ("times", "Times New Roman"),
        ("cour", "Courier New"),
        ("calibri", "Calibri"),
        ("cambria", "Cambria"),
        ("consola", "Consolas"),
        ("comic", "Comic Sans MS"),
        ("georgia", "Georgia"),
        ("segoeui", "Segoe UI"),
        ("tahoma", "Tahoma"),
        ("trebuc", "Trebuchet MS"),
        ("verdana", "Verdana"),
        ("isocpeur", "ISOCPEUR"),
    ];
    match known.iter().find(|(start, _)| small.starts_with(start) && !stem.contains(' ')) {
        Some((_, family)) => (*family).to_owned(),
        None if small.is_empty()
            || small.ends_with(".shx")
            || !file.to_lowercase().ends_with(".ttf") && !stem.contains(char::is_uppercase) =>
        {
            "Arial".into()
        }
        None => stem.to_owned(),
    }
}

const BLACK: Color = Color::Gray(0.0);

/// The colour itself, or by its number.
fn color(whole: Option<f64>, index: i64) -> Option<Color> {
    match whole {
        Some(told) if told >= 0.0 => {
            let told = told as u32;
            Some(Color::Rgb([told >> 16 & 0xFF, told >> 8 & 0xFF, told & 0xFF].map(|part| f64::from(part) / 255.0)))
        }
        _ => (1..=255).contains(&index).then(|| tone(index)),
    }
}

/// The colours that CAD programs number. The seventh is white on their dark ground and black on paper.
pub fn tone(index: i64) -> Color {
    const LEVELS: [f64; 5] = [255.0, 189.0, 129.0, 104.0, 79.0];
    let parts = match index {
        1 => [255.0, 0.0, 0.0],
        2 => [255.0, 255.0, 0.0],
        3 => [0.0, 255.0, 0.0],
        4 => [0.0, 255.0, 255.0],
        5 => [0.0, 0.0, 255.0],
        6 => [255.0, 0.0, 255.0],
        8 => [128.0; 3],
        9 => [192.0; 3],
        10..=249 => {
            let (turn, level) = ((index / 10 - 1) as f64 / 4.0, LEVELS[(index % 10 / 2) as usize]);
            // Of a circle of six parts, how much there is of red, green and blue.
            let share = |shift: f64| ((turn + shift).rem_euclid(6.0) - 3.0).abs() - 1.0;
            let shares = [share(0.0), share(-2.0 + 6.0), share(2.0)].map(|share| share.clamp(0.0, 1.0));
            let pale = if index % 2 == 1 { 2.0 / 3.0 } else { 0.0 };
            shares.map(|share| (level * (pale + (1.0 - pale) * share)).floor())
        }
        250 => [51.0; 3],
        251 => [80.0; 3],
        252 => [105.0; 3],
        253 => [130.0; 3],
        254 => [190.0; 3],
        255 => [255.0; 3],
        _ => return BLACK,
    };
    Color::Rgb(parts.map(|part| part / 255.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_colours() {
        let bytes = |index: i64| match tone(index) {
            Color::Rgb(parts) => parts.map(|part| (part * 255.0).round() as u8),
            _ => [0; 3],
        };
        assert_eq!(bytes(10), [255, 0, 0]);
        assert_eq!(bytes(30), [255, 127, 0]);
        assert_eq!(bytes(50), [255, 255, 0]);
        assert_eq!(bytes(90), [0, 255, 0]);
        assert_eq!(bytes(130), [0, 255, 255]);
        assert_eq!(bytes(170), [0, 0, 255]);
        assert_eq!(bytes(210), [255, 0, 255]);
        assert_eq!(bytes(12), [189, 0, 0]);
        assert_eq!(bytes(11), [255, 170, 170]);
        assert_eq!(bytes(7), [0; 3]);
    }

    #[test]
    fn a_dxf_is_known_by_its_first_lines() {
        assert!(is_one(b"  0\r\nSECTION\r\n  2\r\nHEADER\r\n"));
        assert!(is_one(b"999\nmade by hand\n0\nSECTION\n2\nENTITIES\n"));
        assert!(!is_one(b"0\nSECTION of a list\n"));
        assert!(!is_one(b"0\n1\n2\n3\n"));
    }

    #[test]
    fn families_of_files() {
        assert_eq!(family_of("arialbd.ttf"), "Arial");
        assert_eq!(family_of(&file_of("Times New Roman", true, true)), "Times New Roman");
        assert_eq!(family_of(&file_of("Some Sans", false, true)), "Some Sans");
        assert_eq!(family_of("txt.shx"), "Arial");
        assert_eq!(family_of("Century Gothic"), "Century Gothic");
        assert_eq!(family_of("romans"), "Arial");
    }
}
