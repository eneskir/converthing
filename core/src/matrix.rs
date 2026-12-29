use crate::vector::{Item, Point, Segment, TextLine, turning_points};

/// `[a, b, c, d, e, f]` as in PDF: `x' = a x + c y + e`, `y' = b x + d y + f`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix(pub [f64; 6]);

impl Matrix {
    pub const IDENTITY: Self = Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    /// This change first, `next` after it.
    pub fn then(self, next: Self) -> Self {
        let ([a, b, c, d, e, f], [g, h, i, j, k, l]) = (self.0, next.0);
        Self([a * g + b * i, a * h + b * j, c * g + d * i, c * h + d * j, e * g + f * i + k, e * h + f * j + l])
    }

    pub fn apply(self, x: f64, y: f64) -> Point {
        let [a, b, c, d, e, f] = self.0;
        Point { x: a * x + c * y + e, y: b * x + d * y + f }
    }

    pub fn inverse(self) -> Option<Self> {
        let [a, b, c, d, e, f] = self.0;
        let area = a * d - b * c;
        if area == 0.0 || !area.is_finite() {
            return None;
        }
        Some(Self([d / area, -b / area, -c / area, a / area, (c * f - d * e) / area, (b * e - a * f) / area]))
    }

    /// How much a length grows, on average over all directions.
    pub fn scale(self) -> f64 {
        let [a, b, c, d, ..] = self.0;
        (a * d - b * c).abs().sqrt()
    }

    /// Whether lengths grow the same in all directions.
    pub fn is_even(self) -> bool {
        const SAME: f64 = 0.01;
        let [a, b, c, d, ..] = self.0;
        let (across, up) = (a.hypot(b), c.hypot(d));
        let square = (a * c + b * d).abs() <= SAME * across * up;
        square && (across - up).abs() <= SAME * across.max(up)
    }

    /// Whether a box along the axes stays one.
    pub fn keeps_boxes(self) -> bool {
        const SAME: f64 = 1e-9;
        let [a, b, c, d, ..] = self.0.map(f64::abs);
        (b <= SAME * a && c <= SAME * d) || (a <= SAME * b && d <= SAME * c)
    }
}

/// A box on the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub left: f64,
    pub bottom: f64,
    pub right: f64,
    pub top: f64,
}

impl Bounds {
    /// Touches nothing.
    pub const EMPTY: Self = Self { left: f64::INFINITY, bottom: f64::INFINITY, right: f64::NEG_INFINITY, top: f64::NEG_INFINITY };

    pub fn around(points: impl IntoIterator<Item = Point>) -> Option<Self> {
        let point = |p: Point| Self { left: p.x, bottom: p.y, right: p.x, top: p.y };
        points.into_iter().map(point).reduce(Self::with)
    }

    pub fn of_path(path: &[Segment]) -> Option<Self> {
        let mut points = Vec::new();
        for segment in path {
            match *segment {
                Segment::Move(end) | Segment::Line(end) => points.push(end),
                Segment::Curve(first, second, end) => {
                    let from = points.last().copied().unwrap_or(first);
                    points.extend(turning_points(from, first, second, end));
                    points.push(end);
                }
                Segment::Close => {}
            }
        }
        Self::around(points)
    }

    pub fn of_text(line: &TextLine) -> Option<Self> {
        let matrix = Matrix(line.matrix);
        let corners = [(0.0, line.ascent), (line.width, line.ascent), (0.0, -line.descent), (line.width, -line.descent)];
        // Accents stand higher than fonts say.
        let letters = line.outline.as_deref().and_then(Self::of_path);
        Self::around(corners.map(|(x, y)| matrix.apply(x, y))).into_iter().chain(letters).reduce(Self::with)
    }

    /// What a square of side 1 from the origin becomes.
    pub fn of_square(matrix: Matrix) -> Option<Self> {
        Self::around([(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].map(|(x, y)| matrix.apply(x, y)))
    }

    /// Without the width of outlines.
    pub fn of_item(item: &Item) -> Option<Self> {
        match item {
            Item::Group(items) => items.iter().filter_map(Self::of_item).reduce(Self::with),
            Item::Clip(clip) => {
                let inside = clip.items.iter().filter_map(Self::of_item).reduce(Self::with)?;
                Some(inside.common(Self::of_path(&clip.path)?))
            }
            Item::Shape(shape) => Self::of_path(&shape.path),
            Item::Picture(picture) => match &picture.crop {
                Some(path) => Self::of_path(path),
                None => Self::of_square(Matrix(picture.matrix)),
            },
            Item::Text(line) => Self::of_text(line),
        }
    }

    pub fn with(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            bottom: self.bottom.min(other.bottom),
            right: self.right.max(other.right),
            top: self.top.max(other.top),
        }
    }

    /// What two boxes share; inside out when they do not touch.
    pub fn common(self, other: Self) -> Self {
        Self {
            left: self.left.max(other.left),
            bottom: self.bottom.max(other.bottom),
            right: self.right.min(other.right),
            top: self.top.min(other.top),
        }
    }

    pub fn grown(self, by: f64) -> Self {
        Self { left: self.left - by, bottom: self.bottom - by, right: self.right + by, top: self.top + by }
    }

    pub fn touches(self, other: Self) -> bool {
        self.left <= other.right && other.left <= self.right && self.bottom <= other.top && other.bottom <= self.top
    }

    /// A hundredth of a point outside still counts as inside: programs round their numbers.
    pub fn contains(self, other: Self) -> bool {
        const SLACK: f64 = 0.01;
        let area = self.grown(SLACK);
        area.left <= other.left && area.bottom <= other.bottom && area.right >= other.right && area.top >= other.top
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_and_its_inverse() {
        let matrix = Matrix([2.0, 0.0, 0.0, 3.0, 5.0, 7.0]).then(Matrix([0.0, 1.0, -1.0, 0.0, 1.0, 1.0]));
        assert_eq!(matrix.apply(1.0, 1.0), Point { x: -9.0, y: 8.0 });
        let back = matrix.inverse().unwrap().apply(-9.0, 8.0);
        assert!((back.x - 1.0).abs() < 1e-12 && (back.y - 1.0).abs() < 1e-12);
        assert!(!matrix.is_even() && matrix.keeps_boxes());
    }
}
