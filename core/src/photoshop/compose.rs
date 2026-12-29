//! Puts the layers together to the picture that Photoshop shows.

use std::collections::HashMap;
use std::sync::Arc;

use crate::document::Loss;
use crate::error::Result;
use crate::hands::fill;
use crate::matrix::Matrix;
use crate::media::raw::Hue;
use crate::raster::{Canvas, Space};
use crate::vector::{Color, Fill, FillRule, Item, Mix, Paint as Tint, Point, Segment, Shape};

use super::change::Change;
use super::colour;
use super::descriptor::Object;
use super::effects::{DrawnAll, Effects, on_dot};
use super::outline::{Outline, Way};
use super::sheet::{Laying, Paint, Sheet, Stuff, With, Within};
use super::{Group, Layer, Mask, Photo, Place, What};

pub struct Composer<'a> {
    pub photo: &'a Photo<'a>,
    pub losses: Vec<Loss>,
    /// Layers whose dots are wanted as they would have to be if they were just laid over those below; some only where what
    /// lies below them is not solid everywhere.
    pub wanted: HashMap<Key, bool>,
    pub found: HashMap<Key, Stuff>,
    /// What a layer that cuts through others leaves to be seen.
    below: Below,
}

/// What lies below the layers that are drawn now; nothing if they lie on nothing.
#[derive(Clone, Default)]
struct Below {
    /// Below the group that they are in.
    group: Option<Arc<Sheet>>,
    /// The background of the picture.
    all: Option<Arc<Sheet>>,
}

/// How deep a layer cuts through what lies below it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cut {
    Group,
    All,
}

fn cut(layer: &Layer) -> Option<Cut> {
    match layer.tag(b"knko")?.first()? {
        0 => None,
        1 => Some(Cut::Group),
        _ => Some(Cut::All),
    }
}

/// Whether a layer lets see what lies deeper.
pub fn cuts(layer: &Layer) -> bool {
    cut(layer).is_some()
}

/// Whether one of them lets see what lies below the group itself. `is_in_it` is false for those in a group within it.
pub fn open_group(layers: &[Layer], is_in_it: bool) -> bool {
    layers.iter().filter(|layer| !layer.is_hidden).any(|layer| match (cut(layer), &layer.what) {
        (Some(Cut::All), _) => true,
        (Some(Cut::Group), _) if is_in_it => true,
        (_, What::Group(group)) => group.is_through && open_group(&group.layers, false),
        _ => false,
    })
}

/// Whether one of them does, or one in a group of theirs.
fn have_cuts(layers: &[Layer]) -> bool {
    let has_cuts = |layer: &Layer| cuts(layer) || matches!(&layer.what, What::Group(group) if have_cuts(&group.layers));
    layers.iter().any(|layer| !layer.is_hidden && has_cuts(layer))
}

/// A layer that can be laid on others.
pub struct Ready {
    pub stuff: Stuff,
    pub drawn: DrawnAll,
}

/// Tells the layers of one picture apart.
pub type Key = usize;

pub fn key(layer: &Layer) -> Key {
    std::ptr::from_ref(layer).addr()
}

/// The whole picture, and which layers could not be drawn as Photoshop does.
pub fn compose(photo: &Photo) -> Result<(Sheet, Vec<Loss>)> {
    let mut composer = Composer::new(photo);
    let mut sheet = Sheet::clear(photo.place(), photo.hue.numbers())?;
    composer.layers(&photo.layers, &mut sheet, "")?;
    Ok((sheet, composer.losses))
}

/// How much is left of an effect under a layer that is solid to this part and hides that part of the effect. Where the
/// opacity of the layer lets something through, it is what lies below them both.
pub fn left_beside(solid: f32, hidden: f32, opacity: f32) -> f32 {
    let clear = 1.0 - solid * opacity;
    if clear <= 1e-4 { 1.0 } else { ((1.0 - hidden) / clear).clamp(0.0, 1.0) }
}

/// How many layers above this one are clipped to it.
pub fn clipped(layers: &[Layer], at: usize) -> usize {
    layers[at + 1..].iter().take_while(|layer| layer.is_clipped).count()
}

impl Photo<'_> {
    pub fn place(&self) -> Place {
        Place { left: 0, top: 0, right: self.width as i32, bottom: self.height as i32 }
    }
}

impl<'a> Composer<'a> {
    pub fn new(photo: &'a Photo<'a>) -> Self {
        Self { photo, losses: Vec::new(), wanted: HashMap::new(), found: HashMap::new(), below: Below::default() }
    }

    pub fn layers(&mut self, layers: &[Layer<'a>], sheet: &mut Sheet, path: &str) -> Result<()> {
        let mut at = 0;
        while at < layers.len() {
            let count = clipped(layers, at);
            if !layers[at].is_hidden {
                self.layer(&layers[at], &layers[at + 1..][..count], sheet, path)?;
            }
            // The lowest one of a picture has no clear dots if it is its background.
            if at == 0
                && path.is_empty()
                && !layers[0].has_channel(-1)
                && matches!(layers[0].what, What::Dots)
                && have_cuts(layers)
            {
                let sheet = Arc::new(sheet.clone());
                self.below = Below { group: Some(Arc::clone(&sheet)), all: Some(sheet) };
            }
            at += 1 + count;
        }
        Ok(())
    }

    /// A layer with those that are clipped to it.
    pub fn layer(&mut self, layer: &Layer<'a>, clipped: &[Layer<'a>], sheet: &mut Sheet, path: &str) -> Result<()> {
        let path = if path.is_empty() { layer.name.clone() } else { format!("{path}/{}", layer.name) };
        if !clipped.is_empty() && !layer.takes_clipped_along() {
            self.lose(&path, "what is clipped to it is mixed with it first");
        }
        match &layer.what {
            What::Group(group) if group.is_through && clipped.is_empty() && !cuts(layer) && Effects::of(layer).is_none() => {
                let cover = self.masked(layer, sheet.place)?;
                let opacity = layer.opacity * layer.fill;
                let outer = self.below.clone();
                if have_cuts(&group.layers) {
                    self.below.group = Some(Arc::new(sheet.clone()));
                }
                if cover.is_none() && opacity >= 1.0 {
                    let done = self.layers(&group.layers, sheet, &path);
                    self.below = outer;
                    return done;
                }
                let before = sheet.clone();
                self.layers(&group.layers, sheet, &path)?;
                self.below = outer;
                sheet.fade(&before, cover.as_deref(), opacity);
                return Ok(());
            }
            What::Change(name) => {
                let cover = self.masked(layer, sheet.place)?;
                match Change::read(*name, layer, self.photo) {
                    Some(change) => {
                        if !change.is_exact() {
                            self.lose(&path, "its adjustment only comes near to that of Photoshop");
                        }
                        change.apply(sheet, cover.as_deref(), self.laying(layer));
                    }
                    None => self.lose(&path, "its adjustment is not applied"),
                }
                if clipped.iter().any(|layer| !layer.is_hidden) {
                    let before = sheet.clone();
                    self.alone(clipped, sheet, &path)?;
                    sheet.fade(&before, cover.as_deref(), 1.0);
                }
                return Ok(());
            }
            _ => {}
        }
        let Some(Ready { stuff, drawn }) = self.ready(layer, clipped, sheet.place, &path)? else { return Ok(()) };
        let mut behind = None;
        let cut = cut(layer);
        if !drawn.below.is_empty() || cut.is_some() {
            let place = stuff.place.common(sheet.place);
            let mut under = match cut {
                None => sheet.cut(place)?,
                Some(cut) => match if cut == Cut::Group { &self.below.group } else { &self.below.all } {
                    Some(below) => below.cut(place)?,
                    None => Sheet::clear(place, sheet.numbers)?,
                },
            };
            for below in &drawn.below[..drawn.seen_through] {
                under.each(stuff.place, |at, place, dot| below.on(at, place, 1.0, dot));
            }
            behind = Some(under);
        }
        for below in &drawn.below {
            sheet.each(stuff.place, |at, place, dot| {
                let left = left_beside(stuff.cover[at], stuff.cover[at], layer.opacity);
                below.on(at, place, layer.opacity * left, dot);
            });
        }
        let within: Within = &|at, place, dot| on_dot(&drawn.within, at, place, dot);
        let with = With { within: Some(within), behind: behind.as_ref() };
        if let Some(&only_on_clear) = self.wanted.get(&key(layer))
            && let Some(found) = sheet.led_over(&stuff, self.laying(layer), with, only_on_clear)?
        {
            if cut.is_some() && behind.as_ref().is_some_and(|behind| !behind.is_solid()) {
                self.lose(&path, "the hole that it cuts is left out");
            }
            self.found.insert(key(layer), found);
        }
        sheet.lay(&stuff, self.laying(layer), with);
        Ok(())
    }

    /// A layer, with those that are clipped to it mixed into it and its effects drawn. `place` is the part that is wanted.
    pub fn ready(&mut self, layer: &Layer<'a>, clipped: &[Layer<'a>], place: Place, path: &str) -> Result<Option<Ready>> {
        let mut effects = Effects::of(layer);
        let reach = effects.as_ref().map_or(0, Effects::reach);
        let Some(mut stuff) = self.stuff(layer, place.wider(reach), path)? else { return Ok(None) };
        let own = if stuff.place == place.wider(reach) { place } else { stuff.place };
        let mut drawn = DrawnAll::default();
        if let Some(effects) = &mut effects {
            stuff = stuff.wider(reach);
            drawn = effects.draw(&stuff.cover, stuff.place, own, self.photo);
            effects.missing.iter().for_each(|what| self.lose(path, what));
        }
        if clipped.iter().any(|layer| !layer.is_hidden) {
            let mut inside = Sheet::of(&stuff, self.photo.hue.numbers())?;
            if layer.tag(b"infx").and_then(<[u8]>::first) == Some(&1) {
                let within = std::mem::take(&mut drawn.within);
                inside.each(stuff.place, |at, place, dot| on_dot(&within, at, place, dot));
            }
            self.alone(clipped, &mut inside, path)?;
            stuff.paint = Paint::Sheet(inside);
        }
        Ok(Some(Ready { stuff, drawn }))
    }

    /// Layers that are clipped to another one, which has their place already.
    fn alone(&mut self, layers: &[Layer<'a>], sheet: &mut Sheet, path: &str) -> Result<()> {
        layers.iter().filter(|layer| !layer.is_hidden).try_for_each(|layer| self.layer(layer, &[], sheet, path))
    }

    pub fn lose(&mut self, layer: &str, what: &str) {
        let loss = Loss { layer: layer.to_owned(), what: what.to_owned() };
        if !self.losses.contains(&loss) {
            self.losses.push(loss);
        }
    }

    pub fn laying<'b>(&self, layer: &'b Layer) -> Laying<'b> {
        let is_text = matches!(layer.what, What::Text) && self.photo.hue == Hue::Lights && self.photo.bits < 32;
        Laying { blend: layer.blend, opacity: layer.opacity, fill: layer.fill, ranges: layer.ranges, is_text }
    }

    /// The dots of a layer inside `area`, with its masks but without its opacity.
    pub fn stuff(&mut self, layer: &Layer<'a>, area: Place, path: &str) -> Result<Option<Stuff>> {
        let numbers = self.photo.hue.numbers();
        let mut stuff = match &layer.what {
            What::Group(group) => {
                let mut sheet = self.group(group, area, path)?;
                let numbers = sheet.step() - 1;
                let cover = sheet.dots.iter().skip(numbers).step_by(numbers + 1).copied().collect();
                sheet.rows(|_, _, dot| dot[numbers] = 1.0);
                Stuff { place: sheet.place, paint: Paint::Sheet(sheet), cover }
            }
            _ if !layer.place.is_empty() && layer.has_channel(0) => {
                let place = layer.place.common(area);
                if place.is_empty() {
                    return Ok(None);
                }
                let mut planes = Vec::new();
                for channel in 0..numbers {
                    planes.extend(self.photo.plane(layer, channel as i16)?);
                }
                let solid = self.photo.plane(layer, -1)?;
                if planes.iter().chain(&solid).any(|plane| plane.is_cut) {
                    self.lose(path, "the file ends before this layer does");
                }
                let width = place.width();
                let mut cover = vec![1.0; width * place.height()];
                if let Some(solid) = solid {
                    fill(&mut cover, width, |y, row| {
                        for (x, cover) in (place.left..).zip(row) {
                            *cover = solid.at(x, place.top + y as i32).unwrap_or(0.0);
                        }
                    });
                }
                Stuff { place, paint: Paint::Planes(planes), cover }
            }
            What::Fill(object) => {
                let Some(shade) = colour::shade(object, self.photo.stretch(layer, object), self.photo) else {
                    self.lose(path, "its pattern is left out");
                    return Ok(None);
                };
                let mut cover = vec![0.0; area.width() * area.height()];
                fill(&mut cover, area.width(), |y, row| {
                    let y = area.top + y as i32;
                    (area.left..).zip(row).for_each(|(x, cover)| *cover = shade(x, y).1);
                });
                Stuff { place: area, paint: Paint::Shade(shade), cover }
            }
            _ => return Ok(None),
        };
        if let Some(mask) = self.masked(layer, stuff.place)? {
            stuff.cover.iter_mut().zip(mask).for_each(|(cover, mask)| *cover *= mask);
        }
        Ok(Some(stuff))
    }

    /// The layers of a group for themselves.
    fn group(&mut self, group: &Group<'a>, area: Place, path: &str) -> Result<Sheet> {
        let board = group.board.as_ref().and_then(|board| Some((board, board_place(board)?)));
        let place = match &board {
            Some((_, place)) => place.common(area),
            None => self.reach(&group.layers).common(area),
        };
        let place = if place.is_empty() { Place::default() } else { place };
        let mut sheet = Sheet::clear(place, self.photo.hue.numbers())?;
        if let Some(color) = board.and_then(|(board, _)| colour::of_board(board, self.photo)) {
            sheet.rows(|_, _, dot| {
                let numbers = dot.len() - 1;
                dot[..numbers].copy_from_slice(&color[..numbers]);
                dot[numbers] = 1.0;
            });
        }
        let outer = std::mem::take(&mut self.below);
        let done = self.layers(&group.layers, &mut sheet, path);
        self.below = outer;
        done.map(|()| sheet)
    }

    /// Where these layers can have dots.
    fn reach(&self, layers: &[Layer]) -> Place {
        let mut reach = Place { left: i32::MAX, top: i32::MAX, right: i32::MIN, bottom: i32::MIN };
        for layer in layers.iter().filter(|layer| !layer.is_hidden) {
            let place = match &layer.what {
                What::Change(_) => continue,
                What::Group(group) => self.reach(&group.layers),
                What::Fill(_) if layer.place.is_empty() => self.photo.place(),
                _ => layer.place,
            };
            if !place.is_empty() {
                reach = Place {
                    left: reach.left.min(place.left),
                    top: reach.top.min(place.top),
                    right: reach.right.max(place.right),
                    bottom: reach.bottom.max(place.bottom),
                };
            }
        }
        reach
    }

    /// How much of each dot of `area` the masks of a layer let show. Nothing if they let everything show.
    pub fn masked(&self, layer: &Layer, area: Place) -> Result<Option<Vec<f32>>> {
        let has_own_shape = matches!(layer.what, What::Fill(_)) && layer.has_channel(0) && !layer.place.is_empty();
        let mut shown: Option<Vec<f32>> = None;
        let mut hide = |by: Vec<f32>| match &mut shown {
            Some(shown) => shown.iter_mut().zip(by).for_each(|(shown, by)| *shown *= by),
            None => shown = Some(by),
        };
        let mut is_outline_done = has_own_shape;
        let mask = layer.mask.as_ref().filter(|mask| !mask.is_off);
        if let Some(mask) = mask.and_then(|mask| if has_own_shape { mask.painted() } else { Some(*mask) }) {
            is_outline_done |= mask.is_from_outline;
            let plane = self.photo.mask(layer, &mask)?;
            let outside = f32::from(mask.outside) / 255.0;
            let mut by = vec![outside; area.width() * area.height()];
            fill(&mut by, area.width(), |y, row| {
                for (x, by) in (area.left..).zip(row) {
                    *by = plane.as_ref().and_then(|plane| plane.at(x, area.top + y as i32)).unwrap_or(outside);
                }
            });
            if mask.is_inverted {
                by.iter_mut().for_each(|by| *by = 1.0 - *by);
            }
            if mask.feather > 0.0 {
                super::blur::soften(&mut by, area.width(), &super::blur::bell(mask.feather as f32));
            }
            if mask.density < 1.0 {
                by.iter_mut().for_each(|by| *by = 1.0 - (1.0 - *by) * mask.density);
            }
            hide(by);
        }
        if let Some(outline) = layer.outline.as_ref().filter(|outline| !outline.is_off && !is_outline_done) {
            hide(self.photo.inside(outline, area));
        }
        Ok(shown)
    }
}

impl Photo<'_> {
    /// What the gradient of a layer lies over: the place of its dots, or the whole picture if it is not aligned with them.
    pub fn stretch(&self, layer: &Layer, object: &Object) -> Place {
        let whole = self.place();
        if object.object("Grad").is_none() || object.is("Algn") == Some(false) {
            return whole;
        }
        if !layer.place.is_empty() {
            return layer.place;
        }
        let Some(outline) = layer.outline.as_ref().filter(|outline| !outline.is_off) else { return whole };
        let shown = self.inside(outline, whole);
        let is_shown = |shown: &f32| *shown > 0.5 / 255.0;
        let rows: Vec<_> = shown.chunks(whole.width().max(1)).collect();
        let columns = || rows.iter().filter_map(|row| Some((row.iter().position(is_shown)?, row.iter().rposition(is_shown)?)));
        let (Some(left), Some(right)) = (columns().map(|(first, _)| first).min(), columns().map(|(_, last)| last).max()) else {
            return whole;
        };
        let has_dots = |row: &&[f32]| row.iter().any(is_shown);
        let (top, bottom) = (rows.iter().position(has_dots), rows.iter().rposition(has_dots));
        Place {
            left: whole.left + left as i32,
            top: whole.top + top.unwrap_or(0) as i32,
            right: whole.left + right as i32 + 1,
            bottom: whole.top + bottom.unwrap_or(0) as i32 + 1,
        }
    }

    /// How much of each dot lies inside an outline.
    pub fn inside(&self, outline: &Outline, area: Place) -> Vec<f32> {
        let count = area.width() * area.height();
        let mut shown = vec![f32::from(outline.begins_full); count];
        let size = (area.width() as u32, area.height() as u32);
        let (wide, high) = (self.width as f64, self.height as f64);
        let place = Matrix([wide, 0.0, 0.0, high, -f64::from(area.left), -f64::from(area.top)]);
        for (way, path) in outline.shapes() {
            let path = placed(&path, place);
            let by = covered(&path, size);
            for (shown, by) in shown.iter_mut().zip(by) {
                *shown = match way {
                    Way::Add | Way::Along => *shown + by - *shown * by,
                    Way::Either => *shown + by - 2.0 * *shown * by,
                    Way::Subtract => *shown * (1.0 - by),
                    Way::Intersect => *shown * by,
                };
            }
        }
        if outline.is_inverted {
            shown.iter_mut().for_each(|shown| *shown = 1.0 - *shown);
        }
        shown
    }
}

impl Mask {
    /// Whether something was painted into it, beside the outline that Photoshop drew.
    pub fn is_painted(&self) -> bool {
        !self.is_from_outline || self.painted.is_some()
    }

    /// The painted mask alone, where the usual one holds the outline too.
    fn painted(&self) -> Option<Self> {
        if !self.is_from_outline {
            return Some(*self);
        }
        let (place, outside) = self.painted?;
        Some(Self { place, outside, channel: -3, is_from_outline: false, ..*self })
    }
}

/// How much of each dot lies inside a path.
fn covered(path: &[Segment], size: (u32, u32)) -> Vec<f32> {
    let fill = Fill { paint: Tint::Color(Color::Gray(0.0)), rule: FillRule::EvenOdd, overprint: false };
    let shape = Item::Shape(Shape { path: path.to_vec(), fill: Some(fill), stroke: None, mix: Mix::SOLID, name: None });
    let Some(mut canvas) = Canvas::new(Matrix::IDENTITY, size, Space::Cmyk) else { return Vec::new() };
    canvas.draw(&[shape]);
    canvas.solidity()
}

/// Where an artboard lies.
pub fn board_place(board: &Object) -> Option<Place> {
    let place = board.object("artboardRect")?;
    let side = |name| place.number(name).map(|side| side.round() as i32);
    Some(Place { left: side("Left")?, top: side("Top")?, right: side("Rght")?, bottom: side("Btom")? })
}

pub fn placed(path: &[Segment], by: Matrix) -> Vec<Segment> {
    let to = |point: Point| by.apply(point.x, point.y);
    path.iter()
        .map(|segment| match *segment {
            Segment::Move(end) => Segment::Move(to(end)),
            Segment::Line(end) => Segment::Line(to(end)),
            Segment::Curve(first, second, end) => Segment::Curve(to(first), to(second), to(end)),
            Segment::Close => Segment::Close,
        })
        .collect()
}
