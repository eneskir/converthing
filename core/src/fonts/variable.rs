//! Fonts that hold all their weights and widths in one file, and what they look like at one place between them.

use crate::font::{FAMILY, FOR_POSTSCRIPT, Table, WHOLE_FAMILY, long, name_in, number as short};

/// How a font can change, and the places in it that have a name.
pub struct Variable {
    /// What the names of its places begin with.
    starts: Vec<String>,
    axes: Vec<Axis>,
    named: Vec<(String, Vec<f64>)>,
}

struct Axis {
    tag: String,
    least: f64,
    usual: f64,
    most: f64,
}

/// What places are called after, the family with all its weights, and the family.
const FAMILIES: [usize; 3] = [25, WHOLE_FAMILY, FAMILY];

fn fixed(data: &[u8], at: usize) -> Option<f64> {
    Some(f64::from(long(data, at)? as u32 as i32) / 65536.0)
}

/// A number of two bytes with a sign, in units of 1/16384.
fn part_of_one(data: &[u8], at: usize) -> Option<f64> {
    Some(f64::from(signed(data, at)?) / 16384.0)
}

fn signed(data: &[u8], at: usize) -> Option<i16> {
    Some(short(data, at)? as u16 as i16)
}

/// Without what a PostScript name cannot have.
fn plain(name: &str) -> String {
    name.chars().filter(char::is_ascii_alphanumeric).collect()
}

impl Variable {
    /// From the tables `fvar` and `name`.
    pub fn read(table: &[u8], names: &[u8]) -> Option<Self> {
        const MOST_AXES: usize = 64;
        let (start, count, size) = (short(table, 4)?, short(table, 8)?, short(table, 10)?);
        let (places, room) = (short(table, 12)?, short(table, 14)?);
        if count > MOST_AXES || size < 20 || room < 4 + 4 * count {
            return None;
        }
        let axis = |index: usize| {
            let at = start + index * size;
            let tag = String::from_utf8_lossy(table.get(at..at + 4)?).trim_end().to_owned();
            Some(Axis { tag, least: fixed(table, at + 4)?, usual: fixed(table, at + 8)?, most: fixed(table, at + 12)? })
        };
        let axes = (0..count).map(axis).collect::<Option<Vec<_>>>()?;

        let mut starts: Vec<_> = FAMILIES.iter().filter_map(|number| Some(plain(&name_in(names, *number)?))).collect();
        starts.retain(|start| !start.is_empty());
        let whole = name_in(names, FOR_POSTSCRIPT)?;
        let mut named = Vec::new();
        for at in (0..places).map(|index| start + count * size + index * room) {
            let Some(place) = (0..count).map(|axis| fixed(table, at + 4 + axis * 4)).collect::<Option<Vec<_>>>() else { break };
            let told = |at: usize| name_in(names, short(table, at)?);
            // The font may name the place itself.
            if room >= 6 + 4 * count {
                named.extend(told(at + 4 + 4 * count).map(|name| (name, place.clone())));
            }
            if let Some(style) = told(at) {
                let name = |start: &String| (format!("{start}-{}", plain(&style)), place.clone());
                named.extend(starts.iter().map(name));
                // As programs on a Mac call it.
                named.push((format!("{whole}_{}", plain(&style)), place.clone()));
            }
        }
        starts.push(whole);
        Some(Self { starts, axes, named })
    }

    /// Where the font of this name lies. A place without a name of its own is called after its numbers: `Sans_520wght`.
    pub fn place_of(&self, name: &str) -> Option<Vec<f64>> {
        if let Some((_, place)) = self.named.iter().find(|(known, _)| known == name) {
            return Some(place.clone());
        }
        let after = |start: &String| name.strip_prefix(start.as_str()).and_then(|rest| rest.strip_prefix('_'));
        let mut place: Vec<_> = self.axes.iter().map(|axis| axis.usual).collect();
        for part in self.starts.iter().find_map(after)?.split('_') {
            let end = part.find(|letter: char| !letter.is_ascii_digit() && !"-.".contains(letter))?;
            let axis = self.axes.iter().position(|axis| axis.tag == part[end..])?;
            place[axis] = part[..end].parse().ok()?;
        }
        Some(place)
    }

    /// What the font is called there, if the place has a name.
    pub fn name_of(&self, place: &[f64]) -> Option<String> {
        self.named.iter().find(|(_, known)| known == place).map(|(name, _)| name.clone())
    }

    /// The weight that is nearest to this one.
    pub fn nearest(&self, weight: u16) -> u16 {
        let axis = self.axes.iter().find(|axis| axis.tag == "wght");
        axis.map_or(400, |axis| f64::from(weight).max(axis.least).min(axis.most) as u16)
    }

    /// The width that is nearest to this one in percent, if it has several.
    pub fn nearest_width(&self, wide: f64) -> Option<f64> {
        let axis = self.axes.iter().find(|axis| axis.tag == "wdth")?;
        Some(wide.max(axis.least).min(axis.most))
    }

    /// The usual place, but as heavy and as wide as this.
    pub fn of(&self, weight: u16, wide: f64) -> Vec<f64> {
        let place = |axis: &Axis| match axis.tag.as_str() {
            "wght" => f64::from(self.nearest(weight)),
            "wdth" => self.nearest_width(wide).unwrap_or(axis.usual),
            _ => axis.usual,
        };
        self.axes.iter().map(place).collect()
    }

    /// The place as the tables of changes count it: from -1 to 1 on each axis, 0 where the font is as it lies in the file.
    fn counted(&self, place: &[f64], bends: Option<&[u8]>) -> Vec<f64> {
        let bends = bends.and_then(bends_of).unwrap_or_default();
        let count = |(index, (axis, value)): (usize, (&Axis, &f64))| {
            let value = value.max(axis.least).min(axis.most);
            let end = if value < axis.usual { axis.least } else { axis.most };
            let range = (end - axis.usual).abs();
            let share = if range > 0.0 { (value - axis.usual) / range } else { 0.0 };
            bends.get(index).map_or(share, |bend| bent(bend, share))
        };
        self.axes.iter().zip(place).enumerate().map(count).collect()
    }
}

/// For each axis pairs of numbers: what is said and what is meant.
fn bends_of(table: &[u8]) -> Option<Vec<Vec<(f64, f64)>>> {
    let mut at = 8;
    let mut bends = Vec::new();
    for _ in 0..short(table, 6)? {
        let count = short(table, at)?;
        let pair = |index: usize| Some((part_of_one(table, at + 2 + index * 4)?, part_of_one(table, at + 4 + index * 4)?));
        bends.push((0..count).map(pair).collect::<Option<_>>()?);
        at += 2 + count * 4;
    }
    Some(bends)
}

fn bent(bend: &[(f64, f64)], share: f64) -> f64 {
    let after = bend.partition_point(|(said, _)| *said < share);
    match (after.checked_sub(1).and_then(|before| bend.get(before)), bend.get(after)) {
        (Some((from, low)), Some((to, high))) => low + (high - low) * (share - from) / (to - from),
        (None, Some((said, meant))) if *said == share => *meant,
        _ => share,
    }
}

/// Gives the font the outlines and widths that it has at this place, and takes out what could change them.
pub fn fix(tables: &mut Vec<Table>, variable: &Variable, place: &[f64]) -> Option<()> {
    let of = |name: &[u8; 4]| tables.iter().find(|table| table.name == *name).map(|table| &table.data[..]);
    let weight = variable.axes.iter().zip(place).find(|(axis, _)| axis.tag == "wght").map(|(_, value)| *value);
    let place = variable.counted(place, of(b"avar"));
    let count = short(of(b"maxp")?, 4)?;
    let (outlines, places, sides) = (of(b"glyf")?, of(b"loca")?, of(b"hmtx")?);
    let has_long_places = short(of(b"head")?, 50)? != 0;
    let wide = short(of(b"hhea")?, 34)?.max(1);
    let changes = Changes::read(of(b"gvar")?, variable.axes.len(), &place)?;
    let place_of = |glyph: usize| if has_long_places { long(places, glyph * 4) } else { Some(short(places, glyph * 2)? * 2) };

    let (mut new_outlines, mut new_places, mut new_sides) = (Vec::new(), Vec::new(), Vec::new());
    for glyph in 0..count {
        new_places.extend((new_outlines.len() as u32).to_be_bytes());
        let data = outlines.get(place_of(glyph)?..place_of(glyph + 1)?).unwrap_or_default();
        let width = short(sides, glyph.min(wide - 1) * 4).unwrap_or(0) as f64;
        let bearing = if glyph < wide { glyph * 4 + 2 } else { wide * 4 + (glyph - wide) * 2 };
        let bearing = f64::from(signed(sides, bearing).unwrap_or(0));
        let left = signed(data, 2).map_or(0.0, |left| f64::from(left) - bearing);
        // A glyph that makes no sense stays as it is.
        let made = Outline::read(data).and_then(|outline| {
            let mut points = outline.points.clone();
            points.extend([(left, 0.0), (left + width, 0.0), (0.0, 0.0), (0.0, 0.0)]);
            changes.apply(glyph, &mut points, &outline.ends)?;
            let sides = points.split_off(points.len() - 4);
            let data = outline.written(&points);
            let bearing = signed(&data, 2).map_or(bearing, |left| f64::from(left) - sides[0].0);
            Some((data, sides[1].0 - sides[0].0, bearing))
        });
        let (data, width, bearing) = made.unwrap_or_else(|| (data.to_vec(), width, bearing));
        new_outlines.extend(data);
        new_outlines.resize(new_outlines.len().next_multiple_of(4), 0);
        new_sides.extend((width.round().clamp(0.0, 65535.0) as u16).to_be_bytes());
        new_sides.extend((bearing.round() as i16).to_be_bytes());
    }
    new_places.extend((new_outlines.len() as u32).to_be_bytes());

    // Hints were made for the outlines before.
    const GONE: [&[u8; 4]; 11] =
        [b"fvar", b"gvar", b"avar", b"cvar", b"HVAR", b"VVAR", b"MVAR", b"STAT", b"cvt ", b"fpgm", b"prep"];
    tables.retain(|table| !GONE.contains(&&table.name));
    for Table { name, data: table } in tables {
        let mut put = |at: usize, number: u16| {
            if let Some(place) = table.get_mut(at..at + 2) {
                place.copy_from_slice(&number.to_be_bytes());
            }
        };
        match &*name {
            b"glyf" => *table = std::mem::take(&mut new_outlines),
            b"loca" => *table = std::mem::take(&mut new_places),
            b"hmtx" => *table = std::mem::take(&mut new_sides),
            b"head" => put(50, 1),
            b"hhea" => put(34, count as u16),
            b"OS/2" => weight.into_iter().for_each(|weight| put(4, weight.round() as u16)),
            _ => {}
        }
    }
    Some(())
}

/// A glyph as points that can be moved.
struct Outline<'a> {
    /// The box around it.
    head: &'a [u8],
    /// Of a glyph that is put together, where each part goes.
    points: Vec<(f64, f64)>,
    on_curve: Vec<bool>,
    /// The last point of each line around.
    ends: Vec<usize>,
    parts: Vec<Part<'a>>,
}

/// Another glyph in this one.
struct Part<'a> {
    marks: u16,
    glyph: u16,
    /// How it is scaled and turned.
    change: &'a [u8],
    /// Whether it is placed by a distance and not by a point of each.
    is_moved: bool,
}

impl<'a> Outline<'a> {
    fn read(data: &'a [u8]) -> Option<Self> {
        let mut outline = Self { head: &[], points: Vec::new(), on_curve: Vec::new(), ends: Vec::new(), parts: Vec::new() };
        if data.is_empty() {
            return Some(outline);
        }
        outline.head = data.get(..10)?;
        let count = signed(data, 0)?;
        if count < 0 {
            outline.read_parts(data)?
        } else {
            outline.read_points(data, count as usize)?
        }
        Some(outline)
    }

    fn read_points(&mut self, data: &[u8], count: usize) -> Option<()> {
        const ON_CURVE: u8 = 1;
        const REPEATED: u8 = 8;
        self.ends = (0..count).map(|line| short(data, 10 + line * 2)).collect::<Option<_>>()?;
        if self.ends.windows(2).any(|pair| pair[0] > pair[1]) {
            return None;
        }
        let total = self.ends.last().map_or(0, |last| last + 1);
        let mut at = 10 + count * 2;
        at += 2 + short(data, at)?;
        let mut marks = Vec::with_capacity(total);
        while marks.len() < total {
            let mark = *data.get(at)?;
            at += 1;
            let mut times = 1;
            if mark & REPEATED != 0 {
                times += usize::from(*data.get(at)?);
                at += 1;
            }
            marks.resize(marks.len() + times, mark);
        }
        marks.truncate(total);
        // One byte with its sign apart, or the same as before, or two bytes.
        let mut row = |small: u8, same: u8| {
            let mut value = 0;
            let mut values = Vec::with_capacity(total);
            for mark in &marks {
                let (is_small, is_same) = (mark & small != 0, mark & same != 0);
                if is_small {
                    let step = i32::from(*data.get(at)?);
                    value += if is_same { step } else { -step };
                    at += 1;
                } else if !is_same {
                    value += i32::from(signed(data, at)?);
                    at += 2;
                }
                values.push(f64::from(value));
            }
            Some(values)
        };
        let (across, up) = (row(2, 16)?, row(4, 32)?);
        self.points = across.into_iter().zip(up).collect();
        self.on_curve = marks.iter().map(|mark| mark & ON_CURVE != 0).collect();
        Some(())
    }

    fn read_parts(&mut self, data: &'a [u8]) -> Option<()> {
        const WIDE: u16 = 1;
        const MOVED: u16 = 2;
        const SIZES: [(u16, usize); 3] = [(8, 2), (0x40, 4), (0x80, 8)];
        const MORE: u16 = 0x20;
        const HINTS: u16 = 0x100;
        let mut at = 10;
        loop {
            let (marks, glyph) = (short(data, at)? as u16, short(data, at + 2)? as u16);
            let is_moved = marks & MOVED != 0;
            let (place, length) = if marks & WIDE != 0 {
                ((f64::from(signed(data, at + 4)?), f64::from(signed(data, at + 6)?)), 4)
            } else {
                let [x, y] = *data.get(at + 4..)?.first_chunk()?;
                let told = |byte: u8| if is_moved { f64::from(byte as i8) } else { f64::from(byte) };
                ((told(x), told(y)), 2)
            };
            at += 4 + length;
            let size = SIZES.iter().find(|(mark, _)| marks & mark != 0).map_or(0, |(_, size)| *size);
            self.points.push(place);
            self.parts.push(Part { marks: (marks | WIDE) & !HINTS, glyph, change: data.get(at..at + size)?, is_moved });
            at += size;
            if marks & MORE == 0 {
                return Some(());
            }
        }
    }

    /// The glyph with its points elsewhere, and without hints.
    fn written(&self, points: &[(f64, f64)]) -> Vec<u8> {
        let mut out = self.head.to_vec();
        let whole = |value: f64| value.round().clamp(-32768.0, 32767.0) as i16;
        if !self.parts.is_empty() {
            for ((part, moved), before) in self.parts.iter().zip(points).zip(&self.points) {
                let place = if part.is_moved { moved } else { before };
                for number in [part.marks, part.glyph, whole(place.0) as u16, whole(place.1) as u16] {
                    out.extend(number.to_be_bytes());
                }
                out.extend(part.change);
            }
            return out;
        }
        if points.is_empty() {
            return out;
        }
        let points: Vec<_> = points.iter().map(|(x, y)| (whole(*x), whole(*y))).collect();
        let sides = |of: fn(&(i16, i16)) -> i16| {
            let values = || points.iter().map(of);
            (values().min().unwrap_or(0), values().max().unwrap_or(0))
        };
        let ((left, right), (bottom, top)) = (sides(|point| point.0), sides(|point| point.1));
        out.truncate(2);
        for side in [left, bottom, right, top] {
            out.extend(side.to_be_bytes());
        }
        self.ends.iter().for_each(|end| out.extend((*end as u16).to_be_bytes()));
        out.extend([0, 0]);
        let (mut marks, mut across, mut up) = (Vec::new(), Vec::new(), Vec::new());
        let mut last = (0, 0);
        for (point, on_curve) in points.iter().zip(&self.on_curve) {
            let step = (i32::from(point.0) - i32::from(last.0), i32::from(point.1) - i32::from(last.1));
            marks.push(u8::from(*on_curve) | put_step(step.0, 2, 16, &mut across) | put_step(step.1, 4, 32, &mut up));
            last = *point;
        }
        [out, marks, across, up].concat()
    }
}

/// Writes how far a point lies from the one before it; says how it was written.
fn put_step(step: i32, small: u8, same: u8, out: &mut Vec<u8>) -> u8 {
    match step {
        0 => same,
        1..=255 => {
            out.push(step as u8);
            small | same
        }
        -255..=-1 => {
            out.push(-step as u8);
            small
        }
        // Points further apart than two bytes tell are no letters.
        _ => {
            out.extend((step.clamp(-32768, 32767) as i16).to_be_bytes());
            0
        }
    }
}

/// How points move on the way to one place.
struct Changes<'a> {
    table: &'a [u8],
    axes: usize,
    place: &'a [f64],
    /// Places that many glyphs name.
    peaks: usize,
    places: usize,
    has_long_places: bool,
}

impl<'a> Changes<'a> {
    fn read(table: &'a [u8], axes: usize, place: &'a [f64]) -> Option<Self> {
        if short(table, 4)? != axes {
            return None;
        }
        let has_long_places = short(table, 14)? & 1 != 0;
        Some(Self { table, axes, place, peaks: long(table, 8)?, places: long(table, 16)?, has_long_places })
    }

    fn data_of(&self, glyph: usize) -> Option<&'a [u8]> {
        const PLACES: usize = 20;
        if glyph >= short(self.table, 12)? {
            return Some(&[]);
        }
        let place = |glyph: usize| match self.has_long_places {
            true => long(self.table, PLACES + glyph * 4),
            false => Some(short(self.table, PLACES + glyph * 2)? * 2),
        };
        self.table.get(self.places + place(glyph)?..self.places + place(glyph + 1)?)
    }

    /// Moves the points of a glyph and the four behind them, which tell its sides.
    fn apply(&self, glyph: usize, points: &mut [(f64, f64)], ends: &[usize]) -> Option<()> {
        const SHARED_POINTS: usize = 0x8000;
        const OWN_PEAK: usize = 0x8000;
        const OWN_RANGE: usize = 0x4000;
        const OWN_POINTS: usize = 0x2000;
        const NUMBER: usize = 0x0FFF;
        let data = self.data_of(glyph)?;
        if data.is_empty() {
            return Some(());
        }
        let count = short(data, 0)?;
        let mut body = Packed { data, at: short(data, 2)? };
        let shared = if count & SHARED_POINTS != 0 { Some(body.points()?) } else { None };
        let before = points.to_vec();
        let mut at = 4;
        for _ in 0..count & NUMBER {
            let (length, marks) = (short(data, at)?, short(data, at + 2)?);
            at += 4;
            let row =
                |from: &[u8], at: usize| (0..self.axes).map(|axis| part_of_one(from, at + axis * 2)).collect::<Option<Vec<_>>>();
            let peak = if marks & OWN_PEAK != 0 {
                at += self.axes * 2;
                row(data, at - self.axes * 2)?
            } else {
                row(self.table, self.peaks + (marks & NUMBER) * self.axes * 2)?
            };
            let range = if marks & OWN_RANGE != 0 {
                at += self.axes * 4;
                Some((row(data, at - self.axes * 4)?, row(data, at - self.axes * 2)?))
            } else {
                None
            };
            let end = body.at + length;
            let share = self.share(&peak, range.as_ref());
            if share != 0.0 {
                let own = if marks & OWN_POINTS != 0 { Some(body.points()?) } else { None };
                let which = own.as_ref().or(shared.as_ref()).cloned().flatten();
                let steps = which.as_ref().map_or(points.len(), Vec::len);
                let (across, up) = (body.steps(steps)?, body.steps(steps)?);
                let moves: Vec<_> = across.into_iter().zip(up).collect();
                let moves = match which {
                    None => moves,
                    Some(which) => spread(&before, ends, &which, &moves),
                };
                for (point, step) in points.iter_mut().zip(moves) {
                    *point = (point.0 + step.0 * share, point.1 + step.1 * share);
                }
            }
            body.at = end;
        }
        Some(())
    }

    /// How much of a change counts at the place: all of it at its peak.
    fn share(&self, peak: &[f64], range: Option<&(Vec<f64>, Vec<f64>)>) -> f64 {
        let mut share = 1.0;
        for (axis, (&peak, &at)) in peak.iter().zip(self.place).enumerate() {
            let (from, to) = range.map_or((peak.min(0.0), peak.max(0.0)), |(from, to)| (from[axis], to[axis]));
            let makes_no_sense = from > peak || peak > to || from < 0.0 && to > 0.0;
            if peak == 0.0 || at == peak || range.is_some() && makes_no_sense {
                continue;
            }
            if at <= from || at >= to {
                return 0.0;
            }
            share *= if at < peak { (at - from) / (peak - from) } else { (to - at) / (to - peak) };
        }
        share
    }
}

/// The moves of all points when only some are told: the others go along with their neighbours on the same line.
fn spread(points: &[(f64, f64)], ends: &[usize], which: &[usize], moves: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut told = vec![None; points.len()];
    for (point, step) in which.iter().zip(moves) {
        if let Some(place) = told.get_mut(*point) {
            *place = Some(*step);
        }
    }
    let mut start = 0;
    for &end in ends {
        let line = start..end + 1;
        start = end + 1;
        let known: Vec<usize> = line.clone().filter(|point| told[*point].is_some()).collect();
        for (index, &first) in known.iter().enumerate() {
            let last = known[(index + 1) % known.len()];
            let (Some(from), Some(to)) = (told[first], told[last]) else { continue };
            let mut point = first;
            loop {
                point = if point + 1 == line.end { line.start } else { point + 1 };
                if point == last || point == first {
                    break;
                }
                let between = |of: fn(&(f64, f64)) -> f64| {
                    let (a, b, at) = (of(&points[first]), of(&points[last]), of(&points[point]));
                    let (low, high) = if a <= b { ((a, of(&from)), (b, of(&to))) } else { ((b, of(&to)), (a, of(&from))) };
                    if low.0 == high.0 {
                        if low.1 == high.1 { low.1 } else { 0.0 }
                    } else if at <= low.0 {
                        low.1
                    } else if at >= high.0 {
                        high.1
                    } else {
                        low.1 + (high.1 - low.1) * (at - low.0) / (high.0 - low.0)
                    }
                };
                told[point] = Some((between(|point| point.0), between(|point| point.1)));
            }
        }
    }
    told.into_iter().map(Option::unwrap_or_default).collect()
}

/// Reads lists of numbers that are packed in runs.
struct Packed<'a> {
    data: &'a [u8],
    at: usize,
}

impl Packed<'_> {
    fn byte(&mut self) -> Option<usize> {
        self.at += 1;
        self.data.get(self.at - 1).map(|byte| usize::from(*byte))
    }

    fn pair(&mut self) -> Option<usize> {
        self.at += 2;
        short(self.data, self.at - 2)
    }

    /// The numbers of points, or nothing for all of them.
    fn points(&mut self) -> Option<Option<Vec<usize>>> {
        const LONG: usize = 0x80;
        let mut count = self.byte()?;
        if count == 0 {
            return Some(None);
        }
        if count & LONG != 0 {
            count = (count & 0x7F) << 8 | self.byte()?;
        }
        let (mut points, mut last) = (Vec::with_capacity(count), 0);
        while points.len() < count {
            let run = self.byte()?;
            for _ in 0..(run & 0x7F) + 1 {
                last += if run & LONG != 0 { self.pair()? } else { self.byte()? };
                points.push(last);
            }
        }
        points.truncate(count);
        Some(Some(points))
    }

    fn steps(&mut self, count: usize) -> Option<Vec<f64>> {
        const NOTHING: usize = 0x80;
        const LONG: usize = 0x40;
        let mut steps = Vec::with_capacity(count);
        while steps.len() < count {
            let run = self.byte()?;
            for _ in 0..(run & 0x3F) + 1 {
                steps.push(match run & (NOTHING | LONG) {
                    0 => f64::from(self.byte()? as u8 as i8),
                    LONG => f64::from(self.pair()? as u16 as i16),
                    _ => 0.0,
                });
            }
        }
        steps.truncate(count);
        Some(steps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(axes: Vec<Axis>) -> Variable {
        let named = vec![("Sans-Bold".to_owned(), vec![700.0, 100.0])];
        Variable { starts: vec!["Sans".to_owned(), "Sans-Thin".to_owned()], axes, named }
    }

    fn two_axes() -> Vec<Axis> {
        let axis = |tag: &str, least, usual, most| Axis { tag: tag.to_owned(), least, usual, most };
        vec![axis("wght", 100.0, 400.0, 900.0), axis("wdth", 75.0, 100.0, 100.0)]
    }

    #[test]
    fn places_are_found_by_their_names() {
        let font = wide(two_axes());
        assert_eq!(font.place_of("Sans-Bold"), Some(vec![700.0, 100.0]));
        assert_eq!(font.place_of("Sans_520.5wght"), Some(vec![520.5, 100.0]));
        assert_eq!(font.place_of("Sans-Thin_80wdth_250wght"), Some(vec![250.0, 80.0]));
        for other in ["Sans-Black", "Sans", "Sans_", "Sans_12", "Sans_12opsz", "Serif_520wght"] {
            assert_eq!(font.place_of(other), None, "{other}");
        }
    }

    #[test]
    fn places_are_counted_from_the_middle() {
        let font = wide(two_axes());
        assert_eq!(font.counted(&[650.0, 75.0], None), [0.5, -1.0]);
        assert_eq!(font.counted(&[250.0, 120.0], None), [-0.5, 0.0]);
        let bend = [(-1.0, -1.0), (0.0, 0.0), (0.5, 0.8), (1.0, 1.0)];
        assert_eq!([-0.5, 0.25, 0.5, 0.75, 1.0].map(|share| bent(&bend, share)), [-0.5, 0.4, 0.8, 0.9, 1.0]);
    }

    #[test]
    fn points_go_along_with_their_neighbours() {
        let points = [(0.0, 0.0), (50.0, 0.0), (100.0, 0.0), (120.0, 10.0)];
        let moves = spread(&points, &[3], &[0, 2], &[(0.0, 5.0), (10.0, 5.0)]);
        assert_eq!(moves, [(0.0, 5.0), (5.0, 5.0), (10.0, 5.0), (10.0, 5.0)]);
        assert_eq!(spread(&points, &[1, 3], &[0], &[(1.0, 2.0)])[1..], [(1.0, 2.0), (0.0, 0.0), (0.0, 0.0)]);
    }

    #[test]
    fn an_outline_is_written_as_it_is_read() {
        let outline = Outline {
            head: &[0, 1, 0, 0, 0, 0, 0, 0, 0, 0],
            points: vec![(0.0, 0.0), (300.0, 0.0), (300.0, -20.0)],
            on_curve: vec![true, false, true],
            ends: vec![2],
            parts: Vec::new(),
        };
        let data = outline.written(&outline.points);
        let again = Outline::read(&data).unwrap();
        assert_eq!((&again.points, &again.on_curve, &again.ends), (&outline.points, &outline.on_curve, &outline.ends));
        assert_eq!(signed(&data, 4), Some(-20));
        for end in 0..data.len() {
            Outline::read(&data[..end]);
        }
    }
}
