//! What a drawing is made of, as Illustrator tells it. Lengths are points, y grows upwards, the first item lies at the bottom.

use std::rc::Rc;

use super::old::Old;
use crate::matrix::Matrix;
use crate::vector::Segment;

#[derive(Clone, Debug, PartialEq)]
pub enum Color {
    Gray(f64),
    Cmyk([f64; 4]),
    Rgb([f64; 3]),
    /// An ink by its name, and how much of it.
    Spot(Rc<Spot>, f64),
}

#[derive(Debug, PartialEq)]
pub struct Spot {
    pub name: String,
    /// How it looks where the ink itself is missing.
    pub look: SpotLook,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SpotLook {
    Cmyk([f64; 4]),
    Rgb([f64; 3]),
    /// What its maker measured, and inks that come near.
    Lab {
        lab: [f64; 3],
        cmyk: [f64; 4],
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Color(Color),
    Gradient(Gradient),
    Pattern { name: Vec<u8>, matrix: Matrix },
}

/// How a gradient lies on an object.
#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
    pub name: Vec<u8>,
    /// Where it starts, its angle in degrees and its length.
    pub start: (f64, f64),
    pub angle: f64,
    pub length: f64,
    /// What happened to the object since.
    pub change: Matrix,
    /// Leads from a gradient of length 1 along x to the drawing. Not every program writes it.
    pub matrix: Option<Matrix>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub width: f64,
    pub cap: u8,
    pub join: u8,
    pub miter_limit: f64,
    pub dashes: Vec<f64>,
    pub dash_start: f64,
}

/// How an object mixes with what lies under it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub opacity: f64,
    /// By its place in Illustrator's list.
    pub blend: u8,
    pub is_isolated: bool,
    pub is_knockout: bool,
}

impl Look {
    pub const PLAIN: Self = Self { opacity: 1.0, blend: 0, is_isolated: false, is_knockout: false };
}

pub enum Art {
    Layer(Layer),
    Group(Group),
    Shape(Box<Shape>),
    Picture(Picture),
    Stamp(Stamp),
    Text(Text),
}

pub struct Layer {
    pub name: String,
    pub is_shown: bool,
    pub is_locked: bool,
    /// How many of its objects are locked by themselves.
    pub locks: usize,
    pub look: Look,
    pub clip: Option<Clip>,
    pub items: Vec<Art>,
}

pub struct Group {
    pub look: Look,
    pub clip: Option<Clip>,
    pub items: Vec<Art>,
}

pub struct Clip {
    pub path: Vec<Segment>,
    pub is_even_odd: bool,
}

pub struct Shape {
    pub path: Vec<Segment>,
    pub is_even_odd: bool,
    pub fill: Option<Paint>,
    pub stroke: Option<(Paint, Line)>,
    /// Whether fill and stroke print over what lies under them.
    pub is_over: (bool, bool),
    pub look: Look,
}

pub struct Picture {
    /// From dots to the drawing. The first row begins at the origin, and later rows lie below it.
    pub matrix: Matrix,
    pub width: usize,
    pub height: usize,
    pub bits: usize,
    pub channels: usize,
    pub pixels: Rc<Vec<u8>>,
    /// How solid each dot is.
    pub alpha: Option<Rc<Vec<u8>>>,
    /// The colour of a picture that has none of its own.
    pub ink: Option<Color>,
    pub look: Look,
}

/// A small PDF page that lies on the drawing.
pub struct Stamp {
    pub file: Rc<Vec<u8>>,
    pub bounds: [f64; 4],
    pub look: Look,
}

/// Text that stands in the document of the text engine, or for itself in old files.
pub struct Text {
    pub old: Option<Rc<Old>>,
    /// Whether it is in the second document, which holds what older programs should show.
    pub is_plain: bool,
    pub frame: usize,
    pub story: usize,
    pub look: Look,
}
