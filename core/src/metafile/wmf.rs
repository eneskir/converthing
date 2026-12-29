//! The records of a drawing for Windows of 16 bits (WMF).

use std::rc::Rc;

use super::bytes::Bytes;
use super::dib::{self, Picture};
use super::draw::{How, OTHERS, PICTURES, PUT, Painter, Slice, closed, corners, needs_a_picture, open};
use super::emf::{self, frame, from_top, named, put, set, weight};
use super::state::{Brush, Font, Object, Pen, WHITE};
use super::words;
use crate::error::{Error, Result, damaged};
use crate::matrix::Matrix;
use crate::vector::{Point, Segment};

const PLACED: [u8; 4] = [0xD7, 0xCD, 0xC6, 0x9A];
const PLACE: usize = 22;
const HEAD: usize = 18;
const DOTS_AN_INCH: f64 = 96.0;
const MM_AN_INCH: f64 = 25.4;

pub fn is_one(head: &[u8]) -> bool {
    let plain = |head: &[u8]| {
        let head = Bytes(head);
        matches!(head.u16(0), Some(1 | 2)) && head.u16(2) == Some(9) && matches!(head.u16(4), Some(0x100 | 0x300))
    };
    head.starts_with(&PLACED) || plain(head)
}

/// How large the page is: what it shows in the numbers of the drawing, and in millimetres.
struct Page {
    window: [f64; 4],
    size: [f64; 2],
}

/// The drawing as an SVG, and what is missing in it.
pub fn as_svg(data: &[u8]) -> Result<(String, Vec<String>)> {
    let file = Bytes(data);
    let is_placed = data.starts_with(&PLACED);
    let start = if is_placed { PLACE } else { 0 };
    if data.len() < start + HEAD {
        return damaged("it breaks off in its head");
    }
    let records = file.from(start + HEAD);
    if let Some(better) = newer(records)
        && let Ok(drawn) = emf::as_svg(&better)
    {
        return Ok(drawn);
    }
    let page = if is_placed { placed(file) } else { None };
    let page = match page.or_else(|| told(records)) {
        Some(page) => page,
        None => measured(records)?,
    };
    let dots = DOTS_AN_INCH / MM_AN_INCH;
    let mut painter = Painter::new(Matrix([1.0 / dots, 0.0, 0.0, 1.0 / dots, 0.0, 0.0]), [dots; 2]);
    painter.now.mode = 8;
    painter.now.window = page.window;
    painter.now.view = [0.0, 0.0, page.size[0] * dots, page.size[1] * dots];
    draw(records, &mut painter);
    painter.whole(page.size)
}

/// What the head of a file says that is placed.
fn placed(file: Bytes) -> Option<Page> {
    const TWIPS: f64 = 1440.0;
    let [left, top, right, bottom] = [6, 8, 10, 12].map(|at| f64::from(file.i16(at).unwrap_or(0)));
    let (wide, high) = (right - left, bottom - top);
    let inch = f64::from(file.u16(14)?);
    let inch = if inch > 0.0 { inch } else { TWIPS };
    let size = [wide, high].map(|side| side.abs() / inch * MM_AN_INCH);
    (wide != 0.0 && high != 0.0).then_some(Page { window: [left, top, wide, high], size })
}

/// The size of a part of the drawing, in the way it counts.
fn size(wide: f64, high: f64, mode: u32) -> [f64; 2] {
    const LARGE: f64 = 2000.0;
    let inch = match mode {
        2 => 254.0,
        3 => 2540.0,
        4 => 100.0,
        5 => 1000.0,
        6 => 1440.0,
        // Nobody says it. Large numbers are those of printers.
        _ if wide.abs().max(high.abs()) > LARGE => 1440.0,
        _ => DOTS_AN_INCH,
    };
    [wide, high].map(|side| side.abs() / inch * MM_AN_INCH)
}

/// What the first records say about the window.
fn told(records: Bytes) -> Option<Page> {
    let (mut origin, mut mode) = ([0.0; 2], 8);
    for (kind, record) in each(records) {
        let pair = || Some([f64::from(record.i16(8)?), f64::from(record.i16(6)?)]);
        match kind {
            0x0103 => mode = u32::from(record.u16(6)?),
            0x020B => origin = pair()?,
            0x020C if !(2..=6).contains(&mode) => {
                let [wide, high] = pair()?;
                let window = [origin[0], origin[1], wide, high];
                return (wide != 0.0 && high != 0.0).then(|| Page { window, size: size(wide, high, mode) });
            }
            _ => {}
        }
    }
    None
}

/// What the drawing reaches.
fn measured(records: Bytes) -> Result<Page> {
    let mut painter = Painter::new(Matrix::IDENTITY, [1.0; 2]);
    draw(records, &mut painter);
    painter.end_line();
    let mode = each(records).find(|(kind, _)| *kind == 0x0103).and_then(|(_, record)| record.u16(6)).map_or(8, u32::from);
    let area = painter.reached.ok_or(Error::Lacks("drawing"))?;
    let (wide, high) = ((area.right - area.left).max(1.0), (area.top - area.bottom).max(1.0));
    // Millimetres count upwards.
    let window = if (2..=6).contains(&mode) { [area.left, area.top, wide, -high] } else { [area.left, area.bottom, wide, high] };
    Ok(Page { window, size: size(wide, high, mode) })
}

fn each(records: Bytes<'_>) -> impl Iterator<Item = (u16, Bytes<'_>)> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let (size, kind) = (records.size(at)?.checked_mul(2)?, records.u16(at + 4)?);
        if size < 6 || kind == 0 {
            return None;
        }
        let record = Bytes(records.part(at, size).unwrap_or(records.from(at).0));
        at = at.checked_add(size)?;
        Some((kind, record))
    })
}

/// The same drawing in the newer form, as Office hides it in comments.
fn newer(records: Bytes) -> Option<Vec<u8>> {
    const COMMENT: u16 = 0x0F;
    const PARTS: usize = 10 + 34;
    let mut out = Vec::new();
    let mut whole = 0;
    for (kind, record) in each(records) {
        if kind != 0x0626 || record.u16(6) != Some(COMMENT) || record.part(10, 4) != Some(b"WMFC") {
            continue;
        }
        whole = record.size(10 + 30)?;
        out.extend(record.part(PARTS, record.size(10 + 22)?)?);
    }
    (whole > 0 && out.len() == whole && emf::is_one(&out)).then_some(out)
}

fn draw(records: Bytes, painter: &mut Painter) {
    const ON: [u16; 2] = [0x0213, 0x0214];
    for (kind, record) in each(records) {
        if !ON.contains(&kind) {
            painter.end_line();
        }
        one(kind, record, painter);
    }
}

/// The first free place holds a new thing.
fn keep(painter: &mut Painter, object: Object) {
    let free = (0..).find(|number| !painter.objects.contains_key(number));
    painter.objects.insert(free.unwrap_or(0), object);
}

fn points(record: Bytes, at: usize, count: usize) -> Vec<Point> {
    (0..count)
        .map_while(|step| Some(Point { x: f64::from(record.i16(at + step * 4)?), y: f64::from(record.i16(at + step * 4 + 2)?) }))
        .collect()
}

fn picture(record: Bytes, at: usize, usage: u16, painter: &Painter) -> Option<(Picture, i64, bool)> {
    let whole = record.from(at);
    let palette = (usage == 1).then(|| Rc::clone(&painter.now.palette));
    let bits = whole.from(dib::start(whole, usage == 1)?);
    let read = dib::read(whole, bits.0, palette.as_ref().map(|palette| &palette[..]), false)?;
    Some((read, dib::size(whole)?.1 as i64, dib::is_from_top(whole)))
}

fn region(record: Bytes) -> Option<Vec<[f64; 4]>> {
    let mut at = 28;
    let mut all = Vec::new();
    for _ in 0..record.u16(16)? {
        let (count, top, bottom) = (usize::from(record.u16(at)?), record.i16(at + 2)?, record.i16(at + 4)?);
        for pair in 0..count / 2 {
            let side = |by: usize| record.i16(at + 6 + pair * 4 + by).map(f64::from);
            all.push([side(0)?, f64::from(top), side(2)?, f64::from(bottom)]);
        }
        at += 8 + count * 2;
    }
    Some(all)
}

/// None when it says too little to be drawn.
fn one(kind: u16, record: Bytes, painter: &mut Painter) -> Option<()> {
    let number = |at: usize| record.i16(at).map(f64::from);
    // They stand from the last one to the first.
    let point = |at: usize| Some(Point { x: number(at + 2)?, y: number(at)? });
    let area = |at: usize| Some([number(at + 6)?, number(at + 4)?, number(at + 2)?, number(at)?]);
    match kind {
        0x001E => painter.save(),
        0x0127 => painter.restore(i32::from(record.i16(6)?)),
        0x0102 => painter.now.has_ground = record.u16(6)? == 2,
        0x0104 => painter.now.mixing = u32::from(record.u16(6)?),
        0x0106 => painter.now.is_winding = record.u16(6)? == 2,
        0x0108 => painter.now.letter_room = number(6)?,
        0x012E => painter.now.align = u32::from(record.u16(6)?),
        0x0201 => painter.now.ground = record.color(6)?,
        0x0209 => painter.now.ink = record.color(6)?,
        0x020B => (painter.now.window[1], painter.now.window[0]) = (number(6)?, number(8)?),
        0x020C => (painter.now.window[3], painter.now.window[2]) = (number(6)?, number(8)?),
        0x020F => {
            painter.now.window[1] += number(6)?;
            painter.now.window[0] += number(8)?;
        }
        0x0410 => {
            let share = |up: usize, under: usize| Some(number(up)? / number(under).filter(|under| *under != 0.0)?);
            let (down, across) = (share(8, 6)?, share(12, 10)?);
            painter.now.window[3] *= down;
            painter.now.window[2] *= across;
        }
        // The page is what the whole drawing is fitted into, whatever a program thought of its screen. How pictures are made
        // larger and what only a printer needs is not to be seen either.
        0x0103 | 0x020D | 0x020E | 0x0211 | 0x0412 | 0x0105 | 0x0107 | 0x0149 | 0x020A | 0x0231 | 0x0035 | 0x0436 | 0x0037
        | 0x0139 | 0x0626 => {}
        0x0214 => painter.move_to(point(6)?),
        0x0213 => painter.line_on(&[Segment::Line(point(6)?)]),
        0x0324 => painter.shape(closed(&points(record, 8, usize::from(record.u16(6)?))), true, true),
        0x0325 => painter.shape(open(&points(record, 8, usize::from(record.u16(6)?))), false, true),
        0x0538 => {
            let count = usize::from(record.u16(6)?);
            let mut at = 8 + count * 2;
            let mut path = Vec::new();
            for part in 0..count {
                let count = usize::from(record.u16(8 + part * 2)?);
                path.extend(closed(&points(record, at, count)));
                at += count * 4;
            }
            painter.shape(path, true, true);
        }
        0x0418 => painter.ellipse(area(6)?),
        0x041B => painter.shape(closed(&corners(area(6)?)), true, true),
        0x061C => painter.round(area(10)?, [number(8)?, number(6)?]),
        0x0817 | 0x081A | 0x0830 => {
            let slice = match kind {
                0x0817 => Slice::Arc,
                0x081A => Slice::Pie,
                _ => Slice::Chord,
            };
            painter.slice(area(14)?, point(10)?, point(6)?, slice);
        }
        0x041F => {
            let at = point(10)?;
            painter.regions(&[[at.x, at.y, at.x + 1.0, at.y + 1.0]], Some(Brush::Solid(record.color(6)?)));
        }
        0x0415 => painter.cut_out(area(6)?),
        0x0416 => {
            let place = painter.place();
            painter.cut_to(&[area(6)?], place, false);
        }
        0x012C => match painter.objects.get(&u32::from(record.u16(6)?)).cloned() {
            Some(region @ Object::Region(_)) => painter.select(region),
            _ => painter.cut_anew(),
        },
        0x012D | 0x0234 => {
            let object = painter.objects.get(&u32::from(record.u16(6)?)).cloned()?;
            if !matches!(object, Object::Region(_)) {
                painter.select(object);
            }
        }
        0x01F0 => _ = painter.objects.remove(&u32::from(record.u16(6)?)),
        0x0228 | 0x0429 | 0x012A | 0x012B => {
            let named = |at: usize| painter.objects.get(&u32::from(record.u16(at)?)).cloned();
            let Object::Region(all) = named(6)? else { return None };
            let brush = match kind {
                0x0228 | 0x0429 => match named(8)? {
                    Object::Brush(brush) => Some(brush),
                    _ => return None,
                },
                _ => None,
            };
            match kind {
                0x0429 => frame(painter, &all, brush?, number(12)?, number(10)?),
                0x012A => {
                    let before = std::mem::replace(&mut painter.now.mixing, 6);
                    painter.regions(&all, Some(Brush::Solid(WHITE)));
                    painter.now.mixing = before;
                }
                _ => painter.regions(&all, brush),
            }
        }
        0x02FA => {
            let (style, width) = (u32::from(record.u16(6)?), number(8)?);
            let is_wide = width.abs() * painter.now.mapped(painter.dots).scale() > 1.0;
            // Dashes are only for the thinnest lines here.
            let style = if is_wide && matches!(style & 15, 1..=4) { style & !15 } else { style };
            keep(painter, Object::Pen(Pen::new(style, width, record.color(12)?, is_wide)));
        }
        0x02FC => {
            let brush = match record.u16(6)? {
                0 => Brush::Solid(record.color(8)?),
                2 => Brush::Hatched(record.color(8)?, u32::from(record.u16(12)?)),
                _ => Brush::None,
            };
            keep(painter, Object::Brush(brush));
        }
        0x02FB => {
            let is = |at: usize| record.u8(at).is_some_and(|mark| mark != 0);
            let family: Vec<u8> = record.from(24).0.iter().copied().take(32).take_while(|byte| *byte != 0).collect();
            let charset = record.u8(19)?;
            // Signs have their own letters, but the name of their font is written in usual ones.
            let (family, ..) = words::read(&family, if charset == 2 { 0 } else { charset }, Vec::new());
            let font = Font {
                height: number(6)?,
                width: number(8)?,
                turn: number(10)?,
                weight: weight(i32::from(record.i16(14)?)),
                is_italic: is(16),
                is_underlined: is(17),
                is_struck: is(18),
                charset,
                family: named(&family.into_iter().collect::<String>()),
            };
            keep(painter, Object::Font(Rc::new(font)));
        }
        0x00F7 => {
            let count = usize::from(record.u16(8)?);
            let palette = (0..count).map_while(|step| record.color(10 + step * 4)).collect();
            keep(painter, Object::Palette(Rc::new(palette)));
        }
        0x0142 => {
            let read = picture(record, 10, record.u16(8)?, painter);
            keep(painter, Object::Brush(read.map_or(Brush::None, |(picture, ..)| Brush::Tile(Rc::new(picture)))));
        }
        0x01F9 => {
            painter.lose(PICTURES);
            keep(painter, Object::Brush(Brush::None));
        }
        0x06FF => {
            // It has its number even when it says too little.
            let all = region(record).unwrap_or_default();
            keep(painter, Object::Region(Rc::new(all)));
        }
        0x0521 => {
            let count = usize::from(record.u16(6)?);
            let text = record.part(8, count)?;
            let at = point(8 + count.next_multiple_of(2))?;
            let (letters, ..) = words::read(text, painter.now.font.charset, Vec::new());
            set(painter, at, letters, (Vec::new(), None), 0, None);
        }
        0x0A32 => {
            const WITH_AREA: u16 = 6;
            let (at, count, options) = (point(6)?, usize::from(record.u16(10)?), record.u16(12)?);
            let has_area = options & WITH_AREA != 0;
            // This one stands from the first to the last.
            let area = if has_area { Some([number(14)?, number(16)?, number(18)?, number(20)?]) } else { None };
            let from = if has_area { 22 } else { 14 };
            let text = record.part(from, count)?;
            let after = from + count.next_multiple_of(2);
            let steps: Vec<f64> = (0..count).map_while(|step| number(after + step * 2)).collect();
            let steps = if steps.len() == count { steps } else { Vec::new() };
            let (letters, steps, length) = words::read(text, painter.now.font.charset, steps);
            set(painter, at, letters, (steps, length), u32::from(options), area);
        }
        0x061D => {
            let (high, wide, y, x) = (number(10)?, number(12)?, number(14)?, number(16)?);
            painter.block([x, y, x + wide, y + high], record.u32(6)?);
        }
        0x0940 | 0x0B41 | 0x0922 | 0x0B23 | 0x0F43 | 0x0D33 => pictured(kind, record, painter)?,
        _ => painter.lose(OTHERS),
    }
    Some(())
}

fn pictured(kind: u16, record: Bytes, painter: &mut Painter) -> Option<()> {
    const PLAIN: u16 = 0x0940;
    const STRETCHED: u16 = 0x0B41;
    const OLD: [u16; 2] = [0x0922, 0x0B23];
    const TO_SCREEN: u16 = 0x0D33;
    let number = |at: usize| record.i16(at).map(f64::from);
    let whole = |at: usize| record.i16(at).map(i64::from);
    let how = if kind == TO_SCREEN { PUT } else { record.u32(6)? };
    // One that needs no picture is as short as its name says.
    let is_bare = record.0.len() / 2 == usize::from(kind >> 8) + 3;
    let is_stretched = matches!(kind, STRETCHED | 0x0B23);
    if matches!(kind, PLAIN | STRETCHED | 0x0922 | 0x0B23) && (is_bare || !needs_a_picture(how)) {
        let at = if is_stretched { 18 } else { 14 } + if is_bare { 2 } else { 0 };
        let (high, wide, y, x) = (number(at)?, number(at + 2)?, number(at + 4)?, number(at + 6)?);
        painter.block([x, y, x + wide, y + high], how);
        return Some(());
    }
    if OLD.contains(&kind) {
        painter.lose(PICTURES);
        return None;
    }
    let (from, to, at, usage) = match kind {
        // Up, across, high, wide, and where to.
        PLAIN => (Some([12, 10, 16, 14]), [20, 18, 16, 14], 22, 0),
        STRETCHED => (Some([16, 14, 12, 10]), [24, 22, 20, 18], 26, 0),
        TO_SCREEN => (Some([14, 12, 18, 16]), [22, 20, 18, 16], 24, record.u16(6)?),
        _ => (Some([18, 16, 14, 12]), [26, 24, 22, 20], 28, record.u16(10)?),
    };
    let Some((picture, all, is_from_top)) = picture(record, at, usage, painter) else {
        painter.lose(PICTURES);
        return None;
    };
    let [x, y, wide, high] = from?.map(whole);
    let (x, y, wide, high) = (x?, y?, wide?, high?);
    let y = if matches!(kind, TO_SCREEN | 0x0F43) { from_top(all, is_from_top, y, high) } else { y };
    let [left, top, across, down] = to.map(number);
    put(painter, picture, [x, y, wide, high], [left?, top?, across?, down?], How::By(how));
    Some(())
}
