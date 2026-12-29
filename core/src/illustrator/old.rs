//! Text of files before version 11, which stands among the words of the drawing itself.

use super::art::{Line, Paint};
use super::text::{Ink, Run};
use crate::matrix::{Bounds, Matrix};

#[derive(Clone, Debug)]
pub struct Old {
    /// Where the first line begins, and how it lies.
    pub matrix: Matrix,
    pub align: Align,
    /// The area that the text fills, unless it stands at a point.
    pub frame: Option<Bounds>,
    pub pieces: Vec<Piece>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Align {
    #[default]
    Left,
    Middle,
    Right,
}

/// How letters look until the next words about it.
#[derive(Clone, Debug)]
pub struct Manner {
    pub font: String,
    pub size: f64,
    pub leading: f64,
    /// How much wider the letters are than the font has them.
    pub stretch: f64,
    pub rise: f64,
    /// In parts of the size.
    pub tracking: f64,
    pub fills: bool,
    pub strokes: bool,
}

#[derive(Clone, Debug)]
pub struct Piece {
    pub manner: Manner,
    pub text: String,
    pub fill: Paint,
    pub stroke: (Paint, Line),
}

impl Default for Manner {
    fn default() -> Self {
        Self {
            font: String::new(),
            size: 12.0,
            leading: 14.4,
            stretch: 1.0,
            rise: 0.0,
            tracking: 0.0,
            fills: true,
            strokes: false,
        }
    }
}

impl Manner {
    /// `numbers` and `name` stand before the word. False if the word is about something else.
    pub fn take(&mut self, word: &[u8], numbers: &[f64], name: Option<&[u8]>) -> bool {
        let first = numbers.first().copied().unwrap_or(0.0);
        match word {
            b"Tf" => {
                let name = String::from_utf8_lossy(name.unwrap_or_default());
                self.font = name.strip_prefix('_').unwrap_or(&name).to_owned();
                self.size = first.abs();
            }
            b"Tl" => self.leading = first,
            b"Tz" => self.stretch = first / 100.0,
            b"Ts" => self.rise = first,
            b"Tt" => self.tracking = first / 1000.0,
            b"Tr" => (self.fills, self.strokes) = (matches!(first as u8 % 4, 0 | 2), matches!(first as u8 % 4, 1 | 2)),
            _ => return false,
        }
        true
    }
}

fn ink(paint: &Paint) -> Ink {
    Ink { style: None, color: if let Paint::Color(color) = paint { Some(color.clone()) } else { None } }
}

impl Old {
    /// Leads from the units of the runs, whose y grows downwards, to the drawing.
    pub fn change(&self) -> Matrix {
        const TURNED: Matrix = Matrix([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]);
        if self.frame.is_some() { TURNED } else { TURNED.then(self.matrix) }
    }

    /// The text line by line. `width` measures letters.
    pub fn runs(&self, width: impl Fn(&Manner, &str) -> f64) -> Vec<Run> {
        const IS_END: [char; 3] = ['\r', '\n', '\u{3}'];
        let mut lines: Vec<Vec<(&Piece, &str)>> = vec![Vec::new()];
        for piece in &self.pieces {
            for (index, text) in piece.text.split(IS_END).enumerate() {
                if index > 0 {
                    lines.push(Vec::new());
                }
                if let Some(line) = lines.last_mut().filter(|_| !text.is_empty()) {
                    line.push((piece, text));
                }
            }
        }
        let (left, wide, mut y) = match self.frame {
            Some(frame) => (frame.left, frame.right - frame.left, -frame.top),
            None => (0.0, 0.0, 0.0),
        };
        let mut runs = Vec::new();
        let mut leading = self.pieces.first().map_or(0.0, |piece| piece.manner.leading);
        for (index, line) in lines.into_iter().enumerate() {
            leading = line.iter().map(|(piece, _)| piece.manner.leading).reduce(f64::max).unwrap_or(leading);
            if index > 0 || self.frame.is_some() {
                y += leading;
            }
            let widths: Vec<f64> = line.iter().map(|(piece, text)| width(&piece.manner, text)).collect();
            let rest = wide - widths.iter().sum::<f64>();
            let mut x = left
                + match self.align {
                    Align::Left => 0.0,
                    Align::Middle => rest / 2.0,
                    Align::Right => rest,
                };
            for ((Piece { manner, fill, stroke, .. }, text), width) in line.into_iter().zip(widths) {
                runs.push(Run {
                    font: manner.font.clone(),
                    size: manner.size,
                    stretch: (manner.stretch, 1.0),
                    rise: manner.rise,
                    start: (x, y),
                    width,
                    text: text.to_owned(),
                    // No glyph: the font tells which ones the letters are.
                    glyphs: vec![(u32::MAX, manner.tracking * manner.size)],
                    fill: manner.fills.then(|| ink(fill)),
                    stroke: manner.strokes.then(|| ink(&stroke.0)),
                    line: stroke.1.width,
                });
                x += width;
            }
        }
        runs
    }
}

#[cfg(test)]
mod tests {
    use super::super::art::Color;
    use super::*;

    #[test]
    fn lines_stand_below_each_other() {
        let manner = Manner { size: 10.0, leading: 12.0, ..Manner::default() };
        let line = Line { width: 1.0, cap: 0, join: 0, miter_limit: 4.0, dashes: Vec::new(), dash_start: 0.0 };
        let paint = Paint::Color(Color::Gray(0.0));
        let piece = |text: &str| Piece {
            manner: manner.clone(),
            text: text.into(),
            fill: paint.clone(),
            stroke: (paint.clone(), line.clone()),
        };
        let mut old =
            Old { matrix: Matrix::IDENTITY, align: Align::Middle, frame: None, pieces: vec![piece("ab\rc"), piece("d")] };
        let runs = |old: &Old| {
            old.runs(|_, text| text.len() as f64 * 4.0).iter().map(|run| (run.text.clone(), run.start)).collect::<Vec<_>>()
        };
        assert_eq!(runs(&old), [("ab".into(), (-4.0, 0.0)), ("c".into(), (-4.0, 12.0)), ("d".into(), (0.0, 12.0))]);
        (old.align, old.frame) = (Align::Right, Some(Bounds { left: 10.0, bottom: 0.0, right: 50.0, top: 100.0 }));
        assert_eq!(runs(&old)[0], ("ab".into(), (42.0, -88.0)));
    }
}
