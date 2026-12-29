//! The records of a drawing for Windows of 32 bits (EMF).

use std::rc::Rc;

use super::bytes::Bytes;
use super::dib::{self, Picture};
use super::draw::{How, OTHERS, PICTURES, PUT, Painter, Slice, bent, closed, needs_a_picture, open};
use super::state::{BLACK, Brush, Font, Object, Pen, Tone, WHITE};
use super::words::{self, Line};
use crate::error::{Error, Result, damaged};
use crate::matrix::Matrix;
use crate::vector::{Point, Segment};

const HEAD: usize = 88;

pub fn is_one(head: &[u8]) -> bool {
    head.starts_with(&[1, 0, 0, 0]) && head.get(40..44) == Some(b" EMF")
}

/// The drawing as an SVG, and what is missing in it.
pub fn as_svg(data: &[u8]) -> Result<(String, Vec<String>)> {
    let file = Bytes(data);
    if data.len() < HEAD {
        return damaged("it breaks off in its head");
    }
    let four = |at: usize| [0, 4, 8, 12].map(|by| f64::from(file.i32(at + by).unwrap_or(0)));
    let (bounds, frame) = (four(8), four(24));
    let size = file.size(4).unwrap_or(0);
    let pair = |at: usize| [at, at + 4].map(|at| f64::from(file.i32(at).unwrap_or(0)));
    let (device, mut millimetres) = (pair(72), pair(80));
    // New ones tell it in thousandths.
    if size >= 108 && pair(100).iter().all(|side| *side > 0.0) {
        millimetres = pair(100).map(|side| side / 1000.0);
    }
    let is_told = device.iter().chain(&millimetres).all(|side| *side > 0.0);
    let dots = if is_told { [device[0] / millimetres[0], device[1] / millimetres[1]] } else { [96.0 / 25.4; 2] };
    let of_dots = |area: [f64; 4]| [area[0] / dots[0], area[1] / dots[1], area[2] / dots[0], area[3] / dots[1]];
    let is_area = |area: &[f64; 4]| area[2] > area[0] && area[3] > area[1];
    let frame = Some(frame.map(|side| side / 100.0)).filter(is_area);
    let frame = frame.or_else(|| Some(of_dots([bounds[0], bounds[1], bounds[2] + 1.0, bounds[3] + 1.0])).filter(is_area));
    let paint = |frame: [f64; 4]| {
        let page = Matrix([1.0 / dots[0], 0.0, 0.0, 1.0 / dots[1], -frame[0], -frame[1]]);
        let mut painter = Painter::new(page, dots);
        let is_only_new = records(file, &mut painter);
        (painter, is_only_new)
    };
    let (mut painter, is_only_new) = paint(frame.unwrap_or_default());
    if is_only_new && painter.is_empty() {
        return Err(Error::Unsupported("a drawing that holds only EMF+ records".into()));
    }
    let frame = match (frame, painter.reached) {
        (Some(frame), _) => frame,
        (None, Some(area)) => {
            let area = [area.left, area.bottom, area.right, area.top];
            (painter, _) = paint(area);
            area
        }
        (None, None) => return Err(Error::Lacks("drawing")),
    };
    painter.whole([frame[2] - frame[0], frame[3] - frame[1]])
}

/// Draws them all. True when the file says that its own records are not the whole drawing.
fn records(file: Bytes, painter: &mut Painter) -> bool {
    const END: u32 = 14;
    const COMMENT: u32 = 70;
    let mut at = 0;
    let mut is_only_new = false;
    while let (Some(kind), Some(size)) = (file.u32(at), file.size(at + 4)) {
        if size < 8 || kind == END {
            break;
        }
        // The last one may break off.
        let record = Bytes(file.part(at, size).unwrap_or(file.from(at).0));
        if kind == COMMENT {
            // The first record of the newer form says whether the older one stands beside it.
            if record.part(12, 4) == Some(b"EMF+") && record.u16(16) == Some(0x4001) {
                is_only_new = record.u16(18).is_some_and(|marks| marks & 1 == 0);
            }
        } else {
            if !matches!(kind, 54 | 6 | 89 | 5 | 88 | 55 | 41 | 27) {
                painter.end_line();
            }
            one(kind, record, painter);
        }
        at += size;
    }
    is_only_new
}

fn point(record: Bytes, at: usize) -> Option<Point> {
    Some(Point { x: f64::from(record.i32(at)?), y: f64::from(record.i32(at + 4)?) })
}

fn area(record: Bytes, at: usize) -> Option<[f64; 4]> {
    let from = point(record, at)?;
    let to = point(record, at + 8)?;
    Some([from.x, from.y, to.x, to.y])
}

/// Points of small or of large numbers.
fn points(record: Bytes, at: usize, count: usize, is_small: bool) -> Vec<Point> {
    let small = |at: usize| Some(Point { x: f64::from(record.i16(at)?), y: f64::from(record.i16(at + 2)?) });
    (0..count).map_while(|step| if is_small { small(at + step * 4) } else { point(record, at + step * 8) }).collect()
}

fn matrix(record: Bytes, at: usize) -> Option<Matrix> {
    let mut parts = [0.0; 6];
    for (number, part) in parts.iter_mut().enumerate() {
        *part = record.f32(at + number * 4)?;
    }
    Some(Matrix(parts))
}

/// Rectangles, after a head that says how many.
fn region(data: Bytes) -> Vec<[f64; 4]> {
    let (from, count) = (data.size(0).unwrap_or(32), data.size(8).unwrap_or(0));
    (0..count).map_while(|step| area(data, from.checked_add(step * 16)?)).collect()
}

fn stock(number: u32) -> Option<Object> {
    let brush = |tone: u8| Object::Brush(Brush::Solid([tone; 3]));
    Some(match number & 0xFF {
        0 => brush(255),
        1 => brush(0xC0),
        2 => brush(0x80),
        3 => brush(0x40),
        4 => brush(0),
        5 => Object::Brush(Brush::None),
        6 => Object::Pen(Some(Pen::plain(WHITE))),
        7 => Object::Pen(Some(Pen::plain(BLACK))),
        8 => Object::Pen(None),
        10 | 11 | 16 => Object::Font(Rc::new(Font { height: -13.0, family: "Courier New".into(), ..Font::default() })),
        12..=14 | 17 => Object::Font(Rc::new(Font { height: -11.0, family: "Microsoft Sans Serif".into(), ..Font::default() })),
        18 => Object::Brush(Brush::Solid(WHITE)),
        19 => Object::Pen(Some(Pen::plain(BLACK))),
        _ => return None,
    })
}

fn brush(style: u32, tone: Tone, hatch: u32) -> Brush {
    match style {
        0 => Brush::Solid(tone),
        2 => Brush::Hatched(tone, hatch),
        _ => Brush::None,
    }
}

/// The picture that a record holds in two parts.
fn held(record: Bytes, at: usize, usage: u32, painter: &Painter, is_clear: bool) -> Option<Picture> {
    let part = |at: usize| record.part(record.size(at)?, record.size(at + 4)?);
    let info = Bytes(part(at)?);
    let palette = (usage == 1).then(|| Rc::clone(&painter.now.palette));
    // Bits that break off are shown as far as they go.
    let bits = part(at + 8).unwrap_or(record.from(record.size(at + 8)?).0);
    dib::read(info, bits, palette.as_ref().map(|palette| &palette[..]), is_clear)
}

/// Puts a part of a picture into a rectangle. `from` is counted from the upper left corner of the picture.
pub fn put(painter: &mut Painter, picture: Picture, from: [i64; 4], to: [f64; 4], how: How) {
    let [x, y, wide, high] = to;
    let [left, top, across, down] = from;
    // Turned over when only one side runs the other way.
    let (left, across, wide_way) = if across < 0 { (left + across, -across, -1.0) } else { (left, across, 1.0) };
    let (top, down, high_way) = if down < 0 { (top + down, -down, -1.0) } else { (top, down, 1.0) };
    let corner = |right: f64, below: f64| {
        let right = if wide_way < 0.0 { 1.0 - right } else { right };
        let below = if high_way < 0.0 { 1.0 - below } else { below };
        Point { x: x + wide * right, y: y + high * below }
    };
    put_between(painter, picture, [left, top, across, down], [corner(0.0, 0.0), corner(1.0, 0.0), corner(0.0, 1.0)], how);
}

fn put_between(painter: &mut Painter, picture: Picture, from: [i64; 4], to: [Point; 3], how: How) {
    let picture = match picture {
        Picture::Dots(dots) => match dots.part(from) {
            Some(dots) => Picture::Dots(dots),
            None => return,
        },
        packed @ Picture::Packed { .. } => packed,
    };
    painter.picture(picture, to, how);
}

/// The dots of `mask` that are white show those of `picture` below them.
fn masked(picture: &mut Picture, mask: Option<Picture>, from: [i64; 2]) {
    let (Picture::Dots(dots), Some(Picture::Dots(mask))) = (picture, mask) else { return };
    let size = [dots.width as i64, dots.height as i64];
    if let Some(mask) = mask.part([from[0], from[1], size[0], size[1]]) {
        dots.all.iter_mut().zip(mask.all).for_each(|(dot, mask)| dot[3] = mask[0]);
    }
}

fn whole(record: Bytes, at: usize) -> i64 {
    i64::from(record.i32(at).unwrap_or(0))
}

/// None when it says too little to be drawn.
fn one(kind: u32, record: Bytes, painter: &mut Painter) -> Option<()> {
    let number = |at: usize| record.i32(at).map(f64::from);
    let count = record.size(24).unwrap_or(0);
    let is_small = kind >= 85;
    match kind {
        1 => {}
        2 | 85 => painter.shape(bent(&points(record, 28, count, is_small)), false, true),
        3 | 86 => painter.shape(closed(&points(record, 28, count, is_small)), true, true),
        4 | 87 => painter.shape(open(&points(record, 28, count, is_small)), false, true),
        5 | 88 => {
            let points = points(record, 28, count, is_small);
            painter.line_on(&points.chunks_exact(3).map(|all| Segment::Curve(all[0], all[1], all[2])).collect::<Vec<_>>());
        }
        6 | 89 => painter.line_on(&points(record, 28, count, is_small).into_iter().map(Segment::Line).collect::<Vec<_>>()),
        7 | 8 | 90 | 91 => {
            let is_area = matches!(kind, 8 | 91);
            let counts: Vec<usize> = (0..count).map_while(|step| record.size(32 + step * 4)).collect();
            let mut at = 32 + counts.len() * 4;
            let mut path = Vec::new();
            for count in counts {
                let part = points(record, at, count, is_small);
                at = at.checked_add(count.checked_mul(if is_small { 4 } else { 8 })?)?;
                path.extend(if is_area { closed(&part) } else { open(&part) });
            }
            painter.shape(path, is_area, true);
        }
        9 => (painter.now.window[2], painter.now.window[3]) = (number(8)?, number(12)?),
        10 => (painter.now.window[0], painter.now.window[1]) = (number(8)?, number(12)?),
        11 => (painter.now.view[2], painter.now.view[3]) = (number(8)?, number(12)?),
        12 => (painter.now.view[0], painter.now.view[1]) = (number(8)?, number(12)?),
        15 => {
            let (at, tone) = (point(record, 8)?, record.color(16)?);
            painter.regions(&[[at.x, at.y, at.x + 1.0, at.y + 1.0]], Some(Brush::Solid(tone)));
        }
        17 => painter.now.mode = record.u32(8)?,
        18 => painter.now.has_ground = record.u32(8)? == 2,
        19 => painter.now.is_winding = record.u32(8)? == 2,
        20 => painter.now.mixing = record.u32(8)?,
        22 => painter.now.align = record.u32(8)?,
        24 => painter.now.ink = record.color(8)?,
        25 => painter.now.ground = record.color(8)?,
        // How pictures are made larger, and what only the program needs that shows it.
        13 | 16 | 21 | 23 | 50..=52 | 65 | 98..=106 | 109..=113 | 115 | 119..=122 => {}
        26 => painter.lose(OTHERS),
        27 => painter.move_to(point(record, 8)?),
        28 => painter.keep_cuts(),
        29 => painter.cut_out(area(record, 8)?),
        30 => {
            let place = painter.place();
            painter.cut_to(&[area(record, 8)?], place, false);
        }
        31 | 32 => {
            let share = |up: usize, under: usize| Some(number(up)? / number(under).filter(|under| *under != 0.0)?);
            let (across, down) = (share(8, 12)?, share(16, 20)?);
            let sides = if kind == 31 { &mut painter.now.view } else { &mut painter.now.window };
            (sides[2], sides[3]) = (sides[2] * across, sides[3] * down);
        }
        33 => painter.save(),
        34 => painter.restore(record.i32(8)?),
        35 => painter.now.world = matrix(record, 8)?,
        36 => {
            let change = matrix(record, 8)?;
            painter.now.world = match record.u32(32)? {
                1 => Matrix::IDENTITY,
                2 => change.then(painter.now.world),
                3 => painter.now.world.then(change),
                _ => change,
            };
        }
        37 | 48 => {
            let number = record.u32(8)?;
            let object = if number >> 31 == 1 { stock(number) } else { painter.objects.get(&number).cloned() };
            painter.select(object?);
        }
        38 => {
            let (style, tone) = (record.u32(12)?, record.color(24)?);
            let width = number(16)?;
            let is_wide = width.abs() * painter.now.mapped(painter.dots).scale() > 1.0;
            // Dashes are only for the thinnest lines here.
            let style = if is_wide && matches!(style & 15, 1..=4) { style & !15 } else { style };
            painter.objects.insert(record.u32(8)?, Object::Pen(Pen::new(style, width, tone, is_wide)));
        }
        39 => {
            let brush = brush(record.u32(12)?, record.color(16)?, record.u32(20)?);
            painter.objects.insert(record.u32(8)?, Object::Brush(brush));
        }
        40 => _ = painter.objects.remove(&record.u32(8)?),
        41 => {
            let (from, far) = (record.f32(20)?.to_radians(), record.f32(24)?.to_radians());
            painter.arc_on(point(record, 8)?, f64::from(record.u32(16)?), from, far);
        }
        42 => painter.ellipse(area(record, 8)?),
        43 => painter.shape(closed(&super::draw::corners(area(record, 8)?)), true, true),
        44 => painter.round(area(record, 8)?, [number(24)?, number(28)?]),
        45..=47 => {
            let slice = [Slice::Arc, Slice::Chord, Slice::Pie][kind as usize - 45];
            painter.slice(area(record, 8)?, point(record, 24)?, point(record, 32)?, slice);
        }
        49 => {
            let count = usize::from(record.u16(14)?);
            let palette = (0..count).map_while(|step| record.color(16 + step * 4)).collect();
            painter.objects.insert(record.u32(8)?, Object::Palette(Rc::new(palette)));
        }
        54 => painter.line_on(&[Segment::Line(point(record, 8)?)]),
        55 => painter.arc_between(area(record, 8)?, point(record, 24)?, point(record, 32)?),
        56 | 92 => {
            let all = points(record, 28, count, is_small);
            let kinds = record.from(28 + count.checked_mul(if is_small { 4 } else { 8 })?);
            poly(painter, &all, kinds);
        }
        57 => painter.now.is_clockwise = record.u32(8)? == 2,
        58 => painter.now.miter = record.f32(8).filter(|limit| *limit >= 1.0).or(number(8))?,
        59 => painter.begin_path(),
        60 => painter.end_path(),
        61 => painter.close_figure(),
        62 => painter.draw_path(true, false),
        63 => painter.draw_path(true, true),
        64 => painter.draw_path(false, true),
        66 => painter.lose(OTHERS),
        67 => painter.cut_with(None, record.u32(8)?),
        68 => painter.drop_path(),
        71 | 72 | 74 => {
            let named = |number: u32| match if number >> 31 == 1 { stock(number) } else { painter.objects.get(&number).cloned() }
            {
                Some(Object::Brush(brush)) => Some(brush),
                _ => None,
            };
            let (brush, from) = match kind {
                71 => (Some(named(record.u32(28)?)?), 32),
                72 => (Some(named(record.u32(28)?)?), 40),
                _ => (None, 28),
            };
            let all = region(record.from(from));
            if kind == 72 {
                frame(painter, &all, brush?, number(32)?, number(36)?);
            } else {
                painter.regions(&all, brush);
            }
        }
        73 => {
            let before = std::mem::replace(&mut painter.now.mixing, 6);
            painter.regions(&region(record.from(28)), Some(Brush::Solid(WHITE)));
            painter.now.mixing = before;
        }
        75 => {
            let how = record.u32(12)?;
            if record.size(8)? == 0 {
                painter.cut_anew();
            } else {
                // These are places on the screen already.
                let page = painter.page;
                let path = region(record.from(16)).into_iter().flat_map(|area| closed(&super::draw::corners(area)));
                painter.cut_with(Some(path.map(|part| part.map(|at| page.apply(at.x, at.y))).collect()), how);
            }
        }
        76..=78 | 114 | 116 => pictured(kind, record, painter)?,
        79 => {
            let mut picture = held(record, 96, record.u32(92)?, painter, false)?;
            masked(
                &mut picture,
                held(record, 124, record.u32(120)?, painter, false),
                [whole(record, 112) - whole(record, 48), whole(record, 116) - whole(record, 52)],
            );
            let to = [point(record, 24)?, point(record, 32)?, point(record, 40)?];
            let from = [48, 52, 56, 60].map(|at| whole(record, at));
            put_between(painter, picture, from, to, How::Clear(1.0));
        }
        80 => {
            let picture = held(record, 48, record.u32(64)?, painter, false)?;
            let info = Bytes(record.part(record.size(48)?, record.size(52)?)?);
            let [wide, high] = [40, 44].map(|at| whole(record, at));
            let from = [whole(record, 32), row(info, whole(record, 36), high), wide, high];
            let dot = painter.now.mapped(painter.dots);
            let size = [wide as f64 / dot.0[0].abs().max(1e-9), high as f64 / dot.0[3].abs().max(1e-9)];
            put(painter, picture, from, [number(24)?, number(28)?, size[0], size[1]], How::By(PUT));
        }
        81 => {
            let to = [number(24)?, number(28)?, number(72)?, number(76)?];
            let how = record.u32(68)?;
            if !needs_a_picture(how) {
                painter.block([to[0], to[1], to[0] + to[2], to[1] + to[3]], how);
                return Some(());
            }
            let Some(picture) = held(record, 48, record.u32(64)?, painter, false) else {
                painter.lose(PICTURES);
                return None;
            };
            let info = Bytes(record.part(record.size(48)?, record.size(52)?)?);
            let [wide, high] = [40, 44].map(|at| whole(record, at));
            put(painter, picture, [whole(record, 32), row(info, whole(record, 36), high), wide, high], to, How::By(how));
        }
        82 => {
            let family: Vec<u16> = (0..32).map_while(|step| record.u16(40 + step * 2)).take_while(|unit| *unit != 0).collect();
            let is = |at: usize| record.u8(at).is_some_and(|mark| mark != 0);
            let font = Font {
                height: number(12)?,
                width: number(16)?,
                turn: number(20)?,
                weight: weight(record.i32(28)?),
                is_italic: is(32),
                is_underlined: is(33),
                is_struck: is(34),
                charset: record.u8(35)?,
                family: named(&String::from_utf16_lossy(&family)),
            };
            painter.objects.insert(record.u32(8)?, Object::Font(Rc::new(font)));
        }
        83 | 84 => text(record, 36, kind == 84, painter)?,
        96 | 97 => {
            for step in 0..record.size(36)?.min(record.0.len() / 40) {
                text(record, 40 + step * 40, kind == 97, painter);
            }
        }
        108 => {
            const NO_AREA: u32 = 0x100;
            const SMALL: u32 = 0x200;
            let (count, options) = (record.size(16)?, record.u32(20)?);
            let area = if options & NO_AREA == 0 { area(record, 36) } else { None };
            let from = record.from(if area.is_some() { 52 } else { 36 });
            let charset = painter.now.font.charset;
            let is_small = options & SMALL != 0;
            let letters = if is_small {
                // The lower halves of the same letters.
                from.part(0, count)?.iter().map(|byte| char::from(*byte)).collect()
            } else {
                words::read_wide(from, count, charset, Vec::new()).0
            };
            set(painter, point(record, 8)?, letters, (Vec::new(), None), options, area);
        }
        93 | 94 => {
            let picture = held(record, 16, record.u32(12)?, painter, false);
            let brush = picture.map_or(Brush::None, |picture| Brush::Tile(Rc::new(picture)));
            painter.objects.insert(record.u32(8)?, Object::Brush(brush));
        }
        95 => {
            const WIDE: u32 = 0x1_0000;
            const OWN_DASHES: u32 = 7;
            let style = record.u32(28)?;
            let is_wide = style & WIDE != 0;
            let width = if is_wide { f64::from(record.u32(32)?) } else { 0.0 };
            // One that paints with nothing.
            let style = if record.u32(36)? == 1 { 5 } else { style };
            let mut pen = Pen::new(style, width, record.color(40)?, is_wide);
            if let Some(pen) = pen.as_mut().filter(|_| style & 15 == OWN_DASHES) {
                let count = record.size(48)?.min(32);
                let unit = if is_wide && width > 0.0 { width } else { 1.0 };
                pen.dashes = (0..count).map_while(|step| record.u32(52 + step * 4)).map(|part| f64::from(part) / unit).collect();
                if pen.dashes.iter().all(|part| *part == 0.0) {
                    pen.dashes.clear();
                }
            }
            painter.objects.insert(record.u32(8)?, Object::Pen(pen));
        }
        118 => gradients(record, painter)?,
        _ => painter.lose(OTHERS),
    }
    Some(())
}

/// Rows of some pictures are counted from below; `all` is how many there are.
pub fn from_top(all: i64, is_from_top: bool, from: i64, high: i64) -> i64 {
    if is_from_top { from } else { all - from - high }
}

fn row(info: Bytes, from: i64, high: i64) -> i64 {
    dib::size(info).map_or(from, |(_, all)| from_top(all as i64, dib::is_from_top(info), from, high))
}

fn pictured(kind: u32, record: Bytes, painter: &mut Painter) -> Option<()> {
    const CLEAR: u32 = 114;
    const ONE_TONE_CLEAR: u32 = 116;
    let to = [24, 28, 32, 36].map(|at| f64::from(record.i32(at).unwrap_or(0)));
    let how = record.u32(40)?;
    let has_picture = record.size(88)? > 0;
    if !matches!(kind, CLEAR | ONE_TONE_CLEAR) && (!has_picture || !needs_a_picture(how)) {
        painter.block([to[0], to[1], to[0] + to[2], to[1] + to[3]], how);
        return Some(());
    }
    let is_clear = kind == CLEAR && how >> 24 & 1 != 0;
    let Some(mut picture) = held(record, 84, record.u32(80)?, painter, is_clear) else {
        painter.lose(PICTURES);
        return None;
    };
    let size = match kind {
        76 | 78 => [to[2] as i64, to[3] as i64],
        _ => [whole(record, 100), whole(record, 104)],
    };
    let from = [whole(record, 44), whole(record, 48), size[0], size[1]];
    let how = match kind {
        CLEAR => How::Clear(f64::from(how >> 16 & 0xFF) / 255.0),
        ONE_TONE_CLEAR => {
            let clear = record.color(40)?;
            if let Picture::Dots(dots) = &mut picture {
                dots.all.iter_mut().filter(|dot| dot[..3] == clear).for_each(|dot| dot[3] = 0);
            }
            How::Clear(1.0)
        }
        78 => {
            let shift = [whole(record, 100) - from[0], whole(record, 104) - from[1]];
            masked(&mut picture, held(record, 112, record.u32(108)?, painter, false), shift);
            How::Clear(1.0)
        }
        _ => How::By(how),
    };
    put(painter, picture, from, to, how);
    Some(())
}

/// The edge of an area, as four bars for each part of it.
pub fn frame(painter: &mut Painter, all: &[[f64; 4]], brush: Brush, wide: f64, high: f64) {
    let bars = all.iter().flat_map(|&[left, top, right, bottom]| {
        [
            [left, top, right, top + high],
            [left, bottom - high, right, bottom],
            [left, top + high, left + wide, bottom - high],
            [right - wide, top + high, right, bottom - high],
        ]
    });
    painter.regions(&bars.collect::<Vec<_>>(), Some(brush));
}

fn poly(painter: &mut Painter, all: &[Point], kinds: Bytes) {
    const LINE: u8 = 2;
    const CURVE: u8 = 4;
    const MOVE: u8 = 6;
    let mut at = 0;
    while let (Some(point), Some(kind)) = (all.get(at), kinds.u8(at)) {
        let mut ends = kind & 1 != 0;
        match kind & 6 {
            MOVE => painter.move_to(*point),
            LINE => painter.line_on(&[Segment::Line(*point)]),
            CURVE => {
                let Some(&[one, other, to]) = all.get(at..at + 3) else { return };
                painter.line_on(&[Segment::Curve(one, other, to)]);
                at += 2;
                ends = kinds.u8(at).is_some_and(|kind| kind & 1 != 0);
            }
            _ => return,
        }
        if ends {
            painter.close_line();
        }
        at += 1;
    }
}

pub fn weight(told: i32) -> u16 {
    if told <= 0 { 400 } else { (told.clamp(100, 900) as u16 + 50) / 100 * 100 }
}

/// Some names have a sign for letters that run downwards.
pub fn named(family: &str) -> String {
    let family = family.trim().trim_start_matches('@');
    if family.is_empty() { "Arial".to_owned() } else { family.to_owned() }
}

fn text(record: Bytes, at: usize, is_wide: bool, painter: &mut Painter) -> Option<()> {
    const BY_NUMBER: u32 = 0x10;
    const IN_PAIRS: u32 = 0x2000;
    let (count, from, options) = (record.size(at + 8)?, record.size(at + 12)?, record.u32(at + 16)?);
    let count = count.min(record.0.len());
    let step = if options & IN_PAIRS != 0 { 8 } else { 4 };
    let places = record.size(at + 36).filter(|places| *places > 0).map(|places| record.from(places));
    let steps: Vec<f64> =
        places.map_or_else(Vec::new, |places| (0..count).map_while(|letter| places.i32(letter * step)).map(f64::from).collect());
    let charset = painter.now.font.charset;
    let (letters, steps, length) = if is_wide && options & BY_NUMBER != 0 {
        let glyphs = (0..count).map_while(|letter| record.u16(from.checked_add(letter * 2)?)).collect();
        match painter.letters_of(glyphs) {
            Some(letters) => (letters, steps, None),
            None => {
                painter.lose(super::NUMBERED);
                return None;
            }
        }
    } else if is_wide {
        let (letters, steps) = words::read_wide(record.from(from), count, charset, steps);
        (letters, steps, None)
    } else {
        words::read(record.part(from, count)?, charset, steps)
    };
    set(painter, point(record, at)?, letters, (steps, length), options, area(record, at + 20));
    Some(())
}

/// Sets a line; what is known of its room comes in one of two ways.
pub fn set(
    painter: &mut Painter,
    at: Point,
    letters: Vec<char>,
    (steps, length): (Vec<f64>, Option<f64>),
    options: u32,
    area: Option<[f64; 4]>,
) {
    const FILLED: u32 = 2;
    const CUT: u32 = 4;
    const ON_FROM_HERE: u32 = 1;
    let at = if painter.now.align & ON_FROM_HERE != 0 { painter.now.at } else { at };
    let ground = area.filter(|_| options & FILLED != 0);
    painter.text(Line { at, letters, steps, length, ground, frame: area.filter(|_| options & CUT != 0) });
}

fn gradients(record: Bytes, painter: &mut Painter) -> Option<()> {
    const CORNER: usize = 16;
    let (corners, count, mode) = (record.size(24)?, record.size(28)?, record.u32(32)?);
    let corner = |number: usize| {
        let at = 36 + number.checked_mul(CORNER).filter(|_| number < corners)?;
        let tone = [9, 11, 13].map(|by| record.u8(at + by).unwrap_or(0));
        Some((point(record, at)?, tone))
    };
    let from = 36 + corners.checked_mul(CORNER)?;
    let places = if mode == 2 { 3 } else { 2 };
    for number in 0..count.min(record.0.len() / 8) {
        let at = |place: usize| corner(record.size(from + (number * places + place) * 4)?);
        if mode == 2 {
            let (one, two, three) = (at(0)?, at(1)?, at(2)?);
            painter.three_corners([one.0, two.0, three.0], [one.1, two.1, three.1]);
            continue;
        }
        let ((start, first), (end, last)) = (at(0)?, at(1)?);
        painter.gradient([start.x, start.y, end.x, end.y], first, last, mode == 1);
    }
    Some(())
}
