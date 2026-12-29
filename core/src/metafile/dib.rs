//! Pictures as Windows keeps them in memory.

use super::bytes::Bytes;

const MOST_DOTS: usize = 1 << 25;

pub enum Picture {
    Dots(Dots),
    /// A whole JPEG or PNG file.
    Packed {
        kind: &'static str,
        file: Vec<u8>,
    },
}

/// Rows run from the top; red, green, blue and how solid.
#[derive(Clone, Debug, PartialEq)]
pub struct Dots {
    pub width: usize,
    pub height: usize,
    pub all: Vec<[u8; 4]>,
}

impl Dots {
    /// The part of it that begins at `x`, `y`; what lies outside is clear.
    pub fn part(&self, [x, y, width, height]: [i64; 4]) -> Option<Self> {
        let (wide, high) = (usize::try_from(width).ok()?, usize::try_from(height).ok()?);
        if wide == 0 || high == 0 || wide.checked_mul(high)? > MOST_DOTS {
            return None;
        }
        if [x, y] == [0, 0] && (wide, high) == (self.width, self.height) {
            return Some(self.clone());
        }
        let dot = |across: i64, down: i64| {
            let (across, down) = (usize::try_from(across).ok()?, usize::try_from(down).ok()?);
            (across < self.width && down < self.height).then(|| self.all[down * self.width + across])
        };
        let all = (0..height).flat_map(|down| (0..width).map(move |across| (across, down)));
        let all = all.map(|(across, down)| dot(x + across, y + down).unwrap_or_default()).collect();
        Some(Self { width: wide, height: high, all })
    }

    /// Whether it is only black and white, as one is that cuts another out.
    pub fn is_mask(&self) -> bool {
        self.all.iter().all(|[red, green, blue, _]| red == green && green == blue && matches!(red, 0 | 255))
    }

    pub fn is_grey(&self) -> bool {
        self.all.iter().all(|[red, green, blue, solid]| red == green && green == blue && *solid == 255)
    }

    pub fn is_clear_somewhere(&self) -> bool {
        self.all.iter().any(|dot| dot[3] < 255)
    }

    pub fn turned(mut self) -> Self {
        self.all.iter_mut().for_each(|dot| dot[..3].iter_mut().for_each(|part| *part = 255 - *part));
        self
    }
}

struct Head {
    size: usize,
    width: usize,
    height: usize,
    is_from_top: bool,
    depth: u16,
    packing: u32,
    colours: usize,
}

impl Head {
    fn read(info: Bytes) -> Option<Self> {
        const OLDEST: usize = 12;
        let size = info.size(0)?;
        let (width, height, depth, packing, colours) = if size == OLDEST {
            (i32::from(info.u16(4)?), i32::from(info.u16(6)?), info.u16(10)?, 0, 0)
        } else if (40..=1024).contains(&size) {
            (info.i32(4)?, info.i32(8)?, info.u16(14)?, info.u32(16)?, info.size(32)?)
        } else {
            return None;
        };
        let (wide, high) = (usize::try_from(width).ok()?, height.unsigned_abs() as usize);
        if wide == 0 || high == 0 || wide.checked_mul(high)? > MOST_DOTS {
            return None;
        }
        let most = if depth <= 8 { 1 << depth } else { 0 };
        let colours = if colours == 0 { most } else { colours.min(most) };
        Some(Self { size, width: wide, height: high, is_from_top: height < 0, depth, packing, colours })
    }

    fn color_size(&self) -> usize {
        if self.size == 12 { 3 } else { 4 }
    }

    /// Which bits hold red, green, blue and how solid a dot is.
    fn marks(&self, info: Bytes) -> [u32; 4] {
        const IN_MARKS: u32 = 3;
        let mark = |at: usize| info.u32(at).unwrap_or(0);
        match (self.packing, self.depth) {
            (IN_MARKS, _) => [mark(40), mark(44), mark(48), if self.size >= 56 { mark(52) } else { 0 }],
            (_, 16) => [0x7C00, 0x03E0, 0x001F, 0],
            _ => [0xFF_0000, 0xFF00, 0xFF, 0],
        }
    }

    fn row(&self) -> Option<usize> {
        Some(self.width.checked_mul(usize::from(self.depth))?.div_ceil(32) * 4).filter(|row| *row > 0)
    }
}

/// Where the dots begin in a picture that has all in one piece.
pub fn start(whole: Bytes, has_places: bool) -> Option<usize> {
    let head = Head::read(whole)?;
    let marks = if head.packing == 3 && head.size == 40 { 12 } else { 0 };
    Some(head.size + marks + head.colours * if has_places { 2 } else { head.color_size() })
}

/// How large it is, without reading its dots.
pub fn size(info: Bytes) -> Option<(usize, usize)> {
    Head::read(info).map(|head| (head.width, head.height))
}

/// Whether its rows run from the top.
pub fn is_from_top(info: Bytes) -> bool {
    Head::read(info).is_some_and(|head| head.is_from_top)
}

/// `palette` is meant by those that have places in it instead of colours. With `is_clear` the fourth part of a dot tells how
/// solid it is, and the others are multiplied by it already.
pub fn read(info: Bytes, bits: &[u8], palette: Option<&[[u8; 3]]>, is_clear: bool) -> Option<Picture> {
    let head = Head::read(info)?;
    match head.packing {
        4 if bits.starts_with(&[0xFF, 0xD8]) => return Some(Picture::Packed { kind: "jpeg", file: bits.to_vec() }),
        5 if bits.starts_with(b"\x89PNG") => return Some(Picture::Packed { kind: "png", file: bits.to_vec() }),
        0..=3 => {}
        _ => return None,
    }
    let table = info.from(head.size);
    let colours: Vec<[u8; 3]> = (0..head.colours)
        .map_while(|at| match palette {
            Some(palette) => Some(palette.get(usize::from(table.u16(at * 2)?)).copied().unwrap_or_default()),
            None => table.color(at * head.color_size()).map(|[blue, green, red]| [red, green, blue]),
        })
        .collect();
    let named = |at: usize| colours.get(at).map_or([0, 0, 0, 255], |[red, green, blue]| [*red, *green, *blue, 255]);
    let mut all = Vec::new();
    if matches!((head.packing, head.depth), (1, 8) | (2, 4)) {
        all.extend(unpacked(bits, &head).into_iter().map(|at| named(usize::from(at))));
    } else {
        let row = head.row()?;
        // A file that breaks off shows what it has.
        let rows = (bits.len() / row).min(head.height);
        if rows == 0 {
            return None;
        }
        let parts = head.marks(info).map(|mark| (mark, mark.trailing_zeros().min(31), mark.count_ones()));
        let part = |word: u32, (mark, by, count): (u32, u32, u32)| match count {
            0 => 0,
            8 => ((word & mark) >> by) as u8,
            _ => (u64::from((word & mark) >> by) * 255 / ((1_u64 << count) - 1)).min(255) as u8,
        };
        for line in bits.chunks_exact(row).take(rows) {
            let line = Bytes(line);
            for x in 0..head.width {
                all.push(match head.depth {
                    1 => named(usize::from(line.u8(x / 8)? >> (7 - x % 8) & 1)),
                    4 => named(usize::from(line.u8(x / 2)? >> (4 - x % 2 * 4) & 15)),
                    8 => named(usize::from(line.u8(x)?)),
                    24 => line.color(x * 3).map(|[blue, green, red]| [red, green, blue, 255])?,
                    16 | 32 => {
                        let word = if head.depth == 16 { u32::from(line.u16(x * 2)?) } else { line.u32(x * 4)? };
                        let [red, green, blue, solid] = parts.map(|own| part(word, own));
                        if is_clear && head.depth == 32 {
                            let solid = (word >> 24) as u8;
                            let whole =
                                |part: u8| (u32::from(part) * 255).checked_div(u32::from(solid)).unwrap_or(0).min(255) as u8;
                            [whole(red), whole(green), whole(blue), solid]
                        } else {
                            [red, green, blue, if parts[3].2 > 0 { solid } else { 255 }]
                        }
                    }
                    _ => return None,
                });
            }
        }
        all.resize(head.width * head.height, [0; 4]);
        // Programs forget to say that it is solid.
        if !is_clear && all.iter().all(|dot| dot[3] == 0) {
            all.iter_mut().for_each(|dot| dot[3] = 255);
        }
    }
    if !head.is_from_top {
        all = all.chunks_exact(head.width).rev().flatten().copied().collect();
    }
    Some(Picture::Dots(Dots { width: head.width, height: head.height, all }))
}

/// Dots that are told as how many of one kind follow each other.
fn unpacked(bits: &[u8], head: &Head) -> Vec<u8> {
    let mut all = vec![0; head.width * head.height];
    let (mut x, mut y) = (0, 0);
    let mut put = |x: &mut usize, y: usize, value: u8| {
        if *x < head.width && y < head.height {
            all[y * head.width + *x] = value;
        }
        *x += 1;
    };
    let half = |byte: u8, at: usize| if at.is_multiple_of(2) { byte >> 4 } else { byte & 15 };
    let is_small = head.depth == 4;
    let mut at = 0;
    while let Some([count, value]) = bits.get(at..at + 2) {
        at += 2;
        match (*count, *value) {
            (0, 0) => (x, y) = (0, y + 1),
            (0, 1) => break,
            (0, 2) => {
                let Some([right, down]) = bits.get(at..at + 2) else { break };
                (x, y) = (x + usize::from(*right), y + usize::from(*down));
                at += 2;
            }
            (0, count) => {
                let count = usize::from(count);
                let length = if is_small { count.div_ceil(2) } else { count };
                let Some(plain) = bits.get(at..at + length) else { break };
                (0..count).for_each(|one| put(&mut x, y, if is_small { half(plain[one / 2], one) } else { plain[one] }));
                at += length.next_multiple_of(2);
            }
            (count, value) => {
                (0..usize::from(count)).for_each(|one| put(&mut x, y, if is_small { half(value, one) } else { value }));
            }
        }
        if y >= head.height {
            break;
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(width: i32, height: i32, depth: u16, packing: u32, colours: &[[u8; 4]]) -> Vec<u8> {
        let mut out = 40_u32.to_le_bytes().to_vec();
        out.extend([width, height].iter().flat_map(|side| side.to_le_bytes()));
        out.extend([1, depth].iter().flat_map(|part| part.to_le_bytes()));
        out.extend([packing, 0, 0, 0, colours.len() as u32, 0].iter().flat_map(|part| part.to_le_bytes()));
        out.extend(colours.iter().flatten());
        out
    }

    fn dots(info: &[u8], bits: &[u8]) -> Dots {
        match read(Bytes(info), bits, None, false) {
            Some(Picture::Dots(dots)) => dots,
            _ => panic!("no dots"),
        }
    }

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    #[test]
    fn every_depth_gives_the_same_dots() {
        let table = [[0, 0, 255, 0], [255, 0, 0, 0]];
        let pad = |line: &[u8]| [line, &vec![0; line.len().next_multiple_of(4) - line.len()]].concat();
        let two = |up: &[u8], down: &[u8]| [pad(down), pad(up)].concat();
        for (depth, up, down) in [
            (1, vec![0b0100_0000], vec![0b1000_0000]),
            (4, vec![0x01], vec![0x10]),
            (8, vec![0, 1], vec![1, 0]),
            (16, vec![0, 0x7C, 0x1F, 0], vec![0x1F, 0, 0, 0x7C]),
            (24, vec![0, 0, 255, 255, 0, 0], vec![255, 0, 0, 0, 0, 255]),
            (32, vec![0, 0, 255, 0, 255, 0, 0, 0], vec![255, 0, 0, 0, 0, 0, 255, 0]),
        ] {
            let table = if depth <= 8 { &table[..] } else { &[] };
            let found = dots(&head(2, 2, depth, 0, table), &two(&up, &down));
            assert_eq!(found.all, [RED, BLUE, BLUE, RED], "{depth}");
        }
    }

    #[test]
    fn runs_of_dots_and_broken_ones() {
        let info = head(4, -2, 8, 1, &[[0, 0, 255, 0], [255, 0, 0, 0]]);
        let bits = [3, 1, 1, 0, 0, 0, 0, 3, 0, 1, 0, 0, 1, 1, 0, 1];
        assert_eq!(dots(&info, &bits).all, [BLUE, BLUE, BLUE, RED, RED, BLUE, RED, BLUE]);
        for end in 0..bits.len() {
            read(Bytes(&info), &bits[..end], None, false);
        }
        for end in 0..info.len() {
            read(Bytes(&info[..end]), &bits, None, false);
        }
        assert!(read(Bytes(&head(i32::MAX, i32::MIN, 24, 0, &[])), &bits, None, false).is_none());
    }
}
