//! Layers that change the colours of what lies below them. Photoshop's file format tells their settings; how these change a
//! colour is known from what others measured, so the comments name whatever is only near.

use crate::hands::fill;
use crate::profile::{self, Link};

use super::blend::light;
use super::colour::{self, Ramp};
use super::cursor::Cursor;
use super::descriptor::Object;
use super::sheet::{Laying, MOST, Sheet, over};
use super::{Layer, Photo};

/// How a colour changes; all numbers as on a sheet.
pub enum Change {
    /// A curve for each number, and then one for all of them.
    Curves(Vec<Vec<f32>>),
    Hue(Hues),
    /// How much of red, yellow, green, cyan, blue and magenta becomes light, and a colour for it.
    Grey([f32; 6], Option<[f32; 3]>),
    /// For each number: its share of every number, and what is added.
    Shares(Vec<[f32; 5]>),
    Look(Link),
    /// Black below this light, white from there on.
    Halves(f32),
    Ramp(Ramp),
    /// More or less ink in reds, yellows, greens, cyans, blues, magentas, whites, greys and blacks.
    Chosen {
        by: [[f32; 4]; 9],
        is_absolute: bool,
    },
    /// How strong the colours are, the pale ones first, and all of them.
    Strength(f32, f32),
    Balance {
        by: [[f32; 3]; 3],
        keeps_light: bool,
    },
    Filter {
        color: [f32; 3],
        density: f32,
        keeps_light: bool,
    },
}

pub struct Hues {
    /// One hue for everything.
    is_one: bool,
    /// Of a turn, then strength and light from -1 to 1.
    all: [f32; 3],
    /// Where a range of hues begins, is whole, ends to be whole, and ends, in degrees, and how it changes.
    ranges: Vec<([f32; 4], [f32; 3])>,
}

/// So many steps a curve has.
const STEPS: usize = 1024;

impl Change {
    pub fn read(name: [u8; 4], layer: &Layer, photo: &Photo) -> Option<Self> {
        let mut from = Cursor::new(layer.tag(&name)?);
        let numbers = photo.hue.numbers();
        Some(match &name {
            b"nvrt" => Self::Curves(vec![curve(|number| 1.0 - number); 1]),
            b"thrs" => Self::Halves(f32::from(from.short()?) / 255.0),
            b"post" => {
                let steps = f32::from(from.short()?).max(2.0);
                Self::Curves(vec![curve(|number| ((number * steps).floor() / (steps - 1.0)).min(1.0))])
            }
            b"levl" => levels(&mut from, numbers)?,
            b"curv" => curves(&mut from, numbers)?,
            b"expA" => exposure(&mut from)?,
            b"brit" => brightness(&mut from, layer)?,
            b"hue2" | b"hue " => hues(&mut from, name == *b"hue2")?,
            b"blwh" => grey(&described(layer, &name, 4)?),
            b"mixr" => shares(&mut from, numbers)?,
            b"clrL" => Self::Look(Link::read(described(layer, &name, 6)?.bytes("profile")?)?),
            b"grdm" => Self::Ramp(Ramp::of_map(&mut from, photo)?),
            b"selc" => chosen(&mut from)?,
            b"vibA" => {
                let object = described(layer, &name, 4)?;
                let part = |name| object.number(name).unwrap_or(0.0) as f32 / 100.0;
                Self::Strength(part("vibrance"), part("Strt"))
            }
            b"blnc" => {
                let mut by = [[0.0; 3]; 3];
                for number in by.iter_mut().flatten() {
                    *number = f32::from(from.short()?) / 100.0;
                }
                Self::Balance { by, keeps_light: from.byte()? != 0 }
            }
            b"phfl" => filter(&mut from)?,
            _ => return None,
        })
    }

    /// Whether the formula is Photoshop's own, or only comes near.
    pub fn is_exact(&self) -> bool {
        !matches!(self, Self::Strength(..) | Self::Balance { .. } | Self::Filter { .. })
    }

    pub fn apply(&self, sheet: &mut Sheet, cover: Option<&[f32]>, laying: Laying) {
        let (step, width) = (sheet.step(), sheet.place.width());
        let numbers = sheet.numbers;
        fill(&mut sheet.dots, width * step, |y, row| {
            for (x, dot) in row.chunks_exact_mut(step).enumerate() {
                let opacity = laying.opacity * cover.map_or(1.0, |cover| cover[y * width + x]);
                if opacity > 0.0 && dot[numbers] > 0.0 {
                    self.on(&mut dot[..numbers], Laying { opacity, ..laying });
                }
            }
        });
    }

    /// On the numbers of one colour.
    pub fn on(&self, color: &mut [f32], laying: Laying) {
        let numbers = color.len();
        let mut above = [0.0; 4];
        above[..numbers].copy_from_slice(color);
        self.change(&mut above[..numbers]);
        let mut inside = [1.0; MOST];
        inside[..numbers].copy_from_slice(color);
        over(&mut inside[..=numbers], &mut above[..numbers], laying.blend, laying.fill);
        for (number, inside) in color.iter_mut().zip(inside) {
            *number += (inside - *number) * laying.opacity;
        }
    }

    /// A single colour.
    pub fn change(&self, dot: &mut [f32]) {
        match self {
            Self::Curves(curves) => {
                for (at, number) in dot.iter_mut().enumerate() {
                    if curves.len() > 1 {
                        *number = curves.get(at + 1).map_or(*number, |curve| along(curve, *number));
                    }
                    *number = along(&curves[0], *number);
                }
            }
            Self::Shares(shares) => {
                let before: [f32; 4] = std::array::from_fn(|at| dot.get(at).copied().unwrap_or(0.0));
                for (number, shares) in dot.iter_mut().zip(shares) {
                    let sum: f32 = before.iter().zip(shares).map(|(before, share)| before * share).sum();
                    *number = (sum + shares[4]).clamp(0.0, 1.0);
                }
            }
            Self::Halves(from) => {
                let is_light = self::grey_of(dot) >= *from - 0.002;
                dot.fill(f32::from(is_light));
            }
            Self::Ramp(ramp) => {
                let light = grey_of(dot);
                let color = ramp.at(light);
                dot.iter_mut().zip(color).for_each(|(dot, color)| *dot = color);
            }
            _ => {
                let [r, g, b, ..] = dot else { return };
                let rgb = [*r, *g, *b];
                let changed = match self {
                    Self::Hue(hues) => hues.of(rgb),
                    Self::Grey(shares, tint) => grey_with(rgb, shares, *tint),
                    Self::Look(link) => link.of(rgb),
                    Self::Chosen { by, is_absolute } => choose(rgb, by, *is_absolute),
                    Self::Strength(pale, all) => {
                        let own = rgb.into_iter().fold(0.0, f32::max) - rgb.into_iter().fold(1.0, f32::min);
                        let part = pale * if *pale > 0.0 { 1.0 - own } else { 1.0 };
                        let light = light(rgb);
                        rgb.map(|number| light + (number - light) * (1.0 + part) * (1.0 + all))
                    }
                    Self::Balance { by, keeps_light } => balanced(rgb, by, *keeps_light),
                    Self::Filter { color, density, keeps_light } => {
                        let seen: [f32; 3] = std::array::from_fn(|at| rgb[at] * (1.0 + (color[at] - 1.0) * density));
                        if *keeps_light { as_light_as(seen, light(rgb)) } else { seen }
                    }
                    _ => rgb,
                };
                [*r, *g, *b] = changed.map(|number| number.clamp(0.0, 1.0));
            }
        }
    }
}

fn described<'a>(layer: &Layer<'a>, name: &[u8; 4], version: usize) -> Option<Object<'a>> {
    let mut from = Cursor::new(layer.tag(name)?);
    from.take(version)?;
    Object::read(&mut from)
}

fn grey_of(dot: &[f32]) -> f32 {
    if let [r, g, b, more @ ..] = dot { light([*r, *g, *b]) * more.first().unwrap_or(&1.0) } else { dot[0] }
}

fn curve(of: impl Fn(f32) -> f32) -> Vec<f32> {
    (0..=STEPS).map(|step| of(step as f32 / STEPS as f32).clamp(0.0, 1.0)).collect()
}

pub fn along(curve: &[f32], number: f32) -> f32 {
    let at = number.clamp(0.0, 1.0) * (curve.len() - 1) as f32;
    let first = (at as usize).min(curve.len() - 2);
    curve[first] + (curve[first + 1] - curve[first]) * (at - first as f32)
}

fn levels(from: &mut Cursor, numbers: usize) -> Option<Change> {
    from.take(2)?;
    let mut all = Vec::new();
    for _ in 0..=numbers {
        let [black, white, low, high, gamma] = [(); 5].map(|()| from.short().map(f32::from));
        let (black, white, low, high) = (black? / 255.0, white? / 255.0, low? / 255.0, high? / 255.0);
        let power = 100.0 / gamma?.max(1.0);
        all.push(curve(|number| {
            let part = ((number - black) / (white - black).max(1.0 / 255.0)).clamp(0.0, 1.0);
            low + (high - low) * part.powf(power)
        }));
    }
    Some(Change::Curves(all))
}

fn curves(from: &mut Cursor, numbers: usize) -> Option<Change> {
    let mut all = vec![curve(|number| number); numbers + 1];
    let has_maps = from.byte()? != 0;
    let version = from.short()?;
    let which = from.count()?;
    let wanted =
        if version == 1 { (0..32).filter(|bit| which >> bit & 1 == 1).collect() } else { (0..which).collect::<Vec<_>>() };
    for at in wanted {
        let read = if has_maps {
            let map: Vec<f32> = from.take(256)?.iter().map(|&number| f32::from(number) / 255.0).collect();
            Some(curve(|number| along(&map, number)))
        } else {
            let count = from.short()?;
            let mut points = Vec::new();
            for _ in 0..count {
                let (to, at) = (from.short()?, from.short()?);
                points.push((f32::from(at) / 255.0, f32::from(to) / 255.0));
            }
            smooth(&points)
        };
        if let (Some(curve), Some(slot)) = (read, all.get_mut(at)) {
            *slot = curve;
        }
    }
    Some(Change::Curves(all))
}

/// The smoothest line through these points, straight at its ends; level outside.
pub fn smooth(points: &[(f32, f32)]) -> Option<Vec<f32>> {
    let mut points: Vec<(f64, f64)> = points.iter().map(|&(x, y)| (x.into(), y.into())).collect();
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    points.dedup_by(|a, b| a.0 - b.0 < 1e-6);
    let (first, last) = (*points.first()?, *points.last()?);
    let count = points.len();
    // How much the line bends at each point.
    let (mut bends, mut rest) = (vec![0.0; count], vec![0.0; count]);
    for at in 1..count.saturating_sub(1) {
        let [(x0, y0), (x1, y1), (x2, y2)] = [points[at - 1], points[at], points[at + 1]];
        let share = (x1 - x0) / (x2 - x0);
        let below = share * bends[at - 1] + 2.0;
        bends[at] = (share - 1.0) / below;
        let turn = (y2 - y1) / (x2 - x1) - (y1 - y0) / (x1 - x0);
        rest[at] = (6.0 * turn / (x2 - x0) - share * rest[at - 1]) / below;
    }
    for at in (0..count - 1).rev() {
        bends[at] = bends[at] * bends[at + 1] + rest[at];
    }
    Some(curve(|number| {
        let x = f64::from(number);
        if x <= first.0 {
            return first.1 as f32;
        }
        if x >= last.0 {
            return last.1 as f32;
        }
        let after = points.partition_point(|point| point.0 <= x).clamp(1, count - 1);
        let ((x0, y0), (x1, y1)) = (points[after - 1], points[after]);
        let wide = x1 - x0;
        let (a, b) = ((x1 - x) / wide, (x - x0) / wide);
        let bent = ((a * a * a - a) * bends[after - 1] + (b * b * b - b) * bends[after]) * wide * wide / 6.0;
        (a * y0 + b * y1 + bent) as f32
    }))
}

fn exposure(from: &mut Cursor) -> Option<Change> {
    from.take(2)?;
    let mut number = || from.array().map(f32::from_be_bytes).filter(|number| number.is_finite());
    let (stops, shift, gamma) = (number()?, number()?, number()?);
    Some(Change::Curves(vec![curve(|seen| {
        let light = profile::light(seen) * stops.exp2() + shift;
        profile::on_screen(light.max(0.0).powf(1.0 / gamma.max(0.01)))
    })]))
}

fn brightness(from: &mut Cursor, layer: &Layer) -> Option<Change> {
    let object = described(layer, b"CgEd", 4);
    let number = |name| object.as_ref().and_then(|object| object.number(name)).map(|number| number as f32);
    let is_old = object.as_ref().is_none_or(|object| object.is("useLegacy") == Some(true));
    let (bright, contrast) = match (number("Brgh"), number("Cntr")) {
        (Some(bright), Some(contrast)) => (bright, contrast),
        _ => (f32::from(from.short()?), f32::from(from.short()?)),
    };
    if is_old {
        let mean = number("means").unwrap_or(127.0) / 255.0;
        let slope = if contrast >= 0.0 { 1.0 / (1.0 - contrast / 100.0).max(1e-3) } else { 1.0 + contrast / 100.0 };
        return Some(Change::Curves(vec![curve(|number| (number - mean) * slope + mean + bright / 255.0)]));
    }
    newer_brightness(bright, contrast)
}

/// The newer way keeps black and white: it bends the middle up or down, and the quarters apart or together.
fn newer_brightness(bright: f32, contrast: f32) -> Option<Change> {
    let bend = contrast / 100.0 * 0.125;
    let shift = bright / 255.0 * 0.5;
    let tone = |at: f32, by: f32| (at, (at + by).clamp(0.0, 1.0));
    let points = [(0.0, 0.0), tone(0.25, shift * 0.75 - bend), tone(0.5, shift), tone(0.75, shift * 0.75 + bend), (1.0, 1.0)];
    smooth(&points).map(|curve| Change::Curves(vec![curve]))
}

fn hues(from: &mut Cursor, has_percents: bool) -> Option<Change> {
    from.take(2)?;
    let is_one = from.byte()? != 0;
    from.byte()?;
    let most = if has_percents { 100.0 } else { 127.0 };
    let three = |from: &mut Cursor| {
        let [hue, strength, light] = [from.short()?, from.short()?, from.short()?].map(f32::from);
        Some([hue / 360.0, strength / most, light / most])
    };
    let (one, all) = (three(from)?, three(from)?);
    let mut ranges = Vec::new();
    for _ in 0..6 {
        let ends = [from.short(), from.short(), from.short(), from.short()];
        let [Some(a), Some(b), Some(c), Some(d)] = ends else { break };
        let Some(by) = three(from) else { break };
        if by != [0.0; 3] {
            ranges.push(([a, b, c, d].map(f32::from), by));
        }
    }
    Some(Change::Hue(Hues { is_one, all: if is_one { one } else { all }, ranges }))
}

impl Hues {
    fn of(&self, rgb: [f32; 3]) -> [f32; 3] {
        if self.is_one {
            let [hue, strength, more] = self.all;
            return lighter(from_hue(hue.rem_euclid(1.0), strength, light(rgb)), more);
        }
        let mut dot = shifted(rgb, self.all);
        let own = hue_of(rgb) * 360.0;
        for ([from, begin, end, to], by) in &self.ranges {
            // The ranges go on over the end of the circle.
            let past = |angle: f32| (angle - from).rem_euclid(360.0);
            let (own, begin, end, to) = (past(own), past(*begin), past(*end), past(*to));
            let part = if own < begin {
                own / begin
            } else if own <= end {
                1.0
            } else if own < to {
                (to - own) / (to - end)
            } else {
                0.0
            };
            if part > 0.0 {
                dot = shifted(dot, by.map(|by| by * part));
            }
        }
        dot
    }
}

/// Turns the hue, then makes the colour stronger or weaker, then lighter or darker.
fn shifted(rgb: [f32; 3], [turn, more, lighter_by]: [f32; 3]) -> [f32; 3] {
    let (most, least) = (rgb.into_iter().fold(0.0, f32::max), rgb.into_iter().fold(1.0, f32::min));
    let middle = f32::midpoint(most, least);
    let strength = if most <= least { 0.0 } else { (most - least) / (1.0 - (2.0 * middle - 1.0).abs()) };
    let mut dot = if turn == 0.0 { rgb } else { from_hue((hue_of(rgb) + turn).rem_euclid(1.0), strength, middle) };
    if more > 0.0 && strength > 0.0 {
        let most = if more + strength >= 1.0 { strength } else { 1.0 - more };
        let factor = 1.0 / most;
        dot = dot.map(|number| middle + (number - middle) * factor);
    } else if more < 0.0 {
        dot = dot.map(|number| middle + (number - middle) * (1.0 + more));
    }
    lighter(dot, lighter_by)
}

fn lighter(rgb: [f32; 3], by: f32) -> [f32; 3] {
    rgb.map(|number| {
        let number = number.clamp(0.0, 1.0);
        if by > 0.0 { number + (1.0 - number) * by } else { number * (1.0 + by) }
    })
}

/// From 0 for red over green and blue to 1.
fn hue_of([r, g, b]: [f32; 3]) -> f32 {
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let wide = most - least;
    if wide <= 0.0 {
        return 0.0;
    }
    let hue = if most == r {
        (g - b) / wide
    } else if most == g {
        2.0 + (b - r) / wide
    } else {
        4.0 + (r - g) / wide
    };
    (hue / 6.0).rem_euclid(1.0)
}

fn from_hue(hue: f32, strength: f32, middle: f32) -> [f32; 3] {
    let reach = (1.0 - (2.0 * middle - 1.0).abs()) * strength / 2.0;
    [0.0, 4.0, 2.0].map(|shift| {
        let part = (hue * 6.0 + shift).rem_euclid(6.0);
        middle + reach * (2.0 * ((part - 3.0).abs() - 1.0).clamp(0.0, 1.0) - 1.0)
    })
}

fn grey(object: &Object) -> Change {
    let share = |name| object.number(name).unwrap_or(0.0) as f32 / 100.0;
    let tint = object.object("tintColor").filter(|_| object.is("useTint") == Some(true)).and_then(colour::lights);
    Change::Grey(["Rd", "Yllw", "Grn", "Cyn", "Bl", "Mgnt"].map(share), tint)
}

/// The weakest number is light in any case; what stands out of it counts by its colour.
fn grey_with(rgb: [f32; 3], shares: &[f32; 6], tint: Option<[f32; 3]>) -> [f32; 3] {
    let mut order = [0, 1, 2];
    order.sort_by(|&a, &b| rgb[b].total_cmp(&rgb[a]));
    let [most, middle, least] = order.map(|at| rgb[at]);
    // Red, green and blue stand at even places, and what two of them make between.
    let pair = match order[2] {
        2 => 1,
        0 => 3,
        _ => 5,
    };
    let grey = least + (most - middle) * shares[order[0] * 2] + (middle - least) * shares[pair];
    let grey = grey.clamp(0.0, 1.0);
    tint.map_or([grey; 3], |tint| as_light_as(tint, grey))
}

/// The same colour with another light.
fn as_light_as(rgb: [f32; 3], wanted: f32) -> [f32; 3] {
    let (mut to, below) = ([0.0; 3], [wanted; 3]);
    super::blend::mix(crate::document::Blend::Color, &below, &rgb, &mut to);
    to
}

fn shares(from: &mut Cursor, numbers: usize) -> Option<Change> {
    from.take(2)?;
    let is_grey = from.short()? != 0;
    let mut row = || {
        let mut shares = [0.0; 5];
        for share in &mut shares {
            *share = f32::from(from.short()?) / 100.0;
        }
        Some(shares)
    };
    let mut all = Vec::new();
    for _ in 0..if is_grey { 1 } else { numbers } {
        all.push(row()?);
    }
    if is_grey {
        all = vec![all[0]; numbers];
    }
    Some(Change::Shares(all))
}

fn chosen(from: &mut Cursor) -> Option<Change> {
    from.take(2)?;
    let is_absolute = from.short()? != 0;
    // The first is kept for later versions.
    from.take(8)?;
    let mut by = [[0.0; 4]; 9];
    for number in by.iter_mut().flatten() {
        *number = f32::from(from.short()?) / 100.0;
    }
    Some(Change::Chosen { by, is_absolute })
}

fn choose(rgb: [f32; 3], by: &[[f32; 4]; 9], is_absolute: bool) -> [f32; 3] {
    let (most, least) = (rgb.into_iter().fold(0.0, f32::max), rgb.into_iter().fold(1.0, f32::min));
    let middle = rgb.iter().sum::<f32>() - most - least;
    let [r, g, b] = rgb;
    let one = |is: bool| if is { most - middle } else { 0.0 };
    let two = |is: bool| if is { middle - least } else { 0.0 };
    let parts = [
        one(r == most),
        two(b == least),
        one(g == most),
        two(r == least),
        one(b == most),
        two(g == least),
        (2.0 * least - 1.0).max(0.0),
        1.0 - (most - 0.5).abs() - (least - 0.5).abs(),
        (1.0 - 2.0 * most).max(0.0),
    ];
    std::array::from_fn(|at| {
        let number = rgb[at];
        let sum: f32 = parts
            .iter()
            .zip(by)
            .map(|(part, by)| {
                let more = (-1.0 - by[at]) * by[3] - by[at];
                let more = if is_absolute { more } else { more * (1.0 - number) };
                more.clamp(-number, 1.0 - number) * part
            })
            .sum();
        number + sum
    })
}

fn balanced(rgb: [f32; 3], by: &[[f32; 3]; 3], keeps_light: bool) -> [f32; 3] {
    const EDGE: f32 = 0.25;
    const THIRD: f32 = 0.333;
    const MOST: f32 = 0.7;
    let step = |number: f32| (number / EDGE + 0.5).clamp(0.0, 1.0);
    let seen: [f32; 3] = std::array::from_fn(|at| {
        let number = rgb[at];
        let parts = [step(THIRD - number), step(number - THIRD) * step(1.0 - THIRD - number), step(number + THIRD - 1.0)];
        let sum: f32 = parts.iter().zip(by).map(|(part, by)| part * MOST * by[at]).sum();
        (number + sum).clamp(0.0, 1.0)
    });
    if keeps_light { as_light_as(seen, light(rgb)) } else { seen }
}

fn filter(from: &mut Cursor) -> Option<Change> {
    let version = from.short()?;
    let color = if version == 3 {
        let mut number = || from.whole().map(|number| number as f32);
        let (x, y, z) = (number()?, number()?, number()?);
        profile::of_lab([x / 100.0, y / 100.0, z / 100.0])
    } else {
        colour::of_space(from)?
    };
    let density = from.count()? as f32 / 100.0;
    Some(Change::Filter { color, density: density.clamp(0.0, 1.0), keeps_light: from.byte()? != 0 })
}
