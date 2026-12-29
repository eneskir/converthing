//! Single colours, gradients and patterns, as they stand in the notes of a Photoshop file.

use crate::media::raw::Hue;
use crate::profile::{self, Profile};

use super::blend::light;
use super::cursor::Cursor;
use super::descriptor::Object;
use super::packed::Packed;
use super::{MOST_DOTS, Photo, Place, Plane};

/// The numbers of a dot, of which grey uses one and lights use three, and how solid it is.
pub type Shade = Box<dyn Fn(i32, i32) -> ([f32; 4], f32) + Sync + Send>;

/// Red, green and blue. Every other kind of colour is shown on an ordinary screen.
pub fn lights(color: &Object) -> Option<[f32; 3]> {
    let number = |name| color.number(name).map(|number| number as f32);
    let three = |[a, b, c]: [&'static str; 3]| Some([number(a)?, number(b)?, number(c)?]);
    match color.class.as_str() {
        "RGBC" => {
            let bytes = three(["Rd", "Grn", "Bl"]).map(|dot| dot.map(|number| number / 255.0));
            bytes.or_else(|| three(["redFloat", "greenFloat", "blueFloat"]))
        }
        "HSBC" => three(["H", "Strt", "Brgh"]).map(|[hue, strength, bright]| {
            let (strength, bright) = (strength / 100.0, bright / 100.0);
            [5.0, 3.0, 1.0].map(|shift| {
                let part = (shift + hue / 60.0).rem_euclid(6.0);
                bright * (1.0 - strength * part.min(4.0 - part).clamp(0.0, 1.0))
            })
        }),
        "CMYC" => Some(Profile::coated().seen(&inks(color)?)),
        "Grsc" => number("Gry").map(|ink| [1.0 - ink / 100.0; 3]),
        "LbCl" => three(["Lmnc", "A", "B"]).map(profile::of_lab),
        _ => None,
    }
}

/// From 0 for no ink to 1.
fn inks(color: &Object) -> Option<[f32; 4]> {
    let mut inks = [0.0; 4];
    for (ink, name) in inks.iter_mut().zip(["Cyn", "Mgnt", "Ylw", "Blck"]) {
        *ink = color.number(name)? as f32 / 100.0;
    }
    Some(inks)
}

/// A colour in the numbers of the picture.
pub fn of(color: &Object, hue: Hue) -> Option<[f32; 4]> {
    let own = match (hue, color.class.as_str()) {
        (Hue::Inks, "CMYC") => Some(inks(color)?.map(|ink| 1.0 - ink)),
        (Hue::Inks, "Grsc") => Some([1.0, 1.0, 1.0, 1.0 - color.number("Gry")? as f32 / 100.0]),
        (Hue::Lab, "LbCl") => {
            let [light, red, yellow] =
                [color.number("Lmnc")?, color.number("A")?, color.number("B")?].map(|number| number as f32);
            Some([light / 100.0, (red + 128.0) / 255.0, (yellow + 128.0) / 255.0, 0.0])
        }
        _ => None,
    };
    own.or_else(|| Some(in_numbers(lights(color)?, hue)))
}

pub fn in_numbers(rgb: [f32; 3], hue: Hue) -> [f32; 4] {
    let [r, g, b] = rgb;
    match hue {
        Hue::Grey => [light(rgb), 0.0, 0.0, 0.0],
        Hue::Lights => [r, g, b, 0.0],
        Hue::Lab => {
            let [light, red, yellow] = profile::lab_of(rgb);
            [light / 100.0, (red + 128.0) / 255.0, (yellow + 128.0) / 255.0, 0.0]
        }
        // As much black as there can be.
        Hue::Inks | Hue::Own(_) => {
            let most = r.max(g).max(b);
            let part = |number: f32| if most > 0.0 { number / most } else { 1.0 };
            [part(r), part(g), part(b), most]
        }
    }
}

/// A colour of the older notes: a word for its kind, then four numbers.
fn older(from: &mut Cursor) -> Option<[f32; 3]> {
    let kind = from.short()?;
    let numbers: [u16; 4] = [from.array()?, from.array()?, from.array()?, from.array()?].map(u16::from_be_bytes);
    let part = |at: usize| f32::from(numbers[at]) / 65535.0;
    let signed = |at: usize| f32::from(numbers[at].cast_signed()) / 100.0;
    match kind {
        0 => Some([part(0), part(1), part(2)]),
        1 => {
            let [hue, strength, bright] = [part(0) * 6.0, part(1), part(2)];
            Some([5.0, 3.0, 1.0].map(|shift| {
                let part = (shift + hue).rem_euclid(6.0);
                bright * (1.0 - strength * part.min(4.0 - part).clamp(0.0, 1.0))
            }))
        }
        2 => Some(Profile::coated().seen(&[0, 1, 2, 3].map(|at| 1.0 - part(at)))),
        7 => Some(profile::of_lab([signed(0), signed(1), signed(2)])),
        8 => Some([1.0 - signed(0) / 100.0; 3]),
        _ => None,
    }
}

pub fn of_space(from: &mut Cursor) -> Option<[f32; 3]> {
    older(from)
}

/// What an artboard is filled with before its layers.
pub fn of_board(board: &Object, photo: &Photo) -> Option<[f32; 4]> {
    let plain = |rgb: f32| in_numbers([rgb; 3], photo.hue);
    match board.number("artboardBackgroundType")? as i32 {
        1 => Some(plain(1.0)),
        2 => Some(plain(0.0)),
        4 => of(board.object("Clr")?, photo.hue),
        _ => None,
    }
}

/// What fills a layer or an effect: `whole` is what a gradient stretches over.
pub fn shade(object: &Object, whole: Place, photo: &Photo) -> Option<Shade> {
    if let Some(color) = object.object("Clr") {
        let color = of(color, photo.hue)?;
        return Some(Box::new(move |_, _| (color, 1.0)));
    }
    if let Some(gradient) = object.object("Grad") {
        return Some(over(Ramp::read(gradient, object.is("Rvrs") == Some(true), photo)?, lie(object, whole)));
    }
    pattern(object, object.object("Ptrn")?, whole, photo)
}

/// The colours of a gradient, if there are any.
pub fn ramp(object: &Object, photo: &Photo) -> Option<Ramp> {
    Ramp::read(object.object("Grad")?, object.is("Rvrs") == Some(true), photo)
}

/// How a gradient lies in the picture, in dots.
pub struct Lie {
    pub middle: (f64, f64),
    /// To the right and upwards, together of length 1.
    pub direction: (f64, f64),
    pub length: f64,
    pub kind: String,
}

/// How a gradient lies over a box, as it was measured on pictures that Photoshop finished.
pub fn lie(object: &Object, whole: Place) -> Lie {
    let number = |name, usual: f64| object.number(name).unwrap_or(usual);
    let (wide, high) = (whole.width() as f64, whole.height() as f64);
    let shift = |name| object.object("Ofst").and_then(|shift| shift.number(name)).unwrap_or(0.0) / 100.0;
    let middle = (f64::from(whole.left) + wide * (0.5 + shift("Hrzn")), f64::from(whole.top) + high * (0.5 + shift("Vrtc")));
    let (sin, cos) = number("Angl", 90.0).to_radians().sin_cos();
    let least = |side: f64, part: f64| if part.abs() < 1e-9 { f64::MAX } else { side / part.abs() };
    let length = (least(wide, cos).min(least(high, sin)) * number("Scl", 100.0) / 100.0).max(1e-3);
    let kind = object.word("Type").unwrap_or("Lnr").to_owned();
    Lie { middle, direction: (cos, sin), length, kind }
}

fn over(ramp: Ramp, lie: Lie) -> Shade {
    let Lie { middle, direction: (cos, sin), length, kind } = lie;
    Box::new(move |x, y| {
        let (x, y) = (f64::from(x) + 0.5 - middle.0, middle.1 - f64::from(y) - 0.5);
        let (along, across) = ((x * cos + y * sin) / length, (y * cos - x * sin) / length);
        ramp.color(match kind.as_str() {
            "Rdl" => 2.0 * along.hypot(across),
            "Angl" => (across.atan2(along) / std::f64::consts::TAU).rem_euclid(1.0),
            "Rflc" => 2.0 * along.abs(),
            "Dmnd" => 2.0 * (along.abs() + across.abs()),
            _ => along + 0.5,
        } as f32)
    })
}

/// The colours of a gradient at even steps, each with how solid it is.
pub struct Ramp(Vec<[f32; 5]>);

struct Stop<const N: usize> {
    at: f32,
    numbers: [f32; N],
    /// Where on the way to the next one both are mixed evenly.
    middle: f32,
}

impl Ramp {
    const STEPS: usize = 4096;

    fn read(object: &Object, is_turned: bool, photo: &Photo) -> Option<Self> {
        const WHOLE: f64 = 4096.0;
        let place = |stop: &Object| {
            let middle = stop.number("Mdpn").unwrap_or(50.0) / 100.0;
            Some(((stop.number("Lctn")? / WHOLE) as f32, middle as f32))
        };
        let mut colors = Vec::new();
        for stop in object.objects("Clrs") {
            let (at, middle) = place(stop)?;
            // The stops that take the colours of the brush keep none.
            let color = stop.object("Clr").and_then(|color| of(color, photo.hue));
            colors.push(Stop { at, middle, numbers: color.unwrap_or(in_numbers([0.0; 3], photo.hue)) });
        }
        let mut solids = Vec::new();
        for stop in object.objects("Trns") {
            let (at, middle) = place(stop)?;
            solids.push(Stop { at, middle, numbers: [stop.part("Opct")? as f32] });
        }
        let smooth = (object.number("Intr").unwrap_or(WHOLE) / WHOLE) as f32;
        Self::of(colors, solids, smooth, is_turned)
    }

    /// Of a layer that gives the light of what lies below other colours.
    pub fn of_map(from: &mut Cursor, photo: &Photo) -> Option<Self> {
        let version = from.short()?;
        let is_turned = from.byte()? != 0;
        from.byte()?;
        if version >= 3 {
            from.take(4)?;
        }
        from.text()?;
        let place = |from: &mut Cursor| Some((from.count()? as f32 / 4096.0, from.count()? as f32 / 100.0));
        let mut colors = Vec::new();
        for _ in 0..from.short()? {
            let (at, middle) = place(from)?;
            colors.push(Stop { at, middle, numbers: in_numbers(older(from)?, photo.hue) });
            from.take(2)?;
        }
        let mut solids = Vec::new();
        for _ in 0..from.short()? {
            let (at, middle) = place(from)?;
            solids.push(Stop { at, middle, numbers: [f32::from(from.short()?) / 255.0] });
        }
        from.take(2)?;
        let smooth = f32::from(from.short()?) / 4096.0;
        Self::of(colors, solids, smooth, is_turned)
    }

    fn of(mut colors: Vec<Stop<4>>, mut solids: Vec<Stop<1>>, smooth: f32, is_turned: bool) -> Option<Self> {
        colors.sort_by(|a, b| a.at.total_cmp(&b.at));
        solids.sort_by(|a, b| a.at.total_cmp(&b.at));
        if colors.is_empty() {
            return None;
        }
        let mut steps: Vec<_> = (0..=Self::STEPS)
            .map(|step| {
                let at = step as f32 / Self::STEPS as f32;
                let [a, b, c, d] = between(&colors, at, smooth);
                let solid = if solids.is_empty() { 1.0 } else { between(&solids, at, smooth)[0] };
                [a, b, c, d, solid]
            })
            .collect();
        if is_turned {
            steps.reverse();
        }
        Some(Self(steps))
    }

    pub fn color(&self, at: f32) -> ([f32; 4], f32) {
        let [a, b, c, d, solid] = self.0[(at.clamp(0.0, 1.0) * Self::STEPS as f32 + 0.5) as usize];
        ([a, b, c, d], solid)
    }

    pub fn at(&self, at: f32) -> [f32; 4] {
        self.color(at).0
    }
}

/// From stop to stop in a line, or in the bow that a smooth gradient takes: as steep at each stop as its neighbours lie apart.
fn between<const N: usize>(stops: &[Stop<N>], at: f32, smooth: f32) -> [f32; N] {
    let after = stops.partition_point(|stop| stop.at <= at);
    let (Some(from), Some(to)) = (after.checked_sub(1).map(|before| &stops[before]), stops.get(after)) else {
        return stops[after.min(stops.len() - 1)].numbers;
    };
    let part = (at - from.at) / (to.at - from.at);
    let middle = from.middle.clamp(0.01, 0.99);
    let t = if part < middle { 0.5 * part / middle } else { 0.5 + 0.5 * (part - middle) / (1.0 - middle) };
    let (before, behind) = (&stops[after.saturating_sub(2)], &stops[(after + 1).min(stops.len() - 1)]);
    std::array::from_fn(|i| {
        let (y0, y1) = (from.numbers[i], to.numbers[i]);
        let line = y1 - y0;
        let leaving = line + ((y1 - before.numbers[i]) / 2.0 - line) * smooth;
        let coming = line + ((behind.numbers[i] - y0) / 2.0 - line) * smooth;
        let bow = t * (1.0 - t) * ((leaving - line) * (1.0 - t) - (coming - line) * t);
        (y0 + line * t + bow).clamp(0.0, 1.0)
    })
}

/// A picture side by side with itself.
fn pattern(object: &Object, name: &Object, whole: Place, photo: &Photo) -> Option<Shade> {
    let tile = Tile::find(photo, name.text("Idnt")?)?;
    let scale = (object.number("Scl").unwrap_or(100.0) / 100.0).max(0.01);
    let shift = |name| object.object("phase").and_then(|shift| shift.number(name)).unwrap_or(0.0);
    let is_along = object.is("Algn").or_else(|| object.is("Lnkd")).unwrap_or(true);
    let begin = if is_along { (f64::from(whole.left), f64::from(whole.top)) } else { (0.0, 0.0) };
    let begin = (begin.0 + shift("Hrzn"), begin.1 + shift("Vrtc"));
    let (sin, cos) = object.number("Angl").unwrap_or(0.0).to_radians().sin_cos();
    Some(Box::new(move |x, y| {
        let (x, y) = (f64::from(x) + 0.5 - begin.0, f64::from(y) + 0.5 - begin.1);
        tile.at((x * cos - y * sin) / scale, (x * sin + y * cos) / scale)
    }))
}

struct Tile {
    planes: Vec<Plane>,
    solid: Option<Plane>,
    hue: Hue,
    /// Of the picture that it fills.
    own: Hue,
}

impl Tile {
    fn find(photo: &Photo, wanted: &str) -> Option<Self> {
        for block in [b"Patt", b"Pat2", b"Pat3"].into_iter().filter_map(|name| photo.block(name)) {
            let mut from = Cursor::new(block);
            while let Some(length) = from.count().filter(|length| *length > 0) {
                let mut body = Cursor::new(from.take(length)?);
                if let Some(tile) = Self::read(&mut body, wanted, photo.hue) {
                    return Some(tile);
                }
                from.take(length.next_multiple_of(4) - length);
            }
        }
        None
    }

    fn read(from: &mut Cursor, wanted: &str, own: Hue) -> Option<Self> {
        from.take(4)?;
        let hue = match from.count()? {
            1 => Hue::Grey,
            3 => Hue::Lights,
            4 => Hue::Inks,
            9 => Hue::Lab,
            _ => return None,
        };
        from.take(4)?;
        from.text()?;
        if from.short_name(1)?.iter().map(|&letter| char::from(letter)).collect::<String>() != wanted {
            return None;
        }
        from.take(4 + 4)?;
        let whole = Place::read(from)?;
        let count = from.count()?;
        let mut planes = Vec::new();
        for _ in 0..count + 2 {
            if from.count()? == 0 {
                planes.push(None);
                continue;
            }
            let length = from.count()?;
            if length == 0 {
                planes.push(None);
                continue;
            }
            let mut body = Cursor::new(from.take(length)?);
            body.take(4)?;
            let place = Place::read(&mut body)?;
            let bits = body.short()? as usize;
            let way = body.byte()?;
            let (width, height) = (place.width(), place.height());
            if place != whole || !matches!(bits, 8 | 16) || width.checked_mul(height).is_none_or(|dots| dots > MOST_DOTS) {
                return None;
            }
            let data = [&[0, way], body.take_most(length)].concat();
            let packed = Packed { data: &data, line: width * bits / 8, bits, rows: height, listed: height, is_large: false };
            let (dots, is_cut) = packed.open(0)?;
            planes.push(Some(Plane { place, bytes: bits / 8, dots, is_cut }));
        }
        let solid = planes.split_off(hue.numbers().min(planes.len())).into_iter().flatten().next_back();
        let planes: Vec<_> = planes.into_iter().flatten().collect();
        let is_whole = planes.len() == hue.numbers() && !whole.is_empty();
        is_whole.then_some(Self { planes, solid, hue, own })
    }

    /// Its dots lie on its corners, and between them they are mixed.
    fn at(&self, x: f64, y: f64) -> ([f32; 4], f32) {
        let Place { left, top, .. } = self.planes[0].place;
        let (wide, high) = (self.planes[0].place.width() as i32, self.planes[0].place.height() as i32);
        let (x, y) = ((x - 0.5).rem_euclid(f64::from(wide)), (y - 0.5).rem_euclid(f64::from(high)));
        let (first, line) = (x.floor(), y.floor());
        let (right, down) = ((x - first) as f32, (y - line) as f32);
        let mut dot = [0.0; 5];
        for (dx, dy, share) in [
            (0, 0, (1.0 - right) * (1.0 - down)),
            (1, 0, right * (1.0 - down)),
            (0, 1, (1.0 - right) * down),
            (1, 1, right * down),
        ] {
            if share > 1e-6 {
                let place = (left + (first as i32 + dx).rem_euclid(wide), top + (line as i32 + dy).rem_euclid(high));
                let number = |plane: &Plane| plane.at(place.0, place.1).unwrap_or(0.0);
                self.planes.iter().zip(&mut dot).for_each(|(plane, dot)| *dot += number(plane) * share);
                dot[4] += self.solid.as_ref().map_or(1.0, number) * share;
            }
        }
        let [a, b, c, d, solid] = dot;
        let rgb = match self.hue {
            hue if hue == self.own => return ([a, b, c, d], solid),
            Hue::Grey => [a; 3],
            Hue::Lights => [a, b, c],
            Hue::Lab => profile::of_lab([a * 100.0, b * 255.0 - 128.0, c * 255.0 - 128.0]),
            Hue::Inks | Hue::Own(_) => Profile::coated().seen(&[a, b, c, d].map(|number| 1.0 - number)),
        };
        (in_numbers(rgb, self.own), solid)
    }
}
