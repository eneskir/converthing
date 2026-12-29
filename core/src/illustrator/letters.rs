//! Sets the text of a drawing in the fonts of this computer, as PDF wants it.

use std::collections::{HashMap, HashSet};
use std::io::{self, Write};
use std::rc::Rc;

use super::art::{Art, Text};
use super::old::{Manner, Old};
use super::read::Drawing;
use super::text::{Document, Run};
use crate::fonts::{self, Font};
use crate::matrix::{Bounds, Matrix};
use crate::pdf::{Embedded, Id, Writer};

/// Stand in for fonts that are missing: upright, bold, slanted, and both.
const OTHERS: [&str; 4] = ["ArialMT", "Arial-BoldMT", "Arial-ItalicMT", "Arial-BoldItalicMT"];

pub struct Letters {
    texts: HashMap<Key, Vec<Run>>,
    changes: HashMap<Key, Matrix>,
    fonts: HashMap<String, Font>,
    faces: Vec<Face>,
    unusual: HashSet<Key>,
}

/// A font as the drawing calls it.
struct Face {
    /// The installed font that has its letters.
    font: String,
    embedded: Embedded,
    id: Option<Id>,
}

/// A glyph with its letters and what is added to its width.
struct Set {
    glyph: u32,
    letters: String,
    kern: f64,
}

/// A run that is ready to be painted.
pub struct Ready {
    pub font: Id,
    /// Sets the size and the place, and shows the letters.
    pub words: String,
    /// When its own font is missing.
    pub missing: Option<String>,
}

/// Which text it is: one of the text engine, or one that stands for itself.
type Key = (bool, usize, usize);

fn key(text: &Text) -> Key {
    match &text.old {
        Some(old) => (false, usize::MAX, Rc::as_ptr(old) as usize),
        None => (text.is_plain, text.story, text.frame),
    }
}

/// The font that stands in for a missing one.
fn other(name: &str) -> &'static str {
    let plain = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| plain.contains(word));
    let (is_bold, is_slanted) = (has(&["bold", "black", "heavy", "medium"]), has(&["italic", "oblique"]));
    OTHERS[usize::from(is_bold) + 2 * usize::from(is_slanted)]
}

fn gather<'a>(items: &'a [Art], found: &mut Vec<&'a Text>) {
    for item in items {
        match item {
            Art::Layer(layer) => gather(&layer.items, found),
            Art::Group(group) => gather(&group.items, found),
            Art::Text(text) => found.push(text),
            _ => {}
        }
    }
}

/// Leads from the units of the text engine to those of the drawing. The first artboard tells how they lie.
fn origin(drawing: &Drawing) -> Matrix {
    let board = drawing.notes.find("ArtboardArray").and_then(|boards| boards.values().next());
    let corner = |name: &str| {
        let numbers = board.and_then(|board| board.get(name)).map(|corner| corner.numbers()).unwrap_or_default();
        if let [x, y] = *numbers { (x, y) } else { (0.0, 0.0) }
    };
    let (ruler, first) = (corner("RulerOrigin"), corner("PositionPoint1"));
    Matrix([1.0, 0.0, 0.0, -1.0, first.0 - ruler.0, ruler.1 + first.1])
}

impl Letters {
    pub fn new(drawing: &Drawing) -> Self {
        let mut found = Vec::new();
        gather(&drawing.items, &mut found);
        let mut letters = Self {
            texts: HashMap::new(),
            changes: HashMap::new(),
            fonts: HashMap::new(),
            faces: Vec::new(),
            unusual: HashSet::new(),
        };
        if found.is_empty() {
            return letters;
        }
        let origin = origin(drawing);
        let documents = [0, 1].map(|index| drawing.texts[index].as_deref().and_then(Document::read));
        let mut olds: Vec<(Key, &Old)> = Vec::new();
        for text in found {
            if let Some(old) = &text.old {
                olds.push((key(text), old));
                continue;
            }
            let Some(document) = &documents[usize::from(text.is_plain)] else { continue };
            let key = key(text);
            letters.texts.entry(key).or_insert_with(|| document.runs(text.story, text.frame));
            if !document.is_usual(text.story, text.frame) {
                letters.unusual.insert(key);
            }
            let change = document.change(text.story, text.frame).unwrap_or(Matrix::IDENTITY);
            letters.changes.insert(key, change.then(origin));
        }
        let mut names: HashSet<String> = letters.texts.values().flatten().map(|run| run.font.clone()).collect();
        names.extend(olds.iter().flat_map(|(_, old)| old.pieces.iter().map(|piece| piece.manner.font.clone())));
        let others = OTHERS.iter().map(|name| (*name).to_owned());
        letters.fonts = fonts::find(&names.iter().cloned().chain(others).collect());
        letters.fonts.retain(|name, font| !names.contains(name) || font.may_travel());
        for (key, old) in olds {
            letters.texts.insert(key, old.runs(|manner, text| letters.width(manner, text)));
            letters.changes.insert(key, old.change());
        }
        let mut names: Vec<_> = names.into_iter().collect();
        names.sort();
        letters.faces = names.into_iter().map(|name| letters.face(name)).collect();
        letters
    }

    /// How far letters reach that no text engine has measured.
    fn width(&self, manner: &Manner, text: &str) -> f64 {
        let Some(font) = self.fonts.get(&manner.font).or_else(|| self.fonts.get(other(&manner.font))) else { return 0.0 };
        let glyphs: Vec<u32> = text.chars().map(|letter| font.glyph(letter).unwrap_or(0)).collect();
        let widths: f64 = glyphs.iter().map(|glyph| font.width(*glyph) + manner.tracking).sum();
        let between: f64 = glyphs.windows(2).map(|pair| font.between(pair[0], pair[1])).sum();
        (widths + between) * manner.size * manner.stretch
    }

    fn face(&self, name: String) -> Face {
        let font = if self.fonts.contains_key(&name) { name.clone() } else { other(&name).to_owned() };
        let is_other = name != font;
        let mut face = Face { font, embedded: Embedded::new(name, is_other), id: None };
        if let Some(font) = self.fonts.get(&face.font).filter(|_| face.is_missing()) {
            let runs = self.texts.values().flatten().filter(|run| run.font == face.embedded.name);
            let (told, own) = runs.fold((0.0, 0.0), |(told, own), run| {
                let set = without_end(set(font, true, run));
                let kerns: f64 = set.iter().map(|glyph| glyph.kern).sum();
                let widths: f64 = set.iter().map(|glyph| font.width(glyph.glyph)).sum();
                (told + (run.width - kerns).max(0.0), own + widths * run.size * run.stretch.0)
            });
            if told > 0.0 && own > 0.0 {
                face.embedded.width = (told / own).clamp(0.3, 3.0);
            }
        }
        face
    }

    /// The area that a text covers.
    pub fn bounds(&self, text: &Text) -> Option<Bounds> {
        let (runs, change) = (self.texts.get(&key(text))?, self.changes.get(&key(text))?);
        let area = |run: &Run| {
            let ((x, y), size) = (run.start, run.size * run.stretch.1);
            let corners = [(x, y - size), (x + run.width, y - size), (x + run.width, y + size / 4.0), (x, y + size / 4.0)];
            Bounds::around(corners.map(|(x, y)| change.apply(x, y)))
        };
        runs.iter().filter_map(area).reduce(Bounds::with)
    }

    /// Whether the file holds what the text says.
    pub fn knows(&self, text: &Text) -> bool {
        self.texts.contains_key(&key(text))
    }

    /// Whether the text stands in a way that is not followed here.
    pub fn is_unusual(&self, text: &Text) -> bool {
        self.unusual.contains(&key(text))
    }

    pub fn runs(&self, text: &Text) -> Vec<Run> {
        self.texts.get(&key(text)).cloned().unwrap_or_default()
    }

    /// The words that show a run, without the name of its font.
    pub fn ready<W: Write>(&mut self, text: &Text, run: &Run, writer: &mut Writer<W>) -> Option<Ready> {
        let face = self.faces.iter_mut().find(|face| face.embedded.name == run.font)?;
        let (font, change) = (self.fonts.get(&face.font)?, *self.changes.get(&key(text))?);
        let mut set = set(font, face.is_missing(), run);
        if !face.is_missing() {
            fit(font, run, &mut set);
        }
        let (across, up) = (run.stretch.0.max(0.01), run.stretch.1);
        let size = run.size;
        if set.is_empty() || size <= 0.0 {
            return None;
        }
        let place = Matrix([1.0, 0.0, 0.0, up, 0.0, run.rise]);
        let place = place.then(Matrix([1.0, 0.0, 0.0, -1.0, run.start.0, run.start.1])).then(change);
        let usual = set[0].kern;
        let mut shown = String::new();
        for glyph in &set {
            let number = face.embedded.uses(font, glyph.glyph, &glyph.letters);
            shown += &format!("{number:04X}");
            let more = glyph.kern - usual;
            if more.abs() > 1e-4 {
                shown += &format!("> {} <", -more / (size * across) * 1000.0);
            }
        }
        let place = place.0.map(|value| value.to_string()).join(" ");
        let words = format!("{size} Tf {} Tc {} Tz {place} Tm [<{shown}>] TJ", usual / across, across * 100.0);
        let id = *face.id.get_or_insert_with(|| writer.reserve());
        Some(Ready { font: id, words, missing: face.is_missing().then(|| face.embedded.name.clone()) })
    }

    /// Writes the fonts, once it is known which glyphs are used.
    pub fn finish<W: Write>(&self, writer: &mut Writer<W>) -> io::Result<()> {
        for face in &self.faces {
            if let (Some(id), Some(font)) = (face.id, self.fonts.get(&face.font)) {
                face.embedded.write(id, font, writer)?;
            }
        }
        Ok(())
    }
}

/// Which glyphs a run has. The numbers in the drawing count for the font that it was made with, so they are used only when
/// they fit the letters.
fn set(font: &Font, is_missing: bool, run: &Run) -> Vec<Set> {
    let letters: Vec<char> = run.text.chars().collect();
    let kern = |index: usize| run.glyphs.get(index).or(run.glyphs.last()).map_or(0.0, |(_, kern)| *kern);
    let mut set = Vec::new();
    if !is_missing {
        let mut left = &letters[..];
        for (index, (glyph, kern)) in run.glyphs.iter().enumerate() {
            let more = left.len().saturating_sub(run.glyphs.len() - index);
            let is_own = |letter: Option<&char>| letter.is_some_and(|letter| font.glyph(*letter) == Some(*glyph));
            let next = run.glyphs.get(index + 1).map(|(glyph, _)| *glyph);
            let fits = |count: &usize| left.get(*count).is_some_and(|letter| font.glyph(*letter) == next);
            let joined = if more == 0 || is_own(left.first()) { 1 } else { (2..=more + 1).find(fits).unwrap_or(more + 1) };
            let (own, rest) = left.split_at(joined.min(left.len()));
            set.push(Set { glyph: *glyph, letters: own.iter().collect(), kern: *kern });
            left = rest;
        }
        let single = |glyph: &&Set| glyph.letters.chars().count() == 1;
        let known = |glyph: &Set| glyph.letters.chars().next().and_then(|letter| font.glyph(letter));
        let singles: Vec<_> = set.iter().filter(single).filter_map(|glyph| Some((known(glyph)?, glyph.glyph))).collect();
        let same = singles.iter().filter(|(known, told)| known == told).count();
        if same * 2 < singles.len() || set.iter().any(|glyph| glyph.glyph as usize >= font.count()) {
            set.clear();
        }
    }
    if set.is_empty() {
        let glyph = |(index, letter): (usize, &char)| {
            let glyph = font.glyph(*letter).unwrap_or(0);
            Set { glyph, letters: letter.to_string(), kern: kern(index) }
        };
        set = letters.iter().enumerate().map(glyph).collect();
    }
    // Ends of lines and paragraphs have glyphs too.
    set.retain(|glyph| glyph.letters.is_empty() || !glyph.letters.chars().all(char::is_control));
    set
}

fn without_end(mut set: Vec<Set>) -> Vec<Set> {
    while set.last().is_some_and(|glyph| glyph.letters == " ") {
        set.pop();
    }
    set
}

/// The file tells how long each line is, but not what the font's maker puts between two letters, nor how wide the spaces are
/// in text that fills its lines.
fn fit(font: &Font, run: &Run, set: &mut [Set]) {
    const CLOSE: f64 = 0.005;
    let count = set.iter().rposition(|glyph| glyph.letters != " ").map_or(0, |last| last + 1);
    let set = &mut set[..count];
    if set.is_empty() || run.width <= 0.0 {
        return;
    }
    let size = run.size * run.stretch.0;
    let length: f64 = set.iter().map(|glyph| font.width(glyph.glyph) * size + glyph.kern).sum();
    let last = set.last().map_or(0.0, |glyph| glyph.kern);
    let between: Vec<f64> = set.windows(2).map(|pair| font.between(pair[0].glyph, pair[1].glyph) * size).collect();
    let nearer = |a: f64, b: f64| if a.abs() < b.abs() { a } else { b };
    let missing = |length: f64| nearer(run.width - length, run.width - length + last);
    let (mut more, with_pairs) = (missing(length), missing(length + between.iter().sum::<f64>()));
    if with_pairs.abs() < more.abs() {
        more = with_pairs;
        set.iter_mut().zip(between).for_each(|(glyph, between)| glyph.kern += between);
    }
    if more.abs() <= CLOSE * run.width {
        return;
    }
    let spaces = set.iter().filter(|glyph| glyph.letters == " ").count();
    let takes = |glyph: &Set| spaces == 0 || glyph.letters == " ";
    let share = more / if spaces == 0 { set.len().saturating_sub(1).max(1) } else { spaces } as f64;
    set.iter_mut().filter(|glyph| takes(glyph)).for_each(|glyph| glyph.kern += share);
}

impl Face {
    fn is_missing(&self) -> bool {
        self.embedded.is_other
    }
}
