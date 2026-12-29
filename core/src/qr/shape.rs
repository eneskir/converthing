//! What all QR codes of one size share, after ISO/IEC 18004: where which part lies, and how the data is cut into blocks.

/// How much of a code may be lost.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// 7 %.
    L,
    /// 15 %.
    M,
    /// 25 %.
    Q,
    /// 30 %.
    H,
}

impl Level {
    pub const ALL: [Self; 4] = [Self::L, Self::M, Self::Q, Self::H];

    pub fn named(name: &str) -> Option<Self> {
        let names = ["L", "M", "Q", "H"];
        names.iter().position(|known| known.eq_ignore_ascii_case(name)).map(|at| Self::ALL[at])
    }

    /// As the format of a code says it.
    pub fn bits(self) -> u32 {
        [1, 0, 3, 2][self as usize]
    }

    pub fn of_bits(bits: u32) -> Self {
        [Self::M, Self::L, Self::H, Self::Q][bits as usize & 3]
    }
}

/// Bytes that mend, for each block, and the number of blocks, by level and version.
const MENDING: [[u8; 40]; 4] = [
    [
        7, 10, 15, 20, 26, 18, 20, 24, 30, 18, 20, 24, 26, 30, 22, 24, 28, 30, 28, 28, 28, 28, 30, 30, 26, 28, 30, 30, 30, 30,
        30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
    [
        10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26, 26, 28, 28, 28, 28, 28, 28, 28, 28, 28,
        28, 28, 28, 28, 28, 28, 28, 28, 28, 28,
    ],
    [
        13, 22, 18, 26, 18, 24, 18, 22, 20, 24, 28, 26, 24, 20, 30, 24, 28, 28, 26, 30, 28, 30, 30, 30, 30, 28, 30, 30, 30, 30,
        30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
    [
        17, 28, 22, 16, 22, 28, 26, 26, 24, 28, 24, 28, 22, 24, 24, 30, 28, 28, 26, 28, 30, 24, 30, 30, 30, 30, 30, 30, 30, 30,
        30, 30, 30, 30, 30, 30, 30, 30, 30, 30,
    ],
];
const BLOCKS: [[u8; 40]; 4] = [
    [
        1, 1, 1, 1, 1, 2, 2, 2, 2, 4, 4, 4, 4, 4, 6, 6, 6, 6, 7, 8, 8, 9, 9, 10, 12, 12, 12, 13, 14, 15, 16, 17, 18, 19, 19, 20,
        21, 22, 24, 25,
    ],
    [
        1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16, 17, 17, 18, 20, 21, 23, 25, 26, 28, 29, 31, 33, 35, 37,
        38, 40, 43, 45, 47, 49,
    ],
    [
        1, 1, 2, 2, 4, 4, 6, 6, 8, 8, 8, 10, 12, 16, 12, 17, 16, 18, 21, 20, 23, 23, 25, 27, 29, 34, 34, 35, 38, 40, 43, 45, 48,
        51, 53, 56, 59, 62, 65, 68,
    ],
    [
        1, 1, 2, 4, 4, 4, 5, 6, 8, 8, 11, 11, 16, 16, 18, 16, 19, 21, 25, 25, 25, 34, 30, 32, 35, 37, 40, 42, 45, 48, 51, 54, 57,
        60, 63, 66, 70, 74, 77, 81,
    ],
];

pub const VERSIONS: std::ops::RangeInclusive<usize> = 1..=40;

/// Dots along a side.
pub fn side(version: usize) -> usize {
    version * 4 + 17
}

/// The middles of the small squares, across as down.
pub fn aligned(version: usize) -> Vec<usize> {
    if version < 2 {
        return Vec::new();
    }
    let count = version / 7 + 2;
    let step = if version == 32 { 26 } else { (side(version) - 13).div_ceil(2 * count - 2) * 2 };
    let mut places: Vec<usize> = (0..count - 1).map(|back| side(version) - 7 - back * step).collect();
    places.push(6);
    places.reverse();
    places
}

/// Whether one of the small squares has its middle there; where the large ones stand there is none.
pub fn has_square(version: usize, x: usize, y: usize) -> bool {
    let far = side(version) - 7;
    ![(6, 6), (6, far), (far, 6)].contains(&(x, y))
}

/// How many bytes there are, and how many of them hold data.
pub fn room(version: usize, level: Level) -> (usize, usize) {
    let count = aligned(version).len();
    let small = if count > 0 { (25 * count - 10) * count - 55 } else { 0 };
    let told = if version >= 7 { 36 } else { 0 };
    let all = ((16 * version + 128) * version + 64 - small - told) / 8;
    let (blocks, mending) = blocks(version, level);
    (all, all - blocks * mending)
}

/// How many blocks, and how many bytes mend each.
pub fn blocks(version: usize, level: Level) -> (usize, usize) {
    (BLOCKS[level as usize][version - 1].into(), MENDING[level as usize][version - 1].into())
}

/// How many bytes of data each block has: the shorter ones come first.
pub fn lengths(version: usize, level: Level) -> Vec<usize> {
    let (blocks, _) = blocks(version, level);
    let (_, data) = room(version, level);
    (0..blocks).map(|block| data / blocks + usize::from(block >= blocks - data % blocks)).collect()
}

/// A square of dots, or of what is known about each.
#[derive(Clone, Debug, PartialEq)]
pub struct Square<T> {
    pub side: usize,
    pub dots: Vec<T>,
}

impl<T: Copy> Square<T> {
    pub fn new(side: usize, value: T) -> Self {
        Self { side, dots: vec![value; side * side] }
    }

    pub fn get(&self, x: usize, y: usize) -> T {
        self.dots[y * self.side + x]
    }

    pub fn set(&mut self, x: usize, y: usize, value: T) {
        self.dots[y * self.side + x] = value;
    }
}

/// What is the same in every code of a version: whether a dot is dark, or `None` where data lies. Where the format and the
/// version are told stands `Some(false)`.
pub fn fixed(version: usize) -> Square<Option<bool>> {
    let side = side(version);
    let mut square = Square::new(side, None);
    for at in 0..side {
        square.set(at, 6, Some(at % 2 == 0));
        square.set(6, at, Some(at % 2 == 0));
    }
    let far = side - 7;
    for (left, top) in [(0, 0), (far, 0), (0, far)] {
        for y in top.saturating_sub(1)..(top + 8).min(side) {
            for x in left.saturating_sub(1)..(left + 8).min(side) {
                let ring = x.abs_diff(left + 3).max(y.abs_diff(top + 3));
                square.set(x, y, Some(ring != 2 && ring != 4));
            }
        }
    }
    let places = aligned(version);
    for &top in &places {
        for &left in places.iter().filter(|&&left| has_square(version, left, top)) {
            for y in top - 2..=top + 2 {
                for x in left - 2..=left + 2 {
                    square.set(x, y, Some(x.abs_diff(left).max(y.abs_diff(top)) != 1));
                }
            }
        }
    }
    for at in 0..9 {
        for (x, y) in [(at, 8), (8, at)] {
            if square.get(x, y).is_none() {
                square.set(x, y, Some(false));
            }
        }
    }
    for at in 0..8 {
        square.set(side - 1 - at, 8, Some(false));
        square.set(8, side - 1 - at, Some(false));
    }
    square.set(8, side - 8, Some(true));
    if version >= 7 {
        for (x, y) in told_version().flatten() {
            square.set(x + if x < 6 { 0 } else { side - 17 }, y + if y < 6 { 0 } else { side - 17 }, Some(false));
        }
    }
    square
}

/// The places of the eighteen bits of the version, the lowest first, as for a side of 17.
pub fn told_version() -> impl Iterator<Item = [(usize, usize); 2]> {
    (0..18).map(|bit| [(6 + bit % 3, bit / 3), (bit / 3, 6 + bit % 3)])
}

/// The places of the fifteen bits of the format, the lowest first, both times that it is told.
pub fn told_format(side: usize) -> impl Iterator<Item = [(usize, usize); 2]> {
    (0..15).map(move |bit| {
        let first = match bit {
            0..=5 => (8, bit),
            6 | 7 => (8, bit + 1),
            8 => (7, 8),
            _ => (14 - bit, 8),
        };
        let second = if bit < 8 { (side - 1 - bit, 8) } else { (8, side - 15 + bit) };
        [first, second]
    })
}

/// The format with the bits that mend it.
pub fn format(level: Level, mask: u32) -> u32 {
    let data = level.bits() << 3 | mask;
    let rest = (0..10).fold(data, |rest, _| (rest << 1) ^ ((rest >> 9) * 0x537));
    (data << 10 | rest & 0x3FF) ^ 0x5412
}

/// The version with the bits that mend it.
pub fn version_bits(version: usize) -> u32 {
    let data = version as u32;
    let rest = (0..12).fold(data, |rest, _| (rest << 1) ^ ((rest >> 11) * 0x1F25));
    data << 12 | rest & 0xFFF
}

/// Where the bits of the data lie, in their order.
pub fn path(fixed: &Square<Option<bool>>) -> Vec<(usize, usize)> {
    let side = fixed.side;
    let mut path = Vec::new();
    let columns = (0..side - 7).step_by(2).map(|back| side - 1 - back).chain([5, 3, 1]);
    for (turn, right) in columns.enumerate() {
        for step in 0..side {
            let y = if turn % 2 == 0 { side - 1 - step } else { step };
            path.extend([(right, y), (right - 1, y)].into_iter().filter(|&(x, y)| fixed.get(x, y).is_none()));
        }
    }
    path
}

/// Whether a mask turns this dot over.
pub fn turns(mask: u32, x: usize, y: usize) -> bool {
    match mask {
        0 => (x + y).is_multiple_of(2),
        1 => y.is_multiple_of(2),
        2 => x.is_multiple_of(3),
        3 => (x + y).is_multiple_of(3),
        4 => (x / 3 + y / 2).is_multiple_of(2),
        5 => x * y % 2 + x * y % 3 == 0,
        6 => (x * y % 2 + x * y % 3).is_multiple_of(2),
        _ => ((x + y) % 2 + x * y % 3).is_multiple_of(2),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_those_of_the_standard() {
        assert_eq!(aligned(7), [6, 22, 38]);
        assert_eq!(aligned(32), [6, 34, 60, 86, 112, 138]);
        assert_eq!(aligned(40), [6, 30, 58, 86, 114, 142, 170]);
        assert_eq!([room(1, Level::L), room(40, Level::L), room(40, Level::H)], [(26, 19), (3706, 2956), (3706, 1276)]);
        assert_eq!(lengths(5, Level::Q), [15, 15, 16, 16]);
        assert_eq!(format(Level::M, 5), 0b100_0000_1100_1110);
        assert_eq!(version_bits(7), 0b00_0111_1100_1001_0100);
        for version in VERSIONS {
            let bits = path(&fixed(version)).len();
            assert_eq!(bits / 8, room(version, Level::L).0, "{version}");
            assert!(bits % 8 < 8 && Level::ALL.iter().all(|&level| room(version, level).1 > 0));
        }
    }
}
