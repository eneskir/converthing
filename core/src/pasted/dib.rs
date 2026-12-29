//! Pictures as Windows holds them on the clipboard. Programs write them each in their own way, and old ones leave the fourth
//! byte of a dot as it comes, where others say how much of the dot can be seen.

use crate::error::{Error, Result, damaged};

/// Above it the computer would run out of memory.
const MOST_DOTS: usize = 1 << 28;

/// The oldest head. All others begin like the usual one.
const OLDEST: usize = 12;
const USUAL: usize = 40;
/// From this length on a head tells which bits say how much can be seen.
const WITH_COVER: usize = 56;
const WITH_PROFILE: usize = 124;

/// How the dots are packed.
const PLAIN: u32 = 0;
const RUNS_OF_BYTES: u32 = 1;
const RUNS_OF_HALVES: u32 = 2;
const MASKS: u32 = 3;
const JPEG: u32 = 4;
const PNG: u32 = 5;
const MASKS_WITH_COVER: u32 = 6;

/// A TIFF begins with where its list of entries is, and the dots come right behind that.
const BEFORE_DOTS: usize = 8;

/// The picture as a file that the converter reads, with every dot as it was.
pub fn as_file(dib: &[u8]) -> Result<Vec<u8>> {
    let head = Head::read(dib).ok_or_else(broken)?;
    if matches!(head.packing, JPEG | PNG) {
        return Ok(dib[head.length..].to_vec());
    }
    head.parts(dib)?;
    let mut file = Vec::new();
    let length = head.width * head.height * 4 + BEFORE_DOTS;
    file.try_reserve_exact(length).map_err(|_| Error::NoMemory)?;
    file.resize(length, 0);
    let is_cover_told = head.lay(dib, &mut file[BEFORE_DOTS..])?;
    let cover = cover_of(file[BEFORE_DOTS..].as_chunks_mut().0, is_cover_told);
    if cover == Cover::None {
        for dot in 0..head.width * head.height {
            file.copy_within(BEFORE_DOTS + dot * 4..BEFORE_DOTS + dot * 4 + 3, BEFORE_DOTS + dot * 3);
        }
        file.truncate(BEFORE_DOTS + head.width * head.height * 3);
    }
    head.finish(&mut file, cover, profile(dib, &head));
    Ok(file)
}

fn broken() -> Error {
    Error::Damaged("the copied picture ends too early".into())
}

fn number(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn short(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

struct Head {
    length: usize,
    width: usize,
    height: usize,
    is_from_the_top: bool,
    bits: usize,
    packing: u32,
    dots_a_metre: [u32; 2],
    /// How many colours are in the table, when it is told.
    colours: usize,
    /// Which bits of a dot are red, green, blue, and how much of it can be seen.
    masks: [u32; 4],
}

impl Head {
    fn read(dib: &[u8]) -> Option<Self> {
        let length = number(dib, 0)? as usize;
        let is_oldest = length == OLDEST;
        if !is_oldest && length < USUAL || length > dib.len() {
            return None;
        }
        let (width, height, bits, packing) = if is_oldest {
            (i32::from(short(dib, 4)?), i32::from(short(dib, 6)?), short(dib, 10)?, PLAIN)
        } else {
            (number(dib, 4)? as i32, number(dib, 8)? as i32, short(dib, 14)?, number(dib, 16)?)
        };
        let at = |place: usize| if is_oldest { Some(0) } else { number(dib, place) };
        let mut masks = match bits {
            16 => [0x7C00, 0x3E0, 0x1F, 0],
            _ => [0xFF_0000, 0xFF00, 0xFF, 0],
        };
        if matches!(packing, MASKS | MASKS_WITH_COVER) {
            masks = [at(40)?, at(44)?, at(48)?, 0];
        }
        if length >= WITH_COVER || packing == MASKS_WITH_COVER {
            masks[3] = at(52)?;
        }
        let (width, is_from_the_top, height) = (usize::try_from(width).ok()?, height < 0, height.unsigned_abs() as usize);
        let is_possible = width > 0 && height > 0 && width.checked_mul(height)? <= MOST_DOTS;
        is_possible.then_some(Self {
            length,
            width,
            height,
            is_from_the_top,
            bits: bits.into(),
            packing,
            dots_a_metre: [at(24)?, at(28)?],
            colours: at(32)? as usize,
            masks,
        })
    }

    /// Of a row, which ends at a whole number of four bytes.
    fn wide(&self) -> usize {
        (self.width * self.bits).div_ceil(32) * 4
    }

    /// The table of colours, how many bytes each of them has, and the dots.
    fn parts<'a>(&self, dib: &'a [u8]) -> Result<(&'a [u8], usize, &'a [u8])> {
        let entry = if self.length == OLDEST { 3 } else { 4 };
        let masks = match self.packing {
            MASKS if self.length == USUAL => 12,
            MASKS_WITH_COVER if self.length == USUAL => 16,
            _ => 0,
        };
        let mut from = self.length + masks;
        let is_packed = matches!(self.packing, RUNS_OF_BYTES | RUNS_OF_HALVES);
        // Some programs leave the end of the last row out.
        let least = if is_packed { 0 } else { self.wide() * (self.height - 1) + (self.width * self.bits).div_ceil(8) };
        let has_room = |from: usize| dib.len().checked_sub(least).is_some_and(|last| from <= last);
        let table = match (self.bits, self.colours) {
            (..=8, 0) => entry << self.bits,
            (_, colours) => colours.saturating_mul(entry),
        };
        // Windows and some programs write the masks once more behind a head that has them already.
        let is_repeated = self.packing == MASKS && self.length > USUAL && dib.get(40..52) == dib.get(from..from + 12);
        if is_repeated && has_room(from.saturating_add(table).saturating_add(12)) {
            from += 12;
        }
        // A table for dots that name their colours themselves is only advice, and some tell of one that is not there.
        let table = if self.bits > 8 && !has_room(from.saturating_add(table)) { 0 } else { table };
        let dots = from.checked_add(table).filter(|&at| has_room(at)).and_then(|at| dib.get(at..)).ok_or_else(broken)?;
        Ok((&dib[from..from + table], entry, dots))
    }

    /// Writes red, green, blue and how much can be seen of each dot, from the top. Tells whether the head knows of the last.
    fn lay(&self, dib: &[u8], out: &mut [u8]) -> Result<bool> {
        let (table, entry, dots) = self.parts(dib)?;
        let row = |y: usize| if self.is_from_the_top { y } else { self.height - 1 - y };
        let rows = out.chunks_exact_mut(self.width * 4).enumerate().map(|(y, line)| (row(y), line.as_chunks_mut::<4>().0));
        let colour = |place: usize| match table.get(place * entry..place * entry + 3) {
            Some(&[blue, green, red]) => [red, green, blue, 255],
            _ => [0, 0, 0, 255],
        };
        match (self.packing, self.bits) {
            (RUNS_OF_BYTES, 8) | (RUNS_OF_HALVES, 4) => {
                let places = unrolled(dots, self.width, self.height, self.packing == RUNS_OF_HALVES);
                for (y, line) in rows {
                    let places = &places[y * self.width..];
                    line.iter_mut().zip(places).for_each(|(dot, &place)| *dot = colour(place.into()));
                }
                Ok(true)
            }
            (PLAIN, 1 | 2 | 4 | 8) => {
                let colours: Vec<_> = (0..1 << self.bits).map(colour).collect();
                for (y, line) in rows {
                    let bytes = &dots[y * self.wide()..];
                    for (x, dot) in line.iter_mut().enumerate() {
                        let at = x * self.bits;
                        let place = bytes[at / 8] >> (8 - self.bits - at % 8) & ((1_u16 << self.bits) - 1) as u8;
                        *dot = colours[usize::from(place)];
                    }
                }
                Ok(true)
            }
            (PLAIN | MASKS | MASKS_WITH_COVER, 16 | 24 | 32) => {
                let size = self.bits / 8;
                let whole = u32::MAX >> (32 - self.bits);
                let [red, green, blue, cover] = self.masks.map(|mask| Bits::of(mask & whole));
                let unused = Bits::of(whole & !self.masks.iter().fold(0, |all, mask| all | mask));
                let is_told = cover.most > 0;
                let cover = match (is_told, self.bits) {
                    (true, _) => Some(cover),
                    // Not told, but many programs put it there.
                    (false, 32) if unused.most == 255 => Some(unused),
                    _ => None,
                };
                for (y, line) in rows {
                    let bytes = &dots[y * self.wide()..];
                    for (dot, bytes) in line.iter_mut().zip(bytes.chunks_exact(size)) {
                        let mut whole = [0; 4];
                        whole[..size].copy_from_slice(bytes);
                        let whole = u32::from_le_bytes(whole);
                        let seen = cover.as_ref().map_or(255, |cover| cover.share(whole));
                        *dot = [red.share(whole), green.share(whole), blue.share(whole), seen];
                    }
                }
                Ok(is_told || cover.is_none())
            }
            _ => damaged("the copied picture is packed in an unknown way"),
        }
    }

    /// Writes what a TIFF says of its dots behind them.
    fn finish(&self, tiff: &mut Vec<u8>, cover: Cover, profile: Option<&[u8]>) {
        const SHORT: u16 = 3;
        const LONG: u16 = 4;
        const SHARE: u16 = 5;
        const ANYTHING: u16 = 7;
        let channels = if cover == Cover::None { 3 } else { 4 };
        let long = |value: usize| (value as u32).to_le_bytes().to_vec();
        let shorts = |values: &[u16]| values.iter().flat_map(|value| value.to_le_bytes()).collect::<Vec<_>>();
        let mut entries = vec![
            (256, LONG, 1, long(self.width)),
            (257, LONG, 1, long(self.height)),
            (258, SHORT, channels, shorts(&[8; 4][..channels])),
            (259, SHORT, 1, shorts(&[1])),
            (262, SHORT, 1, shorts(&[2])),
            (273, LONG, 1, long(BEFORE_DOTS)),
            (277, SHORT, 1, shorts(&[channels as u16])),
            (278, LONG, 1, long(self.height)),
            (279, LONG, 1, long(self.width * self.height * channels)),
        ];
        if self.dots_a_metre.iter().all(|&dots| (1..1 << 24).contains(&dots)) {
            const CENTIMETRES: u16 = 3;
            let share = |dots: u32| [dots, 100].map(u32::to_le_bytes).concat();
            entries.push((282, SHARE, 1, share(self.dots_a_metre[0])));
            entries.push((283, SHARE, 1, share(self.dots_a_metre[1])));
            entries.push((296, SHORT, 1, shorts(&[CENTIMETRES])));
        }
        match cover {
            Cover::None => {}
            Cover::Mixed => entries.push((338, SHORT, 1, shorts(&[1]))),
            Cover::Apart => entries.push((338, SHORT, 1, shorts(&[2]))),
        }
        entries.extend(profile.map(|profile| (34675, ANYTHING, profile.len(), profile.to_vec())));

        tiff.resize(tiff.len().next_multiple_of(2), 0);
        let list = tiff.len();
        let mut apart = Vec::new();
        let behind = list + 2 + entries.len() * 12 + 4;
        tiff.extend((entries.len() as u16).to_le_bytes());
        for (tag, kind, count, mut value) in entries {
            tiff.extend(u16::to_le_bytes(tag));
            tiff.extend(kind.to_le_bytes());
            tiff.extend((count as u32).to_le_bytes());
            if value.len() > 4 {
                let at = long(behind + apart.len());
                value.resize(value.len().next_multiple_of(2), 0);
                apart.append(&mut value);
                value = at;
            }
            value.resize(4, 0);
            tiff.extend(value);
        }
        tiff.extend([0; 4]);
        tiff.extend(apart);
        tiff[..4].copy_from_slice(b"II*\0");
        tiff[4..BEFORE_DOTS].copy_from_slice(&(list as u32).to_le_bytes());
    }
}

/// Some bits of a dot that hold one of its numbers.
struct Bits {
    mask: u32,
    from: u32,
    most: u32,
}

impl Bits {
    fn of(mask: u32) -> Self {
        let from = mask.trailing_zeros() % 32;
        Self { mask, from, most: mask >> from }
    }

    /// The number as one of 0 to 255.
    fn share(&self, dot: u32) -> u8 {
        if self.most == 255 {
            return ((dot & self.mask) >> self.from) as u8;
        }
        let (most, value) = (u64::from(self.most.max(1)), u64::from((dot & self.mask) >> self.from));
        ((value * 255 + most / 2) / most) as u8
    }
}

/// Runs of the same place in the table, and single places between them. What they skip stays the first place.
fn unrolled(packed: &[u8], width: usize, height: usize, is_of_halves: bool) -> Vec<u8> {
    let mut places = vec![0; width * height];
    let (mut x, mut y, mut at) = (0, 0, 0);
    let half = |byte: u8, number: usize| if number.is_multiple_of(2) { byte >> 4 } else { byte & 15 };
    while let Some(&[count, value]) = packed.get(at..at + 2) {
        at += 2;
        let mut put = |x: usize, value: u8| {
            if x < width && y < height {
                places[y * width + x] = value;
            }
        };
        match (usize::from(count), value) {
            (0, 0) => (x, y) = (0, y + 1),
            (0, 1) => break,
            (0, 2) => {
                let Some(&[right, up]) = packed.get(at..at + 2) else { break };
                (x, y, at) = (x + usize::from(right), y + usize::from(up), at + 2);
            }
            (0, single) => {
                let single = usize::from(single);
                let length = if is_of_halves { single.div_ceil(2) } else { single };
                let Some(bytes) = packed.get(at..at + length) else { break };
                (0..single).for_each(|n| put(x + n, if is_of_halves { half(bytes[n / 2], n) } else { bytes[n] }));
                (x, at) = (x + single, at + length.next_multiple_of(2));
            }
            (count, value) => {
                (0..count).for_each(|n| put(x + n, if is_of_halves { half(value, n) } else { value }));
                x += count;
            }
        }
    }
    places
}

/// How much of the dots can be seen.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Cover {
    /// All of them.
    None,
    /// The colours are darker by it already, as Windows itself wants them.
    Mixed,
    Apart,
}

/// Whether the fourth number of the dots says what it seems to say. Where the head does not tell of it, it is believed only
/// if nothing that somebody drew would vanish.
fn cover_of(dots: &[[u8; 4]], is_told: bool) -> Cover {
    let first = dots.first().map_or(255, |dot| dot[3]);
    let is_even = dots.iter().all(|dot| dot[3] == first);
    if is_even && (!is_told || matches!(first, 0 | 255)) {
        return Cover::None;
    }
    if is_told {
        return Cover::Apart;
    }
    if dots.iter().all(|&[red, green, blue, seen]| red.max(green).max(blue) <= seen) {
        return Cover::Mixed;
    }
    let mut unseen = dots.iter().filter(|dot| dot[3] == 0).map(|dot| &dot[..3]);
    let hides_something = unseen.next().is_some_and(|first| unseen.any(|dot| dot != first));
    if hides_something { Cover::None } else { Cover::Apart }
}

/// The colour profile that lies in the picture. One that is only named is a file somewhere, which is not opened.
fn profile<'a>(dib: &'a [u8], head: &Head) -> Option<&'a [u8]> {
    const INSIDE: u32 = u32::from_be_bytes(*b"MBED");
    if head.length < WITH_PROFILE || number(dib, 56)? != INSIDE {
        return None;
    }
    let (from, length) = (number(dib, 112)? as usize, number(dib, 116)? as usize);
    let profile = dib.get(from..from.checked_add(length)?)?;
    (profile.get(36..40)? == b"acsp" && profile.get(16..20)? == b"RGB ").then_some(profile)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const WHITE: [u8; 4] = [255; 4];
    const BLACK: [u8; 4] = [0, 0, 0, 255];

    /// A head of any length, with zeros where nothing is said.
    fn head(length: u32, width: i32, height: i32, bits: u16, packing: u32) -> Vec<u8> {
        let mut head = [&length.to_le_bytes()[..], &width.to_le_bytes(), &height.to_le_bytes(), &1_u16.to_le_bytes()].concat();
        head.extend(bits.to_le_bytes());
        head.extend(packing.to_le_bytes());
        head.resize(length as usize, 0);
        head
    }

    fn put(head: &mut [u8], at: usize, values: &[u32]) {
        values.iter().enumerate().for_each(|(n, value)| head[at + n * 4..][..4].copy_from_slice(&value.to_le_bytes()));
    }

    /// The dots from the top, and what the file says of how much can be seen.
    fn seen(dib: &[u8]) -> (Vec<[u8; 4]>, Option<u16>) {
        let file = as_file(dib).unwrap();
        let entry = |wanted: u16| {
            let list = number(&file, 4).unwrap() as usize;
            let count = short(&file, list).unwrap() as usize;
            let entries = (0..count).map(|n| list + 2 + n * 12);
            entries.into_iter().find(|&at| short(&file, at) == Some(wanted)).map(|at| at + 8)
        };
        let channels = short(&file, entry(277).unwrap()).unwrap() as usize;
        let length = number(&file, entry(279).unwrap()).unwrap() as usize;
        let dots = file[8..8 + length].chunks(channels).map(|dot| [dot[0], dot[1], dot[2], dot.get(3).copied().unwrap_or(255)]);
        (dots.collect(), entry(338).map(|at| short(&file, at).unwrap()))
    }

    fn dots(dib: &[u8]) -> Vec<[u8; 4]> {
        seen(dib).0
    }

    const TABLE: [u8; 16] = [0, 0, 0, 0, 0, 0, 255, 0, 0, 255, 0, 0, 255, 0, 0, 0];

    #[test]
    fn tables_of_every_size_are_followed() {
        // Black, red; three dots from the bottom row up.
        let one = [head(40, 3, 2, 1, PLAIN), TABLE[..8].to_vec(), vec![0b0100_0000, 0, 0, 0, 0b1010_0000, 0, 0, 0]].concat();
        assert_eq!(dots(&one), [RED, BLACK, RED, BLACK, RED, BLACK]);
        let mut four = [head(40, 3, 1, 4, PLAIN), TABLE.to_vec(), vec![0x12, 0x30, 0, 0]].concat();
        put(&mut four, 32, &[4]);
        assert_eq!(dots(&four), [RED, GREEN, BLUE]);
        let mut whole = TABLE.to_vec();
        whole.resize(1024, 0);
        whole[1020..1023].fill(255);
        let eight = [head(40, 3, -2, 8, PLAIN), whole, vec![1, 2, 3, 0, 255, 0, 1, 0]].concat();
        assert_eq!(dots(&eight), [RED, GREEN, BLUE, WHITE, BLACK, RED]);
    }

    #[test]
    fn the_oldest_head_has_colours_of_three_bytes() {
        let mut dib = 12_u32.to_le_bytes().to_vec();
        [3_u16, 1, 1, 1].iter().for_each(|value| dib.extend(value.to_le_bytes()));
        dib.extend([0, 0, 0, 0, 0, 255, 0b0100_0000, 0, 0, 0]);
        assert_eq!(dots(&dib), [BLACK, RED, BLACK]);
    }

    #[test]
    fn numbers_of_any_length_reach_from_nothing_to_all() {
        let of_sixteen = |values: [u16; 4]| values.map(u16::to_le_bytes).concat();
        let plain = [head(40, 4, 1, 16, PLAIN), of_sixteen([0x7C00, 0x03E0, 0x001F, 0x8000 | 16 << 10])].concat();
        assert_eq!(dots(&plain), [RED, GREEN, BLUE, [132, 0, 0, 255]]);
        let masks = [0xF800_u32, 0x07E0, 0x001F].map(u32::to_le_bytes).concat();
        let with_masks = [head(40, 4, 1, 16, MASKS), masks, of_sixteen([0xF800, 0x07E0, 0x001F, 0xFFFF])].concat();
        assert_eq!(dots(&with_masks), [RED, GREEN, BLUE, WHITE]);
        let mut deep = [head(108, 2, 1, 32, MASKS), [0x3FF_u32 << 20, 0xC000_0000 | 512].map(u32::to_le_bytes).concat()].concat();
        put(&mut deep, 40, &[0x3FF << 20, 0x3FF << 10, 0x3FF, 0xC000_0000]);
        assert_eq!(seen(&deep), (vec![[255, 0, 0, 0], [0, 0, 128, 255]], Some(2)));
        let threes = [head(40, 1, 2, 24, PLAIN), vec![255, 0, 0, 0, 0, 0, 255, 0]].concat();
        assert_eq!(dots(&threes), [RED, BLUE]);
    }

    #[test]
    fn runs_are_unrolled() {
        let runs = vec![2, 1, 1, 2, 0, 0, 0, 3, 3, 2, 1, 0, 0, 1];
        let mut eight = [head(40, 3, 2, 8, RUNS_OF_BYTES), TABLE.to_vec(), runs].concat();
        put(&mut eight, 32, &[4]);
        assert_eq!(dots(&eight), [BLUE, GREEN, RED, RED, RED, GREEN]);
        let halves = vec![3, 0x12, 0, 0, 0, 2, 1, 0, 0, 3, 0x32, 0x10, 0, 1];
        let mut four = [head(40, 4, 2, 4, RUNS_OF_HALVES), TABLE.to_vec(), halves].concat();
        put(&mut four, 32, &[4]);
        assert_eq!(dots(&four), [BLACK, BLUE, GREEN, RED, RED, GREEN, RED, BLACK]);
    }

    fn with_cover(length: u32, dots: &[[u8; 4]]) -> Vec<u8> {
        let mut dib = head(length, dots.len() as i32, -1, 32, PLAIN);
        dib.extend(dots.iter().flat_map(|&[red, green, blue, seen]| [blue, green, red, seen]));
        dib
    }

    #[test]
    fn a_fourth_byte_nobody_tells_of_is_believed_only_if_it_makes_sense() {
        let nothing = [[9, 8, 7, 0], [6, 5, 4, 0]];
        assert_eq!(seen(&with_cover(40, &nothing)), (vec![[9, 8, 7, 255], [6, 5, 4, 255]], None));
        let mixed = [[0, 0, 0, 0], [100, 50, 0, 128], [255, 0, 0, 255]];
        assert_eq!(seen(&with_cover(40, &mixed)), (mixed.to_vec(), Some(1)));
        let apart = [[255, 255, 255, 0], [200, 50, 0, 128], [255, 255, 255, 0]];
        assert_eq!(seen(&with_cover(40, &apart)), (apart.to_vec(), Some(2)));
        let hidden = [[255, 255, 255, 0], [200, 50, 0, 255], [1, 2, 3, 0]];
        let all: Vec<_> = hidden.iter().map(|&[red, green, blue, _]| [red, green, blue, 255]).collect();
        assert_eq!(seen(&with_cover(40, &hidden)), (all, None));
        let even = [[200, 100, 50, 7], [1, 2, 3, 7]];
        assert_eq!(seen(&with_cover(40, &even)).1, None);
    }

    #[test]
    fn a_fourth_byte_the_head_tells_of_is_believed() {
        let told = |dots: &[[u8; 4]]| {
            let mut dib = with_cover(124, dots);
            put(&mut dib, 52, &[0xFF00_0000]);
            seen(&dib)
        };
        let hidden = [[255, 255, 255, 0], [200, 50, 0, 128], [1, 2, 3, 0]];
        assert_eq!(told(&hidden), (hidden.to_vec(), Some(2)));
        let dark = [[10, 10, 10, 128], [20, 20, 20, 255]];
        assert_eq!(told(&dark), (dark.to_vec(), Some(2)));
        assert_eq!(told(&[[9, 8, 7, 0], [6, 5, 4, 0]]), (vec![[9, 8, 7, 255], [6, 5, 4, 255]], None));
    }

    #[test]
    fn masks_that_stand_there_twice_are_no_dots() {
        let masks = [0xFF_0000, 0xFF00, 0xFF];
        for (is_repeated, spare) in [(true, 0), (false, 0), (false, 16)] {
            let mut dib = head(124, 2, 1, 32, MASKS);
            put(&mut dib, 40, &masks);
            if is_repeated {
                dib.extend(masks.map(u32::to_le_bytes).concat());
            }
            dib.extend([0, 0, 255, 0, 0, 255, 0, 0]);
            dib.resize(dib.len() + spare, 0xAA);
            assert_eq!(dots(&dib), [RED, GREEN], "{is_repeated} {spare}");
        }
    }

    #[test]
    fn a_table_that_is_only_told_of_is_left_out() {
        let mut dib = [head(40, 1, 1, 24, PLAIN), vec![0, 0, 255]].concat();
        put(&mut dib, 32, &[256]);
        assert_eq!(dots(&dib), [RED]);
        let mut with_table = [head(40, 1, 1, 24, PLAIN), vec![7; 8], vec![0, 255, 0, 0]].concat();
        put(&mut with_table, 32, &[2]);
        assert_eq!(dots(&with_table), [GREEN]);
    }

    #[test]
    fn a_whole_file_inside_comes_out() {
        let dib = [head(40, 1, 1, 0, PNG), b"\x89PNG".to_vec()].concat();
        assert_eq!(as_file(&dib).unwrap(), b"\x89PNG");
    }

    #[test]
    fn only_a_sound_profile_goes_along() {
        let mut profile = vec![0; 128];
        profile[16..20].copy_from_slice(b"RGB ");
        profile[36..40].copy_from_slice(b"acsp");
        let mut dib = head(124, 1, 1, 24, PLAIN);
        put(&mut dib, 56, &[u32::from_be_bytes(*b"MBED")]);
        put(&mut dib, 112, &[128, 128]);
        dib.extend([0, 0, 255, 0]);
        let has_profile = |dib: &[u8]| as_file(dib).unwrap().windows(4).any(|word| word == b"acsp");
        assert!(!has_profile(&dib), "it lies beyond the end");
        dib.extend(&profile);
        assert!(has_profile(&dib));
        put(&mut dib, 56, &[u32::from_be_bytes(*b"LINK")]);
        assert!(!has_profile(&dib));
    }

    #[test]
    fn a_broken_picture_is_an_error() {
        let short = [head(40, 100, 100, 32, PLAIN), vec![0; 100]].concat();
        let huge = head(40, i32::MAX, i32::MIN, 1, PLAIN);
        let odd = [head(40, 1, 1, 7, PLAIN), vec![0; 2000]].concat();
        for dib in [&short, &huge, &odd, &head(40, 0, 1, 8, PLAIN), &head(40, -1, 1, 8, PLAIN), &vec![40, 0, 0, 0], &vec![]] {
            assert!(as_file(dib).is_err());
        }
        let whole = [head(124, 2, 2, 32, MASKS), vec![7; 40]].concat();
        (0..whole.len()).for_each(|end| drop(as_file(&whole[..end])));
        // Whatever stands in the head, there is an answer.
        for (at, value) in (0..124).flat_map(|at| [0, 1, 7, 127, 255].map(|value| (at, value))) {
            let mut wrong = whole.clone();
            wrong[at] = value;
            drop(as_file(&wrong));
        }
    }
}
