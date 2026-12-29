//! All that stands on a page, for whoever makes a document of it: words with their look, lines, boxes, drawings, pictures and
//! links. Places are told from the upper left corner, and down is more.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use super::color::Space;
use super::file::File;
use super::font::text_string;
use super::limits::Limits;
use super::object::{Dict, Object};
use super::page::{self, Painter, Seen};
use super::{Frame, Source, Written, hidden_layers, image, page_frame};
use crate::error::{Error, Result};
use crate::matrix::{Bounds, Matrix};
use crate::media::png;
use crate::profile::Profile;
use crate::vector::{Color, Image, Pixels, Point};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Area {
    pub fn width(self) -> f64 {
        self.right - self.left
    }

    pub fn height(self) -> f64 {
        self.bottom - self.top
    }

    pub fn with(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    pub fn grown(self, by: f64) -> Self {
        Self { left: self.left - by, top: self.top - by, right: self.right + by, bottom: self.bottom + by }
    }

    pub fn touches(self, other: Self) -> bool {
        self.left <= other.right && other.left <= self.right && self.top <= other.bottom && other.top <= self.bottom
    }

    /// Whether the middle of the other one lies in it.
    pub fn holds(self, other: Self) -> bool {
        let (x, y) = ((other.left + other.right) / 2.0, (other.top + other.bottom) / 2.0);
        (self.left..=self.right).contains(&x) && (self.top..=self.bottom).contains(&y)
    }
}

/// Letters without room between them, or some that the file tells at once.
#[derive(Clone, Debug, Default)]
pub struct Word {
    pub text: String,
    /// Of a word that is turned, where it stands once the page is turned until its line runs across.
    pub area: Area,
    /// Where its letters stand.
    pub base: f64,
    pub size: f64,
    /// Of its font.
    pub family: Rc<str>,
    pub colour: Option<Color>,
    pub is_bold: bool,
    pub is_italic: bool,
    pub is_even: bool,
    pub is_struck: bool,
    pub is_under: bool,
    /// Against the clock, in degrees.
    pub turn: i32,
    pub tag: Option<u32>,
    pub is_outside: bool,
    /// Whether a space of the file follows.
    pub has_space: bool,
    pub link: Option<Rc<str>>,
    /// The note it leads to, once somebody found that.
    pub note: Option<usize>,
}

pub struct Sheet {
    pub width: f64,
    pub height: f64,
    /// In the order in which they were painted.
    pub words: Vec<Word>,
    pub lines: Vec<Area>,
    pub boxes: Vec<Area>,
    pub drawn: Vec<Area>,
    pub pictures: Vec<Shown>,
    /// Whether some links lead to another place of the file.
    pub has_inner_links: bool,
    /// How much there is, without the text itself.
    pub written: Written,
    /// From the measures of the file to those of the page as it is seen, up being more.
    matrix: Matrix,
}

/// A picture on a page.
pub struct Shown {
    pub area: Area,
    pub tag: Option<u32>,
    pub is_outside: bool,
    /// Whether it stands upright and whole, so that its own dots are what the page shows.
    pub is_plain: bool,
    seen: Seen,
}

/// How far letters reach over and below the line they stand on, in parts of their size.
pub const ABOVE: f64 = 0.75;
pub const BELOW: f64 = 0.2;

impl Sheet {
    pub fn of(source: &Source, number: usize) -> Result<Self> {
        let (file, page) = (&source.file, &source.pages.get(number).ok_or(Error::Lacks("page of that number"))?.dict);
        let Frame { width, height, matrix, shown } = page_frame(file, page);
        file.check_copying()?;
        let (hidden, limits) = (hidden_layers(file, &file.catalog()), Limits::new());
        let mut painter = Painter::new(file, &hidden, &limits, matrix, shown);
        painter.reading = Some(page::Reading::of_all());
        painter.run(&page::content(file, page)?, &file.dict(page.get("Resources")));
        painter.annotations(page);
        let reading = painter.reading.unwrap_or_default();
        let look = reading.look.unwrap_or_default();
        let down =
            |area: Bounds| Area { left: area.left, top: height - area.top, right: area.right, bottom: height - area.bottom };
        let all = |areas: Vec<Bounds>| areas.into_iter().map(down).collect();

        let mut written = Written { pictures: reading.pictures / (width * height), ..Written::default() };
        let mut words = Vec::new();
        for word in &reading.words {
            let Some(place) = Place::of(word, width, height) else { continue };
            let letters = word.text.chars().filter(|letter| !letter.is_whitespace()).count();
            *if word.is_seen { &mut written.seen } else { &mut written.unseen } += letters;
            written.unknown += word.unknown;
            words.extend(parted(word, place));
        }
        let (links, inner) = links(file, page, matrix);
        let has_inner_links = !inner.is_empty();
        for (area, address) in links {
            let area = down(area);
            for word in words.iter_mut().filter(|word: &&mut Word| word.turn == 0 && area.holds(word.area)) {
                word.link = Some(address.clone());
            }
        }
        let lines: Vec<Area> = all(look.lines);
        mark(&mut words, &lines);
        for area in inner.into_iter().map(down) {
            // The line under a link belongs to that.
            words.iter_mut().filter(|word| area.holds(word.area)).for_each(|word| word.is_under = false);
            words.retain(|word| !(is_way_back(&word.text) && area.holds(word.area)));
        }
        let pictures = look.pictures.into_iter().map(|seen| Shown {
            area: down(seen.area),
            tag: seen.tag,
            is_outside: seen.is_outside,
            is_plain: is_plain(&seen),
            seen,
        });
        Ok(Self {
            width,
            height,
            words,
            lines,
            boxes: all(look.boxes),
            drawn: all(look.drawn),
            pictures: pictures.collect(),
            has_inner_links,
            written,
            matrix,
        })
    }
}

impl Sheet {
    /// Where something stands whose corners the file tells.
    pub fn area_of(&self, [left, bottom, right, top]: [f64; 4]) -> Option<Area> {
        let around = Bounds::around([(left, bottom), (right, top)].map(|(x, y)| self.matrix.apply(x, y)))?;
        let area =
            Area { left: around.left, top: self.height - around.top, right: around.right, bottom: self.height - around.bottom };
        let own = Area {
            left: area.left.max(0.0),
            top: area.top.max(0.0),
            right: area.right.min(self.width),
            bottom: area.bottom.min(self.height),
        };
        (own.width() > 0.0 && own.height() > 0.0).then_some(own)
    }
}

/// Finds the lines through words and those under them.
fn mark(words: &mut [Word], lines: &[Area]) {
    /// More lines are a drawing, or a table of many cells.
    const MOST: usize = 3000;
    if lines.len() > MOST {
        return;
    }
    for line in lines.iter().filter(|line| line.width() > 4.0 * line.height()) {
        let own = |word: &&mut Word| {
            let area = word.area;
            let is_along = area.left > line.left - 1.5 && area.right < line.right + 1.5;
            word.turn == 0 && is_along && line.height() < 0.2 * word.size && (area.top..area.bottom).contains(&line.top)
        };
        let mut found: Vec<&mut Word> = words.iter_mut().filter(own).collect();
        let reach = found.iter().map(|word| word.area).reduce(Area::with);
        // Lines that go on where no letters are part a page or a table.
        if !reach.is_some_and(|reach| line.width() < reach.width() + 3.0) {
            continue;
        }
        for word in &mut found {
            let over = (word.base - (line.top + line.bottom) / 2.0) / word.size;
            word.is_struck |= (0.15..0.5).contains(&over);
            word.is_under |= (-0.3..0.05).contains(&over) && word.link.is_none();
        }
    }
}

/// Where a word stands on its page.
pub(super) struct Place {
    pub degrees: i32,
    pub left: f64,
    pub right: f64,
    pub base: f64,
    pub size: f64,
}

impl Place {
    /// Nothing for what has no letters or lies beside the page.
    pub(super) fn of(word: &page::Word, width: f64, height: f64) -> Option<Self> {
        let [start, end, up] = [(0.0, 0.0), (word.width, 0.0), (0.0, word.size)].map(|(x, y)| word.matrix.apply(x, y));
        let reach = Bounds::around([start, end, up, start])?;
        let is_on_page = reach.left < width && reach.right > 0.0 && reach.bottom < height && reach.top > 0.0;
        if !is_on_page || word.text.trim().is_empty() {
            return None;
        }
        let degrees = (start.y - end.y).atan2(end.x - start.x).to_degrees().round() as i32;
        let (sin, cos) = f64::from(degrees).to_radians().sin_cos();
        let level = |at: Point| (at.x * cos + (height - at.y) * sin, (height - at.y) * cos - at.x * sin);
        let ((left, base), (right, _)) = (level(start), level(end));
        Some(Self { degrees, left, right, base, size: (up.x - start.x).hypot(up.y - start.y) })
    }
}

/// The words of a piece of text that is painted at once.
fn parted(word: &page::Word, place: Place) -> Vec<Word> {
    const BOLD: u16 = 600;
    let Place { degrees, left, right, base, size } = place;
    let (mut is_bold, mut is_italic, mut is_even) = (word.is_outlined, false, false);
    if let Some(font) = &word.font {
        // The fonts of TeX tell their look in their short names only.
        let name = font.face.family.replace(' ', "").to_uppercase();
        let is_of = |names: &[&str]| names.iter().any(|start| name.starts_with(start));
        is_bold |= font.face.weight >= BOLD || is_of(&["CMBX", "CMSSBX", "SFBX", "CMB1", "SFRB", "LMROMAN10-BOLD"]);
        is_italic = font.face.italic || font.leans || is_of(&["CMTI", "CMSL", "SFTI", "CMMI"]);
        is_even = font.is_even || crate::writing::is_mono(&font.face.family) || is_of(&["CMTT", "SFTT", "LMMONO"]);
    }
    let family: Rc<str> = word.font.as_ref().map(|font| font.face.family.as_str()).unwrap_or_default().into();
    let one = |text: &str, left: f64, right: f64, has_space: bool| Word {
        family: family.clone(),
        colour: word.colour,
        text: text.to_owned(),
        area: Area { left, top: base - ABOVE * size, right, bottom: base + BELOW * size },
        base,
        size,
        is_bold,
        is_italic,
        is_even,
        is_struck: false,
        is_under: false,
        turn: degrees,
        tag: word.tag,
        is_outside: word.is_outside,
        has_space,
        link: None,
        note: None,
    };
    let letters: Vec<char> = word.text.chars().collect();
    let is_known = word.ends.len() == letters.len() && word.width != 0.0;
    if !is_known && word.text != crate::pdf::order::turned(&word.text) {
        // The room at its ends is none of its letters, and of a word that is read from the right the first one is there.
        let own = word.text.trim();
        let room = |start: &str| start.chars().count() as f64 / letters.len() as f64 * (right - left);
        let (before, after) =
            (room(&word.text[..word.text.len() - word.text.trim_start().len()]), room(&word.text[word.text.trim_end().len()..]));
        let is_from_left = !crate::pdf::order::runs_left(own);
        let (left, right) = if is_from_left { (left + before, right - after) } else { (left + after, right - before) };
        return vec![one(own, left, right, word.text.ends_with(' '))];
    }
    let end_of = |at: usize| {
        let share = match at.checked_sub(1) {
            None => 0.0,
            Some(before) if is_known => word.ends[before] / word.width,
            Some(_) => at as f64 / letters.len() as f64,
        };
        left + (right - left) * share
    };
    let is_room = |letter: char| letter.is_whitespace();
    let mut out: Vec<Word> = Vec::new();
    let mut at = 0;
    while at < letters.len() {
        let end = at + letters[at..].iter().take_while(|letter| !is_room(**letter)).count();
        if end > at {
            let text: String = letters[at..end].iter().collect();
            out.push(one(&text, end_of(at), end_of(end), end < letters.len()));
        }
        at = end.max(at) + 1;
    }
    out
}

/// Whether it only leads from a note back to the text.
fn is_way_back(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|sign| matches!(sign, '↩' | '↑' | '\u{fe0e}' | '\u{fe0f}'))
}

/// Where links to other places lead, and where those to places of the file stand.
fn links(file: &File, page: &Dict, matrix: Matrix) -> (Vec<(Bounds, Rc<str>)>, Vec<Bounds>) {
    let (mut links, mut inner) = (Vec::new(), Vec::new());
    for note in file.entry(page, "Annots").array().unwrap_or_default() {
        let note = file.dict(Some(note));
        if file.entry(&note, "Subtype").name() != Some("Link") {
            continue;
        }
        let address = file.entry(&file.dict(note.get("A")), "URI").string().map(text_string);
        let Some(address) = address.map(|address| address.trim().to_owned()).filter(|address| is_safe(address)) else {
            if note.contains_key("Dest") || note.contains_key("A") {
                let corners = note.get("Rect").map(|value| file.numbers(value)).unwrap_or_default();
                inner.extend(Bounds::around(corners.chunks_exact(2).map(|place| matrix.apply(place[0], place[1]))));
            }
            continue;
        };
        let address: Rc<str> = address.into();
        let numbers = |key: &str| note.get(key).map(|value| file.numbers(value)).unwrap_or_default();
        let corners = |places: &[f64]| Bounds::around(places.chunks_exact(2).map(|place| matrix.apply(place[0], place[1])));
        let parts = numbers("QuadPoints");
        let areas: Vec<Bounds> = parts.chunks_exact(8).filter_map(corners).collect();
        let areas = if areas.is_empty() { corners(&numbers("Rect")).into_iter().collect() } else { areas };
        links.extend(areas.into_iter().map(|area| (area, address.clone())));
    }
    (links, inner)
}

/// An address that opens a page or a letter, and runs nothing.
fn is_safe(address: &str) -> bool {
    let start = address.split(':').next().unwrap_or_default().to_ascii_lowercase();
    !address.is_empty() && ["http", "https", "mailto", "tel", "ftp"].contains(&start.as_str())
}

fn is_plain(seen: &Seen) -> bool {
    const LEAN: f64 = 0.02;
    /// A picture that is cut a little at its edge is still whole.
    const CUT: f64 = 0.98;
    let [a, b, c, d, ..] = seen.matrix.0;
    let whole = Bounds::of_square(seen.matrix).map_or(0.0, |whole| (whole.right - whole.left) * (whole.top - whole.bottom));
    let shown = (seen.area.right - seen.area.left) * (seen.area.top - seen.area.bottom);
    a > 0.0 && d > 0.0 && b.abs() < LEAN * a && c.abs() < LEAN * d && shown > CUT * whole
}

/// What a picture of a page turned out to be.
pub enum Taken {
    /// Its bytes as a PNG that is still to be packed well, or as the JPEG it is already.
    Picture(Vec<u8>),
    /// Only the shadow of something else.
    Shadow,
    Unread,
}

pub fn taken(source: &Source, shown: &Shown) -> Taken {
    match picture(source, shown) {
        Some(bytes) if bytes.is_empty() => Taken::Shadow,
        Some(bytes) => Taken::Picture(bytes),
        None => Taken::Unread,
    }
}

/// One colour that is nowhere solid is a shadow.
fn is_shadow(dots: &[u8], alpha: &[u8]) -> bool {
    const SOLID: u8 = 200;
    let mut seen = dots.as_chunks::<3>().0.iter().zip(alpha).filter(|(_, solid)| **solid > 0).map(|(dot, _)| dot);
    let first = seen.next();
    alpha.iter().all(|solid| *solid < SOLID) && seen.all(|dot| Some(dot) == first)
}

fn picture(source: &Source, shown: &Shown) -> Option<Vec<u8>> {
    const DOTS_AN_INCH: f64 = 96.0;
    let (file, seen) = (&source.file, &shown.seen);
    if let Some(jpeg) = as_jpeg(file, seen) {
        return Some(jpeg);
    }
    let (image, is_grey) = match seen.color {
        Some(color) => {
            (image::read_stencil(file, &seen.dict, &seen.raw, color, 1.0).ok()?.image, matches!(color, Color::Gray(_)))
        }
        None => {
            let found = image::read(file, &seen.dict, &seen.raw, &seen.resources, 1.0).ok()?;
            let is_grey = found.space.components() == 1;
            (found.image, is_grey)
        }
    };
    let Image { width, pixels, alpha, .. } = image;
    let colours = on_screen(pixels, is_grey);
    let (step, dots) = match alpha {
        Some(alpha) if is_shadow(&colours, &alpha) => return Some(Vec::new()),
        Some(alpha) => {
            let dots = colours.as_chunks::<3>().0.iter().zip(&alpha).flat_map(|(&[r, g, b], &solid)| [r, g, b, solid]);
            (4, dots.collect())
        }
        None => (3, colours),
    };
    png::quick(width as usize, step, &dots, DOTS_AN_INCH)
}

/// Dots of red, green and blue.
fn on_screen(pixels: Pixels, is_grey: bool) -> Vec<u8> {
    let ink = match pixels {
        Pixels::Rgb(dots) => return dots,
        Pixels::Cmyk(ink) => ink,
    };
    let profile = Profile::coated();
    let mut known: HashMap<[u8; 4], [u8; 3]> = HashMap::new();
    let mut dots = Vec::with_capacity(ink.len() / 4 * 3);
    for &dot in ink.as_chunks::<4>().0 {
        dots.extend(if is_grey && dot[..3] == [0; 3] {
            [255 - dot[3]; 3]
        } else {
            *known.entry(dot).or_insert_with(|| {
                profile.seen(&dot.map(|part| f32::from(part) / 255.0)).map(|light| (light.clamp(0.0, 1.0) * 255.0).round() as u8)
            })
        });
    }
    dots
}

/// The bytes of the file, when every program shows them as the page does.
fn as_jpeg(file: &File, seen: &Seen) -> Option<Vec<u8>> {
    let dict = &seen.dict;
    let is_jpeg = match file.entry(dict, "Filter") {
        Object::Name(name) => &*name == "DCTDecode",
        Object::Array(names) => matches!(&names[..], [name] if file.resolve(name).name() == Some("DCTDecode")),
        _ => false,
    };
    let has_more = ["SMask", "Mask", "Decode", "DecodeParms", "ImageMask"].iter().any(|key| dict.contains_key(*key));
    if !is_jpeg || has_more || !seen.raw.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return None;
    }
    let space = Space::read(file, dict.get("ColorSpace")?, &seen.resources).ok()?;
    matches!(*space, Space::Rgb | Space::Gray).then(|| seen.raw.to_vec())
}

/// What the file says about itself: its title, who wrote it, and its language.
pub fn about(source: &Source) -> [String; 3] {
    let file = &source.file;
    let info = file.dict(file.trailer().get("Info"));
    let told = |dict: &Dict, key: &str| file.entry(dict, key).string().map(text_string).unwrap_or_default().trim().to_owned();
    [told(&info, "Title"), told(&info, "Author"), told(&file.catalog(), "Lang")]
}

/// Whether its pages are turned from right to left.
pub fn is_from_right(source: &Source) -> bool {
    let file = &source.file;
    file.entry(&file.dict(file.catalog().get("ViewerPreferences")), "Direction").name() == Some("R2L")
}

/// The numbers of the pages, by those of their objects.
pub(super) fn places(source: &Source) -> HashMap<u32, usize> {
    let numbers = source.pages.iter().enumerate().filter_map(|(place, page)| Some((page.number?, place)));
    let mut seen = HashSet::new();
    numbers.filter(|(number, _)| seen.insert(*number)).collect()
}
