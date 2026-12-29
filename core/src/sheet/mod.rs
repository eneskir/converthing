//! Sheets that the converter lays out itself: charts of colours and of letters, as a PDF or as a picture.

mod pdf;

pub use pdf::font;

use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use crate::error::{Error, Result};
use crate::font::{Face, Font};
use crate::matrix::Matrix;
use crate::media;
use crate::palette::Colour;
use crate::raster::{Canvas, Space};
use crate::vector::{Color, Fill, FillRule, Item, Mix, Paint, Pixels, Point, Segment, Shape};

/// In points, from the upper left corner.
pub struct Page {
    pub width: f64,
    pub height: f64,
    pub marks: Vec<Mark>,
}

/// The colour of a mark, and the name of the ink if it is one of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct Ink(pub Colour, pub Option<String>);

impl Ink {
    pub const BLACK: Self = Self(Colour::Grey(0.0), None);

    pub fn grey(light: f32) -> Self {
        Self(Colour::Grey(light), None)
    }
}

/// Left, top, width and height.
pub type Place = [f64; 4];

pub enum Mark {
    Field(Place, Ink),
    /// Its lower left corner, how large, and what.
    Text(Point, f64, Vec<Run>, Ink),
    /// A path in parts of a size, where its corner lies and that size. It grows upwards.
    Path(Point, f64, Vec<Segment>, Ink),
}

/// Letters that one font has.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    /// Its place among the fonts of the letters.
    pub face: usize,
    /// Each with the letter that it stands for.
    pub glyphs: Vec<(u32, char)>,
    pub width: f64,
}

/// The fonts of Windows that sheets are set with: the first that has a letter sets it.
const FACES: [&str; 8] =
    ["segoeui.ttf", "arial.ttf", "msyh.ttc", "malgun.ttf", "YuGothM.ttc", "Nirmala.ttc", "LeelawUI.ttf", "seguisym.ttf"];

pub struct Letters {
    faces: Vec<OnceCell<Option<Face>>>,
}

impl Letters {
    /// An error if there is no font at all.
    pub fn of_windows() -> Result<Self> {
        let letters = Self { faces: FACES.iter().map(|_| OnceCell::new()).collect() };
        if (0..FACES.len()).any(|at| letters.face(at).is_some()) {
            Ok(letters)
        } else {
            Err(Error::Unsupported("sheets without any font of Windows".into()))
        }
    }

    pub fn face(&self, at: usize) -> Option<&Face> {
        let open = || {
            let windows = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from("C:/Windows"), PathBuf::from);
            let data = fs::read(windows.join("Fonts").join(FACES[at])).ok()?;
            Face::of(Font::read(&data).ok()?.0)
        };
        self.faces.get(at)?.get_or_init(open).as_ref()
    }

    /// Letters that no font has are left out.
    pub fn set(&self, text: &str) -> Vec<Run> {
        let mut runs: Vec<Run> = Vec::new();
        for letter in text.chars() {
            let found = (0..FACES.len()).find_map(|at| Some((at, self.face(at)?, self.face(at)?.glyph(letter)?)));
            let Some((at, face, glyph)) = found else { continue };
            let width = face.width(glyph);
            match runs.last_mut().filter(|run| run.face == at) {
                Some(run) => {
                    run.glyphs.push((glyph, letter));
                    run.width += width;
                }
                None => runs.push(Run { face: at, glyphs: vec![(glyph, letter)], width }),
            }
        }
        runs
    }

    pub fn width(&self, text: &str, size: f64) -> f64 {
        self.set(text).iter().map(|run| run.width).sum::<f64>() * size
    }

    /// The text in lines no wider than `room`; with more than `most` lines the last one ends in dots.
    pub fn lines(&self, text: &str, size: f64, room: f64, most: usize) -> Vec<String> {
        let fits = |line: &str| self.width(line, size) <= room;
        let mut lines: Vec<String> = Vec::new();
        for word in text.split_whitespace() {
            match lines.last_mut() {
                Some(line) if fits(&format!("{line} {word}")) => *line = format!("{line} {word}"),
                _ => lines.push(word.to_owned()),
            }
        }
        let is_cut = lines.len() > most;
        lines.truncate(most);
        let last = lines.len().saturating_sub(1);
        for (at, line) in lines.iter_mut().enumerate() {
            let has_dots = is_cut && at == last;
            let ending = |line: &str| format!("{}…", line.trim_end());
            if !fits(line) || has_dots {
                while !line.is_empty() && !fits(&ending(line)) {
                    line.pop();
                }
                *line = ending(line);
            }
        }
        lines
    }
}

pub struct Sheet {
    pub letters: Letters,
    pub pages: Vec<Page>,
}

impl Sheet {
    pub fn pdf(&self) -> Result<Vec<u8>> {
        pdf::write(self)
    }

    /// The first page, so many dots for each point.
    pub fn png(&self, scale: f64) -> Result<Vec<u8>> {
        const POINTS_AN_INCH: f64 = 72.0;
        let page = self.pages.first().ok_or(Error::Broken)?;
        let size = [page.width, page.height].map(|side| (side * scale).round().max(1.0) as u32);
        let to_dots = Matrix([scale, 0.0, 0.0, -scale, 0.0, f64::from(size[1])]);
        let mut canvas = Canvas::new(to_dots, (size[0], size[1]), Space::Rgb).ok_or(Error::Broken)?;
        canvas.fill(Color::Rgb([1.0; 3]));
        // From here on it grows upwards.
        let up = f64::from(size[1]) / scale;
        for mark in &page.marks {
            canvas.draw(&self.items(mark, up));
        }
        let Pixels::Rgb(dots) = canvas.whole().pixels else { return Err(Error::Broken) };
        media::png_of(size[0] as usize, 3, &dots, scale * POINTS_AN_INCH).ok_or(Error::Broken)
    }

    /// The first page. Letters become curves, so that it looks the same everywhere.
    pub fn svg(&self) -> Result<String> {
        let page = self.pages.first().ok_or(Error::Broken)?;
        let round = |value: f64| (value * 1000.0).round() / 1000.0;
        let at = |point: Point| format!("{} {}", round(point.x), round(page.height - point.y));
        let (width, height) = (round(page.width), round(page.height));
        let mut out = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}pt\" height=\"{height}pt\" viewBox=\"0 0 {width} {height}\">\n  \
             <rect width=\"{width}\" height=\"{height}\" fill=\"#fff\"/>\n"
        );
        for mark in &page.marks {
            let mut path = String::new();
            for item in self.items(mark, page.height) {
                let Item::Shape(shape) = item else { continue };
                for segment in shape.path {
                    path += &match segment {
                        Segment::Move(point) => format!("M{}", at(point)),
                        Segment::Line(point) => format!("L{}", at(point)),
                        Segment::Curve(one, other, point) => format!("C{} {} {}", at(one), at(other), at(point)),
                        Segment::Close => "Z".into(),
                    };
                }
            }
            let (Mark::Field(_, ink) | Mark::Text(.., ink) | Mark::Path(.., ink)) = mark;
            let [red, green, blue] = ink.0.bytes();
            out += &format!("  <path fill=\"#{red:02x}{green:02x}{blue:02x}\" d=\"{path}\"/>\n");
        }
        Ok(out + "</svg>\n")
    }

    fn items(&self, mark: &Mark, up: f64) -> Vec<Item> {
        let filled = |path: Vec<Segment>, ink: &Ink| {
            let paint = Paint::Color(Color::Rgb(ink.0.bytes().map(|byte| f64::from(byte) / 255.0)));
            Item::Shape(Shape {
                path,
                fill: Some(Fill { paint, rule: FillRule::NonZero, overprint: false }),
                stroke: None,
                mix: Mix::SOLID,
                name: None,
            })
        };
        let placed = |corner: Point, size: f64, path: &[Segment]| {
            crate::pdf::moved(path, Matrix([size, 0.0, 0.0, size, corner.x, up - corner.y]))
        };
        match mark {
            Mark::Field([left, top, width, height], ink) => {
                vec![filled(placed(Point { x: *left, y: top + height }, 1.0, &field(*width, *height)), ink)]
            }
            Mark::Path(corner, size, path, ink) => vec![filled(placed(*corner, *size, path), ink)],
            Mark::Text(corner, size, runs, ink) => {
                let mut items = Vec::new();
                let mut x = corner.x;
                for run in runs {
                    let Some(face) = self.letters.face(run.face) else { continue };
                    for (glyph, _) in &run.glyphs {
                        let path = face.path(*glyph).unwrap_or_default();
                        if !path.is_empty() {
                            items.push(filled(placed(Point { x, y: corner.y }, *size, &path), ink));
                        }
                        x += face.width(*glyph) * size;
                    }
                }
                items
            }
        }
    }

    /// The glyphs of each font that the pages use.
    fn used(&self) -> Vec<BTreeSet<(u32, char)>> {
        let mut used = vec![BTreeSet::new(); FACES.len()];
        for mark in self.pages.iter().flat_map(|page| &page.marks) {
            if let Mark::Text(_, _, runs, _) = mark {
                runs.iter().for_each(|run| used[run.face].extend(&run.glyphs));
            }
        }
        used
    }
}

/// From its lower left corner.
pub fn field(width: f64, height: f64) -> Vec<Segment> {
    let point = |x: f64, y: f64| Point { x, y };
    vec![
        Segment::Move(point(0.0, 0.0)),
        Segment::Line(point(width, 0.0)),
        Segment::Line(point(width, height)),
        Segment::Line(point(0.0, height)),
        Segment::Close,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_are_set_with_the_first_font_that_has_them() {
        let letters = Letters::of_windows().unwrap();
        let runs = letters.set("Şığ 你好 ok");
        assert_eq!(runs.iter().map(|run| run.glyphs.len()).sum::<usize>(), 9);
        assert_eq!(runs.first().map(|run| run.face), runs.last().map(|run| run.face));
        assert!((letters.width("ab", 10.0) - letters.width("a", 10.0) - letters.width("b", 10.0)).abs() < 1e-9);
        assert_eq!(letters.lines("one two three four", 10.0, 45.0, 2).len(), 2);
        assert!(letters.lines("one two three four five six", 10.0, 45.0, 2)[1].ends_with('…'));
        assert!(letters.lines("Donaudampfschifffahrt", 10.0, 45.0, 2)[0].ends_with('…'));
    }
}
