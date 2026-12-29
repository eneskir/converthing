//! Outlines and letters of a TrueType font.

use std::collections::HashMap;

use crate::matrix::Matrix;
use crate::vector::{Point, Segment};

pub struct TrueType {
    data: Vec<u8>,
    /// Start and length by name.
    tables: HashMap<[u8; 4], (usize, usize)>,
    units: f64,
    has_long_places: bool,
    /// Platform, encoding, and glyph by code.
    maps: Vec<(u16, u16, HashMap<u32, u32>)>,
}

impl TrueType {
    pub fn read(data: Vec<u8>) -> Option<Self> {
        let count = usize::from(word(&data, 4)?);
        let mut tables = HashMap::new();
        for at in (0..count).map(|index| 12 + index * 16) {
            let name = data.get(at..at + 4)?.try_into().ok()?;
            tables.insert(name, (long(&data, at + 8)? as usize, long(&data, at + 12)? as usize));
        }
        let head = tables.get(b"head")?.0;
        let units = f64::from(word(&data, head + 18)?);
        let has_long_places = word(&data, head + 50)? != 0;
        let maps = tables.get(b"cmap").map(|(at, _)| letter_maps(&data, *at)).unwrap_or_default();
        (units > 0.0).then_some(Self { data, tables, units, has_long_places, maps })
    }

    /// The whole of a table, for a font that holds its outlines in another way.
    pub fn table(&self, name: &[u8; 4]) -> Option<&[u8]> {
        let (start, length) = *self.tables.get(name)?;
        self.data.get(start..start.checked_add(length)?)
    }

    /// So many of them make the size of the text.
    pub fn units(&self) -> f64 {
        self.units
    }

    /// The glyphs of all letters by their numbers in Unicode, or those of a font of symbols.
    pub fn letters(&self) -> Option<&HashMap<u32, u32>> {
        let find = |kind: (u16, u16)| self.maps.iter().find(|(p, e, _)| (*p, *e) == kind).map(|(.., map)| map);
        [UNICODE, UNICODE_BMP, SYMBOLS].into_iter().find_map(find)
    }

    /// The glyphs that this one is made of.
    pub fn parts_of(&self, glyph: u32) -> Vec<u32> {
        let mut parts = Vec::new();
        let Some(data) = self.data_of(glyph as usize).filter(|data| signed(data, 0).is_some_and(|contours| contours < 0)) else {
            return parts;
        };
        let mut at = 10;
        while let (Some(flags), Some(part)) = (word(data, at), word(data, at + 2)) {
            parts.push(part.into());
            let turned = [(1 << 3, 2), (1 << 6, 4), (1 << 7, 8)].iter().find(|(flag, _)| flags & flag != 0);
            at += 4 + if flags & 1 != 0 { 4 } else { 2 } + turned.map_or(0, |(_, length)| *length);
            if flags & 1 << 5 == 0 {
                break;
            }
        }
        parts
    }

    pub fn glyph_of(&self, platform: u16, encoding: u16, code: u32) -> Option<u32> {
        let map = self.maps.iter().find(|(p, e, _)| (*p, *e) == (platform, encoding))?;
        map.2.get(&code).copied().filter(|glyph| *glyph != 0)
    }

    /// In parts of the text size. `None` for a glyph the font does not have.
    pub fn path(&self, glyph: u32) -> Option<Vec<Segment>> {
        let mut path = Vec::new();
        let mut parts_left = 64;
        let scale = 1.0 / self.units;
        self.add(
            glyph,
            Matrix([scale, 0.0, 0.0, scale, self.shift(glyph).unwrap_or(0.0) * scale, 0.0]),
            &mut parts_left,
            &mut path,
        )?;
        Some(path)
    }

    /// How far the outline moves so that it starts at the side the font's metrics tell.
    fn shift(&self, glyph: u32) -> Option<f64> {
        let glyph = glyph as usize;
        let wide = usize::from(word(self.table(b"hhea")?, 34)?);
        let metrics = self.table(b"hmtx")?;
        // After the last glyph with a width of its own only the sides follow.
        let side = signed(metrics, if glyph < wide { glyph * 4 + 2 } else { wide * 4 + (glyph - wide) * 2 })?;
        let start = signed(self.data_of(glyph)?, 2)?;
        Some(f64::from(side) - f64::from(start))
    }

    /// Empty for a glyph without an outline.
    pub fn data_of(&self, glyph: usize) -> Option<&[u8]> {
        let places = self.table(b"loca")?;
        let place = |index: usize| {
            if self.has_long_places {
                long(places, index * 4).map(|at| at as usize)
            } else {
                word(places, index * 2).map(|at| usize::from(at) * 2)
            }
        };
        self.table(b"glyf")?.get(place(glyph)?..place(glyph + 1)?)
    }

    fn add(&self, glyph: u32, matrix: Matrix, parts_left: &mut usize, path: &mut Vec<Segment>) -> Option<()> {
        *parts_left = parts_left.checked_sub(1)?;
        let data = self.data_of(glyph as usize)?;
        if data.is_empty() {
            return Some(());
        }
        let contours = signed(data, 0)?;
        if contours < 0 {
            self.add_parts(data, matrix, parts_left, path)
        } else {
            add_contours(data, contours as usize, matrix, path)
        }
    }

    fn add_parts(&self, data: &[u8], matrix: Matrix, parts_left: &mut usize, path: &mut Vec<Segment>) -> Option<()> {
        const WORDS: u16 = 1;
        const IS_SHIFT: u16 = 1 << 1;
        const ONE_SCALE: u16 = 1 << 3;
        const MORE: u16 = 1 << 5;
        const TWO_SCALES: u16 = 1 << 6;
        const FULL_MATRIX: u16 = 1 << 7;
        let mut at = 10;
        loop {
            let (flags, glyph) = (word(data, at)?, word(data, at + 2)?);
            at += 4;
            let (x, y) = if flags & WORDS != 0 {
                at += 4;
                (signed(data, at - 4)?, signed(data, at - 2)?)
            } else {
                at += 2;
                (i16::from(*data.get(at - 2)? as i8), i16::from(*data.get(at - 1)? as i8))
            };
            // Placing by numbered points is not done; no such font has been seen.
            let (x, y) = if flags & IS_SHIFT != 0 { (f64::from(x), f64::from(y)) } else { (0.0, 0.0) };
            let mut part = || {
                at += 2;
                signed(data, at - 2).map(|value| f64::from(value) / 16384.0)
            };
            let [a, b, c, d] = if flags & ONE_SCALE != 0 {
                let scale = part()?;
                [scale, 0.0, 0.0, scale]
            } else if flags & TWO_SCALES != 0 {
                [part()?, 0.0, 0.0, part()?]
            } else if flags & FULL_MATRIX != 0 {
                [part()?, part()?, part()?, part()?]
            } else {
                [1.0, 0.0, 0.0, 1.0]
            };
            self.add(u32::from(glyph), Matrix([a, b, c, d, x, y]).then(matrix), parts_left, path)?;
            if flags & MORE == 0 {
                return Some(());
            }
        }
    }
}

fn add_contours(data: &[u8], contours: usize, matrix: Matrix, path: &mut Vec<Segment>) -> Option<()> {
    const ON_CURVE: u8 = 1;
    const REPEATS: u8 = 1 << 3;
    let ends = (0..contours).map(|index| word(data, 10 + index * 2).map(usize::from)).collect::<Option<Vec<_>>>()?;
    let Some(last) = ends.last() else { return Some(()) };
    let mut at = 10 + contours * 2;
    at += 2 + usize::from(word(data, at)?);
    let mut flags = Vec::new();
    while flags.len() <= *last {
        let flag = *data.get(at)?;
        at += 1;
        flags.push(flag);
        if flag & REPEATS != 0 {
            flags.extend(std::iter::repeat_n(flag, usize::from(*data.get(at)?)));
            at += 1;
        }
    }
    flags.truncate(last + 1);
    // Each place counts from the one before: a byte with its sign in the flags, two bytes, or no change.
    let mut places = |short: u8, same: u8| {
        let mut place = 0.0;
        let mut out = Vec::with_capacity(flags.len());
        for flag in &flags {
            if flag & short != 0 {
                let step = f64::from(*data.get(at)?);
                place += if flag & same != 0 { step } else { -step };
                at += 1;
            } else if flag & same == 0 {
                place += f64::from(signed(data, at)?);
                at += 2;
            }
            out.push(place);
        }
        Some(out)
    };
    let (xs, ys) = (places(1 << 1, 1 << 4)?, places(1 << 2, 1 << 5)?);
    let points: Vec<_> = xs.iter().zip(&ys).map(|(x, y)| matrix.apply(*x, *y)).collect();

    let middle = |a: Point, b: Point| Point { x: f64::midpoint(a.x, b.x), y: f64::midpoint(a.y, b.y) };
    let mut first = 0;
    for end in ends {
        let (Some(points), Some(flags)) = (points.get(first..=end), flags.get(first..=end)) else { return None };
        first = end + 1;
        if points.is_empty() {
            continue;
        }
        let is_on = |index: usize| flags[index % flags.len()] & ON_CURVE != 0;
        let point = |index: usize| points[index % points.len()];
        // Between two points off the curve lies one on it.
        let start_at = (0..points.len()).find(|index| is_on(*index));
        let (start, begin) = start_at.map_or((middle(point(points.len() - 1), point(0)), 0), |index| (point(index), index + 1));
        path.push(Segment::Move(start));
        let count = points.len() - usize::from(start_at.is_some());
        let mut from = start;
        for step in 0..count {
            let index = begin + step;
            if is_on(index) {
                // A point on the curve after one off it is that curve's end.
                if step == 0 || is_on(index - 1) {
                    path.push(Segment::Line(point(index)));
                }
                from = point(index);
                continue;
            }
            let end = match step + 1 {
                next if next == count => start,
                _ if is_on(index + 1) => point(index + 1),
                _ => middle(point(index), point(index + 1)),
            };
            let bend = point(index);
            let toward =
                |from: Point| Point { x: from.x + (bend.x - from.x) * 2.0 / 3.0, y: from.y + (bend.y - from.y) * 2.0 / 3.0 };
            path.push(Segment::Curve(toward(from), toward(end), end));
            from = end;
        }
        path.push(Segment::Close);
    }
    Some(())
}

/// Platform and encoding of the maps that are asked for.
const USED: [(u16, u16); 4] = [UNICODE, UNICODE_BMP, SYMBOLS, MACINTOSH];
pub const UNICODE: (u16, u16) = (3, 1);
pub const UNICODE_BMP: (u16, u16) = (0, 3);
pub const SYMBOLS: (u16, u16) = (3, 0);
pub const MACINTOSH: (u16, u16) = (1, 0);

fn letter_maps(data: &[u8], table: usize) -> Vec<(u16, u16, HashMap<u32, u32>)> {
    let count = word(data, table + 2).unwrap_or(0);
    let mut seen = [false; USED.len()];
    let map = |index: usize| {
        let at = table + 4 + index * 8;
        let start = table + long(data, at + 4)? as usize;
        let kind = (word(data, at)?, word(data, at + 2)?);
        // Fonts list one map for each kind.
        let place = USED.iter().position(|used| *used == kind).filter(|place| !std::mem::replace(&mut seen[*place], true))?;
        Some((USED[place].0, USED[place].1, letter_map(data, start)?))
    };
    (0..usize::from(count)).filter_map(map).collect()
}

/// All of Unicode; more than that means a damaged list.
const MOST_LETTERS: u32 = 0x11_0000;

fn letter_map(data: &[u8], at: usize) -> Option<HashMap<u32, u32>> {
    let mut map = HashMap::new();
    match word(data, at)? {
        0 => map.extend((0..256).zip(data.get(at + 6..at + 262)?).map(|(code, glyph)| (code, u32::from(*glyph)))),
        4 => {
            let size = usize::from(word(data, at + 6)?);
            let row = |row: usize, column: usize| word(data, at + 14 + row * size + column * 2 + if row > 0 { 2 } else { 0 });
            let mut left = MOST_LETTERS;
            for column in 0..size / 2 {
                let (end, start, shift, place) = (row(0, column)?, row(1, column)?, row(2, column)?, row(3, column)?);
                for code in start..=end.min(0xfffe) {
                    left = left.checked_sub(1)?;
                    let glyph = if place == 0 {
                        code.wrapping_add(shift)
                    } else {
                        // The place counts from where it is written.
                        let from = at + 16 + 3 * size + column * 2;
                        match word(data, from + usize::from(place) + usize::from(code - start) * 2) {
                            Some(glyph) if glyph != 0 => glyph.wrapping_add(shift),
                            _ => 0,
                        }
                    };
                    map.insert(u32::from(code), u32::from(glyph));
                }
            }
        }
        6 => {
            let (first, count) = (u32::from(word(data, at + 6)?), usize::from(word(data, at + 8)?));
            map.extend(
                (first..).zip((0..count).map_while(|index| word(data, at + 10 + index * 2))).map(|(c, g)| (c, u32::from(g))),
            );
        }
        12 => {
            let mut left = MOST_LETTERS;
            for group in (0..long(data, at + 12)? as usize).map(|index| at + 16 + index * 12) {
                let (Some(first), Some(last), Some(glyph)) = (long(data, group), long(data, group + 4), long(data, group + 8))
                else {
                    break;
                };
                if first <= last {
                    left = left.checked_sub(last - first)?;
                    map.extend((first..=last).map(|code| (code, glyph.wrapping_add(code - first))));
                }
            }
        }
        _ => return None,
    }
    Some(map)
}

fn word(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(at..)?.first_chunk().copied()?))
}

fn signed(data: &[u8], at: usize) -> Option<i16> {
    word(data, at).map(|value| value as i16)
}

fn long(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..)?.first_chunk().copied()?))
}
