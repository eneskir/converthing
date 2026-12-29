//! Opacity masks. CorelDRAW 2019 has no such thing for any object, so what a mask covers becomes a picture whose pixels
//! hold it.

use std::rc::Rc;

use crate::matrix::{Bounds, Matrix};
use crate::pdf::function::Function;
use crate::pdf::limits::Limits;
use crate::raster::{Canvas, Space, pixels_of};
use crate::vector::{Blend, Color, Fill, FillRule, Image, Item, Join, Mix, Paint, Picture, Segment, Shape, Veil};

pub struct Mask {
    pub veil: Rc<Veil>,
    pub transfer: Option<Function>,
}

pub enum Masked {
    /// The mask hides nothing here.
    Same,
    /// The mask hides everything.
    Hidden,
    Picture(Picture),
    /// Text would have to be drawn, and the file does not bring its outlines along.
    Impossible,
}

impl Mask {
    /// Shows what lies in a path, by the non-zero rule.
    pub fn of_area(path: Vec<Segment>) -> Self {
        let fill = Some(Fill { paint: Paint::Color(Color::Gray(0.0)), rule: FillRule::NonZero, overprint: false });
        let items = vec![Item::Shape(Shape { path, fill, stroke: None, mix: Mix::SOLID, name: None })];
        Self { veil: Rc::new(Veil { items, by_light: false, ground: None }), transfer: None }
    }

    /// Whether it shows all of an area, or nothing of it. Neither where it lets only some of it through.
    pub fn is_open(&self, area: Bounds) -> Option<bool> {
        const SIDE: u32 = 64;
        if !(area.left < area.right && area.bottom < area.top) {
            return Some(false);
        }
        if has_open_text(&self.veil.items) {
            return None;
        }
        let values = self.values(pixels_of(area, (SIDE, SIDE)), (SIDE, SIDE))?;
        let first = values[0];
        ([0, 255].contains(&first) && values.iter().all(|value| *value == first)).then_some(first > 0)
    }

    /// `items` as they look through the mask, inside `area`.
    pub fn over(&self, items: &[Item], blend: Blend, area: Bounds, limits: &Limits) -> Masked {
        /// Pixels per point in print quality, 300 per inch.
        const FINE: f64 = 300.0 / 72.0;
        /// A picture with fewer pixels than this per point gets new ones, or the mask would look rough.
        const COARSE: f64 = 100.0 / 72.0;
        const MOST_PIXELS: f64 = (1 << 23) as f64;

        if has_open_text(&self.veil.items) {
            return Masked::Impossible;
        }
        if let [Item::Picture(picture)] = items
            && picture.crop.is_none()
            && let Some(back) = Matrix(picture.matrix).inverse()
        {
            let (width, height) = (picture.image.width, picture.image.height);
            let grid = back.then(Matrix([f64::from(width), 0.0, 0.0, -f64::from(height), 0.0, f64::from(height)]));
            if grid.scale() >= COARSE && limits.take_pixels(f64::from(width) * f64::from(height)) {
                return self.picture(picture, grid, blend);
            }
        }
        let mut area = area;
        if let Some(reach) = reach(items) {
            area = area.common(reach);
        }
        let whole = area;
        // Outside its paint such a mask hides everything.
        if self.veil.ground.is_none() && self.transfer.is_none() {
            let Some(reach) = reach(&self.veil.items) else { return Masked::Hidden };
            area = area.common(reach);
        }
        let (across, down) = (area.right - area.left, area.top - area.bottom);
        if !(across > 0.0 && down > 0.0) {
            return Masked::Hidden;
        }
        let scale = limits.resolution(across, down, FINE);
        let side = |length: f64| (length * scale).ceil().clamp(1.0, MOST_PIXELS) as u32;
        let size = (side(across), side(down));
        let grid = pixels_of(area, size);
        let Some(values) = self.values(grid, size) else { return Masked::Hidden };
        match plain(&values) {
            Some(Masked::Same) if !area.contains(whole) => {}
            Some(plain) => return plain,
            None => {}
        }
        if has_open_text(items) {
            return Masked::Impossible;
        }
        let Some(mut canvas) = Canvas::new(grid, size, Space::of(items)) else { return Masked::Hidden };
        canvas.draw(items);
        canvas.thin(&values);
        canvas.painted(blend).map_or(Masked::Hidden, Masked::Picture)
    }

    /// A picture keeps its own pixels.
    fn picture(&self, picture: &Picture, grid: Matrix, blend: Blend) -> Masked {
        let image = &picture.image;
        let Some(values) = self.values(grid, (image.width, image.height)) else { return Masked::Hidden };
        if let Some(plain) = plain(&values) {
            return plain;
        }
        let solid = |at: usize| image.alpha.as_ref().map_or(255, |alpha| u16::from(alpha[at]));
        let alpha = values.iter().enumerate().map(|(at, value)| ((u16::from(*value) * solid(at) + 127) / 255) as u8).collect();
        let image = Image { width: image.width, height: image.height, pixels: image.pixels.clone(), alpha: Some(alpha) };
        let mut picture = Picture { image: Rc::new(image), matrix: picture.matrix, crop: None, mix: picture.mix, name: None };
        picture.mix.blend = blend;
        Masked::Picture(picture)
    }

    /// How much of each pixel the mask shows. Drawn in strips, as a pixel takes much more room while it is drawn.
    fn values(&self, grid: Matrix, (width, height): (u32, u32)) -> Option<Vec<u8>> {
        const STRIP: u32 = 1 << 22;
        const LEVELS: f32 = 255.0;
        let space = Space::of(&self.veil.items);
        let level = |value: f32| (value.clamp(0.0, 1.0) * LEVELS + 0.5) as u8;
        let transfer = self.transfer.as_ref().map(|transfer| {
            let value = |step: u8| transfer.at(&[f64::from(step) / 255.0]).first().map_or(0.0, |value| *value as f32);
            (0..=255).map(|step| level(value(step))).collect::<Vec<_>>()
        });
        let rows = (STRIP / width).max(1);
        let mut values = Vec::with_capacity(width as usize * height as usize);
        for top in (0..height).step_by(rows as usize) {
            let place = grid.then(Matrix([1.0, 0.0, 0.0, 1.0, 0.0, -f64::from(top)]));
            let mut canvas = Canvas::new(place, (width, rows.min(height - top)), space)?;
            if let Some(ground) = self.veil.ground {
                canvas.fill(ground);
            }
            canvas.draw(&self.veil.items);
            let shown = if self.veil.by_light { canvas.light() } else { canvas.solidity() };
            let shown = shown.into_iter().map(level);
            match &transfer {
                Some(transfer) => values.extend(shown.map(|level| transfer[usize::from(level)])),
                None => values.extend(shown),
            }
        }
        Some(values)
    }
}

/// A mask that shows all or nothing. Rounding leaves the pixels at its edge a little open.
fn plain(values: &[u8]) -> Option<Masked> {
    const SLACK: u8 = 5;
    if values.iter().all(|value| *value >= 255 - SLACK) {
        return Some(Masked::Same);
    }
    values.iter().all(|value| *value == 0).then_some(Masked::Hidden)
}

/// Text whose outlines are not known cannot be drawn.
pub fn has_open_text(items: &[Item]) -> bool {
    items.iter().any(|item| match item {
        Item::Text(line) => line.outline.is_none(),
        Item::Group(items) => has_open_text(items),
        Item::Clip(clip) => has_open_text(&clip.items),
        Item::Shape(_) | Item::Picture(_) => false,
    })
}

/// The box around everything painted, outlines and their tips too.
fn reach(items: &[Item]) -> Option<Bounds> {
    let of_item = |item: &Item| match item {
        Item::Group(items) => reach(items),
        Item::Clip(clip) => Some(reach(&clip.items)?.common(Bounds::of_path(&clip.path)?)),
        Item::Shape(shape) => {
            let outline = shape.stroke.as_ref().map_or(0.0, |stroke| {
                let tip = if stroke.join == Join::Miter { stroke.miter_limit.max(2.0) } else { 2.0 };
                stroke.width / 2.0 * tip
            });
            Some(Bounds::of_path(&shape.path)?.grown(outline))
        }
        Item::Picture(_) | Item::Text(_) => Bounds::of_item(item),
    };
    items.iter().filter_map(of_item).reduce(Bounds::with)
}
