//! Draws items as pixels, for what the other format cannot hold as an object, and for previews. Text whose
//! outlines are not known is left out.

use std::borrow::Cow;
use std::ops::Range;
use std::rc::Rc;

use crate::hands::beside;
use crate::matrix::{Bounds, Matrix};
use crate::photoshop::blend::mix;
use crate::profile::Profile;
use crate::vector::{
    Blend, Cap, Color, FillRule, Gradient, GradientKind, Group, Image, Item, Join, Mix, Paint, Picture, Pixels, Point, Segment,
    Stroke,
};

/// What the numbers of a pixel mean. Mixing happens in the same terms as in the source, so black ink stays black ink.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    Rgb,
    Cmyk,
}

impl Space {
    /// Light as soon as anything is in light, else ink.
    pub fn of(items: &[Item]) -> Self {
        let is_light = |color: &Color| matches!(color, Color::Rgb(_));
        let is_rgb = |item: &Item| match item {
            Item::Group(items) => Self::of(items) == Self::Rgb,
            Item::Clip(clip) => Self::of(&clip.items) == Self::Rgb,
            Item::Shape(shape) => {
                let fill = shape.fill.as_ref().is_some_and(|fill| match &fill.paint {
                    Paint::Color(color) => is_light(color),
                    Paint::Gradient(gradient) => gradient.stops.iter().any(|stop| is_light(&stop.color)),
                });
                fill || shape.stroke.as_ref().is_some_and(|stroke| is_light(&stroke.color))
            }
            Item::Picture(picture) => matches!(picture.image.pixels, Pixels::Rgb(_)),
            Item::Text(line) => is_light(&line.color),
        };
        if items.iter().any(is_rgb) { Self::Rgb } else { Self::Cmyk }
    }

    pub fn parts(self, color: Color) -> [f32; 4] {
        let parts = match (self, color) {
            (Self::Rgb, Color::Rgb([r, g, b])) => [r, g, b, 0.0],
            (Self::Rgb, Color::Gray(light)) => [light, light, light, 0.0],
            (Self::Rgb, Color::Cmyk(ink)) => {
                let [r, g, b] = Profile::coated().seen(&ink.map(|part| part as f32)).map(f64::from);
                [r, g, b, 0.0]
            }
            (Self::Cmyk, Color::Cmyk(parts)) => parts,
            (Self::Cmyk, Color::Gray(light)) => [0.0, 0.0, 0.0, 1.0 - light],
            (Self::Cmyk, Color::Rgb([r, g, b])) => {
                let black = 1.0 - r.max(g).max(b);
                let ink = |light: f64| if black < 1.0 { (1.0 - light - black) / (1.0 - black) } else { 0.0 };
                [ink(r), ink(g), ink(b), black]
            }
        };
        parts.map(|part| part as f32)
    }
}

/// Pixels in rows from the top: four colour parts, each times how solid the pixel is, and how solid it is.
pub struct Canvas {
    /// From the page to the pixels, and back.
    place: Matrix,
    back: Matrix,
    width: usize,
    height: usize,
    space: Space,
    /// Whether pictures drawn larger than they are get their colours from between their pixels.
    is_smooth: bool,
    pixels: Vec<[f32; 5]>,
}

/// Draws a picture of any size in bands from the top, as a large one would not fit into memory at once.
pub fn in_bands(
    place: Matrix,
    (width, height): (u32, u32),
    space: Space,
    draw: &dyn Fn(&mut Canvas),
    mut take: impl FnMut(&Canvas),
) {
    const MOST: u32 = 1 << 21;
    let high = (MOST / width.max(1)).max(16);
    for from in (0..height).step_by(high as usize) {
        let to_band = Matrix([1.0, 0.0, 0.0, 1.0, 0.0, -f64::from(from)]);
        let Some(canvas) = Canvas::new(place.then(to_band), (width, high.min(height - from)), space) else { return };
        let mut canvas = canvas.smooth();
        draw(&mut canvas);
        take(&canvas);
    }
}

/// From the page to a grid of pixels laid over a box.
pub fn pixels_of(area: Bounds, (width, height): (u32, u32)) -> Matrix {
    let (across, down) = (f64::from(width) / (area.right - area.left), f64::from(height) / (area.top - area.bottom));
    Matrix([across, 0.0, 0.0, -down, -area.left * across, area.top * down])
}

/// How much of each pixel in a box a shape covers.
struct Cover {
    left: usize,
    top: usize,
    width: usize,
    values: Vec<f32>,
}

impl Cover {
    fn columns(&self) -> Range<usize> {
        self.left..self.left + self.width
    }

    fn rows(&self) -> Range<usize> {
        self.top..self.top + self.values.len() / self.width
    }

    fn at(&self, column: usize, row: usize) -> f32 {
        let is_inside = self.columns().contains(&column) && self.rows().contains(&row);
        if is_inside { self.values[(row - self.top) * self.width + column - self.left] } else { 0.0 }
    }

    /// Leaves what shows in another shape too.
    fn limit(&mut self, other: &Self) {
        let (left, top, width) = (self.left, self.top, self.width);
        for (index, value) in self.values.iter_mut().enumerate() {
            *value *= other.at(left + index % width, top + index / width);
        }
    }
}

/// Whether the two fill rules show different areas of a path: where it lies on itself and runs the same way round.
pub fn depends_on_rule(path: &[Segment]) -> bool {
    const SIDE: u32 = 128;
    const VISIBLE: f32 = 0.05;
    // One triangle or quadrangle never goes round a place twice.
    let is_simple = |(index, segment): (usize, &Segment)| match segment {
        Segment::Move(_) => index == 0,
        Segment::Line(point) => index < 4 || (index == 4 && path[0] == Segment::Move(*point)),
        Segment::Curve(..) => false,
        Segment::Close => true,
    };
    if path.iter().enumerate().all(is_simple) {
        return false;
    }
    let size = (SIDE, SIDE);
    let Some(canvas) = Bounds::of_path(path).and_then(|area| Canvas::new(pixels_of(area, size), size, Space::Rgb)) else {
        return false;
    };
    let polygons = canvas.polygons(path);
    let [whole, holed] = [FillRule::NonZero, FillRule::EvenOdd].map(|rule| canvas.cover(&polygons, rule).values);
    whole.iter().zip(holed).any(|(whole, holed)| whole - holed > VISIBLE)
}

/// The same area with every part of the path to the left of its outline, so that areas can be joined by the non-zero rule. `None`
/// when parts of it run both ways round where the area shows.
pub fn one_way_round(path: &[Segment]) -> Option<Vec<Segment>> {
    const SIDE: u32 = 128;
    const VISIBLE: f32 = 0.05;
    let area = Bounds::of_path(path)?;
    let size = (SIDE, SIDE);
    let canvas = Canvas::new(pixels_of(area, size), size, Space::Rgb)?;
    // A frame around everything leaves a hole just where the path runs once the other way.
    let runs_only = |frame: [(f64, f64); 4]| {
        let [first, rest @ ..] = frame.map(|(x, y)| Point { x, y });
        let frame = [Segment::Move(first)].into_iter().chain(rest.map(Segment::Line)).chain([Segment::Close]);
        let both: Vec<_> = path.iter().copied().chain(frame).collect();
        canvas.cover(&canvas.polygons(&both), FillRule::NonZero).values.iter().all(|value| *value > 1.0 - VISIBLE)
    };
    let around = area.grown((area.right - area.left).max(area.top - area.bottom));
    let Bounds { left, bottom, right, top } = around;
    if runs_only([(left, bottom), (right, bottom), (right, top), (left, top)]) {
        Some(path.to_vec())
    } else if runs_only([(left, bottom), (left, top), (right, top), (right, bottom)]) {
        Some(turned_round(path))
    } else {
        // Parts that lie apart may each run their own way.
        const MOST_PARTS: usize = 64;
        let parts: Vec<_> = path.chunk_by(|_, next| !matches!(next, Segment::Move(_))).collect();
        if !(2..=MOST_PARTS).contains(&parts.len()) {
            return None;
        }
        // Parts that share a place belong together: the area they cover, and their path.
        let mut heaps: Vec<(Vec<f32>, Vec<Segment>)> = Vec::new();
        for part in parts {
            let cover = canvas.cover(&canvas.polygons(part), FillRule::NonZero);
            let mut covered = vec![0.0_f32; canvas.width * canvas.height];
            for (row, values) in cover.values.chunks_exact(cover.width).enumerate() {
                covered[(cover.top + row) * canvas.width + cover.left..][..cover.width].copy_from_slice(values);
            }
            let mut whole = part.to_vec();
            let share =
                |first: &[f32], second: &[f32]| first.iter().zip(second).any(|(first, second)| first + second > 1.0 + VISIBLE);
            while let Some(at) = heaps.iter().position(|(other, _)| share(other, &covered)) {
                let (other, others) = heaps.swap_remove(at);
                covered.iter_mut().zip(other).for_each(|(value, other)| *value = value.max(other));
                whole.extend(others);
            }
            heaps.push((covered, whole));
        }
        if heaps.len() < 2 {
            return None;
        }
        let turned: Option<Vec<_>> = heaps.iter().map(|(_, path)| one_way_round(path)).collect();
        Some(turned?.concat())
    }
}

/// Every part of the path the other way round, and closed.
fn turned_round(path: &[Segment]) -> Vec<Segment> {
    let mut out = Vec::with_capacity(path.len());
    let mut back = Vec::new();
    let (mut start, mut at) = (None, None);
    for segment in path.iter().chain([&Segment::Close]) {
        match *segment {
            Segment::Line(point) => {
                back.extend(at.map(Segment::Line));
                at = Some(point);
            }
            Segment::Curve(first, second, point) => {
                back.extend(at.map(|at| Segment::Curve(second, first, at)));
                at = Some(point);
            }
            Segment::Move(_) | Segment::Close => {
                if !back.is_empty() {
                    out.extend(at.map(Segment::Move));
                    out.extend(back.drain(..).rev());
                    out.push(Segment::Close);
                }
                // What follows a closed part without a move goes on from its start.
                if let Segment::Move(point) = *segment {
                    start = Some(point);
                }
                at = start;
            }
        }
    }
    out
}

impl Canvas {
    /// `place` goes from the page to the pixels. `None` when it flattens the page.
    pub fn new(place: Matrix, (width, height): (u32, u32), space: Space) -> Option<Self> {
        let (width, height) = (width as usize, height as usize);
        Some(Self {
            place,
            back: place.inverse()?,
            width,
            height,
            space,
            is_smooth: false,
            pixels: vec![[0.0; 5]; width * height],
        })
    }

    /// Draws photos that are larger than their pixels without steps.
    pub fn smooth(self) -> Self {
        Self { is_smooth: true, ..self }
    }

    /// One colour under everything.
    pub fn fill(&mut self, color: Color) {
        let [a, b, c, d] = self.space.parts(color);
        self.pixels.fill([a, b, c, d, 1.0]);
    }

    pub fn draw(&mut self, items: &[Item]) {
        self.items(items, None);
    }

    /// The box that holds all paint, as a picture. `None` when nothing is painted.
    pub fn painted(&self, blend: Blend) -> Option<Picture> {
        let is_painted = |at: usize| self.pixels[at][4] > 0.5 / 255.0;
        let rows: Vec<_> = (0..self.height).filter(|row| (0..self.width).any(|x| is_painted(row * self.width + x))).collect();
        let columns: Vec<_> = (0..self.width).filter(|x| (0..self.height).any(|row| is_painted(row * self.width + x))).collect();
        let (left, top) = (*columns.first()?, *rows.first()?);
        let (width, height) = (columns.last()? + 1 - left, rows.last()? + 1 - top);
        let [w, h, l, b] = [width, height, left, top + height].map(|side| side as f64);
        let matrix = Matrix([w, 0.0, 0.0, -h, l, b]).then(self.back);
        let image = Rc::new(self.image(left, top, width, height));
        Some(Picture { image, matrix: matrix.0, crop: None, mix: Mix { opacity: 1.0, blend }, name: None })
    }

    /// The whole of it, whose sizes are those of the pixels.
    pub fn whole(&self) -> Image {
        self.image(0, 0, self.width, self.height)
    }

    fn image(&self, left: usize, top: usize, width: usize, height: usize) -> Image {
        let level = |part: f32| (part * 255.0 + 0.5) as u8;
        let channels = if self.space == Space::Rgb { 3 } else { 4 };
        let mut colors = Vec::with_capacity(width * height * channels);
        let mut alpha = Vec::with_capacity(width * height);
        for pixel in (top..top + height).flat_map(|row| &self.pixels[row * self.width + left..][..width]) {
            let solid = pixel[4];
            colors.extend(pixel[..channels].iter().map(|part| if solid > 0.0 { level(part / solid) } else { 0 }));
            alpha.push(level(solid));
        }
        spread(&mut colors, &alpha, width, channels);
        let pixels = if self.space == Space::Rgb { Pixels::Rgb(colors) } else { Pixels::Cmyk(colors) };
        let alpha = alpha.iter().any(|level| *level < 255).then_some(alpha);
        Image { width: width as u32, height: height as u32, pixels, alpha }
    }

    /// Four parts of each pixel, times how solid it is, and how solid it is.
    pub fn dots(&self) -> &[[f32; 5]] {
        &self.pixels
    }

    /// For each pixel, how solid it is.
    pub fn solidity(&self) -> Vec<f32> {
        self.pixels.iter().map(|pixel| pixel[4]).collect()
    }

    /// For each pixel, how light it is; what is not painted counts as black.
    pub fn light(&self) -> Vec<f32> {
        let light = |pixel: &[f32; 5]| match self.space {
            Space::Rgb => 0.3 * pixel[0] + 0.59 * pixel[1] + 0.11 * pixel[2],
            Space::Cmyk => (pixel[4] - 0.3 * pixel[0] - 0.59 * pixel[1] - 0.11 * pixel[2] - pixel[3]).max(0.0),
        };
        self.pixels.iter().map(light).collect()
    }

    /// Thins each pixel.
    pub fn thin(&mut self, by: &[u8]) {
        for (pixel, by) in self.pixels.iter_mut().zip(by) {
            pixel.iter_mut().for_each(|part| *part *= f32::from(*by) / 255.0);
        }
    }

    /// How many places across a pixel are looked at in a cell; the cell should have that many times the pixels.
    pub const FINER: usize = 3;

    /// How many copies of a cell lie on each other at most, across and up.
    pub fn copies(size: (f64, f64), step: (f64, f64)) -> (usize, usize) {
        /// So that rounding makes no second copy.
        const SLACK: f64 = 1e-6;
        let count = |size: f64, step: f64| (size / step - SLACK).ceil().max(1.0) as usize;
        (count(size.0, step.0), count(size.1, step.1))
    }

    /// Fills an empty canvas with copies of a cell. `to_cell` goes from the page to the cell's units, in which `size` is how large
    /// the cell is and `step` how far apart the copies are.
    pub fn tile(&mut self, cell: &Self, to_cell: Matrix, size: (f64, f64), step: (f64, f64)) {
        let to_cell = self.back.then(to_cell);
        let copies = Self::copies(size, step);
        for (at, pixel) in self.pixels.iter_mut().enumerate() {
            for part in 0..Self::FINER * Self::FINER {
                let shift = |part: usize| (part as f64 + 0.5) / Self::FINER as f64;
                let place = to_cell.apply(
                    (at % self.width) as f64 + shift(part % Self::FINER),
                    (at / self.width) as f64 + shift(part / Self::FINER),
                );
                let (x, y) = (place.x.rem_euclid(step.0), place.y.rem_euclid(step.1));
                let mut seen = [0.0; 5];
                // The copies before this one may reach here too, and lie under it.
                for back in (0..copies.0 * copies.1).rev() {
                    let (x, y) = (x + (back % copies.0) as f64 * step.0, y + (back / copies.0) as f64 * step.1);
                    let (x, y) = (x / size.0, y / size.1);
                    if x < 1.0 && y < 1.0 {
                        let (column, row) = ((x * cell.width as f64) as usize, ((1.0 - y) * cell.height as f64) as usize);
                        let found = cell.pixels[row.min(cell.height - 1) * cell.width + column];
                        (0..5).for_each(|index| seen[index] = found[index] + seen[index] * (1.0 - found[4]));
                    }
                }
                (0..5).for_each(|index| pixel[index] += seen[index] / (Self::FINER * Self::FINER) as f32);
            }
        }
    }

    fn items(&mut self, items: &[Item], clip: Option<&Cover>) {
        for item in items {
            match item {
                Item::Group(group) if group.is_one() => self.one(group, clip),
                Item::Group(items) => self.items(items, clip),
                Item::Clip(inner) => {
                    let mut cover = self.cover(&self.polygons(&inner.path), inner.rule);
                    if let Some(clip) = clip {
                        cover.limit(clip);
                    }
                    self.items(&inner.items, Some(&cover));
                }
                Item::Shape(shape) => {
                    let polygons = self.polygons(&shape.path);
                    if let Some(fill) = &shape.fill {
                        let cover = self.cover(&polygons, fill.rule);
                        match &fill.paint {
                            Paint::Color(color) => {
                                let parts = self.space.parts(*color);
                                self.paint(&cover, clip, shape.mix, |_| (parts, 1.0));
                            }
                            Paint::Gradient(gradient) => {
                                if let Some(shade) = Shade::new(gradient, self.space, self.back) {
                                    self.paint(&cover, clip, shape.mix, |point| (shade.at(point), 1.0));
                                }
                            }
                        }
                    }
                    if let Some(stroke) = &shape.stroke {
                        let outline = outline(&polylines(&shape.path, |curve| self.steps(curve)), stroke, self.back.scale());
                        let outline =
                            outline.into_iter().map(|part| part.into_iter().map(|p| self.place(p)).collect()).collect::<Vec<_>>();
                        let cover = self.cover(&outline, FillRule::NonZero);
                        let parts = self.space.parts(stroke.color);
                        self.paint(&cover, clip, shape.mix, |_| (parts, 1.0));
                    }
                }
                Item::Picture(picture) => self.picture(picture, clip),
                Item::Text(line) => {
                    let Some(path) = &line.outline else { continue };
                    let cover = self.cover(&self.polygons(path), FillRule::NonZero);
                    let parts = self.space.parts(line.color);
                    self.paint(&cover, clip, line.mix, |_| (parts, 1.0));
                }
            }
        }
    }

    /// A group that is painted by itself first.
    fn one(&mut self, group: &Group, clip: Option<&Cover>) {
        let empty = |space| Self { pixels: vec![[0.0; 5]; self.pixels.len()], space, ..*self };
        let mut own = empty(self.space);
        own.items(group, None);
        if let Some(veil) = &group.veil {
            let mut shade = empty(Space::of(&veil.items));
            if let Some(ground) = veil.ground {
                shade.fill(ground);
            }
            shade.items(&veil.items, None);
            let shown = if veil.by_light { shade.light() } else { shade.solidity() };
            for (pixel, shown) in own.pixels.iter_mut().zip(shown) {
                pixel.iter_mut().for_each(|part| *part *= shown.clamp(0.0, 1.0));
            }
        }
        let (width, dots) = (self.width, own.pixels);
        let all = Cover { left: 0, top: 0, width, values: vec![1.0; width * self.height] };
        self.paint(&all, clip, group.mix, |point| {
            let dot = dots[point.y as usize * width + point.x as usize];
            let solid = dot[4];
            let part = |at: usize| if solid > 0.0 { dot[at] / solid } else { 0.0 };
            (std::array::from_fn(part), solid)
        });
    }

    fn picture(&mut self, picture: &Picture, clip: Option<&Cover>) {
        let matrix = Matrix(picture.matrix);
        let Some(back) = matrix.inverse() else { return };
        let whole = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].map(|(x, y)| matrix.apply(x, y));
        let path = [Segment::Move(whole[0]), Segment::Line(whole[1]), Segment::Line(whole[2]), Segment::Line(whole[3])];
        let mut cover = self.cover(&self.polygons(&path), FillRule::NonZero);
        if let Some(crop) = &picture.crop {
            cover.limit(&self.cover(&self.polygons(crop), FillRule::EvenOdd));
        }
        let image = Rc::clone(&picture.image);
        let (width, height) = (f64::from(image.width), f64::from(image.height));
        // A picture drawn smaller than it is: several places in each pixel, so fine lines do not vanish.
        const MOST: f64 = 8.0;
        let back = self.back.then(back);
        let [a, b, c, d, ..] = back.0;
        let finest = (a.hypot(c) * width).max(b.hypot(d) * height);
        let samples = finest.ceil().clamp(1.0, MOST) as u32;
        let space = self.space;
        // Small ones are more often signs than photos, and signs keep their edges.
        const LEAST: f64 = 64.0;
        let is_smooth = self.is_smooth && (0.2..0.999).contains(&finest) && width.min(height) >= LEAST;
        self.paint(&cover, clip, picture.mix, |point| {
            let mut sum = [0.0_f32; 5];
            let level = |byte: u8| f64::from(byte) / 255.0;
            if is_smooth {
                let place = back.apply(point.x, point.y);
                let (x, y) = (place.x * width - 0.5, (1.0 - place.y) * height - 0.5);
                for index in 0..4 {
                    let (right, down) = (f64::from(index % 2), f64::from(index / 2));
                    let share = |at: f64, next: f64| if next > 0.0 { at - at.floor() } else { 1.0 - (at - at.floor()) };
                    let part = (share(x, right) * share(y, down)) as f32;
                    let column = (x.floor() + right).clamp(0.0, width - 1.0) as usize;
                    let row = (y.floor() + down).clamp(0.0, height - 1.0) as usize;
                    let at = row * image.width as usize + column;
                    let color = match &image.pixels {
                        Pixels::Rgb(rgb) => Color::Rgb(std::array::from_fn(|i| level(rgb[at * 3 + i]))),
                        Pixels::Cmyk(cmyk) => Color::Cmyk(std::array::from_fn(|i| level(cmyk[at * 4 + i]))),
                    };
                    let solid = part * image.alpha.as_ref().map_or(1.0, |alpha| level(alpha[at]) as f32);
                    let parts = space.parts(color);
                    (0..4).for_each(|i| sum[i] += parts[i] * solid);
                    sum[4] += solid;
                }
                let solid = sum[4];
                return (if solid > 0.0 { std::array::from_fn(|i| sum[i] / solid) } else { [0.0; 4] }, solid);
            }
            for index in 0..samples * samples {
                let shift = |part: u32| (f64::from(part) + 0.5) / f64::from(samples) - 0.5;
                let place = back.apply(point.x + shift(index % samples), point.y + shift(index / samples));
                let column = (place.x * width).clamp(0.0, width - 1.0) as usize;
                let row = ((1.0 - place.y) * height).clamp(0.0, height - 1.0) as usize;
                let at = row * image.width as usize + column;
                let color = match &image.pixels {
                    Pixels::Rgb(rgb) => Color::Rgb(std::array::from_fn(|i| level(rgb[at * 3 + i]))),
                    Pixels::Cmyk(cmyk) => Color::Cmyk(std::array::from_fn(|i| level(cmyk[at * 4 + i]))),
                };
                let solid = image.alpha.as_ref().map_or(1.0, |alpha| level(alpha[at]) as f32);
                let parts = space.parts(color);
                (0..4).for_each(|i| sum[i] += parts[i] * solid);
                sum[4] += solid;
            }
            let solid = sum[4];
            let parts = if solid > 0.0 { std::array::from_fn(|i| sum[i] / solid) } else { [0.0; 4] };
            (parts, solid / (samples * samples) as f32)
        });
    }

    /// Mixes a colour into every covered pixel. `color` gives the colour at a place among the pixels, and how solid it is.
    fn paint(&mut self, cover: &Cover, clip: Option<&Cover>, mix: Mix, color: impl Fn(Point) -> ([f32; 4], f32)) {
        let is_ink = self.space == Space::Cmyk;
        let mut pixels = std::mem::take(&mut self.pixels);
        self.each(cover, clip, |at, part, point| {
            let (parts, solid) = color(point);
            let solid = solid * part * mix.opacity as f32;
            let under = &mut pixels[at];
            let ground = under[4];
            let parts = if ground > 0.0 { whole_blend(mix.blend, under, parts, is_ink).unwrap_or(parts) } else { parts };
            for (index, part) in parts.into_iter().enumerate() {
                let mixed = if ground > 0.0 && mix.blend != Blend::Normal {
                    let below = (under[index] / ground).min(1.0);
                    let blended =
                        if is_ink { 1.0 - blend(mix.blend, 1.0 - below, 1.0 - part) } else { blend(mix.blend, below, part) };
                    part + (blended - part) * ground
                } else {
                    part
                };
                under[index] += (mixed - under[index]) * solid;
            }
            under[4] += (1.0 - ground) * solid;
        });
        self.pixels = pixels;
    }

    /// Calls back with each covered pixel: its number, how much of it shows, and its middle.
    fn each(&self, cover: &Cover, clip: Option<&Cover>, mut pixel: impl FnMut(usize, f32, Point)) {
        let common = |a: Range<usize>, b: Range<usize>| a.start.max(b.start)..a.end.min(b.end);
        let (mut columns, mut rows) = (cover.columns(), cover.rows());
        if let Some(clip) = clip {
            (columns, rows) = (common(columns, clip.columns()), common(rows, clip.rows()));
        }
        for row in rows {
            for column in columns.clone() {
                let part = cover.at(column, row) * clip.map_or(1.0, |clip| clip.at(column, row));
                if part > 0.0 {
                    pixel(row * self.width + column, part, Point { x: column as f64 + 0.5, y: row as f64 + 0.5 });
                }
            }
        }
    }

    fn place(&self, point: Point) -> Point {
        self.place.apply(point.x, point.y)
    }

    fn steps(&self, curve: [Point; 4]) -> u32 {
        let [from, first, second, end] = curve.map(|point| self.place(point));
        let length = |a: Point, b: Point| (b.x - a.x).hypot(b.y - a.y);
        let length = length(from, first) + length(first, second) + length(second, end);
        length.sqrt().ceil().clamp(2.0, 100.0) as u32
    }

    fn polygons(&self, path: &[Segment]) -> Vec<Vec<Point>> {
        let lines = polylines(path, |curve| self.steps(curve));
        lines.into_iter().map(|line| line.points.into_iter().map(|point| self.place(point)).collect()).collect()
    }

    /// Exact across, in eighths of a pixel down.
    fn cover(&self, polygons: &[Vec<Point>], rule: FillRule) -> Cover {
        const LINES: usize = 8;
        let nothing = Cover { left: 0, top: 0, width: 1, values: Vec::new() };
        let polygons = within_reach(polygons);
        let Some(bounds) = Bounds::around(polygons.iter().flatten().copied()) else { return nothing };
        let within = |value: f64, most: usize| value.clamp(0.0, most as f64);
        let (left, right) = (within(bounds.left.floor(), self.width) as usize, within(bounds.right.ceil(), self.width) as usize);
        // Upside down here: `bottom` is the smallest y.
        let (top, end) = (within(bounds.bottom.floor(), self.height) as usize, within(bounds.top.ceil(), self.height) as usize);
        if left >= right || top >= end {
            return nothing;
        }
        let width = right - left;
        let mut values = vec![0.0_f32; width * (end - top)];

        // For each line of eighths, where the sides cross it and in which direction.
        let mut crossings: Vec<Vec<(f64, i32)>> = vec![Vec::new(); (end - top) * LINES];
        for polygon in polygons.iter() {
            let next = polygon.iter().cycle().skip(1);
            for (a, b) in polygon.iter().zip(next) {
                let (low, high, turn) = if a.y < b.y { (a, b, 1) } else { (b, a, -1) };
                let line_after =
                    |y: f64| ((y - top as f64) * LINES as f64 - 0.5).ceil().clamp(0.0, crossings.len() as f64) as usize;
                let lines = line_after(low.y)..line_after(high.y);
                let slope = (high.x - low.x) / (high.y - low.y);
                let first = lines.start;
                for (line, crossing) in (first..).zip(&mut crossings[lines]) {
                    let y = top as f64 + (line as f64 + 0.5) / LINES as f64;
                    crossing.push((low.x + (y - low.y) * slope, turn));
                }
            }
        }
        for (line, crossing) in crossings.iter_mut().enumerate() {
            crossing.sort_by(|a, b| a.0.total_cmp(&b.0));
            let row = &mut values[line / LINES * width..][..width];
            let mut winding = 0;
            for pair in crossing.windows(2) {
                winding += pair[0].1;
                let is_inside = if rule == FillRule::NonZero { winding != 0 } else { winding % 2 != 0 };
                if is_inside {
                    let limit = |x: f64| (x - left as f64).clamp(0.0, width as f64);
                    span(row, limit(pair[0].0), limit(pair[1].0), 1.0 / LINES as f32);
                }
            }
        }
        values.iter_mut().for_each(|value| *value = value.min(1.0));
        Cover { left, top, width, values }
    }
}

/// Damaged files put points where numbers end. Such a point moves near enough to reckon with, or goes.
fn within_reach(polygons: &[Vec<Point>]) -> Cow<'_, [Vec<Point>]> {
    const FAR: f64 = 1e9;
    if polygons.iter().flatten().all(|point| point.x.abs() <= FAR && point.y.abs() <= FAR) {
        return polygons.into();
    }
    let near = |point: &Point| {
        let is_number = !point.x.is_nan() && !point.y.is_nan();
        is_number.then(|| Point { x: point.x.clamp(-FAR, FAR), y: point.y.clamp(-FAR, FAR) })
    };
    polygons.iter().map(|polygon| polygon.iter().filter_map(near).collect()).collect()
}

/// Adds a stretch of a line, with the parts of the pixels at its ends.
fn span(row: &mut [f32], from: f64, to: f64, weight: f32) {
    let (first, last) = (from as usize, to as usize);
    if first == last {
        if let Some(pixel) = row.get_mut(first) {
            *pixel += (to - from) as f32 * weight;
        }
        return;
    }
    row[first] += (first as f64 + 1.0 - from) as f32 * weight;
    row[first + 1..last].iter_mut().for_each(|pixel| *pixel += weight);
    if let Some(pixel) = row.get_mut(last) {
        *pixel += (to - last as f64) as f32 * weight;
    }
}

/// Gives the clear pixels beside the paint its colour. Programs mix neighbours when they scale a picture, and the colour of
/// clear pixels would show there as a dark seam.
pub(crate) fn spread(colors: &mut [u8], alpha: &[u8], width: usize, channels: usize) {
    const REACH: usize = 2;
    let height = alpha.len() / width;
    let mut has_color: Vec<_> = alpha.iter().map(|level| *level > 0).collect();
    for _ in 0..REACH {
        let is_painted = beside(height, |row| has_color[row * width..][..width].contains(&true));
        let found = beside(height, |y| {
            let rows = y.saturating_sub(1)..(y + 2).min(height);
            if !is_painted[rows.clone()].contains(&true) {
                return Vec::new();
            }
            let near = |x: usize| {
                let columns = x.saturating_sub(1)..(x + 2).min(width);
                let mut around = rows.clone().flat_map(|row| columns.clone().map(move |column| row * width + column));
                around.find(|other| has_color[*other])
            };
            let clear = (0..width).filter(|x| !has_color[y * width + x]);
            clear.filter_map(|x| Some((y * width + x, near(x)?))).collect()
        });
        for (at, other) in found.into_iter().flatten() {
            colors.copy_within(other * channels..(other + 1) * channels, at * channels);
            has_color[at] = true;
        }
    }
}

/// The colour above, mixed by one of the four modes that work on whole colours as far as something solid lies below.
fn whole_blend(mode: Blend, under: &[f32; 5], above: [f32; 4], is_ink: bool) -> Option<[f32; 4]> {
    use crate::document::Blend as Own;
    let mode = match mode {
        Blend::Hue => Own::Hue,
        Blend::Saturation => Own::Saturation,
        Blend::Color => Own::Color,
        Blend::Luminosity => Own::Luminosity,
        _ => return None,
    };
    let ground = under[4];
    let turned = |dot: [f32; 4]| if is_ink { dot.map(|part| 1.0 - part) } else { dot };
    let below = turned([0, 1, 2, 3].map(|index| (under[index] / ground).min(1.0)));
    let numbers = if is_ink { 4 } else { 3 };
    let mut mixed = [0.0; 4];
    mix(mode, &below[..numbers], &turned(above)[..numbers], &mut mixed[..numbers]);
    let mixed = turned(mixed);
    Some(std::array::from_fn(|index| above[index] + (mixed[index] - above[index]) * ground))
}

/// How two levels of light mix. The four modes that work on whole colours are done before, and count as Normal here.
fn blend(mode: Blend, below: f32, above: f32) -> f32 {
    let hard = |below: f32, above: f32| {
        if above <= 0.5 { 2.0 * below * above } else { 1.0 - 2.0 * (1.0 - below) * (1.0 - above) }
    };
    match mode {
        Blend::Normal | Blend::Hue | Blend::Saturation | Blend::Color | Blend::Luminosity => above,
        Blend::Multiply => below * above,
        Blend::Screen => below + above - below * above,
        Blend::Overlay => hard(above, below),
        Blend::HardLight => hard(below, above),
        Blend::Darken => below.min(above),
        Blend::Lighten => below.max(above),
        Blend::ColorDodge if below == 0.0 => 0.0,
        Blend::ColorDodge => {
            if above >= 1.0 {
                1.0
            } else {
                (below / (1.0 - above)).min(1.0)
            }
        }
        Blend::ColorBurn if below >= 1.0 => 1.0,
        Blend::ColorBurn => {
            if above <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - below) / above).min(1.0)
            }
        }
        Blend::SoftLight if above <= 0.5 => below - (1.0 - 2.0 * above) * below * (1.0 - below),
        Blend::SoftLight => {
            let curve = if below <= 0.25 { ((16.0 * below - 12.0) * below + 4.0) * below } else { below.sqrt() };
            below + (2.0 * above - 1.0) * (curve - below)
        }
        Blend::Difference => (below - above).abs(),
        Blend::Exclusion => below + above - 2.0 * below * above,
    }
}

/// A gradient ready to be asked for its colour.
struct Shade {
    kind: GradientKind,
    focus: (f64, f64),
    /// From the pixels to the gradient: x is the place along a linear one, the distance from the origin that in a round one.
    back: Matrix,
    stops: Vec<(f32, [f32; 4])>,
}

impl Shade {
    fn new(gradient: &Gradient, space: Space, to_page: Matrix) -> Option<Self> {
        let Gradient { kind, start, end, across, focus, stops } = gradient;
        let matrix = Matrix([end.x - start.x, end.y - start.y, across.x, across.y, start.x, start.y]);
        let stops = stops.iter().map(|stop| (stop.at as f32, space.parts(stop.color))).collect();
        Some(Self { kind: *kind, focus: focus.unwrap_or_default(), back: to_page.then(matrix.inverse()?), stops })
    }

    fn at(&self, point: Point) -> [f32; 4] {
        let place = self.back.apply(point.x, point.y);
        let place = match self.kind {
            GradientKind::Linear => place.x,
            // How large the circle is that the place lies on, of all that grow out of the focus into the last one.
            GradientKind::Round => {
                let (fx, fy) = self.focus;
                let (x, y) = (place.x - fx, place.y - fy);
                let (along, room) = (x * fx + y * fy, 1.0 - fx * fx - fy * fy);
                (along + (along * along + room * (x * x + y * y)).sqrt()) / room
            }
        } as f32;
        let after = self.stops.partition_point(|(at, _)| *at <= place);
        let (Some(before), Some(next)) = (self.stops[..after].last(), self.stops.get(after)) else {
            return self.stops[after.min(self.stops.len() - 1)].1;
        };
        let part = (place - before.0) / (next.0 - before.0);
        std::array::from_fn(|index| before.1[index] + (next.1[index] - before.1[index]) * part)
    }
}

/// One part of a path as straight lines.
pub struct Polyline {
    pub points: Vec<Point>,
    pub is_closed: bool,
}

/// `steps` says into how many lines a curve falls.
pub fn polylines(path: &[Segment], steps: impl Fn([Point; 4]) -> u32) -> Vec<Polyline> {
    let mut lines: Vec<Polyline> = Vec::new();
    for segment in path {
        // After a closed part the next one starts at the same place.
        let is_new = lines.last().is_none_or(|line| line.is_closed);
        if is_new && !matches!(segment, Segment::Move(_) | Segment::Close) {
            let start = lines.last().map_or(Point { x: 0.0, y: 0.0 }, |line| line.points[0]);
            lines.push(Polyline { points: vec![start], is_closed: false });
        }
        let Some(line) = lines.last_mut().filter(|_| !matches!(segment, Segment::Move(_))) else {
            if let Segment::Move(point) = segment {
                lines.push(Polyline { points: vec![*point], is_closed: false });
            }
            continue;
        };
        match *segment {
            Segment::Move(_) => {}
            Segment::Line(point) => line.points.push(point),
            Segment::Curve(first, second, end) => {
                let from = line.points[line.points.len() - 1];
                let count = steps([from, first, second, end]);
                for step in 1..=count {
                    let t = f64::from(step) / f64::from(count);
                    let u = 1.0 - t;
                    let mix = |a: f64, b: f64, c: f64, d: f64| {
                        u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d
                    };
                    line.points
                        .push(Point { x: mix(from.x, first.x, second.x, end.x), y: mix(from.y, first.y, second.y, end.y) });
                }
            }
            Segment::Close => line.is_closed = true,
        }
    }
    lines
}

/// The area of a stroke as a path to be filled by the non-zero rule.
pub fn outline_path(path: &[Segment], stroke: &Stroke) -> Vec<Segment> {
    /// Steps as fine as pixels in print quality.
    const LEAST: f64 = 72.0 / 300.0;
    let steps = |[from, first, second, end]: [Point; 4]| {
        let length = |a: Point, b: Point| (b.x - a.x).hypot(b.y - a.y);
        let length = length(from, first) + length(first, second) + length(second, end);
        (length / LEAST).sqrt().ceil().clamp(2.0, 200.0) as u32
    };
    let closed = |piece: Vec<Point>| {
        let mut points = piece.into_iter();
        let first = points.next().map(Segment::Move);
        first.into_iter().chain(points.map(Segment::Line)).chain([Segment::Close]).collect::<Vec<_>>()
    };
    outline(&polylines(path, steps), stroke, LEAST).into_iter().flat_map(closed).collect()
}

/// The area of a stroke, as pieces that all turn the same way round. A line thinner than `least` is drawn that wide.
fn outline(lines: &[Polyline], stroke: &Stroke, least: f64) -> Vec<Vec<Point>> {
    let half = stroke.width.max(least) / 2.0;
    // Dashes too short to be seen make a whole line.
    let dashes = if stroke.dashes.iter().sum::<f64>() < least / 2.0 { &[] } else { &stroke.dashes[..] };
    let mut pieces = Vec::new();
    for line in lines {
        let mut points = line.points.clone();
        if line.is_closed {
            points.push(points[0]);
        }
        points.dedup();
        if points.len() == 1 && stroke.cap != Cap::Butt {
            // A dot.
            points.push(Point { x: points[0].x + least / 100.0, y: points[0].y });
        }
        let is_whole = line.is_closed && dashes.is_empty();
        for dash in dashed(&points, dashes, stroke.dash_start) {
            stroke_line(&dash, is_whole, half, least, stroke, &mut pieces);
        }
    }
    pieces
}

/// The painted stretches of a line. Lengths alternate between painted and left out; the line begins so far into them.
fn dashed(points: &[Point], dashes: &[f64], start: f64) -> Vec<Vec<Point>> {
    /// More than any drawing shows; it stops a dash of almost no length from running on.
    const MOST: usize = 100_000;
    let whole: f64 = dashes.iter().sum();
    if dashes.is_empty() || whole <= 0.0 || !whole.is_finite() {
        return vec![points.to_vec()];
    }
    let mut out: Vec<Vec<Point>> = Vec::new();
    let mut lengths = dashes.iter().copied().cycle();
    let mut left = lengths.next().unwrap_or(whole);
    let mut paints = true;
    let mut start = if start > 0.0 { start % (2.0 * whole) } else { 0.0 };
    while start >= left {
        start -= left;
        paints = !paints;
        left = lengths.next().unwrap_or(whole);
    }
    left -= start;
    let mut open = points.first().map(|point| vec![*point]).unwrap_or_default();
    for pair in points.windows(2) {
        let (mut from, to) = (pair[0], pair[1]);
        loop {
            let length = (to.x - from.x).hypot(to.y - from.y);
            if length <= left || out.len() > MOST {
                left -= length;
                open.push(to);
                break;
            }
            let part = left / length;
            from = Point { x: from.x + (to.x - from.x) * part, y: from.y + (to.y - from.y) * part };
            open.push(from);
            let done = std::mem::replace(&mut open, vec![from]);
            if paints {
                out.push(done);
            }
            paints = !paints;
            left = lengths.next().unwrap_or(whole);
        }
    }
    if paints && open.len() > 1 {
        out.push(open);
    }
    out
}

fn stroke_line(points: &[Point], is_closed: bool, half: f64, least: f64, stroke: &Stroke, pieces: &mut Vec<Vec<Point>>) {
    let at = |point: Point, x: f64, y: f64| Point { x: point.x + x * half, y: point.y + y * half };
    let circle = |middle: Point| {
        // Sides that stay within a tenth of a pixel of the circle.
        let sides = (std::f64::consts::PI * (half / least * 5.0).sqrt()).clamp(12.0, 200.0) as u32;
        let corner = |side: u32| (f64::from(side) / f64::from(sides) * std::f64::consts::TAU).sin_cos();
        (0..sides).map(corner).map(|(sine, cosine)| at(middle, cosine, sine)).collect::<Vec<_>>()
    };
    let directions: Vec<_> = points
        .windows(2)
        .map(|pair| {
            let (x, y) = (pair[1].x - pair[0].x, pair[1].y - pair[0].y);
            let length = x.hypot(y);
            (x / length, y / length)
        })
        .collect();
    // Stretches without a sharp corner are one piece: its right side forth and its left side back.
    let mut corners = Vec::new();
    let (mut right, mut left) = (Vec::new(), Vec::new());
    for (index, (x, y)) in directions.iter().enumerate() {
        if right.is_empty() {
            right.push(at(points[index], *y, -x));
            left.push(at(points[index], -y, *x));
        }
        let end = points[index + 1];
        if let Some((next_x, next_y)) = directions.get(index + 1) {
            const SMOOTH: f64 = 0.97;
            let along = x * next_x + y * next_y;
            let bend = half * (x * next_y - y * next_x).abs() / (1.0 + along);
            let shortest = |a: Point, b: Point| (b.x - a.x).hypot(b.y - a.y);
            // Neighbouring bends must not meet on the inner side.
            if along > SMOOTH && 2.0 * bend < shortest(points[index], end).min(shortest(end, points[index + 2])) {
                let (aside_x, aside_y) = ((y + next_y) / (1.0 + along), -(x + next_x) / (1.0 + along));
                right.push(at(end, aside_x, aside_y));
                left.push(at(end, -aside_x, -aside_y));
                continue;
            }
            corners.push((end, (*x, *y), (*next_x, *next_y)));
        }
        right.push(at(end, *y, -x));
        left.push(at(end, -y, *x));
        let back = std::mem::take(&mut left);
        pieces.push(std::mem::take(&mut right).into_iter().chain(back.into_iter().rev()).collect());
    }
    let last = directions.last().zip(directions.first()).filter(|_| is_closed).map(|(a, b)| (points[0], *a, *b));
    for (point, (ax, ay), (bx, by)) in corners.into_iter().chain(last) {
        if stroke.join == Join::Round {
            pieces.push(circle(point));
            continue;
        }
        // The gap opens on the outer side of the turn.
        let turn = ax * by - ay * bx;
        if turn == 0.0 {
            continue;
        }
        let side = turn.signum();
        let (first, second) = (at(point, ay * side, -ax * side), at(point, by * side, -bx * side));
        let mut piece = vec![point, first, second];
        // The tip lies on the middle direction, at 1 over the cosine of half the turn.
        let (x, y) = ((ay + by) * side, -(ax + bx) * side);
        let square = x * x + y * y;
        if stroke.join == Join::Miter && square > 0.0 && 2.0 / square.sqrt() <= stroke.miter_limit {
            piece.insert(2, at(point, x * 2.0 / square, y * 2.0 / square));
        }
        if side < 0.0 {
            piece.reverse();
        }
        pieces.push(piece);
    }
    if let (false, [first, .., last], [(ax, ay), ..], Some((bx, by))) = (is_closed, points, &directions[..], directions.last()) {
        for (point, x, y) in [(*first, -ax, -ay), (*last, *bx, *by)] {
            match stroke.cap {
                Cap::Butt => {}
                Cap::Round => pieces.push(circle(point)),
                Cap::Square => {
                    pieces.push(vec![at(point, y, -x), at(point, x + y, y - x), at(point, x - y, y + x), at(point, -y, x)])
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector::{Clip, Fill, Shape, Stop};

    const AREA: Bounds = Bounds { left: 0.0, bottom: 0.0, right: 10.0, top: 10.0 };

    fn at(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    fn square(left: f64, bottom: f64, side: f64) -> Vec<Segment> {
        let corners = [at(left + side, bottom), at(left + side, bottom + side), at(left, bottom + side)];
        [Segment::Move(at(left, bottom))].into_iter().chain(corners.map(Segment::Line)).chain([Segment::Close]).collect()
    }

    fn filled(path: Vec<Segment>, paint: Paint, mix: Mix) -> Item {
        Item::Shape(Shape {
            path,
            fill: Some(Fill { paint, rule: FillRule::NonZero, overprint: false }),
            stroke: None,
            mix,
            name: None,
        })
    }

    fn drawn(items: &[Item]) -> Canvas {
        let mut canvas = Canvas::new(pixels_of(AREA, (10, 10)), (10, 10), Space::of(items)).unwrap();
        canvas.draw(items);
        canvas
    }

    fn close(pixel: [f32; 5], wanted: [f32; 5]) {
        assert!(pixel.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 0.01), "{pixel:?}, not {wanted:?}");
    }

    #[test]
    fn parts_of_pixels_ink_and_opacity() {
        let red = Paint::Color(Color::Cmyk([0.0, 1.0, 1.0, 0.0]));
        let black = Paint::Color(Color::Gray(0.0));
        let half = Mix { opacity: 0.5, blend: Blend::Normal };
        let canvas = drawn(&[filled(square(0.0, 0.0, 4.5), red, Mix::SOLID), filled(square(2.0, 2.0, 8.0), black, half)]);
        assert_eq!(canvas.space, Space::Cmyk);
        // Row 9 is the lowest.
        close(canvas.pixels[90], [0.0, 1.0, 1.0, 0.0, 1.0]);
        close(canvas.pixels[94], [0.0, 0.5, 0.5, 0.0, 0.5]);
        close(canvas.pixels[73], [0.0, 0.5, 0.5, 0.5, 1.0]);
        close(canvas.pixels[9], [0.0, 0.0, 0.0, 0.5, 0.5]);
        close(canvas.pixels[0], [0.0; 5]);
    }

    #[test]
    fn a_gradient_inside_a_clip() {
        let stops = [(0.0, 0.0), (1.0, 1.0)].map(|(at, light)| Stop { at, color: Color::Rgb([light; 3]) }).to_vec();
        let gradient = |kind, start, end, across| {
            let paint = Paint::Gradient(Gradient { kind, start, end, across, focus: None, stops: stops.clone() });
            filled(square(0.0, 0.0, 10.0), paint, Mix::SOLID)
        };
        let items = vec![gradient(GradientKind::Linear, at(0.0, 0.0), at(10.0, 0.0), at(0.0, 1.0))];
        let canvas = drawn(&[Item::Clip(Clip { path: square(5.0, 0.0, 5.0), rule: FillRule::EvenOdd, items })]);
        close(canvas.pixels[97], [0.75, 0.75, 0.75, 0.0, 1.0]);
        close(canvas.pixels[92], [0.0; 5]);
        close(canvas.pixels[7], [0.0; 5]);
        assert!((canvas.light()[97] - 0.75).abs() < 0.01);

        // Rings twice as wide as high around the middle of the pixel at 2, 2.
        let canvas = drawn(&[gradient(GradientKind::Round, at(2.5, 2.5), at(10.5, 2.5), at(0.0, 4.0))]);
        close(canvas.pixels[72], [0.0, 0.0, 0.0, 0.0, 1.0]);
        close(canvas.pixels[76], [0.5, 0.5, 0.5, 0.0, 1.0]);
        close(canvas.pixels[52], [0.5, 0.5, 0.5, 0.0, 1.0]);
        close(canvas.pixels[2], [1.0, 1.0, 1.0, 0.0, 1.0]);

        // They grow out of a place halfway to the end: from there it is as far to the end as three times that on the other side.
        let mut round = gradient(GradientKind::Round, at(2.5, 2.5), at(10.5, 2.5), at(0.0, 8.0));
        if let Item::Shape(Shape { fill: Some(Fill { paint: Paint::Gradient(round), .. }), .. }) = &mut round {
            round.focus = Some((0.5, 0.0));
        }
        let canvas = drawn(&[round]);
        close(canvas.pixels[76], [0.0, 0.0, 0.0, 0.0, 1.0]);
        close(canvas.pixels[78], [0.5, 0.5, 0.5, 0.0, 1.0]);
        close(canvas.pixels[73], [0.25, 0.25, 0.25, 0.0, 1.0]);
    }

    #[test]
    fn clear_pixels_beside_the_paint_have_its_colour() {
        let canvas = drawn(&[filled(square(5.0, 5.0, 1.0), Paint::Color(Color::Rgb([1.0, 0.0, 0.0])), Mix::SOLID)]);
        let image = canvas.whole();
        let Pixels::Rgb(colors) = &image.pixels else { panic!("not light") };
        let red = colors.chunks(3).filter(|color| *color == [255, 0, 0]).count();
        assert_eq!((red, image.alpha.unwrap().iter().filter(|level| **level > 0).count()), (25, 1));
    }

    #[test]
    fn an_outline_covers_its_width_once() {
        let stroke = |join, dashes: &[f64]| Stroke {
            color: Color::Rgb([1.0; 3]),
            width: 2.0,
            cap: Cap::Butt,
            join,
            miter_limit: 10.0,
            overprint: false,
            dashes: dashes.to_vec(),
            dash_start: 0.0,
        };
        let shape = |stroke| {
            Item::Shape(Shape { path: square(2.0, 2.0, 6.0), fill: None, stroke: Some(stroke), mix: Mix::SOLID, name: None })
        };
        let area = |item| drawn(&[item]).solidity().iter().sum::<f32>();
        // A frame of 8 by 8 around one of 4 by 4; bevels cut half a unit off each corner.
        assert!((area(shape(stroke(Join::Miter, &[]))) - 48.0).abs() < 0.2);
        assert!((area(shape(stroke(Join::Bevel, &[]))) - 46.0).abs() < 0.2);
        // Half of 24 painted.
        assert!((area(shape(stroke(Join::Miter, &[1.0, 1.0]))) - 24.0).abs() < 1.1);
    }
}
