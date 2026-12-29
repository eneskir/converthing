//! Light as wide as the eye sees it, in few bits: LogL and LogLuv, which TIFF took over from Silicon Graphics. How bright a dot
//! is stands there by its power of two, and its colour as a place in the diagram of all colours (CIE 1976).

/// Runs of the same byte and bytes as they are, for the highest byte of all dots of a line first.
fn planes(packed: &mut &[u8], bytes: usize, wide: usize) -> Option<Vec<u32>> {
    let mut line = vec![0_u32; wide];
    for plane in (0..bytes).rev() {
        let mut at = 0;
        while at < wide {
            let (&count, rest) = packed.split_first()?;
            let count = usize::from(count);
            if count >= 128 {
                let (&byte, rest) = rest.split_first()?;
                let end = (at + count - 126).min(wide);
                line[at..end].iter_mut().for_each(|dot| *dot |= u32::from(byte) << (8 * plane));
                (at, *packed) = (end, rest);
            } else {
                let own = rest.get(..count)?;
                line[at..].iter_mut().zip(own).for_each(|(dot, byte)| *dot |= u32::from(*byte) << (8 * plane));
                (at, *packed) = (at + count, &rest[count..]);
            }
        }
    }
    Some(line)
}

/// How a part is packed: a brightness alone, both in four bytes, or both in three.
#[derive(Clone, Copy, PartialEq)]
pub enum Way {
    Bright,
    Fine,
    Short,
}

impl Way {
    pub fn numbers(self) -> usize {
        if self == Self::Bright { 1 } else { 3 }
    }
}

/// The light of the dots as fractions of four bytes: of red, green and blue, or of all together.
pub fn unpack(mut packed: &[u8], way: Way, wide: usize, high: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(wide * high * way.numbers() * 4);
    let mut put = |light: f64| out.extend((light as f32).to_be_bytes());
    for _ in 0..high {
        let line = match way {
            Way::Bright => planes(&mut packed, 2, wide),
            Way::Fine => planes(&mut packed, 4, wide),
            Way::Short => packed.split_at_checked(wide * 3).map(|(line, rest)| {
                packed = rest;
                line.chunks_exact(3).map(|dot| dot.iter().fold(0, |all, &byte| all << 8 | u32::from(byte))).collect()
            }),
        };
        let Some(line) = line else { break };
        for dot in line {
            match way {
                Way::Bright => put(bright(dot)),
                Way::Fine => {
                    let place = |byte: u32| (f64::from(byte & 0xFF) + 0.5) / 410.0;
                    lights(bright(dot >> 16), (place(dot >> 8), place(dot))).into_iter().for_each(&mut put);
                }
                Way::Short => {
                    let power = dot >> 14;
                    let bright = if power == 0 { 0.0 } else { ((f64::from(power) + 0.5) / 64.0 - 12.0).exp2() };
                    lights(bright, place(dot & 0x3FFF)).into_iter().for_each(&mut put);
                }
            }
        }
    }
    out
}

/// One bit for below zero, and 15 for the power of two.
fn bright(number: u32) -> f64 {
    let power = number & 0x7FFF;
    let light = if power == 0 { 0.0 } else { ((f64::from(power) + 0.5) / 256.0 - 64.0).exp2() };
    if number & 0x8000 == 0 { light } else { -light }
}

/// Red, green and blue of a screen, for a white in the middle of the diagram.
fn lights(bright: f64, (u, v): (f64, f64)) -> [f64; 3] {
    let share = 1.0 / (6.0 * u - 16.0 * v + 12.0);
    let (x, y) = (9.0 * u * share, 4.0 * v * share);
    let (x, z) = (x / y * bright, (1.0 - x - y) / y * bright);
    [2.690 * x - 1.276 * bright - 0.414 * z, -1.022 * x + 1.978 * bright + 0.044 * z, 0.061 * x - 0.224 * bright + 1.163 * z]
}

/// The side of the squares that the short way divides the diagram into, and the lowest of them.
const SQUARE: f64 = 0.0035;
const LOWEST: f64 = 0.01694;
/// Where the squares of a row begin, in millionths, how many there are, and how many rows of this kind follow each other.
const ROWS: [(u32, u32, u32); 78] = [
    (247663, 4, 1),
    (243779, 6, 1),
    (241684, 7, 1),
    (237874, 9, 1),
    (235906, 10, 1),
    (232153, 12, 1),
    (228352, 14, 1),
    (226259, 15, 1),
    (222371, 17, 1),
    (220410, 18, 1),
    (214710, 21, 1),
    (212714, 22, 1),
    (210721, 23, 1),
    (204976, 26, 1),
    (202986, 27, 1),
    (199245, 29, 1),
    (195525, 31, 1),
    (193560, 32, 1),
    (189878, 34, 1),
    (186216, 36, 2),
    (182592, 38, 1),
    (179003, 40, 1),
    (175466, 42, 1),
    (172001, 44, 2),
    (168612, 46, 2),
    (163575, 49, 1),
    (158642, 52, 3),
    (153815, 55, 2),
    (149097, 58, 2),
    (142746, 62, 3),
    (138270, 65, 3),
    (132166, 69, 2),
    (126204, 73, 3),
    (120381, 77, 4),
    (112962, 82, 3),
    (107450, 86, 4),
    (100343, 91, 3),
    (95126, 95, 4),
    (88276, 100, 4),
    (81523, 105, 4),
    (74861, 110, 4),
    (68290, 115, 4),
    (63573, 119, 4),
    (57219, 124, 4),
    (50985, 129, 5),
    (44859, 134, 4),
    (40571, 138, 4),
    (36339, 142, 4),
    (32139, 146, 4),
    (27947, 150, 3),
    (23739, 154, 4),
    (19504, 158, 3),
    (16976, 161, 4),
    (12639, 165, 3),
    (9991, 168, 3),
    (9016, 170, 3),
    (6217, 173, 2),
    (5097, 175, 3),
    (3909, 177, 2),
    (2340, 177, 1),
    (2389, 170, 1),
    (1068, 164, 1),
    (1653, 157, 1),
    (717, 150, 1),
    (1614, 143, 1),
    (270, 136, 1),
    (484, 129, 1),
    (1103, 123, 1),
    (1242, 115, 1),
    (1188, 109, 1),
    (1011, 103, 1),
    (709, 97, 1),
    (301, 89, 1),
    (2416, 82, 1),
    (3251, 76, 1),
    (3246, 69, 1),
    (4141, 62, 1),
    (5963, 55, 1),
];
/// The last rows, which grow short quickly.
const LAST: [(u32, u32, u32); 4] = [(8839, 47, 1), (10490, 40, 1), (16994, 31, 1), (23659, 21, 1)];

/// The middle of a square by its number; that of white for a number that no square has.
fn place(number: u32) -> (f64, f64) {
    const WHITE: (f64, f64) = (0.210_526, 0.473_684);
    let (mut first, mut row) = (0, 0);
    for &(begin, count, rows) in ROWS.iter().chain(&LAST) {
        let all = count * rows;
        if number < first + all {
            let (line, at) = ((number - first) / count, (number - first) % count);
            let u = f64::from(begin) / 1e6 + (f64::from(at) + 0.5) * SQUARE;
            return (u, LOWEST + (f64::from(row + line) + 0.5) * SQUARE);
        }
        (first, row) = (first + all, row + rows);
    }
    WHITE
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(data: &[u8]) -> Vec<f32> {
        data.as_chunks::<4>().0.iter().map(|bytes| f32::from_be_bytes(*bytes)).collect()
    }

    #[test]
    fn white_is_white_in_every_way() {
        assert_eq!(ROWS.iter().chain(&LAST).map(|(_, count, rows)| count * rows).sum::<u32>(), 16_289);
        assert_eq!(ROWS.iter().chain(&LAST).map(|(.., rows)| rows).sum::<u32>(), 163);
        // One, by its power of two.
        let one = 64 * 256;
        let fine = [128, (one >> 8) as u8, 2, one as u8, one as u8, 130, 86, 128, 194];
        let light = seen(&unpack(&fine, Way::Fine, 2, 1));
        assert!(light.len() == 6 && light.iter().all(|light| (light - 1.0).abs() < 0.03), "{light:?}");
        let light = seen(&unpack(&[129, (one >> 8) as u8, 129, one as u8], Way::Bright, 3, 1));
        assert!(light.len() == 3 && light.iter().all(|light| (light - 1.0).abs() < 0.01), "{light:?}");
        let code = (0..16_289).min_by(|&one, &other| {
            let far = |number| (place(number).0 - 0.2105).hypot(place(number).1 - 0.4737);
            far(one).total_cmp(&far(other))
        });
        let short = ((12 * 64) << 14 | code.unwrap()).to_be_bytes();
        let light = seen(&unpack(&short[1..], Way::Short, 1, 1));
        assert!(light.len() == 3 && light.iter().all(|light| (light - 1.0).abs() < 0.05), "{light:?}");
        assert_eq!(place(0x3FFF).0, 0.210_526);
    }

    #[test]
    fn cut_parts_break_nothing() {
        for length in 0..9 {
            unpack(&[128, 1, 2, 3, 4, 5, 6, 7, 8][..length], Way::Fine, 3, 2);
            unpack(&[128, 1, 2, 3, 4, 5, 6, 7, 8][..length], Way::Short, 3, 2);
        }
    }
}
