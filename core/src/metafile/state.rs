//! What a drawing is made with at a moment: pens, brushes, letters, and how its numbers become places on the page.

use std::rc::Rc;

use super::dib::Picture;
use crate::matrix::Matrix;
use crate::vector::Point;

pub type Tone = [u8; 3];
pub const BLACK: Tone = [0; 3];
pub const WHITE: Tone = [255; 3];

#[derive(Clone, Debug, PartialEq)]
pub struct Pen {
    pub color: Tone,
    /// In the numbers of the drawing; nothing for one dot of the screen.
    pub width: f64,
    pub cap: &'static str,
    pub join: &'static str,
    /// In widths of the line, or in dots for one of a dot.
    pub dashes: Vec<f64>,
}

impl Pen {
    pub fn plain(color: Tone) -> Self {
        Self { color, width: 0.0, cap: "round", join: "round", dashes: Vec::new() }
    }

    /// `is_wide` is a line whose dashes grow with it.
    pub fn new(style: u32, width: f64, color: Tone, is_wide: bool) -> Option<Self> {
        const NONE: u32 = 5;
        let kind = style & 15;
        if kind == NONE {
            return None;
        }
        let dashes: &[f64] = match (kind, is_wide) {
            (1, true) => &[3.0, 1.0],
            (2, true) => &[1.0, 1.0],
            (3, true) => &[3.0, 1.0, 1.0, 1.0],
            (4, true) => &[3.0, 1.0, 1.0, 1.0, 1.0, 1.0],
            (1, false) => &[18.0, 6.0],
            (2, false) => &[3.0, 3.0],
            (3, false) => &[9.0, 6.0, 3.0, 6.0],
            (4, false) => &[9.0, 3.0, 3.0, 3.0, 3.0, 3.0],
            (8, _) => &[1.0, 1.0],
            _ => &[],
        };
        let cap = ["round", "square", "butt"].get((style >> 8 & 15) as usize).copied().unwrap_or("round");
        let join = ["round", "bevel", "miter"].get((style >> 12 & 15) as usize).copied().unwrap_or("round");
        Some(Self { color, width: width.abs(), cap, join, dashes: dashes.to_vec() })
    }
}

#[derive(Clone)]
pub enum Brush {
    None,
    Solid(Tone),
    /// Lines: level, upright, falling, rising, a cross, or a cross that is turned.
    Hatched(Tone, u32),
    Tile(Rc<Picture>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Font {
    /// Of the letters if below zero, else of the whole line; nothing for the usual one.
    pub height: f64,
    pub width: f64,
    /// Tenths of a degree, to the left.
    pub turn: f64,
    pub weight: u16,
    pub is_italic: bool,
    pub is_underlined: bool,
    pub is_struck: bool,
    pub charset: u8,
    pub family: String,
}

impl Default for Font {
    fn default() -> Self {
        Self {
            height: 0.0,
            width: 0.0,
            turn: 0.0,
            weight: 400,
            is_italic: false,
            is_underlined: false,
            is_struck: false,
            charset: 0,
            family: "Arial".to_owned(),
        }
    }
}

#[derive(Clone)]
pub enum Object {
    Pen(Option<Pen>),
    Brush(Brush),
    Font(Rc<Font>),
    Palette(Rc<Vec<Tone>>),
    /// Rectangles: left, top, right, bottom.
    Region(Rc<Vec<[f64; 4]>>),
}

#[derive(Clone)]
pub struct State {
    pub pen: Option<Pen>,
    pub brush: Brush,
    pub font: Rc<Font>,
    pub palette: Rc<Vec<Tone>>,
    pub ink: Tone,
    pub ground: Tone,
    pub has_ground: bool,
    pub align: u32,
    pub letter_room: f64,
    pub is_winding: bool,
    pub mixing: u32,
    pub miter: f64,
    pub is_clockwise: bool,
    pub at: Point,
    pub world: Matrix,
    pub mode: u32,
    /// Where it begins and how far it reaches, in the numbers of the drawing and in dots.
    pub window: [f64; 4],
    pub view: [f64; 4],
    /// Numbers of the areas that all cut out what is drawn; the first ones stay when the others are changed.
    pub cuts: Vec<usize>,
    pub kept_cuts: usize,
}

pub const MIXED_PLAIN: u32 = 13;

impl State {
    pub fn new() -> Self {
        Self {
            pen: Some(Pen::plain(BLACK)),
            brush: Brush::Solid(WHITE),
            font: Rc::default(),
            palette: Rc::default(),
            ink: BLACK,
            ground: WHITE,
            has_ground: true,
            align: 0,
            letter_room: 0.0,
            is_winding: false,
            mixing: MIXED_PLAIN,
            miter: 10.0,
            is_clockwise: false,
            at: Point { x: 0.0, y: 0.0 },
            world: Matrix::IDENTITY,
            mode: 1,
            window: [0.0, 0.0, 1.0, 1.0],
            view: [0.0, 0.0, 1.0, 1.0],
            cuts: Vec::new(),
            kept_cuts: 0,
        }
    }

    /// How many dots one is across and down. `dots` are those of a millimetre.
    fn scale(&self, dots: [f64; 2]) -> [f64; 2] {
        const EVEN: u32 = 7;
        const FREE: u32 = 8;
        // Millimetres, and up is up.
        let fixed = match self.mode {
            2 => 0.1,
            3 => 0.01,
            4 => 0.254,
            5 => 0.0254,
            6 => 25.4 / 1440.0,
            EVEN | FREE => {
                let share = |at: usize| if self.window[at] == 0.0 { 1.0 } else { self.view[at] / self.window[at] };
                let (across, down) = (share(2), share(3));
                if self.mode == FREE {
                    return [across, down];
                }
                let least = (across.abs() / dots[0]).min(down.abs() / dots[1]);
                return [(least * dots[0]).copysign(across), (least * dots[1]).copysign(down)];
            }
            _ => return [1.0, 1.0],
        };
        [fixed * dots[0], -fixed * dots[1]]
    }

    /// From the numbers of the drawing to dots, without the way it is turned as a whole.
    pub fn mapped(&self, dots: [f64; 2]) -> Matrix {
        let [across, down] = self.scale(dots);
        let [left, top, ..] = self.window;
        Matrix([across, 0.0, 0.0, down, self.view[0] - left * across, self.view[1] - top * down])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_become_dots() {
        let mut state = State::new();
        let place = |state: &State, x: f64, y: f64| {
            let point = state.mapped([4.0, 4.0]).apply(x, y);
            (point.x, point.y)
        };
        assert_eq!(place(&state, 5.0, 6.0), (5.0, 6.0));
        (state.window, state.view) = ([10.0, 10.0, 100.0, 50.0], [1.0, 2.0, 200.0, 200.0]);
        state.mode = 8;
        assert_eq!(place(&state, 20.0, 20.0), (21.0, 42.0));
        state.mode = 7;
        assert_eq!(place(&state, 20.0, 20.0), (21.0, 22.0));
        state.mode = 2;
        assert_eq!(place(&state, 20.0, 20.0), (5.0, -2.0));
    }

    #[test]
    fn pens_of_every_kind() {
        assert_eq!(Pen::new(5, 1.0, BLACK, false), None);
        let pen = Pen::new(0x1_2201, 4.0, BLACK, true).unwrap();
        assert_eq!((pen.cap, pen.join, pen.dashes), ("butt", "miter", vec![3.0, 1.0]));
    }
}
