//! Gradient meshes: triangles, or patches with curved sides, with a colour at each corner.

use crate::error::{Error, Result, damaged};
use crate::matrix::{Bounds, Matrix};
use crate::vector::{Color, Point};

pub enum Mesh {
    Triangles(Vec<[Corner; 3]>),
    Patches(Vec<Patch>),
}

#[derive(Clone, Copy)]
pub struct Corner {
    pub at: Point,
    /// When the mesh has a function, its input stands here as a grey.
    pub color: Color,
}

/// A surface of sixteen points, and the colours of its corners: first row and column, end of the row, the corner across, end of
/// the column.
#[derive(Clone)]
pub struct Patch {
    points: [[Point; 4]; 4],
    colors: [Color; 4],
}

/// How the numbers of a mesh are packed.
pub struct Packing {
    /// 4 to 7, as PDF numbers its shadings.
    pub kind: i32,
    pub flag_bits: u32,
    pub place_bits: u32,
    pub color_bits: u32,
    pub channels: usize,
    /// The lowest and highest value of x, y and each channel.
    pub ranges: Vec<f64>,
    pub in_a_row: usize,
}

/// Triangles or patches of one mesh.
const MOST_FACES: usize = 1 << 20;

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn take(&mut self, count: u32) -> Option<u32> {
        let end = self.at + count as usize;
        if end > self.data.len() * 8 {
            return None;
        }
        let value = (self.at..end).fold(0_u64, |value, at| value << 1 | u64::from(self.data[at / 8] >> (7 - at % 8) & 1));
        self.at = end;
        Some(value as u32)
    }

    fn skip_to_byte(&mut self) {
        self.at = self.at.next_multiple_of(8);
    }
}

struct Reader<'a> {
    bits: Bits<'a>,
    packing: &'a Packing,
    to_color: &'a dyn Fn(&[f64]) -> Color,
}

impl Reader<'_> {
    fn number(&mut self, bits: u32, range: usize) -> Option<f64> {
        let part = f64::from(self.bits.take(bits)?) / ((1_u64 << bits) - 1) as f64;
        let [low, high] = [self.packing.ranges[2 * range], self.packing.ranges[2 * range + 1]];
        Some(low + part * (high - low))
    }

    fn flag(&mut self) -> Option<u32> {
        Some(self.bits.take(self.packing.flag_bits)? & 3)
    }

    fn point(&mut self) -> Option<Point> {
        let bits = self.packing.place_bits;
        Some(Point { x: self.number(bits, 0)?, y: self.number(bits, 1)? })
    }

    fn color(&mut self) -> Option<Color> {
        let parts = (0..self.packing.channels).map(|channel| self.number(self.packing.color_bits, 2 + channel));
        let parts = parts.collect::<Option<Vec<_>>>()?;
        Some((self.to_color)(&parts))
    }

    fn corner(&mut self) -> Option<Corner> {
        let corner = Corner { at: self.point()?, color: self.color()? };
        self.bits.skip_to_byte();
        Some(corner)
    }

    /// The next triangle, which may share a side with the one before.
    fn triangle(&mut self, before: Option<&[Corner; 3]>) -> Option<[Corner; 3]> {
        let flag = self.flag()?;
        let new = self.corner()?;
        match (flag, before) {
            (1, Some([_, b, c])) => Some([*b, *c, new]),
            (2, Some([a, _, c])) => Some([*a, *c, new]),
            _ => {
                self.flag()?;
                let second = self.corner()?;
                self.flag()?;
                Some([new, second, self.corner()?])
            }
        }
    }

    /// The next patch, which may share a side with the one before.
    fn patch(&mut self, before: Option<&Patch>) -> Option<Patch> {
        /// Row and column of the points in the order of the file: once around, then the inner ones.
        const ORDER: [(usize, usize); 16] = [
            (0, 0),
            (0, 1),
            (0, 2),
            (0, 3),
            (1, 3),
            (2, 3),
            (3, 3),
            (3, 2),
            (3, 1),
            (3, 0),
            (2, 0),
            (1, 0),
            (1, 1),
            (1, 2),
            (2, 2),
            (2, 1),
        ];
        let flag = self.flag()? as usize;
        let mut points = [[Point { x: 0.0, y: 0.0 }; 4]; 4];
        let mut colors = [Color::Gray(0.0); 4];
        let mut known = 0;
        if let (1..=3, Some(before)) = (flag, before) {
            for (index, (row, column)) in ORDER[..4].iter().enumerate() {
                let (from_row, from_column) = ORDER[(3 * flag + index) % 12];
                points[*row][*column] = before.points[from_row][from_column];
            }
            (colors[0], colors[1]) = (before.colors[flag], before.colors[(flag + 1) % 4]);
            known = 4;
        }
        let has_inner = self.packing.kind == 7;
        for (row, column) in &ORDER[known..if has_inner { 16 } else { 12 }] {
            points[*row][*column] = self.point()?;
        }
        for color in &mut colors[known / 2..] {
            *color = self.color()?;
        }
        self.bits.skip_to_byte();
        if !has_inner {
            fill_inner(&mut points);
        }
        Some(Patch { points, colors })
    }
}

/// The inner points that make a surface out of its four sides alone.
fn fill_inner(points: &mut [[Point; 4]; 4]) {
    for (i, j) in [(1, 1), (1, 2), (2, 1), (2, 2)] {
        // The nearest corner, and the one across.
        let (a, b) = (if i == 1 { 0 } else { 3 }, if j == 1 { 0 } else { 3 });
        let (far_a, far_b) = (3 - a, 3 - b);
        let p = &*points;
        let part = |of: fn(Point) -> f64| {
            let at = |row: usize, column: usize| of(p[row][column]);
            (-4.0 * at(a, b) + 6.0 * (at(a, j) + at(i, b)) - 2.0 * (at(a, far_b) + at(far_a, b))
                + 3.0 * (at(far_a, j) + at(i, far_b))
                - at(far_a, far_b))
                / 9.0
        };
        let inner = Point { x: part(|point| point.x), y: part(|point| point.y) };
        points[i][j] = inner;
    }
}

impl Mesh {
    /// Reads what there is of a mesh that breaks off.
    pub fn read(data: &[u8], packing: &Packing, to_color: &dyn Fn(&[f64]) -> Color) -> Result<Self> {
        let is_packed = matches!(packing.place_bits, 1..=32) && matches!(packing.color_bits, 1..=16);
        let has_flags = packing.kind == 5 || matches!(packing.flag_bits, 2..=8);
        if !is_packed || !has_flags || packing.ranges.len() < 4 + 2 * packing.channels {
            return damaged("a gradient mesh whose numbers cannot be read");
        }
        let mut reader = Reader { bits: Bits { data, at: 0 }, packing, to_color };
        let too_many = || Err(Error::Unsupported("a gradient mesh of over a million parts".into()));
        let mut triangles: Vec<[Corner; 3]> = Vec::new();
        let mut patches: Vec<Patch> = Vec::new();
        match packing.kind {
            4 => {
                while let Some(triangle) = reader.triangle(triangles.last()) {
                    triangles.push(triangle);
                    if triangles.len() > MOST_FACES {
                        return too_many();
                    }
                }
            }
            5 if packing.in_a_row < 2 => return damaged("a gradient mesh without rows"),
            5 => {
                let mut above: Vec<Corner> = Vec::new();
                loop {
                    let mut row = Vec::new();
                    while row.len() < packing.in_a_row
                        && let Some(corner) = reader.corner()
                    {
                        row.push(corner);
                    }
                    if row.len() < packing.in_a_row {
                        break;
                    }
                    for (up, down) in above.windows(2).zip(row.windows(2)) {
                        triangles.extend([[up[0], up[1], down[0]], [up[1], down[0], down[1]]]);
                    }
                    if triangles.len() > MOST_FACES {
                        return too_many();
                    }
                    above = row;
                }
            }
            _ => {
                while let Some(patch) = reader.patch(patches.last()) {
                    patches.push(patch);
                    if patches.len() > MOST_FACES {
                        return too_many();
                    }
                }
                return if patches.is_empty() { damaged("a gradient mesh without parts") } else { Ok(Self::Patches(patches)) };
            }
        }
        if triangles.is_empty() { damaged("a gradient mesh without parts") } else { Ok(Self::Triangles(triangles)) }
    }

    /// The colours at all corners.
    pub fn colors(&self) -> Vec<Color> {
        match self {
            Self::Triangles(triangles) => triangles.iter().flatten().map(|corner| corner.color).collect(),
            Self::Patches(patches) => patches.iter().flat_map(|patch| patch.colors).collect(),
        }
    }

    /// The box around all its points, moved by a matrix. The points of a curved side lie around it.
    pub fn bounds(&self, matrix: Matrix) -> Option<Bounds> {
        let place = |point: &Point| matrix.apply(point.x, point.y);
        match self {
            Self::Triangles(triangles) => Bounds::around(triangles.iter().flatten().map(|corner| place(&corner.at))),
            Self::Patches(patches) => Bounds::around(patches.iter().flat_map(|patch| patch.points.iter().flatten()).map(place)),
        }
    }

    /// Paints a picture of the mesh, one colour for each pixel. `matrix` goes to pixels, down from the top left. `None` when that
    /// would take very long.
    pub fn paint(&self, matrix: Matrix, columns: usize, rows: usize) -> Option<Vec<Option<Color>>> {
        let mut canvas = Pixels { columns, rows, seen: vec![None; columns * rows], left: MOST_WORK };
        let place = |corner: Corner| Corner { at: matrix.apply(corner.at.x, corner.at.y), ..corner };
        match self {
            Self::Triangles(triangles) => triangles.iter().try_for_each(|triangle| canvas.triangle(triangle.map(place)))?,
            Self::Patches(patches) => patches.iter().try_for_each(|patch| canvas.patch(patch, matrix))?,
        }
        Some(canvas.seen)
    }
}

/// Pixels painted for one mesh, those under others too.
const MOST_WORK: usize = 1 << 28;

struct Pixels {
    columns: usize,
    rows: usize,
    seen: Vec<Option<Color>>,
    left: usize,
}

impl Pixels {
    fn work(&mut self, amount: usize) -> Option<()> {
        self.left = self.left.checked_sub(amount)?;
        Some(())
    }

    /// Paints the pixels whose middle lies in a triangle, so that neighbours leave no gap.
    fn triangle(&mut self, mut corners: [Corner; 3]) -> Option<()> {
        self.work(1)?;
        if corners.iter().any(|corner| !corner.at.x.is_finite() || !corner.at.y.is_finite()) {
            return Some(());
        }
        corners.sort_by(|a, b| a.at.y.total_cmp(&b.at.y));
        let [top, middle, bottom] = corners;
        let first = |place: f64, count: usize| (place - 0.5).ceil().clamp(0.0, count as f64) as usize;
        for row in first(top.at.y, self.rows)..first(bottom.at.y, self.rows) {
            let y = row as f64 + 0.5;
            let on = |a: Corner, b: Corner| {
                let part = (y - a.at.y) / (b.at.y - a.at.y);
                (a.at.x + part * (b.at.x - a.at.x), a.color.toward(b.color, part))
            };
            let one = on(top, bottom);
            let other = if y < middle.at.y { on(top, middle) } else { on(middle, bottom) };
            let (left, right) = if one.0 <= other.0 { (one, other) } else { (other, one) };
            let span = first(left.0, self.columns)..first(right.0, self.columns);
            self.work(1 + span.len())?;
            for column in span {
                let part = (column as f64 + 0.5 - left.0) / (right.0 - left.0);
                self.seen[row * self.columns + column] = Some(left.1.toward(right.1, part));
            }
        }
        Some(())
    }

    /// Paints a patch as a net of triangles.
    fn patch(&mut self, patch: &Patch, matrix: Matrix) -> Option<()> {
        /// Pixels along a side of the net's triangles.
        const FINE: f64 = 6.0;
        let points = patch.points.map(|row| row.map(|point| matrix.apply(point.x, point.y)));
        let length =
            |line: [Point; 4]| line.windows(2).map(|pair| (pair[1].x - pair[0].x).hypot(pair[1].y - pair[0].y)).sum::<f64>();
        let across = points.iter().map(|row| length(*row)).fold(0.0, f64::max);
        let down = (0..4).map(|column| length(points.map(|row| row[column]))).fold(0.0, f64::max);
        let steps = |length: f64| (length / FINE).ceil().clamp(1.0, 400.0) as usize;
        let (across, down) = (steps(across), steps(down));
        self.work(across * down)?;

        let weights = |part: f64| {
            let rest = 1.0 - part;
            [rest * rest * rest, 3.0 * part * rest * rest, 3.0 * part * part * rest, part * part * part]
        };
        let [first, along, opposite, below] = patch.colors;
        let corner = |row: usize, column: usize| {
            let (u, v) = (column as f64 / across as f64, row as f64 / down as f64);
            let mut at = Point { x: 0.0, y: 0.0 };
            for (line, by_row) in points.iter().zip(weights(v)) {
                for (point, by_column) in line.iter().zip(weights(u)) {
                    at.x += by_row * by_column * point.x;
                    at.y += by_row * by_column * point.y;
                }
            }
            Corner { at, color: first.toward(along, u).toward(below.toward(opposite, u), v) }
        };
        let mut above: Vec<_> = (0..=across).map(|column| corner(0, column)).collect();
        for row in 1..=down {
            let next: Vec<_> = (0..=across).map(|column| corner(row, column)).collect();
            for (up, low) in above.windows(2).zip(next.windows(2)) {
                self.triangle([up[0], up[1], low[0]])?;
                self.triangle([up[1], low[0], low[1]])?;
            }
            above = next;
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_triangles_that_share_a_side_fill_a_square() {
        let packing = Packing {
            kind: 4,
            flag_bits: 8,
            place_bits: 8,
            color_bits: 8,
            channels: 1,
            ranges: vec![0.0, 255.0, 0.0, 255.0, 0.0, 1.0],
            in_a_row: 0,
        };
        let data = [0, 0, 0, 0, 0, 10, 0, 255, 0, 0, 10, 0, 1, 10, 10, 255, 1, 9];
        let mesh = Mesh::read(&data, &packing, &|parts| Color::Gray(parts[0])).unwrap();
        let seen = mesh.paint(Matrix::IDENTITY, 12, 12).unwrap();
        assert_eq!(seen.iter().flatten().count(), 100);
        let Some(Color::Gray(light)) = seen[5 * 12 + 5] else { panic!("nothing in the middle") };
        assert!((light - 0.55).abs() < 1e-9, "{light}");
    }

    #[test]
    fn straight_sides_give_a_flat_net() {
        let line = |row: usize| std::array::from_fn(|column| Point { x: column as f64, y: row as f64 });
        let whole: [[Point; 4]; 4] = std::array::from_fn(line);
        let mut points = whole;
        for (row, column) in [(1, 1), (1, 2), (2, 1), (2, 2)] {
            points[row][column] = Point { x: 99.0, y: 99.0 };
        }
        fill_inner(&mut points);
        for (found, wanted) in points.iter().flatten().zip(whole.iter().flatten()) {
            assert!((found.x - wanted.x).abs() < 1e-9 && (found.y - wanted.y).abs() < 1e-9);
        }
    }
}
