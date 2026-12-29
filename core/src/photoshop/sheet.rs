//! A part of the picture while it is put together.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::document::Blend;
use crate::hands::fill;

use super::blend::{light, mix, thin};
use super::colour::Shade;
use super::{MOST_DOTS, Place, Plane};
use crate::error::{Error, Result};

/// Most numbers of a dot, with the one that tells how solid it is.
pub const MOST: usize = 5;

/// Dots in rows from the top. Of each first the numbers of its colour, 1 being all light or no ink, then how solid it is.
#[derive(Clone)]
pub struct Sheet {
    pub place: Place,
    /// Of a colour.
    pub numbers: usize,
    pub dots: Vec<f32>,
}

/// What the dots of a layer look like.
pub enum Paint {
    /// One for each number of a colour.
    Planes(Vec<Plane>),
    Sheet(Sheet),
    Shade(Shade),
}

/// A layer ready to be laid on a sheet.
pub struct Stuff {
    pub place: Place,
    pub paint: Paint,
    /// How solid each dot of the place is.
    pub cover: Vec<f32>,
}

/// How a layer goes onto what lies below it.
#[derive(Clone, Copy)]
pub struct Laying<'a> {
    pub blend: Blend,
    pub opacity: f32,
    pub fill: f32,
    pub ranges: Option<&'a [u8]>,
    /// Photoshop mixes text with what lies below in another way, so that thin letters look the same on dark and on light.
    pub is_text: bool,
}

/// Changes the colour where a layer is, before how solid the layer is comes into it. It gets the number of the dot in the
/// layer, where it lies, and the dot as it is with the layer all solid.
pub type Within<'a> = &'a (dyn Fn(usize, (i32, i32), &mut [f32]) + Sync);

#[derive(Clone, Copy, Default)]
pub struct With<'a> {
    pub within: Option<Within<'a>>,
    /// What the layer mixes with, if that is not what lies on the sheet: a layer hides its own shadow.
    pub behind: Option<&'a Sheet>,
}

impl Laying<'_> {
    fn toward(self, dot: &mut [f32], other: &[f32], part: f32) {
        if !self.is_text || part >= 1.0 {
            return toward(dot, other, part);
        }
        let numbers = dot.len() - 1;
        let even = |dot: &mut [f32]| dot[..numbers].iter_mut().for_each(|number| *number = even(*number));
        let mut above = [0.0; MOST];
        above[..=numbers].copy_from_slice(other);
        even(dot);
        even(&mut above[..=numbers]);
        toward(dot, &above[..=numbers], part);
        dot[..numbers].iter_mut().for_each(|number| *number = uneven(*number));
    }

    #[cfg(test)]
    pub const PLAIN: Self = Laying { blend: Blend::Normal, opacity: 1.0, fill: 1.0, ranges: None, is_text: false };
}

impl Plane {
    /// The number at a place, or nothing outside.
    pub fn at(&self, x: i32, y: i32) -> Option<f32> {
        let Place { left, top, right, bottom } = self.place;
        let is_inside = (left..right).contains(&x) && (top..bottom).contains(&y);
        is_inside.then(|| self.number((y - top) as usize * self.place.width() + (x - left) as usize))
    }

    /// Of dots that are bytes, those of a part of a line.
    pub fn line(&self, y: i32, columns: std::ops::Range<i32>) -> &[u8] {
        let first = (y - self.place.top) as usize * self.place.width() + (columns.start - self.place.left) as usize;
        &self.dots[first..][..columns.len()]
    }

    fn number(&self, at: usize) -> f32 {
        match self.bytes {
            1 => f32::from(self.dots[at]) / 255.0,
            2 => f32::from(u16::from_be_bytes([self.dots[at * 2], self.dots[at * 2 + 1]])) / 65535.0,
            _ => {
                let bytes = [0, 1, 2, 3].map(|byte| self.dots[at * 4 + byte]);
                Some(f32::from_be_bytes(bytes)).filter(|number| number.is_finite()).unwrap_or(0.0)
            }
        }
    }
}

impl Stuff {
    /// How solid it is at each dot, with this much of it left.
    pub fn thinned(&self, left: f32) -> Vec<f32> {
        self.cover.iter().map(|cover| cover * left).collect()
    }

    /// The same with this much room around it.
    pub fn wider(self, by: i32) -> Self {
        let place = self.place.wider(by);
        let mut cover = vec![0.0; place.width() * place.height()];
        let (width, side) = (self.place.width(), by as usize);
        for (row, from) in cover.chunks_exact_mut(place.width()).skip(side).zip(self.cover.chunks_exact(width.max(1))) {
            row[side..side + width].copy_from_slice(from);
        }
        Self { place, paint: self.paint, cover }
    }
}

impl Paint {
    pub fn dot(&self, x: i32, y: i32, to: &mut [f32]) {
        match self {
            Self::Planes(planes) => {
                to.iter_mut().zip(planes).for_each(|(to, plane)| *to = plane.at(x, y).unwrap_or(0.0));
            }
            Self::Sheet(sheet) => {
                if let Some(at) = sheet.at(x, y) {
                    to.copy_from_slice(&sheet.dots[at..at + to.len()]);
                }
            }
            Self::Shade(shade) => to.copy_from_slice(&shade(x, y).0[..to.len()]),
        }
    }
}

impl Sheet {
    pub fn clear(place: Place, numbers: usize) -> Result<Self> {
        let count = place.width().checked_mul(place.height()).filter(|&count| count <= MOST_DOTS).ok_or(Error::NoMemory)?;
        let mut dots = Vec::new();
        dots.try_reserve_exact(count * (numbers + 1)).map_err(|_| Error::NoMemory)?;
        dots.resize(count * (numbers + 1), 0.0);
        Ok(Self { place, numbers, dots })
    }

    /// The same dots, all solid, to lay clipped layers on.
    pub fn of(stuff: &Stuff, numbers: usize) -> Result<Self> {
        let mut sheet = Self::clear(stuff.place, numbers)?;
        sheet.rows(|x, y, dot| {
            let (color, solid) = dot.split_at_mut(numbers);
            stuff.paint.dot(x, y, color);
            solid[0] = 1.0;
        });
        Ok(sheet)
    }

    /// Whether nothing shows through it.
    pub fn is_solid(&self) -> bool {
        self.dots.iter().skip(self.numbers).step_by(self.step()).all(|solid| *solid >= 0.999)
    }

    pub fn step(&self) -> usize {
        self.numbers + 1
    }

    fn at(&self, x: i32, y: i32) -> Option<usize> {
        let Place { left, top, right, bottom } = self.place;
        let is_inside = (left..right).contains(&x) && (top..bottom).contains(&y);
        is_inside.then(|| ((y - top) as usize * self.place.width() + (x - left) as usize) * self.step())
    }

    /// Does something with every dot, given its place.
    pub fn rows(&mut self, change: impl Fn(i32, i32, &mut [f32]) + Sync) {
        self.each(self.place, |_, (x, y), dot| change(x, y, dot));
    }

    /// Does something with every dot that lies in `place`: it gets the number of the dot there, where it lies, and the dot.
    pub fn each(&mut self, place: Place, change: impl Fn(usize, (i32, i32), &mut [f32]) + Sync) {
        let area = place.common(self.place);
        if area.is_empty() {
            return;
        }
        let (step, left, top) = (self.step(), self.place.left, self.place.top);
        let line = self.place.width() * step;
        let first = (area.top - top) as usize * line;
        fill(&mut self.dots[first..first + area.height() * line], line, |row, dots| {
            let y = area.top + row as i32;
            let at = (y - place.top) as usize * place.width() + (area.left - place.left) as usize;
            let dots = &mut dots[(area.left - left) as usize * step..][..area.width() * step];
            for (x, dot) in dots.chunks_exact_mut(step).enumerate() {
                change(at + x, (area.left + x as i32, y), dot);
            }
        });
    }

    /// The part of it that lies there.
    pub fn cut(&self, place: Place) -> Result<Self> {
        let mut cut = Self::clear(place, self.numbers)?;
        cut.rows(|x, y, dot| {
            if let Some(at) = self.at(x, y) {
                dot.copy_from_slice(&self.dots[at..at + dot.len()]);
            }
        });
        Ok(cut)
    }

    /// Lays a layer on it.
    pub fn lay(&mut self, stuff: &Stuff, laying: Laying, with: With) {
        self.each(stuff.place, |at, place, dot| {
            let mut inside = [0.0; MOST];
            let inside = &mut inside[..dot.len()];
            let cover = met(dot, stuff, at, place, laying, with, inside);
            laying.toward(dot, inside, cover);
        });
    }

    /// What leads from this sheet to the one with the layer on it, if it is just laid over it. Nothing where the layer lies on
    /// solid dots alone and `only_on_clear` is asked.
    pub fn led_over(&self, stuff: &Stuff, laying: Laying, with: With, only_on_clear: bool) -> Result<Option<Stuff>> {
        let numbers = self.numbers;
        // Text keeps its colour, and only its edges become more or less solid.
        let keeps_color = laying.is_text && laying.blend == Blend::Normal && laying.ranges.is_none();
        let is_on_clear = AtomicBool::new(false);
        let mut to = self.cut(stuff.place.common(self.place))?;
        let width = stuff.place.width();
        to.rows(|x, y, dot| {
            let at = (y - stuff.place.top) as usize * width + (x - stuff.place.left) as usize;
            let mut inside = [0.0; MOST];
            let inside = &mut inside[..=numbers];
            let cover = met(dot, stuff, at, (x, y), laying, with, inside);
            if cover <= 0.0 {
                return dot.fill(0.0);
            }
            let mut before = [0.0; MOST];
            before[..=numbers].copy_from_slice(dot);
            is_on_clear.fetch_or(before[numbers] < 0.999, Ordering::Relaxed);
            laying.toward(dot, inside, cover);
            let (own, all) = (before[numbers], dot[numbers]);
            // Nothing that is laid over others can take them away.
            if all < own - 0.002 {
                return dot.fill(0.0);
            }
            if keeps_color {
                let way = |at: usize| inside[at] - before[at];
                let far: f32 = (0..numbers).map(|at| way(at) * way(at)).sum();
                let gone: f32 = (0..numbers).map(|at| way(at) * (dot[at] - before[at])).sum();
                let is_told = own >= 0.999 && far > 1e-3;
                dot[..numbers].copy_from_slice(&inside[..numbers]);
                dot[numbers] = if is_told { (gone / far).clamp(0.0, 1.0) } else { cover };
                return;
            }
            let solid = if own < 0.999 { 1.0 - (1.0 - all) / (1.0 - own) } else { cover };
            if solid <= 0.0 {
                return dot.fill(0.0);
            }
            for (dot, before) in dot.iter_mut().zip(before).take(numbers) {
                *dot = ((*dot * all - before * own * (1.0 - solid)) / solid).clamp(0.0, 1.0);
            }
            dot[numbers] = solid;
        });
        Ok((!only_on_clear || is_on_clear.into_inner()).then(|| to.packed()))
    }

    /// The same in less room.
    fn packed(self) -> Stuff {
        let step = self.step();
        let number = |number: &f32| (number.clamp(0.0, 1.0) * 65535.0 + 0.5) as u16;
        let plane = |channel: usize| {
            let dots = self.dots.iter().skip(channel).step_by(step).flat_map(|dot| number(dot).to_be_bytes()).collect();
            Plane { place: self.place, bytes: 2, dots, is_cut: false }
        };
        let paint = Paint::Planes((0..self.numbers).map(plane).collect());
        let cover = self.dots.iter().skip(self.numbers).step_by(step).copied().collect();
        Stuff { place: self.place, paint, cover }
    }

    /// Goes back to what it was before, as far as the layers in between are not solid.
    pub fn fade(&mut self, before: &Self, cover: Option<&[f32]>, opacity: f32) {
        let (step, width) = (self.step(), self.place.width());
        fill(&mut self.dots, width * step, |y, row| {
            for (x, dot) in row.chunks_exact_mut(step).enumerate() {
                let at = y * width + x;
                let cover = opacity * cover.map_or(1.0, |cover| cover[at]);
                let mut now = [0.0; MOST];
                now[..step].copy_from_slice(dot);
                dot.copy_from_slice(&before.dots[at * step..][..step]);
                toward(dot, &now[..step], cover);
            }
        });
    }
}

/// What a dot becomes where the layer is solid, and how solid it is there.
fn met(dot: &[f32], stuff: &Stuff, at: usize, (x, y): (i32, i32), laying: Laying, with: With, inside: &mut [f32]) -> f32 {
    let numbers = dot.len() - 1;
    let mut cover = stuff.cover[at] * laying.opacity;
    if cover <= 0.0 {
        return 0.0;
    }
    let mut above = [0.0; 4];
    let above = &mut above[..numbers];
    stuff.paint.dot(x, y, above);
    if let Some(ranges) = laying.ranges {
        cover *= shown(ranges, above, dot);
    }
    if laying.blend == Blend::Dissolve {
        inside[..numbers].copy_from_slice(above);
        inside[numbers] = 1.0;
        return f32::from(cover * laying.fill > chance(x, y));
    }
    match with.behind.and_then(|behind| Some((behind, behind.at(x, y)?))) {
        Some((behind, at)) => inside.copy_from_slice(&behind.dots[at..at + inside.len()]),
        None => inside.copy_from_slice(dot),
    }
    over(inside, above, laying.blend, laying.fill);
    if let Some(within) = with.within {
        within(at, (x, y), inside);
    }
    cover
}

/// Lays a colour, solid but for its fill, on a dot.
pub fn over(dot: &mut [f32], above: &mut [f32], blend: Blend, fill: f32) {
    let numbers = above.len();
    let fill = if fill < 1.0 && thin(blend, fill, above) { 1.0 } else { fill };
    let below = dot[numbers];
    let mut inside = [0.0; MOST];
    mix(blend, &dot[..numbers], above, &mut inside[..numbers]);
    for (inside, above) in inside.iter_mut().zip(&*above) {
        *inside = above + (*inside - above) * below;
    }
    inside[numbers] = 1.0;
    toward(dot, &inside[..=numbers], fill);
}

/// The power that Photoshop's colour settings give for mixing text.
const TEXT: f32 = 1.45;

/// The numbers in which text is mixed: between those of light and those of the screen.
pub fn even(number: f32) -> f32 {
    crate::profile::light(number).powf(1.0 / TEXT)
}

pub fn uneven(number: f32) -> f32 {
    crate::profile::on_screen(number.powf(TEXT))
}

/// Moves a dot a part of the way to another; what is hardly there counts little.
fn toward(dot: &mut [f32], other: &[f32], part: f32) {
    if part >= 1.0 {
        return dot.copy_from_slice(other);
    }
    if part <= 0.0 {
        return;
    }
    let numbers = dot.len() - 1;
    let (own, new) = (dot[numbers] * (1.0 - part), other[numbers] * part);
    let solid = own + new;
    if solid <= 0.0 {
        return;
    }
    for (dot, other) in dot.iter_mut().zip(other).take(numbers) {
        *dot = (*dot * own + other * new) / solid;
    }
    dot[numbers] = solid.min(1.0);
}

/// How much of a dot shows between the ends that are set for its own light and for that of the dot below.
fn shown(ranges: &[u8], above: &[f32], below: &[f32]) -> f32 {
    let grey = |dot: &[f32]| if let [r, g, b, ..] = dot { light([*r, *g, *b]) } else { dot[0] };
    let part = |range: &[u8], number: f32| {
        let [from, begin, end, to] = [0, 1, 2, 3].map(|at| f32::from(range[at]) / 255.0);
        if number < from || number > to {
            0.0
        } else if number < begin {
            (number - from) / (begin - from)
        } else if number > end {
            (to - number) / (to - end)
        } else {
            1.0
        }
    };
    let numbers = above.len();
    let mut shown = 1.0;
    for (at, pair) in ranges.chunks_exact(8).take(numbers + 1).enumerate() {
        let (own, other) = match at {
            0 => (grey(above), grey(&below[..numbers])),
            _ => (above[at - 1], below[at - 1]),
        };
        shown *= part(&pair[..4], own);
        // Where nothing lies below, it hides nothing.
        shown *= 1.0 - (1.0 - part(&pair[4..], other)) * below[numbers];
    }
    shown
}

/// A number for each dot between 0 and 1 that looks like chance and is always the same.
fn chance(x: i32, y: i32) -> f32 {
    let mut bits = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
    bits = (bits ^ bits >> 15).wrapping_mul(0x2C1B_3C6D);
    bits = (bits ^ bits >> 12).wrapping_mul(0x297A_2D39);
    (bits ^ bits >> 15) as f32 / u32::MAX as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(dot: &[f32], wanted: &[f32]) {
        assert!(dot.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 1e-4), "{dot:?} and not {wanted:?}");
    }

    fn stuff(color: [f32; 4], cover: f32) -> Stuff {
        Stuff {
            place: Place { left: 0, top: 0, right: 1, bottom: 1 },
            paint: Paint::Shade(Box::new(move |_, _| (color, 1.0))),
            cover: vec![cover],
        }
    }

    #[test]
    fn half_clear_layers_mix_by_what_is_there() {
        let mut sheet = Sheet::clear(Place { left: 0, top: 0, right: 1, bottom: 1 }, 1).unwrap();
        sheet.lay(&stuff([0.8, 0.0, 0.0, 0.0], 0.5), Laying::PLAIN, With::default());
        close(&sheet.dots, &[0.8, 0.5]);
        sheet.lay(&stuff([0.2, 0.0, 0.0, 0.0], 0.5), Laying { blend: Blend::Multiply, ..Laying::PLAIN }, With::default());
        // Half of the way: a quarter of the first, and a half of what is half multiplied and half as it is.
        close(&sheet.dots, &[(0.25 * 0.8 + 0.5 * f32::midpoint(0.16, 0.2)) / 0.75, 0.75]);
        sheet.lay(&stuff([1.0, 0.0, 0.0, 0.0], 1.0), Laying { opacity: 0.5, fill: 0.0, ..Laying::PLAIN }, With::default());
        close(&sheet.dots[1..], &[0.75]);
        let before = sheet.clone();
        sheet.lay(&stuff([1.0, 0.0, 0.0, 0.0], 1.0), Laying::PLAIN, With::default());
        sheet.fade(&before, Some(&[0.0]), 1.0);
        close(&sheet.dots, &before.dots);
    }

    /// Measured in pictures that Photoshop finished.
    #[test]
    fn text_is_mixed_in_a_light_of_its_own() {
        let mut sheet = Sheet::clear(Place { left: 0, top: 0, right: 1, bottom: 1 }, 1).unwrap();
        sheet.lay(&stuff([229.0 / 255.0, 0.0, 0.0, 0.0], 1.0), Laying::PLAIN, With::default());
        let text = Laying { is_text: true, ..Laying::PLAIN };
        sheet.lay(&stuff([64.0 / 255.0, 0.0, 0.0, 0.0], 143.0 / 255.0), text, With::default());
        assert_eq!((sheet.dots[0] * 255.0).round(), 151.0);
    }

    #[test]
    fn only_the_chosen_light_shows() {
        let ranges = [0, 0, 100, 200, 0, 0, 255, 255];
        let mut sheet = Sheet::clear(Place { left: 0, top: 0, right: 1, bottom: 1 }, 1).unwrap();
        sheet.lay(
            &stuff([150.0 / 255.0, 0.0, 0.0, 0.0], 1.0),
            Laying { ranges: Some(&ranges), ..Laying::PLAIN },
            With::default(),
        );
        close(&sheet.dots, &[150.0 / 255.0, 0.5]);
    }
}
