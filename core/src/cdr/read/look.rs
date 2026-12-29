//! What fills objects and what draws their edges, from the tables of a CorelDRAW file.

use crate::cdr::UNITS_PER_POINT;
use crate::cdr::read::tree::{f64_at, i32_at, u16_at, u32_at};
use crate::matrix::{Bounds, Matrix};
use crate::vector::{
    Blend, Cap, Color, Fill, FillRule, Gradient, GradientKind, Item, Join, Mix, Point, Segment, Shape, Stop, Stroke,
};

/// The bytes of a colour.
const COLOR: usize = 12;
/// Marks a record that comes before others with its own length.
const TAGGED: u32 = 2400;

pub enum Paint {
    None,
    Flat {
        color: Color,
        overprint: bool,
    },
    Fountain(Fountain),
    /// A pattern, a picture or a program for printers: told, and a colour in its place.
    Other(Color),
    /// With an ink of a palette, whose look only CorelDRAW knows.
    Named(Box<Self>),
}

impl Paint {
    pub fn fountain(&self) -> Option<&Fountain> {
        match self {
            Self::Fountain(fountain) => Some(fountain),
            Self::Named(inside) => inside.fountain(),
            _ => None,
        }
    }

    /// One colour for all of it.
    pub fn color(&self) -> Option<Color> {
        match self {
            Self::None => None,
            Self::Flat { color, .. } | Self::Other(color) => Some(*color),
            Self::Fountain(fountain) => fountain.stops.first().map(|stop| stop.color),
            Self::Named(inside) => inside.color(),
        }
    }
}

pub struct Fountain {
    code: u8,
    pub overprint: bool,
    /// In degrees.
    angle: f64,
    /// Of the box, in parts of it.
    pad: f64,
    /// The middle, from the middle of the box, and both ways through it, all in parts of the box.
    place: Option<[f64; 6]>,
    stops: Vec<Stop>,
}

pub struct Pen {
    color: Color,
    /// In file units.
    width: f64,
    cap: Cap,
    join: Join,
    miter_limit: f64,
    /// In widths of the line.
    dashes: Vec<f64>,
    overprint: bool,
    /// With the object it is on.
    grows: bool,
    /// Whether its colour is an ink of a palette.
    pub is_named: bool,
}

/// A colour of 12 bytes: its model, its palette, and four values.
pub fn color(bytes: &[u8]) -> Option<Color> {
    let model = u16_at(bytes, 0)?;
    let values: [u8; 4] = bytes.get(8..COLOR)?.try_into().ok()?;
    let part = |value: u8, all: f64| (f64::from(value) / all).min(1.0);
    let [a, b, c, d] = values;
    Some(match model {
        1 | 2 => Color::Cmyk(values.map(|value| part(value, 100.0))),
        3 | 17 => Color::Cmyk(values.map(|value| part(value, 255.0))),
        4 => Color::Cmyk([part(a, 255.0), part(b, 255.0), part(c, 255.0), 0.0]),
        5 => Color::Rgb([part(c, 255.0), part(b, 255.0), part(a, 255.0)]),
        6 => from_hue(f64::from(u16::from_le_bytes([a, b])), part(c, 255.0), part(d, 255.0), false),
        7 => from_hue(f64::from(u16::from_le_bytes([a, b])), part(d, 255.0), part(c, 255.0), true),
        9 => Color::Gray(part(a, 255.0)),
        12 | 18 => {
            let sides = if model == 12 {
                [b, c].map(|side| f64::from(side.cast_signed()))
            } else {
                [b, c].map(|side| f64::from(side) - 128.0)
            };
            from_lab(part(a, 255.0) * 100.0, sides[0], sides[1])
        }
        // On every plate.
        20 => Color::Cmyk([1.0; 4]),
        // An ink of a palette that is not in the file: its strength in black.
        _ => Color::Cmyk([0.0, 0.0, 0.0, if u16_at(bytes, 10).unwrap_or(100) == 0 { 0.0 } else { 1.0 }]),
    })
}

/// Whether the colour names an ink whose look only a palette of CorelDRAW tells.
fn is_of_palette(bytes: &[u8]) -> bool {
    !matches!(u16_at(bytes, 0), Some(1..=7 | 9 | 12 | 17 | 18 | 20))
}

/// The hue in degrees. `is_light` when the third value is how light it is, not how bright.
fn from_hue(hue: f64, strength: f64, height: f64, is_light: bool) -> Color {
    let high = match is_light {
        true if height <= 0.5 => height * (1.0 + strength),
        true => height + strength - height * strength,
        false => height,
    };
    let low = if is_light { 2.0 * height - high } else { high * (1.0 - strength) };
    let part = |from: f64| {
        let place = ((hue + from) / 60.0).rem_euclid(6.0);
        low + (high - low) * (place - 3.0).abs().mul_add(1.0, -1.0).clamp(0.0, 1.0)
    };
    Color::Rgb([part(0.0), part(240.0), part(120.0)])
}

/// Under the light of print, 5000 K, as red, green and blue of a screen.
fn from_lab(light: f64, a: f64, b: f64) -> Color {
    let y = (light + 16.0) / 116.0;
    let open = |t: f64| if t > 6.0 / 29.0 { t.powi(3) } else { (t - 4.0 / 29.0) * 108.0 / 841.0 };
    let (x, y, z) = (0.9642 * open(y + a / 500.0), open(y), 0.8249 * open(y - b / 200.0));
    let bent = |part: f64| if part <= 0.003_130_8 { 12.92 * part } else { 1.055 * part.powf(1.0 / 2.4) - 0.055 };
    Color::Rgb(
        [3.1339 * x - 1.6169 * y - 0.4906 * z, -0.9788 * x + 1.9161 * y + 0.0335 * z, 0.0719 * x - 0.2290 * y + 1.4052 * z]
            .map(|part| bent(part.max(0.0)).clamp(0.0, 1.0)),
    )
}

/// A colour that newer versions write as pieces: a number, a length and what it says. Gives how many bytes it took.
fn pieces(bytes: &[u8]) -> Option<(Color, bool, usize)> {
    const RECORD: u8 = 1;
    if bytes.first() != Some(&RECORD) || u32_at(bytes, 1) != Some(COLOR as u32) {
        return Some((color(bytes)?, is_of_palette(bytes), COLOR));
    }
    let (mut at, mut found) = (0, None);
    while let (Some(&piece), Some(length)) = (bytes.get(at), u32_at(bytes, at + 1)) {
        at += 5;
        if piece == 0 {
            break;
        }
        if piece == RECORD {
            let record = bytes.get(at..)?;
            found = Some((color(record)?, is_of_palette(record)));
        }
        at = at.checked_add(length as usize)?;
    }
    found.map(|(color, is_named)| (color, is_named, at))
}

/// Skips the records in front that do not say what the thing looks like.
fn body(bytes: &[u8], mut at: usize) -> &[u8] {
    if u32_at(bytes, at) == Some(TAGGED) {
        at += 8 + u32_at(bytes, at + 4).unwrap_or(0) as usize;
    }
    bytes.get(at..).unwrap_or_default()
}

/// A record of the table of fills. `true` when an ink of a palette stands in it.
pub fn paint(bytes: &[u8], version: u32) -> Option<(Paint, bool)> {
    const NONE: u16 = 0;
    const FLAT: u16 = 1;
    const FOUNTAIN: u16 = 2;
    let black = Color::Cmyk([0.0, 0.0, 0.0, 1.0]);
    if version < 1300 {
        let kind = u16_at(bytes, 4)?;
        return Some(match kind {
            NONE => (Paint::None, false),
            FLAT => {
                let record = bytes.get(8..)?;
                (Paint::Flat { color: color(record)?, overprint: false }, is_of_palette(record))
            }
            _ => (Paint::Other(black), false),
        });
    }
    // A version, a length, the kind, a version again, a length again.
    let record = body(bytes, 4);
    let kind = u16_at(record, 8)?;
    let inside = record.get(18..).unwrap_or_default();
    match kind {
        NONE => Some((Paint::None, false)),
        FLAT => {
            let (color, is_named, length) = pieces(inside)?;
            let overprint = u32_at(inside, length + 4).unwrap_or(0) == 1;
            Some((Paint::Flat { color, overprint }, is_named))
        }
        FOUNTAIN => {
            let length = u32_at(record, 14)? as usize;
            let (mut fountain, is_named) = fountain(inside.get(..length)?, inside.get(length + 8..).unwrap_or_default())?;
            // CorelDRAW turns the colours around a point about when it saves for a version before 17, and gives them a place too.
            if version < 1700 && fountain.code == CONICAL && fountain.place.is_some() {
                fountain.stops = backwards(&fountain.stops);
            }
            Some((Paint::Fountain(fountain), is_named))
        }
        _ => Some((Paint::Other(black), false)),
    }
}

/// The colours, and the place of them that version 17 added.
fn fountain(bytes: &[u8], place: &[u8]) -> Option<(Fountain, bool)> {
    const MOST: u16 = 1000;
    let count = u16_at(bytes, 40)?;
    let (mut at, mut stops, mut is_named) = (42, Vec::new(), false);
    for _ in 0..count.min(MOST) {
        let (color, named, length) = pieces(bytes.get(at..)?)?;
        let percent = u16_at(bytes, at + length)?;
        stops.push(Stop { at: (f64::from(percent) / 100.0).min(1.0), color });
        (at, is_named) = (at + length + 2, is_named || named);
    }
    if stops.len() < 2 {
        return None;
    }
    stops.sort_by(|a, b| a.at.total_cmp(&b.at));
    let numbers: Option<Vec<f64>> = (0..8).map(|index| f64_at(place, index * 8)).collect();
    let fountain = Fountain {
        code: bytes[0],
        overprint: u32_at(bytes, 6)? == 1,
        pad: f64::from(u16_at(bytes, 18)?.min(49)) / 100.0,
        angle: f64::from(i32_at(bytes, 20)?) / 1e6,
        place: numbers.map(|n| [n[0], n[1], n[2], n[5], n[3], n[6]]),
        stops,
    };
    Some((fountain, is_named))
}

/// The code of a gradient whose colours turn around a point.
const CONICAL: u8 = 3;

fn backwards(stops: &[Stop]) -> Vec<Stop> {
    stops.iter().rev().map(|stop| Stop { at: 1.0 - stop.at, ..*stop }).collect()
}

impl Fountain {
    /// Whether another kind of gradient stands for it: rings of corners, or colours around a point.
    pub fn is_unlike(&self) -> bool {
        self.code > 2
    }

    /// The middle, from it to the last colour and back, and across that.
    fn axes(&self, bounds: Bounds) -> (Point, Point, Point) {
        let Gradient { kind, start, end, across, .. } = self.gradient(bounds);
        debug_assert!(kind == GradientKind::Round);
        (start, Point { x: end.x - start.x, y: end.y - start.y }, across)
    }

    /// Pieces that look like a gradient around a point, or like one in square rings.
    pub fn pieces(&self, bounds: Bounds) -> Vec<Item> {
        let (middle, run, across) = self.axes(bounds);
        // In halves of the box that the gradient fills.
        let on_page = Matrix([run.x, run.y, across.x, across.y, middle.x, middle.y]);
        let corners =
            [(bounds.left, bounds.bottom), (bounds.right, bounds.bottom), (bounds.right, bounds.top), (bounds.left, bounds.top)];
        let far = on_page.inverse().map_or(1.0, |back| {
            corners.iter().map(|(x, y)| back.apply(*x, *y)).fold(1.0, |far: f64, point| far.max(point.x.abs()).max(point.y.abs()))
        });
        let far = far * 2.0;
        let piece = |points: &[(f64, f64)], paint| {
            let mut path: Vec<Segment> = points.iter().map(|(x, y)| Segment::Line(on_page.apply(*x, *y))).collect();
            if let Some(Segment::Line(first)) = path.first().copied() {
                path[0] = Segment::Move(first);
            }
            path.push(Segment::Close);
            let fill = Some(Fill { paint, rule: FillRule::NonZero, overprint: self.overprint });
            Item::Shape(Shape { path, fill, stroke: None, mix: Mix::SOLID, name: None })
        };
        if self.code == CONICAL {
            return self.turned(far, piece);
        }
        // Rings of four sides are four gradients that meet in the corners. They lie a little on each other, so that nothing
        // shows between them.
        const OVER: f64 = 0.002;
        let stops = backwards(&self.stops);
        let sides = [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)];
        let side = |(x, y): (f64, f64)| {
            let wide = 1.0 + OVER;
            let points = [
                (-x * OVER, -y * OVER),
                ((x - y * wide) * far, (y + x * wide) * far),
                ((x + y * wide) * far, (y - x * wide) * far),
            ];
            let (end, aside) = (on_page.apply(x, y), on_page.apply(-y, x));
            let across = Point { x: aside.x - middle.x, y: aside.y - middle.y };
            let gradient = Gradient { kind: GradientKind::Linear, start: middle, end, across, focus: None, stops: stops.clone() };
            piece(&points, crate::vector::Paint::Gradient(gradient))
        };
        sides.into_iter().map(side).collect()
    }

    /// Colours that turn once around the middle. Each piece goes on under those after it, so that nothing shows between them.
    fn turned(&self, far: f64, piece: impl Fn(&[(f64, f64)], crate::vector::Paint) -> Item) -> Vec<Item> {
        const STEPS: usize = 240;
        // Files before version 17 have no place for the gradient, and theirs goes there and back.
        let is_twice = self.place.is_none();
        let color = |part: f64| {
            let part = if is_twice { 1.0 - (2.0 * part - 1.0).abs() } else { part };
            let next = self.stops.iter().position(|stop| stop.at >= part).unwrap_or(self.stops.len() - 1).max(1);
            let (from, to) = (self.stops[next - 1], self.stops[next]);
            from.color.toward(to.color, ((part - from.at) / (to.at - from.at).max(1e-9)).clamp(0.0, 1.0))
        };
        let on_ring = |part: f64| {
            let turn = part * std::f64::consts::TAU;
            (-turn.cos() * far * 2.0, turn.sin() * far * 2.0)
        };
        let step = |index: usize| {
            let from = index as f64 / STEPS as f64;
            let quarters = (1..4).map(|quarter| f64::from(quarter) / 4.0).filter(|quarter| *quarter > from);
            let mut points = vec![(0.0, 0.0), on_ring(from)];
            points.extend(quarters.map(on_ring));
            points.push(on_ring(1.0));
            piece(&points, crate::vector::Paint::Color(color((index as f64 + 0.5) / STEPS as f64)))
        };
        (0..STEPS).map(step).collect()
    }

    /// In the box of its object on the page.
    pub fn gradient(&self, bounds: Bounds) -> Gradient {
        let (width, height) = (bounds.right - bounds.left, bounds.top - bounds.bottom);
        let kind = if self.code == 1 { GradientKind::Linear } else { GradientKind::Round };
        let (sin, cos) = self.angle.to_radians().sin_cos();
        let [x, y, run_x, run_y, across_x, across_y] = self.place.unwrap_or_else(|| {
            let part = 1.0 - 2.0 * self.pad;
            if kind == GradientKind::Round {
                let across = width.hypot(height) * part;
                return [0.0, 0.0, across / width.max(1e-9), 0.0, 0.0, across / height.max(1e-9)];
            }
            // The first and the last colour lie where a line across the gradient touches the box.
            let length = (width * cos.abs() + height * sin.abs()) * part;
            [0.0, 0.0, length * cos / width.max(1e-9), length * sin / height.max(1e-9), -sin, cos]
        });
        let middle = Point {
            x: f64::midpoint(bounds.left, bounds.right) + x * width,
            y: f64::midpoint(bounds.bottom, bounds.top) + y * height,
        };
        let (run, across) = ((run_x * width, run_y * height), (across_x * width, across_y * height));
        let beside = |part: f64| Point { x: middle.x + run.0 * part, y: middle.y + run.1 * part };
        match kind {
            GradientKind::Linear => {
                let across = Point { x: across.0, y: across.1 };
                Gradient { kind, start: beside(-0.5), end: beside(0.5), across, focus: None, stops: self.stops.clone() }
            }
            GradientKind::Round => {
                // CorelDRAW counts rings from the outside.
                let stops = backwards(&self.stops);
                let across = Point { x: across.0 / 2.0, y: across.1 / 2.0 };
                Gradient { kind, start: middle, end: beside(0.5), across, focus: None, stops }
            }
        }
    }
}

/// A record of the table of outlines.
pub fn pen(bytes: &[u8], version: u32) -> Option<Pen> {
    const NONE: u16 = 1;
    const DASHED: u16 = 4;
    const GROWS: u16 = 32;
    const LINE: u32 = 1;
    const MITER: u32 = 3;
    let (mut line, mut angle, mut at) = (None, 5e6, 4);
    if version < 1300 {
        line = bytes.get(4..);
    } else {
        while let (Some(piece), Some(length)) = (u32_at(bytes, at), u32_at(bytes, at + 4)) {
            let part = bytes.get(at + 8..(at + 8).checked_add(length as usize)?)?;
            match piece {
                LINE => line = Some(part),
                MITER => angle = f64::from(u32_at(part, 0)?),
                _ => {}
            }
            at += 8 + length as usize;
        }
    }
    let line = line?;
    let kind = u16_at(line, 0)?;
    if kind & NONE != 0 {
        return None;
    }
    // The colour comes after the width, which older versions put on a multiple of four, and a matrix.
    let (width_at, color_at) = if version < 1300 { (8, 72) } else { (6, 64) };
    let record = line.get(color_at..)?;
    let count = u16_at(record, COLOR + 16).unwrap_or(0).min(100);
    let dashes = (0..usize::from(count)).filter_map(|index| u16_at(record, COLOR + 18 + 2 * index)).map(f64::from);
    Some(Pen {
        color: color(record)?,
        width: f64::from(i32_at(line, width_at)?).max(0.0),
        cap: match u16_at(line, 2)? {
            1 => Cap::Round,
            2 => Cap::Square,
            _ => Cap::Butt,
        },
        join: match u16_at(line, 4)? {
            1 => Join::Round,
            2 => Join::Bevel,
            _ => Join::Miter,
        },
        miter_limit: 1.0 / (angle / 1e6).clamp(0.1, 180.0).to_radians().mul_add(0.5, 0.0).sin(),
        dashes: if kind & DASHED != 0 { dashes.collect() } else { Vec::new() },
        overprint: u32_at(record, COLOR + 4).unwrap_or(0) == 1,
        grows: kind & GROWS != 0,
        is_named: is_of_palette(record),
    })
}

impl Pen {
    /// On an object that was changed by the matrix.
    pub fn stroke(&self, matrix: Matrix) -> Stroke {
        /// CorelDRAW shows a line without width as thin as it can.
        const THINNEST: f64 = 0.216;
        let grown = if self.grows { matrix.scale() } else { 1.0 };
        let width = (self.width / UNITS_PER_POINT * grown).max(THINNEST);
        Stroke {
            color: self.color,
            width,
            cap: self.cap,
            join: self.join,
            miter_limit: self.miter_limit,
            dashes: self.dashes.iter().map(|dash| dash * width).collect(),
            dash_start: 0.0,
            overprint: self.overprint,
        }
    }
}

/// The way of mixing that CorelDRAW gives this number, when there is one like it.
pub fn blend(mode: u32) -> Option<Blend> {
    Some(match mode {
        0 => Blend::Normal,
        9 => Blend::Multiply,
        11 => Blend::Lighten,
        12 => Blend::Darken,
        14 => Blend::Color,
        15 => Blend::Hue,
        16 => Blend::Saturation,
        17 => Blend::Luminosity,
        24 => Blend::Difference,
        28 => Blend::Screen,
        29 => Blend::Overlay,
        30 => Blend::SoftLight,
        31 => Blend::HardLight,
        33 => Blend::ColorDodge,
        34 => Blend::ColorBurn,
        36 => Blend::Exclusion,
        _ => return None,
    })
}
