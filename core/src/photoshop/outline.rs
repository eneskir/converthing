//! The outlines of shapes and vector masks.

use crate::vector::{Point, Segment};

use super::cursor::Cursor;

pub struct Outline {
    pub parts: Vec<Part>,
    pub is_off: bool,
    pub is_inverted: bool,
    /// Everything shows until a part takes something away.
    pub begins_full: bool,
}

/// One line of an outline, in parts of the width and the height of the picture from its upper left corner.
pub struct Part {
    pub path: Vec<Segment>,
    pub way: Way,
}

/// What a part does to those before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// Belongs to the same shape as the part before.
    Along,
    /// Shows where one of the two is, but not both.
    Either,
    Add,
    Subtract,
    Intersect,
}

struct Knot {
    before: Point,
    at: Point,
    after: Point,
}

impl Outline {
    /// The shapes that it is made of, and what each does to those before it.
    pub fn shapes(&self) -> Vec<(Way, Vec<Segment>)> {
        let mut shapes: Vec<(Way, Vec<Segment>)> = Vec::new();
        for part in &self.parts {
            match shapes.last_mut() {
                Some((_, path)) if part.way == Way::Along => path.extend(&part.path),
                _ => shapes.push((part.way, part.path.clone())),
            }
        }
        shapes
    }

    pub fn read(body: &[u8]) -> Option<Self> {
        const INVERTED: usize = 1;
        const OFF: usize = 1 << 2;
        const RECORD: usize = 26;
        let mut from = Cursor::new(body);
        from.take(4)?;
        let flags = from.count()?;
        let mut outline =
            Self { parts: Vec::new(), is_off: flags & OFF != 0, is_inverted: flags & INVERTED != 0, begins_full: false };
        // Knots of the part that is being read, how many are to come, and whether it is closed.
        let mut knots: Vec<Knot> = Vec::new();
        let (mut left, mut is_closed, mut way) = (0, true, Way::Add);
        while let Some(record) = from.take(RECORD) {
            let mut record = Cursor::new(record);
            match record.short()? {
                kind @ (0 | 3) => {
                    outline.add(&mut knots, is_closed, way);
                    left = record.short()?;
                    is_closed = kind == 0;
                    way = match record.short()? {
                        0 => Way::Either,
                        2 => Way::Subtract,
                        3 => Way::Intersect,
                        -1 => Way::Along,
                        _ => Way::Add,
                    };
                }
                1 | 2 | 4 | 5 if left > 0 => {
                    left -= 1;
                    let mut point = || {
                        const ONE: f64 = 16_777_216.0;
                        let (y, x) = (record.whole()?, record.whole()?);
                        Some(Point { x: f64::from(x) / ONE, y: f64::from(y) / ONE })
                    };
                    knots.push(Knot { before: point()?, at: point()?, after: point()? });
                }
                8 => outline.begins_full = record.short()? == 1,
                _ => {}
            }
        }
        outline.add(&mut knots, is_closed, way);
        // What takes away first takes it from everything.
        outline.begins_full |= outline.parts.first().is_some_and(|part| part.way == Way::Subtract);
        Some(outline)
    }

    fn add(&mut self, knots: &mut Vec<Knot>, is_closed: bool, way: Way) {
        let Some(first) = knots.first() else { return };
        let mut path = vec![Segment::Move(first.at)];
        let step = |from: &Knot, to: &Knot| {
            let is_straight = from.after == from.at && to.before == to.at;
            if is_straight { Segment::Line(to.at) } else { Segment::Curve(from.after, to.before, to.at) }
        };
        path.extend(knots.windows(2).map(|pair| step(&pair[0], &pair[1])));
        if is_closed {
            path.extend(knots.last().map(|last| step(last, first)));
            path.push(Segment::Close);
        }
        knots.clear();
        self.parts.push(Part { path, way });
    }
}
