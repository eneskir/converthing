//! What all Data Matrix codes of one size share: where which part lies, and how the data is cut into blocks.

/// A size: dots down and across, fields down and across, bytes of data, bytes that mend all of them, and blocks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    pub high: usize,
    pub wide: usize,
    fields: (usize, usize),
    pub data: usize,
    pub mending: usize,
    pub blocks: usize,
}

const fn size(high: usize, wide: usize, fields: (usize, usize), data: usize, mending: usize, blocks: usize) -> Size {
    Size { high, wide, fields, data, mending, blocks }
}

/// How many of them are squares, which come first.
pub const SQUARES: usize = 24;
pub const SIZES: [Size; 30] = [
    size(10, 10, (1, 1), 3, 5, 1),
    size(12, 12, (1, 1), 5, 7, 1),
    size(14, 14, (1, 1), 8, 10, 1),
    size(16, 16, (1, 1), 12, 12, 1),
    size(18, 18, (1, 1), 18, 14, 1),
    size(20, 20, (1, 1), 22, 18, 1),
    size(22, 22, (1, 1), 30, 20, 1),
    size(24, 24, (1, 1), 36, 24, 1),
    size(26, 26, (1, 1), 44, 28, 1),
    size(32, 32, (2, 2), 62, 36, 1),
    size(36, 36, (2, 2), 86, 42, 1),
    size(40, 40, (2, 2), 114, 48, 1),
    size(44, 44, (2, 2), 144, 56, 1),
    size(48, 48, (2, 2), 174, 68, 1),
    size(52, 52, (2, 2), 204, 84, 2),
    size(64, 64, (4, 4), 280, 112, 2),
    size(72, 72, (4, 4), 368, 144, 4),
    size(80, 80, (4, 4), 456, 192, 4),
    size(88, 88, (4, 4), 576, 224, 4),
    size(96, 96, (4, 4), 696, 272, 4),
    size(104, 104, (4, 4), 816, 336, 6),
    size(120, 120, (6, 6), 1050, 408, 6),
    size(132, 132, (6, 6), 1304, 496, 8),
    size(144, 144, (6, 6), 1558, 620, 10),
    size(8, 18, (1, 1), 5, 7, 1),
    size(8, 32, (1, 2), 10, 11, 1),
    size(12, 26, (1, 1), 16, 14, 1),
    size(12, 36, (1, 2), 22, 18, 1),
    size(16, 36, (1, 2), 32, 24, 1),
    size(16, 48, (1, 2), 49, 28, 1),
];

/// What a dot of a code is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Dot {
    /// Always dark, or always light.
    Fixed(bool),
    /// A bit of a byte, the highest one first.
    Bit(usize, usize),
}

impl Size {
    /// Row by row.
    pub fn dots(&self) -> Vec<Dot> {
        let (high, wide) = (self.high / self.fields.0, self.wide / self.fields.1);
        let across = self.wide - 2 * self.fields.1;
        let inner = placed(self.high - 2 * self.fields.0, across);
        let mut dots = Vec::with_capacity(self.high * self.wide);
        for y in 0..self.high {
            for x in 0..self.wide {
                dots.push(match (x % wide, y % high) {
                    (0, _) => Dot::Fixed(true),
                    (_, row) if row == high - 1 => Dot::Fixed(true),
                    (column, 0) => Dot::Fixed(column % 2 == 0),
                    (column, row) if column == wide - 1 => Dot::Fixed(row % 2 == 1),
                    _ => inner[(y - 2 * (y / high) - 1) * across + x - 2 * (x / wide) - 1],
                });
            }
        }
        dots
    }

    /// The lines around the fields alone: across, down, and whether it is dark there.
    pub fn lines(&self) -> Vec<(usize, usize, bool)> {
        let (high, wide) = (self.high / self.fields.0, self.wide / self.fields.1);
        let places = (0..self.high).flat_map(|y| (0..self.wide).map(move |x| (x, y)));
        let told = |(x, y): (usize, usize)| match (x % wide, y % high) {
            (0, _) => Some((x, y, true)),
            (_, row) if row == high - 1 => Some((x, y, true)),
            (column, 0) => Some((x, y, column % 2 == 0)),
            (column, row) if column == wide - 1 => Some((x, y, row % 2 == 1)),
            _ => None,
        };
        places.filter_map(told).collect()
    }
}

/// The eight dots of a byte against the last one of them, down and across.
const SHAPE: [(isize, isize); 8] = [(-2, -2), (-2, -1), (-1, -2), (-1, -1), (-1, 0), (0, -2), (0, -1), (0, 0)];
/// The same where a byte lies in the corners. What is below zero counts from the far side.
const CORNERS: [[(isize, isize); 8]; 4] = [
    [(-1, 0), (-1, 1), (-1, 2), (0, -2), (0, -1), (1, -1), (2, -1), (3, -1)],
    [(-3, 0), (-2, 0), (-1, 0), (0, -4), (0, -3), (0, -2), (0, -1), (1, -1)],
    [(-3, 0), (-2, 0), (-1, 0), (0, -2), (0, -1), (1, -1), (2, -1), (3, -1)],
    [(-1, 0), (-1, -1), (0, -3), (0, -2), (0, -1), (1, -3), (1, -2), (1, -1)],
];

/// Where the bits of all bytes lie, without the lines around the fields.
fn placed(high: usize, wide: usize) -> Vec<Dot> {
    let (rows, columns) = (high as isize, wide as isize);
    let mut dots: Vec<Option<Dot>> = vec![None; high * wide];
    let mut byte = 0;
    let mut lay = |dots: &mut Vec<Option<Dot>>, places: [(isize, isize); 8]| {
        for (bit, (y, x)) in places.into_iter().enumerate() {
            dots[(y * columns + x) as usize] = Some(Dot::Bit(byte, bit));
        }
        byte += 1;
    };
    let usual = |row: isize, column: isize| {
        SHAPE.map(|(down, right)| {
            let (mut y, mut x) = (row + down, column + right);
            if y < 0 {
                y += rows;
                x += 4 - (rows + 4) % 8;
            }
            if x < 0 {
                x += columns;
                y += 4 - (columns + 4) % 8;
            }
            (y, x)
        })
    };
    let is_free = |dots: &[Option<Dot>], row: isize, column: isize| {
        (0..rows).contains(&row) && (0..columns).contains(&column) && dots[(row * columns + column) as usize].is_none()
    };
    let (mut row, mut column) = (4, 0);
    while row < rows || column < columns {
        let corner = match (row - rows, column) {
            (0, 0) => Some(0),
            (-2, 0) if columns % 8 == 4 => Some(2),
            (-2, 0) if columns % 4 != 0 => Some(1),
            (4, 2) if columns % 8 == 0 => Some(3),
            _ => None,
        };
        if let Some(corner) = corner {
            lay(&mut dots, CORNERS[corner].map(|(y, x)| (y.rem_euclid(rows), x.rem_euclid(columns))));
        }
        // Up to the right, and then down to the left.
        while row >= 0 && column < columns {
            if is_free(&dots, row, column) {
                lay(&mut dots, usual(row, column));
            }
            (row, column) = (row - 2, column + 2);
        }
        (row, column) = (row + 1, column + 3);
        while row < rows && column >= 0 {
            if is_free(&dots, row, column) {
                lay(&mut dots, usual(row, column));
            }
            (row, column) = (row + 2, column - 2);
        }
        (row, column) = (row + 3, column + 1);
    }
    // Four dots are left over in some sizes.
    let is_dark = |at: usize| at == high * wide - 1 || at == (high - 1) * wide - 2;
    dots.into_iter().enumerate().map(|(at, dot)| dot.unwrap_or(Dot::Fixed(is_dark(at)))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bit_lies_in_one_place() {
        for size in SIZES {
            let mut seen = vec![0; (size.data + size.mending) * 8];
            for dot in size.dots() {
                if let Dot::Bit(byte, bit) = dot {
                    seen[byte * 8 + bit] += 1;
                }
            }
            assert!(seen.iter().all(|&count| count == 1), "{size:?}");
        }
    }
}
