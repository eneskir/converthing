//! WOFF2: all tables of a font packed as one with Brotli, and the outlines told in fewer bytes.

use crate::error::{Error, Result};

use super::{Font, Found, Table, broken, brotli, number};

/// All tables together, unpacked. More is a trap.
const MOST: usize = 1 << 27;

/// Tables that need no name, only their place in this list.
const KNOWN: &[u8; 252] = b"cmapheadhheahmtxmaxpnameOS/2postcvt fpgmglyflocaprepCFF VORGEBDTEBLCgasphdmxkernLTSHPCLTVDMXvheavmtx\
BASEGDEFGPOSGSUBEBSCJSTFMATHCBDTCBLCCOLRCPALSVG sbixacntavarbdatblocbslncvarfdscfeatfmtxfvargvarhstyjustlcarmortmorxopbdprop\
trakZapfSilfGlatGlocFeatSill";

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    fn byte(&mut self) -> Option<usize> {
        self.take(1).map(|one| one[0].into())
    }

    fn number(&mut self) -> Option<usize> {
        self.take(2).and_then(|two| number(two, 0))
    }

    fn long(&mut self) -> Option<usize> {
        Some(self.number()? << 16 | self.number()?)
    }

    fn name(&mut self) -> Option<[u8; 4]> {
        self.take(4)?.try_into().ok()
    }

    /// A number that is small most of the time.
    fn small(&mut self) -> Option<usize> {
        match self.byte()? {
            253 => self.number(),
            254 => Some(506 + self.byte()?),
            255 => Some(253 + self.byte()?),
            small => Some(small),
        }
    }

    /// Seven bits in each byte, as long as the eighth is set.
    fn stretched(&mut self) -> Option<usize> {
        let mut all = 0;
        for at in 0..5 {
            let byte = self.byte()?;
            if at == 0 && byte == 0x80 || all >> 25 != 0 {
                return None;
            }
            all = all << 7 | byte & 0x7F;
            if byte & 0x80 == 0 {
                return Some(all);
            }
        }
        None
    }
}

struct Entry {
    name: [u8; 4],
    /// Of what is kept here.
    length: usize,
    /// Whether it is told in another way than in a font.
    is_changed: bool,
}

impl Entry {
    fn read(reader: &mut Reader) -> Option<Self> {
        let flags = reader.byte()?;
        let place = (flags & 63) * 4;
        let name = match KNOWN.get(place..place + 4) {
            Some(name) => name.try_into().ok()?,
            None => reader.name()?,
        };
        let length = reader.stretched()?;
        let is_changed = match (&name, flags >> 6) {
            (b"glyf" | b"loca", 0) | (b"hmtx", 1) => true,
            (b"glyf" | b"loca", 3) | (_, 0) => false,
            _ => return None,
        };
        let length = if is_changed { reader.stretched()? } else { length };
        Some(Self { name, length, is_changed })
    }
}

pub fn read(data: &[u8]) -> Result<Found> {
    let mut reader = Reader(data);
    let mut parts = || {
        reader.take(4)?;
        let flavour = reader.name()?;
        reader.long()?;
        let count = reader.number()?;
        reader.take(6)?;
        let packed = reader.long()?;
        reader.take(4)?;
        let [_, notes, _, _, own] = [(); 5].map(|()| reader.long());
        let has_notes = notes? > 0 || own? > 0;
        let entries = (0..count).map(|_| Entry::read(&mut reader)).collect::<Option<Vec<_>>>()?;
        let collection = if flavour == *b"ttcf" { Some(first_of(&mut reader, count)?) } else { None };
        Some((flavour, entries, collection, reader.take(packed)?, has_notes))
    };
    let (flavour, entries, collection, packed, has_notes) = parts().ok_or_else(broken)?;
    let whole = entries.iter().fold(0_usize, |all, entry| all.saturating_add(entry.length));
    if whole > MOST {
        return Err(Error::Unsupported("fonts of that size".into()));
    }
    let cannot = || Error::Damaged("the font cannot be unpacked".into());
    let all = brotli::unpack(packed, whole).filter(|all| all.len() == whole).ok_or_else(cannot)?;
    let mut rest = Reader(&all);
    let tables = entries.iter().filter_map(|entry| Some((entry, rest.take(entry.length)?))).collect::<Vec<_>>();
    let (flavour, count, tables) = match collection {
        Some((count, flavour, places)) => {
            (flavour, count, places.into_iter().filter_map(|place| tables.get(place).copied()).collect())
        }
        None => (flavour, 1, tables),
    };
    let font = Font { flavour, tables: rebuilt(&tables).ok_or_else(cannot)? };
    // Whatever else is wrong shows when it is read like any other.
    let (font, _) = Font::read(&font.written())?;
    Ok(Found { font, has_notes, count })
}

/// How many fonts share the tables, and of the first its outlines and the places of its tables.
fn first_of(reader: &mut Reader, tables: usize) -> Option<(usize, [u8; 4], Vec<usize>)> {
    reader.long()?;
    let fonts = reader.small()?;
    let mut first = None;
    for _ in 0..fonts {
        let count = reader.small()?;
        let flavour = reader.name()?;
        let places = (0..count).map(|_| reader.small().filter(|&place| place < tables)).collect::<Option<Vec<_>>>()?;
        first.get_or_insert((fonts, flavour, places));
    }
    first
}

/// The tables as a font has them.
fn rebuilt(kept: &[(&Entry, &[u8])]) -> Option<Vec<Table>> {
    let mut tables: Vec<_> = kept.iter().map(|(entry, data)| Table { name: entry.name, data: data.to_vec() }).collect();
    let place = |name: &[u8; 4]| kept.iter().position(|(entry, _)| entry.name == *name);
    let is_changed = |place: Option<usize>| place.is_some_and(|place| kept[place].0.is_changed);
    let (outlines, places, head) = (place(b"glyf"), place(b"loca"), place(b"head")?);
    if is_changed(outlines) {
        let (told, starts) = glyphs(kept[outlines?].1)?;
        let is_long = told.len() > usize::from(u16::MAX) * 2 || number(kept[outlines?].1, 6)? != 0;
        tables[outlines?].data = told;
        let two = |start: usize| ((start / 2) as u16).to_be_bytes();
        let four = |start: usize| (start as u32).to_be_bytes();
        tables[places?].data =
            if is_long { starts.into_iter().flat_map(four).collect() } else { starts.into_iter().flat_map(two).collect() };
        *tables[head].data.get_mut(51)? = is_long.into();
    }
    if is_changed(place(b"hmtx")) {
        let own = place(b"hmtx")?;
        let wide = number(kept[place(b"hhea")?].1, 34)?;
        let count = number(kept[place(b"maxp")?].1, 4)?;
        let is_long = *tables[head].data.get(51)? != 0;
        let sides = sides(&tables[outlines?].data, &tables[places?].data, is_long, count)?;
        tables[own].data = widths(kept[own].1, wide, &sides)?;
    }
    Some(tables)
}

/// Where the outline of each glyph begins on its left.
fn sides(outlines: &[u8], places: &[u8], is_long: bool, count: usize) -> Option<Vec<[u8; 2]>> {
    let place = |glyph: usize| {
        if is_long { super::long(places, glyph * 4) } else { number(places, glyph * 2).map(|half| half * 2) }
    };
    let side = |glyph: usize| {
        let (start, end) = (place(glyph)?, place(glyph + 1)?);
        if start == end { Some([0, 0]) } else { outlines.get(start + 2..start + 4)?.try_into().ok() }
    };
    (0..count).map(side).collect()
}

/// The widths of the glyphs with the room on their left, which is only told where the outline does not say it.
fn widths(data: &[u8], wide: usize, sides: &[[u8; 2]]) -> Option<Vec<u8>> {
    let mut reader = Reader(data);
    let flags = reader.byte()?;
    let narrow = sides.len().checked_sub(wide)?;
    let widths = reader.take(wide * 2)?;
    let mut told = |is_left_out: bool, own: &[[u8; 2]]| {
        if is_left_out { Some(own.concat()) } else { reader.take(own.len() * 2).map(<[u8]>::to_vec) }
    };
    let first = told(flags & 1 != 0, &sides[..wide])?;
    let rest = told(flags & 2 != 0, &sides[wide..])?;
    let mut out = Vec::with_capacity(wide * 4 + narrow * 2);
    for (width, side) in widths.chunks(2).zip(first.chunks(2)) {
        out.extend(width);
        out.extend(side);
    }
    out.extend(rest);
    Some(out)
}

/// All outlines as the table of a font has them, and where each begins; the last place is the end.
fn glyphs(data: &[u8]) -> Option<(Vec<u8>, Vec<usize>)> {
    let mut all = Reader(data);
    all.number()?;
    let options = all.number()?;
    let count = all.number()?;
    all.number()?;
    let sizes = [(); 7].map(|()| all.long());
    let mut stream = |place: usize| all.take(sizes[place]?).map(Reader);
    let mut streams = Streams {
        contours: stream(0)?,
        counts: stream(1)?,
        flags: stream(2)?,
        points: stream(3)?,
        parts: stream(4)?,
        boxes: stream(5)?,
        code: stream(6)?,
    };
    let overlaps = if options & 1 != 0 { all.take(count.div_ceil(8))? } else { &[] };
    let has_box = streams.boxes.take(count.div_ceil(32) * 4)?;
    let is_set = |bits: &[u8], at: usize| bits.get(at / 8).is_some_and(|byte| byte & 0x80 >> (at % 8) != 0);
    let (mut out, mut starts) = (Vec::new(), vec![0]);
    for glyph in 0..count {
        let own_box = if is_set(has_box, glyph) { Some(streams.boxes.take(8)?) } else { None };
        match streams.contours.number()? {
            0 if own_box.is_some() => return None,
            0 => {}
            0xFFFF => streams.composed(own_box?, &mut out)?,
            contours => streams.simple(contours, own_box, is_set(overlaps, glyph), &mut out)?,
        }
        out.resize(out.len().next_multiple_of(4), 0);
        starts.push(out.len());
    }
    Some((out, starts))
}

/// What is told of the glyphs, each kind of number for itself.
struct Streams<'a> {
    contours: Reader<'a>,
    counts: Reader<'a>,
    flags: Reader<'a>,
    points: Reader<'a>,
    parts: Reader<'a>,
    boxes: Reader<'a>,
    code: Reader<'a>,
}

const IS_ON_CURVE: u8 = 1;
const REPEATS: u8 = 1 << 3;
const OVERLAPS: u8 = 1 << 6;

impl Streams<'_> {
    /// The program that fits the outline to the dots of a screen.
    fn add_code(&mut self, out: &mut Vec<u8>) -> Option<()> {
        let length = self.points.small()?;
        out.extend((length as u16).to_be_bytes());
        out.extend(self.code.take(length)?);
        Some(())
    }

    /// A glyph out of others.
    fn composed(&mut self, own_box: &[u8], out: &mut Vec<u8>) -> Option<()> {
        out.extend([0xFF, 0xFF]);
        out.extend(own_box);
        let mut has_code = false;
        loop {
            let flags = number(self.parts.0, 0)?;
            let places = if flags & 1 != 0 { 4 } else { 2 };
            let turned = [(1 << 3, 2), (1 << 6, 4), (1 << 7, 8)].iter().find(|(flag, _)| flags & flag != 0);
            out.extend(self.parts.take(4 + places + turned.map_or(0, |(_, length)| *length))?);
            has_code |= flags & 1 << 8 != 0;
            if flags & 1 << 5 == 0 {
                break;
            }
        }
        if has_code { self.add_code(out) } else { Some(()) }
    }

    fn simple(&mut self, contours: usize, own_box: Option<&[u8]>, overlaps: bool, out: &mut Vec<u8>) -> Option<()> {
        let mut count = 0_usize;
        let mut ends = Vec::new();
        for _ in 0..contours {
            count += self.counts.small()?;
            ends.extend(u16::try_from(count.checked_sub(1)?).ok()?.to_be_bytes());
        }
        let flags = self.flags.take(count)?;
        let steps = flags.iter().map(|&flag| self.step(flag)).collect::<Option<Vec<_>>>()?;
        out.extend((contours as u16).to_be_bytes());
        match own_box {
            Some(own_box) => out.extend(own_box),
            None => out.extend(bounds(&steps)),
        }
        out.extend(ends);
        self.add_code(out)?;
        let (mut across, mut up) = (Vec::new(), Vec::new());
        let mut before = None;
        for (at, (&told, &(x, y))) in flags.iter().zip(&steps).enumerate() {
            let mut flag = if told & 0x80 == 0 { IS_ON_CURVE } else { 0 };
            if overlaps && at == 0 {
                flag |= OVERLAPS;
            }
            flag |= put_step(x, 1, &mut across) | put_step(y, 2, &mut up);
            match &mut before {
                Some((last, times)) if *last == flag && *times < 255 => *times += 1,
                _ => {
                    put_flag(before.take(), out);
                    before = Some((flag, 0));
                }
            }
        }
        put_flag(before, out);
        out.extend(across);
        out.extend(up);
        Some(())
    }

    /// How far a point is from the one before.
    fn step(&mut self, flag: u8) -> Option<(i32, i32)> {
        let flag = usize::from(flag & 0x7F);
        let mut byte = || self.points.byte();
        let (x, y) = match flag {
            0..10 => (0, ((flag & 14) << 7) + byte()?),
            10..20 => ((((flag - 10) & 14) << 7) + byte()?, 0),
            20..84 => {
                let (own, both) = (flag - 20, byte()?);
                (1 + (own & 0x30) + (both >> 4), 1 + ((own & 0x0C) << 2) + (both & 0x0F))
            }
            84..120 => {
                let own = flag - 84;
                (1 + ((own / 12) << 8) + byte()?, 1 + (((own % 12) >> 2) << 8) + byte()?)
            }
            120..124 => {
                let (first, both) = (byte()?, byte()?);
                ((first << 4) + (both >> 4), ((both & 0x0F) << 8) + byte()?)
            }
            _ => ((byte()? << 8) + byte()?, (byte()? << 8) + byte()?),
        };
        let signed = |value: usize, bit: usize| if bit & 1 != 0 { value as i32 } else { -(value as i32) };
        // The sign of the only number is always the first bit.
        Some((signed(x, flag), signed(y, if flag < 10 { flag } else { flag >> 1 })))
    }
}

/// `place` is 1 for steps across and 2 for steps up; the flags for both lie side by side.
fn put_step(step: i32, place: u8, out: &mut Vec<u8>) -> u8 {
    let (is_short, same) = (place << 1, place << 4);
    match step {
        0 => same,
        -255..=255 => {
            out.push(step.unsigned_abs() as u8);
            if step > 0 { is_short | same } else { is_short }
        }
        _ => {
            out.extend((step as i16).to_be_bytes());
            0
        }
    }
}

fn put_flag(flag: Option<(u8, u8)>, out: &mut Vec<u8>) {
    match flag {
        Some((flag, 0)) => out.push(flag),
        Some((flag, times)) => out.extend([flag | REPEATS, times]),
        None => {}
    }
}

/// The least and the most of all points, as each outline begins with them.
fn bounds(steps: &[(i32, i32)]) -> Vec<u8> {
    let (mut x, mut y) = (0_i32, 0_i32);
    let mut all: Option<[i32; 4]> = None;
    for step in steps {
        (x, y) = (x.wrapping_add(step.0), y.wrapping_add(step.1));
        let [left, low, right, high] = all.unwrap_or([x, y, x, y]);
        all = Some([left.min(x), low.min(y), right.max(x), high.max(y)]);
    }
    all.unwrap_or_default().into_iter().flat_map(|value| (value as i16).to_be_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_read_as_the_standard_says() {
        let small = |bytes: &[u8]| Reader(bytes).small();
        assert_eq!(small(&[252]), Some(252));
        // The three ways to say 506 that the standard shows.
        assert_eq!([small(&[255, 253]), small(&[254, 0]), small(&[253, 1, 250])], [Some(506); 3]);
        let stretched = |bytes: &[u8]| Reader(bytes).stretched();
        assert_eq!(stretched(&[63]), Some(63));
        assert_eq!(stretched(&[0x8F, 0xFF, 0xFF, 0xFF, 0x7F]), Some(u32::MAX as usize));
        assert_eq!(stretched(&[0x80, 63]), None);
        assert_eq!(stretched(&[0x9F, 0xFF, 0xFF, 0xFF, 0x7F]), None);
        assert_eq!(stretched(&[0xFF; 6]), None);
    }

    #[test]
    fn outlines_are_written_as_a_font_has_them() {
        // A square with one corner off the curve, without a box of its own.
        let data = [
            &[0, 0, 0, 0, 0, 2, 0, 0][..],
            &[0, 0, 0, 4, 0, 0, 0, 1, 0, 0, 0, 4, 0, 0, 0, 5, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0, 0],
            &[0, 0, 0, 1],
            &[4],
            &[1, 11, 0x81, 10],
            &[0, 100, 100, 100, 0],
            &[0, 0, 0, 0],
        ]
        .concat();
        let (out, starts) = glyphs(&data).unwrap();
        assert_eq!(starts, [0, 0, 24]);
        let told = [0, 1, 0, 0, 0, 0, 0, 100, 0, 100, 0, 3, 0, 0, 0x31, 0x33, 0x34, 0x23, 100, 100, 100];
        assert_eq!(out[..21], told);
    }
}
