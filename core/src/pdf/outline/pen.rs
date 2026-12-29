//! Draws with steps from the last point, as PostScript glyphs do.

use crate::vector::{Point, Segment};

#[derive(Default)]
pub struct Pen {
    pub path: Vec<Segment>,
    pub x: f64,
    pub y: f64,
}

impl Pen {
    fn step(&mut self, x: f64, y: f64) -> Point {
        self.x += x;
        self.y += y;
        Point { x: self.x, y: self.y }
    }

    pub fn close(&mut self) {
        if !matches!(self.path.last(), None | Some(Segment::Close)) {
            self.path.push(Segment::Close);
        }
    }

    pub fn start(&mut self, x: f64, y: f64) {
        self.close();
        let point = self.step(x, y);
        self.path.push(Segment::Move(point));
    }

    pub fn line(&mut self, x: f64, y: f64) {
        let point = self.step(x, y);
        self.path.push(Segment::Line(point));
    }

    pub fn curve(&mut self, [x1, y1, x2, y2, x3, y3]: [f64; 6]) {
        let curve = Segment::Curve(self.step(x1, y1), self.step(x2, y2), self.step(x3, y3));
        self.path.push(curve);
    }
}
