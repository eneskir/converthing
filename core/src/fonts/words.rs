//! Lines of text as the glyphs of a font.

use crate::fonts::{Font, Shelf};
use crate::matrix::Matrix;
use crate::vector::{Item, Segment, TextLine, Typeface};

/// Stand in for fonts that are missing.
const OTHERS: [&str; 2] = ["Arial", "Segoe UI"];

/// The fonts that a drawing asks for, and whether another one stands in for them.
#[derive(Default)]
pub struct Fonts {
    shelf: Option<Shelf>,
    found: Vec<(Typeface, Option<(Font, bool)>)>,
}

impl Fonts {
    /// The font for a typeface, and whether it is another one than asked for.
    pub fn of(&mut self, face: &Typeface) -> Option<&(Font, bool)> {
        let known = self.found.iter().position(|(known, _)| known == face);
        let at = known.unwrap_or_else(|| {
            let shelf = self.shelf.get_or_insert_with(Shelf::new);
            let find = |family: &str| shelf.find(family, face.weight, 100.0, face.italic);
            let own = find(&face.family).map(|font| (font, false));
            let font = own.or_else(|| OTHERS.iter().find_map(|name| find(name)).map(|font| (font, true)));
            self.found.push((face.clone(), font));
            self.found.len() - 1
        });
        self.found[at].1.as_ref()
    }

    /// Gives every line the curves of its letters.
    pub fn draw(&mut self, items: &mut [Item]) {
        for item in items {
            match item {
                Item::Group(group) => self.draw(&mut group.items),
                Item::Clip(clip) => self.draw(&mut clip.items),
                Item::Text(line) if line.outline.is_none() => {
                    let font = self.of(&line.face);
                    line.outline = font.map(|(font, _)| Words::of(line, font).outline(line, font));
                }
                _ => {}
            }
        }
    }
}

/// A line of text set in a font.
pub struct Words {
    /// Each glyph, what it stands for, and the room after it beyond its own width, in text sizes.
    pub glyphs: Vec<(u32, String, f64)>,
    /// What makes the line as long as it is told to be.
    pub stretch: f64,
}

impl Words {
    pub fn of(line: &TextLine, font: &Font) -> Self {
        let space = font.glyph(' ').map_or(0.25, |glyph| font.width(glyph));
        let letters: Vec<char> = line.text.chars().collect();
        let glyph = |letter: char| font.glyph(letter).unwrap_or(0);
        let mut glyphs: Vec<(u32, String, f64)> = Vec::new();
        for (index, letter) in letters.iter().enumerate() {
            let next = letters.get(index + 1);
            let mut more = 0.0;
            if *letter == ' ' {
                // Of several spaces in a row, one is as wide as told.
                if next != Some(&' ') {
                    more += space * (line.spacing.words - 1.0);
                }
            } else if let Some(next) = next.filter(|next| **next != ' ') {
                more += font.between(glyph(*letter), glyph(*next)) + line.spacing.letters * space;
            }
            glyphs.push((glyph(*letter), letter.to_string(), more));
        }
        let own: f64 = glyphs.iter().map(|(glyph, _, more)| font.width(*glyph) + more).sum::<f64>() * line.size;
        let stretch = if own > 0.0 && line.width > 0.0 { (line.width / own).clamp(0.3, 3.0) } else { 1.0 };
        Self { glyphs, stretch }
    }

    /// The curves of its letters on the page.
    pub fn outline(&self, line: &TextLine, font: &Font) -> Vec<Segment> {
        let mut across = 0.0;
        let mut path = Vec::new();
        for (glyph, _, more) in &self.glyphs {
            let place = Matrix([line.size * self.stretch, 0.0, 0.0, line.size, across, 0.0]).then(Matrix(line.matrix));
            let own = font.face().path(*glyph).unwrap_or_default();
            path.extend(own.into_iter().map(|part| part.map(|point| place.apply(point.x, point.y))));
            across += (font.width(*glyph) + more) * line.size * self.stretch;
        }
        path
    }
}
