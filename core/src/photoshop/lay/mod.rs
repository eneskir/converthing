//! Lays pages of a drawing into Photoshop documents: shapes stay shapes, text stays text, frames become vector masks. Beside
//! each of them lie its dots, so that every program shows the same.

mod line;
mod values;
mod words;

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use crate::document::{Loss, times};
use crate::error::{Error, Result};
use crate::fonts::words::{Fonts, Words};
use crate::matrix::{Bounds, Matrix};
use crate::psd::{Frame, HIDDEN, Mask, Packed, Record, Stack};
use crate::raster::{Canvas, Space, in_bands};
use crate::vector::{
    Blend, Clip, Color, Drawing, FillRule, Gradient, GradientKind, Group, Item, Layer, Mix, Page, Paint, Picture, Pixels, Point,
    Segment, Shape, Stop, TextLine, Typeface, Veil, layer_path,
};

use values::{Object, Value};

const OVERPRINT: &str = "overprint left out: Photoshop does not have it";
const ROUND: &str = "gradient of a kind that Photoshop does not have written as a picture";
const NO_FONT: &str = "text looks right until it is edited: its font is not on this computer";
const OTHER_FONT: &str = "text shown with another font: its own is not on this computer";
const FOLDED: &str = "warped text written as a picture";
const COARSE: &str = "picture scaled down to the resolution of the document";
const CUT: &str = "parts of pictures far outside the page cut off";
const MANY: &str = "groups written as one layer each: Photoshop cannot work with so many layers";
const SCREEN: &str = "print colours (CMYK) became screen colours";

/// Photoshop opens more, but becomes too slow to work with.
const MOST_LAYERS: usize = 2000;
const POINTS_AN_INCH: f64 = 72.0;

/// Every page as a document of its own in the folder `output`, or the first one as the file `output`.
pub fn write_all(drawing: &mut Drawing, name: &str, output: &Path, is_folder: bool) -> Result<Vec<Loss>> {
    let many = drawing.pages.len() > 1;
    let (mut fonts, mut losses) = (Fonts::default(), Vec::new());
    for (index, page) in drawing.pages.iter_mut().enumerate().take(if is_folder { usize::MAX } else { 1 }) {
        let file = if is_folder { output.join(format!("{name}-{}.psd", index + 1)) } else { output.to_owned() };
        let mut file = BufWriter::new(File::create(file)?);
        for layer in &mut page.layers {
            fonts.draw(&mut layer.items);
        }
        let told = Sheet::new(page, &mut fonts)?.write(page, &mut file)?;
        file.flush()?;
        let told = told.into_iter().map(|loss| Loss {
            layer: if loss.layer.is_empty() { loss.layer } else { layer_path(many, index, &loss.layer) },
            what: loss.what,
        });
        losses.extend(told.filter(|loss| !loss.layer.is_empty() || !losses.contains(loss)).collect::<Vec<_>>());
    }
    if drawing.pages.is_empty() { Err(Error::NoDrawing) } else { Ok(losses) }
}

/// Dots in rows, from the upper left corner of the document.
#[derive(Clone, Copy, PartialEq)]
struct Area {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Area {
    const NOTHING: Self = Self { left: 0, top: 0, right: 0, bottom: 0 };

    fn width(self) -> usize {
        (self.right - self.left).max(0) as usize
    }

    fn height(self) -> usize {
        (self.bottom - self.top).max(0) as usize
    }

    fn is_empty(self) -> bool {
        self.width() == 0 || self.height() == 0
    }

    fn sides(self) -> [i32; 4] {
        [self.top, self.left, self.bottom, self.right]
    }
}

struct Sheet<'a> {
    fonts: &'a mut Fonts,
    /// From the page to the dots.
    place: Matrix,
    size: (u32, u32),
    dots_an_inch: f64,
    space: Space,
    stack: Stack,
    /// Groups this deep become one layer each.
    deepest: usize,
    /// The page layer that is being written, and what it lost.
    layer: String,
    lost: Vec<(&'static str, usize)>,
    count: usize,
}

/// What stands beside the dots of a layer.
#[derive(Default)]
struct More {
    tags: Vec<([u8; 4], Vec<u8>)>,
    mask: Option<(Mask, Vec<u8>)>,
}

fn each<'a>(items: &'a [Item], look: &mut impl FnMut(&'a Item)) {
    for item in items {
        look(item);
        match item {
            Item::Group(group) => each(&group.items, look),
            Item::Clip(clip) => each(&clip.items, look),
            _ => {}
        }
    }
}

/// How many layers the items become when groups at `deepest` become one.
fn layers_of(items: &[Item], depth: usize, deepest: usize) -> usize {
    let inside = |items: &[Item]| if depth >= deepest { 1 } else { 2 + layers_of(items, depth + 1, deepest) };
    items
        .iter()
        .map(|item| match item {
            Item::Group(group) => inside(&group.items),
            Item::Clip(clip) if is_mosaic(clip, &clip.items) => 1,
            Item::Clip(clip) => inside(&clip.items),
            _ => 1,
        })
        .sum()
}

fn depth_of(items: &[Item]) -> usize {
    let depth = |item: &Item| match item {
        Item::Group(group) => 1 + depth_of(&group.items),
        Item::Clip(clip) => 1 + depth_of(&clip.items),
        _ => 0,
    };
    items.iter().map(depth).max().unwrap_or(0)
}

/// How many dots an inch a page gets: those of print, or fewer on a large one, but not fewer than its finest picture has.
fn dots_an_inch(page: &Page) -> f64 {
    const PRINT: f64 = 300.0;
    /// A2 in print.
    const LARGE: f64 = 36e6;
    const LARGEST: f64 = 150e6;
    const LONGEST: f64 = 30_000.0;
    let (across, up) = (page.width / POINTS_AN_INCH, page.height / POINTS_AN_INCH);
    let within = |dots: f64| (dots / (across * up)).sqrt();
    let mut finest = 0.0_f64;
    for layer in &page.layers {
        each(&layer.items, &mut |item| {
            if let Item::Picture(picture) = item {
                finest = finest.max(fineness(picture));
            }
        });
    }
    PRINT.min(within(LARGE).max(finest)).min(within(LARGEST)).min(LONGEST / across.max(up))
}

/// How many of its dots lie on an inch of the page.
fn fineness(picture: &Picture) -> f64 {
    let [a, b, c, d, ..] = picture.matrix;
    let dots = |count: u32, length: f64| f64::from(count) / (length / POINTS_AN_INCH).max(1e-9);
    dots(picture.image.width, a.hypot(b)).min(dots(picture.image.height, c.hypot(d)))
}

/// Ink if nothing but ink is there.
fn space_of(page: &Page) -> (Space, bool) {
    let (mut ink, mut light) = (false, false);
    let mut note = |color: &Color| match color {
        Color::Cmyk(_) => ink = true,
        Color::Rgb(_) => light = true,
        Color::Gray(_) => {}
    };
    let (mut has_light, mut has_ink) = (false, false);
    for layer in &page.layers {
        each(&layer.items, &mut |item| match item {
            Item::Shape(shape) => {
                match shape.fill.as_ref().map(|fill| &fill.paint) {
                    Some(Paint::Color(color)) => note(color),
                    Some(Paint::Gradient(gradient)) => gradient.stops.iter().for_each(|stop| note(&stop.color)),
                    None => {}
                }
                shape.stroke.iter().for_each(|stroke| note(&stroke.color));
            }
            Item::Text(line) => note(&line.color),
            Item::Picture(picture) => match picture.image.pixels {
                Pixels::Rgb(_) => has_light = true,
                Pixels::Cmyk(_) => has_ink = true,
            },
            Item::Group(_) | Item::Clip(_) => {}
        });
    }
    let (ink, light) = (ink || has_ink, light || has_light);
    (if ink && !light { Space::Cmyk } else { Space::Rgb }, ink && light)
}

fn key(blend: Blend) -> &'static [u8; 4] {
    match blend {
        Blend::Normal => b"norm",
        Blend::Multiply => b"mul ",
        Blend::Screen => b"scrn",
        Blend::Overlay => b"over",
        Blend::Darken => b"dark",
        Blend::Lighten => b"lite",
        Blend::ColorDodge => b"div ",
        Blend::ColorBurn => b"idiv",
        Blend::HardLight => b"hLit",
        Blend::SoftLight => b"sLit",
        Blend::Difference => b"diff",
        Blend::Exclusion => b"smud",
        Blend::Hue => b"hue ",
        Blend::Saturation => b"sat ",
        Blend::Color => b"colr",
        Blend::Luminosity => b"lum ",
    }
}

fn opacity(mix: Mix) -> u8 {
    (mix.opacity.clamp(0.0, 1.0) * 255.0).round() as u8
}

impl<'a> Sheet<'a> {
    fn new(page: &Page, fonts: &'a mut Fonts) -> Result<Self> {
        if !(page.width > 0.0 && page.height > 0.0) {
            return Err(Error::NoDrawing);
        }
        let dots_an_inch = dots_an_inch(page);
        let scale = dots_an_inch / POINTS_AN_INCH;
        let side = |length: f64| (length * scale).round().max(1.0) as u32;
        let (space, is_mixed) = space_of(page);
        let all = |deepest| page.layers.iter().map(|layer| 2 + layers_of(&layer.items, 0, deepest)).sum::<usize>();
        let depth = page.layers.iter().map(|layer| depth_of(&layer.items)).max().unwrap_or(0);
        let deepest = (0..=depth).rev().find(|depth| all(*depth) <= MOST_LAYERS).unwrap_or(0);
        Ok(Self {
            fonts,
            place: Matrix([scale, 0.0, 0.0, -scale, 0.0, page.height * scale]),
            size: (side(page.width), side(page.height)),
            dots_an_inch,
            space,
            stack: Stack::default(),
            deepest,
            layer: String::new(),
            lost: if is_mixed { vec![(SCREEN, 1)] } else { Vec::new() },
            count: 0,
        })
    }

    fn lose(&mut self, what: &'static str) {
        match self.lost.iter_mut().find(|(known, _)| *known == what) {
            Some((_, count)) => *count += 1,
            None => self.lost.push((what, 1)),
        }
    }

    fn told(&mut self, losses: &mut Vec<Loss>) {
        let layer = self.layer.clone();
        losses.extend(self.lost.drain(..).map(|(what, count)| Loss { layer: layer.clone(), what: times(what, count) }));
    }

    fn write(mut self, page: &Page, out: &mut impl Write) -> Result<Vec<Loss>> {
        let mut losses = Vec::new();
        self.told(&mut losses);
        for layer in &page.layers {
            self.layer.clone_from(&layer.name);
            self.layer(layer)?;
            self.told(&mut losses);
        }
        let (merged, is_clear) = self.merged(page);
        let (width, height) = self.size;
        let frame = Frame { width, height, is_ink: self.space == Space::Cmyk, dots_an_inch: self.dots_an_inch, merged, is_clear };
        frame.write(&self.stack, None, out)?;
        Ok(losses)
    }

    fn page(&self) -> Area {
        Area { left: 0, top: 0, right: self.size.0 as i32, bottom: self.size.1 as i32 }
    }

    /// The dots that a box of the page touches.
    fn area(&self, bounds: Bounds) -> Area {
        const FAR: f64 = 1e6;
        let Bounds { left, bottom, right, top } = bounds;
        let (first, second) = (self.place.apply(left, top), self.place.apply(right, bottom));
        let side = |at: f64| at.clamp(-FAR, FAR) as i32;
        Area {
            left: side(first.x.floor()),
            top: side(first.y.floor()),
            right: side(second.x.ceil()),
            bottom: side(second.y.ceil()),
        }
    }

    fn on_page(&self, area: Area) -> Area {
        let page = self.page();
        let area = Area {
            left: area.left.max(page.left),
            top: area.top.max(page.top),
            right: area.right.min(page.right),
            bottom: area.bottom.min(page.bottom),
        };
        if area.is_empty() { Area::NOTHING } else { area }
    }

    fn bands(&self, area: Area, space: Space, draw: &dyn Fn(&mut Canvas), take: impl FnMut(&Canvas)) {
        let place = self.place.then(Matrix([1.0, 0.0, 0.0, 1.0, -f64::from(area.left), -f64::from(area.top)]));
        in_bands(place, (area.width() as u32, area.height() as u32), space, draw, take);
    }

    /// How solid the dots are and their colours, packed.
    fn dots(&self, area: Area, items: &[Item]) -> Vec<(i16, Vec<u8>)> {
        let count = self.channels();
        let is_ink = self.space == Space::Cmyk;
        let mut packed: Vec<Packed> = (0..=count).map(|_| Packed::default()).collect();
        self.bands(area, self.space, &|canvas| canvas.draw(items), |canvas| {
            let image = canvas.whole();
            let (Pixels::Rgb(colors) | Pixels::Cmyk(colors)) = &image.pixels;
            let width = image.width as usize;
            match &image.alpha {
                Some(alpha) => packed[0].put(width, alpha, 0, 1, |level| level),
                None => packed[0].put(width, colors, 0, count, |_| 255),
            }
            for channel in 0..count {
                // Photoshop counts the paper that ink leaves free.
                packed[1 + channel].put(width, colors, channel, count, |level| if is_ink { 255 - level } else { level });
            }
        });
        (-1..).zip(packed.into_iter().map(Packed::with_header)).collect()
    }

    fn channels(&self) -> usize {
        if self.space == Space::Cmyk { 4 } else { 3 }
    }

    fn empty(&self) -> Vec<(i16, Vec<u8>)> {
        (-1..self.channels() as i16).map(|channel| (channel, vec![0, 0])).collect()
    }

    /// What the page looks like, with white under what is not solid.
    fn merged(&self, page: &Page) -> (Vec<Packed>, bool) {
        let count = self.channels();
        let is_ink = self.space == Space::Cmyk;
        let mut packed: Vec<Packed> = (0..=count).map(|_| Packed::default()).collect();
        let mut is_clear = false;
        let draw = |canvas: &mut Canvas| {
            page.layers.iter().filter(|layer| layer.visible).for_each(|layer| canvas.draw(&layer.items));
        };
        let width = self.size.0 as usize;
        self.bands(self.page(), self.space, &draw, |canvas| {
            let level = |part: f32| (part.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            let mut rows = vec![0; width * (count + 1)];
            for dots in canvas.dots().chunks_exact(width) {
                for (dot, out) in dots.iter().zip(rows.chunks_exact_mut(count + 1)) {
                    let solid = dot[4];
                    for (out, part) in out.iter_mut().zip(&dot[..count]) {
                        *out = level(if is_ink { 1.0 - part } else { part + 1.0 - solid });
                    }
                    out[count] = level(solid);
                    is_clear |= out[count] < 255;
                }
                for (channel, packed) in packed.iter_mut().enumerate() {
                    packed.put(width, &rows, channel, count + 1, |level| level);
                }
            }
        });
        if !is_clear {
            packed.pop();
        }
        (packed, is_clear)
    }

    fn name(&mut self, name: Option<&str>, kind: &str) -> String {
        self.count += 1;
        name.filter(|name| !name.trim().is_empty()).map_or_else(|| format!("{kind} {}", self.count), str::to_owned)
    }

    fn put(&mut self, name: &str, area: Area, mix: Mix, channels: Vec<(i16, Vec<u8>)>, more: More) -> Result<()> {
        let record = Record::layer(name, area.sides(), (key(mix.blend), opacity(mix)), channels);
        self.stack.add(record.with(more.tags), more.mask)
    }

    /// A layer that holds only dots.
    fn picture_of(&mut self, name: &str, items: &[Item], mix: Mix, more: More) -> Result<()> {
        let bounds = items.iter().filter_map(Item::reached).reduce(Bounds::with);
        let area = bounds.map_or(Area::NOTHING, |bounds| self.on_page(self.area(bounds)));
        let channels = if area.is_empty() { self.empty() } else { self.dots(area, items) };
        self.put(name, area, mix, channels, more)
    }

    fn open(&mut self) -> Result<()> {
        let channels = self.empty();
        self.stack.add(Record::start_of_group(channels), None)
    }

    fn close(&mut self, name: &str, mix: Option<Mix>, flags: u8, more: More) -> Result<()> {
        let channels = self.empty();
        let look = mix.map(|mix| (key(mix.blend), opacity(mix)));
        self.stack.add(Record::group(name, look, flags, channels).with(more.tags), more.mask)
    }

    fn layer(&mut self, layer: &Layer) -> Result<()> {
        self.open()?;
        self.items(&layer.items, 0)?;
        let mut more = More::default();
        if layer.locked {
            more.tags.push(locked());
        }
        self.close(&layer.name, None, if layer.visible { 0 } else { HIDDEN }, more)
    }

    fn items(&mut self, items: &[Item], depth: usize) -> Result<()> {
        // So many that they are not even few with every group as one.
        if depth == 0 && items.len() > MOST_LAYERS {
            for items in items.chunks(items.len().div_ceil(MOST_LAYERS)) {
                self.lose(MANY);
                let name = self.name(None, "Group");
                self.picture_of(&name, items, Mix::SOLID, More::default())?;
            }
            return Ok(());
        }
        items.iter().try_for_each(|item| self.item(item, depth))
    }

    fn item(&mut self, item: &Item, depth: usize) -> Result<()> {
        match item {
            Item::Group(group) if group.items.is_empty() => Ok(()),
            Item::Group(group) if group.items.len() == 1 && !group.is_one() && group.name.is_none() => {
                self.item(&group.items[0], depth)
            }
            Item::Clip(clip) if clip.path.is_empty() || clip.items.is_empty() => Ok(()),
            Item::Clip(clip) => match &clip.items[..] {
                [Item::Picture(picture)] if picture.crop.is_none() => self.picture(picture, Some((&clip.path, clip.rule))),
                items if is_mosaic(clip, items) => {
                    self.lose(ROUND);
                    let name = self.name(None, "Gradient");
                    self.picture_of(&name, std::slice::from_ref(item), Mix::SOLID, More::default())
                }
                _ if depth >= self.deepest => self.as_one(item, None),
                [Item::Group(group)] if !group.is_one() => self.clip(clip, &group.items, group.name.as_deref(), depth),
                items => self.clip(clip, items, None, depth),
            },
            Item::Group(group) if depth >= self.deepest => self.as_one(item, group.name.as_deref()),
            Item::Group(group) => self.group(group, depth),
            Item::Shape(shape) => self.shape(shape),
            Item::Picture(picture) => self.picture(picture, picture.crop.as_deref().map(|crop| (crop, FillRule::EvenOdd))),
            Item::Text(line) => self.text(line),
        }
    }

    fn as_one(&mut self, item: &Item, name: Option<&str>) -> Result<()> {
        self.lose(MANY);
        let name = self.name(name, "Group");
        let blend = if let Item::Group(group) = item { group.mix.blend } else { Blend::Normal };
        self.picture_of(&name, std::slice::from_ref(item), Mix { opacity: 1.0, blend }, More::default())
    }

    fn clip(&mut self, clip: &Clip, items: &[Item], name: Option<&str>, depth: usize) -> Result<()> {
        let name = self.name(name, "Frame");
        self.open()?;
        self.items_inside(items, depth)?;
        let more = More { tags: vec![(*b"vmsk", self.outline(&clip.path, clip.rule, false))], mask: None };
        self.close(&name, None, 0, more)
    }

    fn items_inside(&mut self, items: &[Item], depth: usize) -> Result<()> {
        items.iter().try_for_each(|item| self.item(item, depth + 1))
    }

    fn group(&mut self, group: &Group, depth: usize) -> Result<()> {
        let name = self.name(group.name.as_deref(), "Group");
        self.open()?;
        self.items_inside(&group.items, depth)?;
        let mut more = More::default();
        if group.locked {
            more.tags.push(locked());
        }
        if let Some(veil) = &group.veil {
            let bounds = group.items.iter().filter_map(Item::reached).reduce(Bounds::with);
            more.mask = bounds.map(|bounds| self.veil(veil, self.on_page(self.area(bounds))));
        }
        self.close(&name, group.is_one().then_some(group.mix), 0, more)
    }

    /// A mask in dots, which hides everything outside of them.
    fn veil(&self, veil: &Veil, area: Area) -> (Mask, Vec<u8>) {
        let mut packed = Packed::default();
        let draw = |canvas: &mut Canvas| {
            if let Some(ground) = veil.ground {
                canvas.fill(ground);
            }
            canvas.draw(&veil.items);
        };
        self.bands(area, Space::of(&veil.items), &draw, |canvas| {
            let shown = if veil.by_light { canvas.light() } else { canvas.solidity() };
            let shown: Vec<u8> = shown.into_iter().map(|part| (part.clamp(0.0, 1.0) * 255.0).round() as u8).collect();
            packed.put(area.width(), &shown, 0, 1, |level| level);
        });
        (Mask { sides: area.sides(), outside: 0, flags: 0 }, packed.with_header())
    }

    fn outline(&self, path: &[Segment], rule: FillRule, is_open: bool) -> Vec<u8> {
        line::outline(path, rule, is_open, self.place, self.size)
    }

    fn picture(&mut self, picture: &Picture, frame: Option<(&[Segment], FillRule)>) -> Result<()> {
        /// Times the page: what a picture may hide outside of it.
        const FAR: f64 = 4.0;
        if fineness(picture) > self.dots_an_inch * 1.02 {
            self.lose(COARSE);
        }
        let name = self.name(picture.name.as_deref(), "Picture");
        let own = Picture { crop: None, mix: Mix::SOLID, name: None, ..picture.clone() };
        let bounds = Bounds::of_square(Matrix(picture.matrix));
        let mut area = bounds.map_or(Area::NOTHING, |bounds| self.area(bounds));
        let page = self.page();
        if area.width() as f64 * area.height() as f64 > FAR * page.width() as f64 * page.height() as f64 {
            self.lose(CUT);
            area = self.on_page(area);
        }
        let tags = frame.map(|(path, rule)| (*b"vmsk", self.outline(path, rule, false)));
        let channels = if area.is_empty() { self.empty() } else { self.dots(area, &[Item::Picture(own)]) };
        self.put(&name, area, picture.mix, channels, More { tags: tags.into_iter().collect(), mask: None })
    }

    fn shape(&mut self, shape: &Shape) -> Result<()> {
        let Shape { path, fill, stroke, mix, name } = shape;
        if fill.as_ref().is_some_and(|fill| fill.overprint) || stroke.as_ref().is_some_and(|stroke| stroke.overprint) {
            self.lose(OVERPRINT);
        }
        let alone = |fill: Option<_>, stroke: Option<_>| Shape { fill, stroke, ..shape.clone() };
        // An area and its line are two in a drawing, and one in Photoshop.
        if *mix != Mix::SOLID && fill.is_some() && stroke.is_some() {
            self.shape(&alone(fill.clone(), None))?;
            return self.shape(&alone(None, stroke.clone()));
        }
        if path.is_empty() || fill.is_none() && stroke.is_none() {
            return Ok(());
        }
        let color = match fill.as_ref().map(|fill| &fill.paint) {
            Some(Paint::Color(color)) => Some((*b"SoCo", values::flat(*color, self.space))),
            Some(Paint::Gradient(gradient)) => match self.gradient(gradient, path) {
                Some(described) => Some((*b"GdFl", described)),
                None => {
                    self.lose(ROUND);
                    let name = self.name(name.as_deref(), "Shape");
                    let own = Item::Shape(Shape { mix: Mix::SOLID, ..alone(fill.clone(), None) });
                    self.picture_of(&name, &[own], *mix, More::default())?;
                    return if stroke.is_some() { self.shape(&alone(None, stroke.clone())) } else { Ok(()) };
                }
            },
            None => None,
        };
        let name = self.name(name.as_deref(), "Shape");
        let is_filled = color.is_some();
        let rule = fill.as_ref().map_or(FillRule::NonZero, |fill| fill.rule);
        let outline = self.outline(path, rule, !is_filled);
        let paint = stroke.as_ref().map(|stroke| stroke.color);
        let (kind, described) = color.unwrap_or_else(|| (*b"SoCo", values::flat(paint.unwrap_or(Color::Gray(0.0)), self.space)));
        // Only newer versions of Photoshop draw lines around shapes, and keep such ones under other names.
        let tags = match stroke {
            Some(stroke) => {
                let paint =
                    Object::new("solidColorLayer", vec![("Clr ", Value::Object(values::color(stroke.color, self.space)))]);
                vec![
                    (*b"vsms", outline),
                    (*b"vstk", line::stroke(stroke, is_filled, paint, self.dots_an_inch)),
                    (*b"vscg", [&kind[..], &described.whole()].concat()),
                ]
            }
            None => vec![(kind, described.whole()), (*b"vmsk", outline)],
        };
        let own = Item::Shape(Shape { mix: Mix::SOLID, ..shape.clone() });
        self.picture_of(&name, &[own], *mix, More { tags, mask: None })
    }

    fn text(&mut self, line: &TextLine) -> Result<()> {
        if line.text.trim().is_empty() {
            return Ok(());
        }
        if line.overprint {
            self.lose(OVERPRINT);
        }
        let place = Matrix(line.matrix).then(self.place);
        let space = self.space;
        let font = self.fonts.of(&line.face);
        let is_own = font.is_some_and(|(_, is_other)| !is_other);
        let (name, stretch, room) = match font {
            Some((font, false)) => {
                let room = font.glyph(' ').map_or(0.25, |glyph| font.width(glyph));
                (font.script.clone(), Words::of(line, font).stretch, room)
            }
            _ => (guessed(&line.face), 1.0, 0.25),
        };
        let words = words::Line { line, font: &name, tracking: line.spacing.letters * room, stretch, place, space };
        let tag = words.tag();
        if tag.is_none() {
            self.lose(FOLDED);
        } else if !is_own {
            self.lose(NO_FONT);
        }
        let shown: String = line.text.trim().chars().take(60).collect();
        let Some(outline) = &line.outline else {
            self.lose(OTHER_FONT);
            return self.put(&shown, Area::NOTHING, line.mix, self.empty(), text_tags(tag));
        };
        let fill = crate::vector::Fill { paint: Paint::Color(line.color), rule: FillRule::NonZero, overprint: false };
        let own = Item::Shape(Shape { path: outline.clone(), fill: Some(fill), stroke: None, mix: Mix::SOLID, name: None });
        self.picture_of(&shown, &[own], line.mix, text_tags(tag))
    }

    /// The gradient as Photoshop lays one over a layer, or nothing if it has none like it.
    fn gradient(&self, gradient: &Gradient, path: &[Segment]) -> Option<Object> {
        /// How much of the layer a gradient may fill, in percent.
        const LEAST: f64 = 10.0;
        const MOST: f64 = 150.0;
        let bounds = Bounds::of_path(path)?;
        let (corner, end) = (self.place.apply(bounds.left, bounds.top), self.place.apply(bounds.right, bounds.bottom));
        let (wide, high) = (end.x - corner.x, end.y - corner.y);
        if wide <= 0.0 || high <= 0.0 || gradient.stops.len() < 2 {
            return None;
        }
        let middle = Point { x: corner.x + wide / 2.0, y: corner.y + high / 2.0 };
        let to_dots = |point: Point| self.place.apply(point.x, point.y);
        let (start, finish) = (to_dots(gradient.start), to_dots(gradient.end));
        let run = (finish.x - start.x, finish.y - start.y);
        let side = to_dots(Point { x: gradient.start.x + gradient.across.x, y: gradient.start.y + gradient.across.y });
        let across = (side.x - start.x, side.y - start.y);
        let (long, high_across) = (run.0.hypot(run.1), across.0.hypot(across.1));
        if long < 1e-6 || high_across < 1e-6 {
            return None;
        }
        // The length that is 100 percent.
        let whole = |(x, y): (f64, f64)| {
            let least = |side: f64, part: f64| if part.abs() < 1e-9 { f64::MAX } else { side / part.abs() };
            least(wide, x).min(least(high, y))
        };
        let (kind, direction, centre, length, reach) = match gradient.kind {
            GradientKind::Linear => {
                // Bands may lie askew: what counts is the way straight across them.
                let mut direction = (-across.1 / high_across, across.0 / high_across);
                let mut length = run.0 * direction.0 + run.1 * direction.1;
                if length < 0.0 {
                    (direction, length) = ((-direction.0, -direction.1), -length);
                }
                let along = |point: Point| point.x * direction.0 + point.y * direction.1;
                let shift = along(start) + length / 2.0 - along(middle);
                let centre = Point { x: middle.x + direction.0 * shift, y: middle.y + direction.1 * shift };
                let reach = shift.abs() + (wide * direction.0.abs() + high * direction.1.abs()) / 2.0;
                ("Lnr ", direction, centre, length, reach)
            }
            GradientKind::Round => {
                let is_even = (long / high_across - 1.0).abs() < 0.01
                    && (run.0 * across.0 + run.1 * across.1).abs() < 0.01 * long * high_across;
                if !is_even || gradient.focus.is_some() {
                    return None;
                }
                let far = [corner.x, end.x].into_iter().flat_map(|x| [corner.y, end.y].map(|y| (x - start.x).hypot(y - start.y)));
                let share = |direction: &(f64, f64)| (2.0 * long / whole(*direction)).ln().abs();
                let direction = [(1.0, 0.0), (0.0, 1.0)].into_iter().min_by(|a, b| share(a).total_cmp(&share(b)))?;
                ("Rdl ", direction, start, 2.0 * long, far.fold(0.0, f64::max))
            }
        };
        if length < 1e-6 {
            return None;
        }
        let percent = (length / whole(direction) * 100.0).clamp(LEAST, MOST);
        let shown = whole(direction) * percent / 100.0;
        // A longer one loses its ends, which may only be if they lie outside.
        if shown < length * 0.999 && shown / 2.0 < reach - 0.5 {
            return None;
        }
        let stops = match gradient.kind {
            GradientKind::Linear => within(&gradient.stops, 0.5 - shown / length / 2.0, 0.5 + shown / length / 2.0),
            GradientKind::Round => within(&gradient.stops, 0.0, shown / length),
        };
        let color = |stop: &Stop| {
            Value::Object(Object::new(
                "Clrt",
                vec![
                    ("Clr ", Value::Object(values::color(stop.color, self.space))),
                    ("Type", Value::Word("Clry", "UsrS")),
                    ("Lctn", Value::Whole((stop.at * 4096.0).round() as i32)),
                    ("Mdpn", Value::Whole(50)),
                ],
            ))
        };
        let solid = |at: i32| {
            let values = vec![("Opct", Value::Length(b"#Prc", 100.0)), ("Lctn", Value::Whole(at)), ("Mdpn", Value::Whole(50))];
            Value::Object(Object::new("TrnS", values))
        };
        let ramp = Object::new(
            "Grdn",
            vec![
                ("Nm  ", Value::Text("Gradient".to_owned())),
                ("GrdF", Value::Word("GrdF", "CstS")),
                // Without Photoshop's own softening between colours.
                ("Intr", Value::Number(0.0)),
                ("Clrs", Value::List(stops.iter().map(color).collect())),
                ("Trns", Value::List(vec![solid(0), solid(4096)])),
            ],
        );
        let shift = |by: f64, all: f64| Value::Length(b"#Prc", by / all * 100.0);
        let offset =
            Object::new("Pnt ", vec![("Hrzn", shift(centre.x - middle.x, wide)), ("Vrtc", shift(centre.y - middle.y, high))]);
        Some(Object::new(
            "null",
            vec![
                ("Angl", Value::Length(b"#Ang", (-direction.1).atan2(direction.0).to_degrees())),
                ("Type", Value::Word("GrdT", kind)),
                ("Scl ", Value::Length(b"#Prc", percent)),
                ("Ofst", Value::Object(offset)),
                ("Grad", Value::Object(ramp)),
            ],
        ))
    }
}

/// Whether a frame holds only pieces that all go on outside of it, which is how gradients are drawn that no format has.
fn is_mosaic(clip: &Clip, items: &[Item]) -> bool {
    const FEWEST: usize = 4;
    let Some(frame) = Bounds::of_path(&clip.path) else { return false };
    let is_piece = |item: &Item| match item {
        Item::Shape(Shape { path, fill: Some(_), stroke: None, name: None, .. }) => {
            Bounds::of_path(path).is_some_and(|piece| frame.grown(-1.0).with(piece) != frame.grown(-1.0))
        }
        _ => false,
    };
    items.len() >= FEWEST && items.iter().all(is_piece)
}

/// Every lock at once.
fn locked() -> ([u8; 4], Vec<u8>) {
    (*b"lspf", vec![0x80, 0, 0, 0])
}

fn text_tags(tag: Option<Vec<u8>>) -> More {
    More { tags: tag.map(|tag| (*b"TySh", tag)).into_iter().collect(), mask: None }
}

/// What a font that is not here is probably called.
fn guessed(face: &Typeface) -> String {
    let family: String = face.family.chars().filter(char::is_ascii_alphanumeric).collect();
    let weight = match face.weight {
        0..=150 => "Thin",
        151..=250 => "ExtraLight",
        251..=350 => "Light",
        351..=450 => "",
        451..=550 => "Medium",
        551..=650 => "SemiBold",
        651..=750 => "Bold",
        751..=850 => "ExtraBold",
        _ => "Black",
    };
    let style = match (weight, face.italic) {
        ("", false) => "Regular".to_owned(),
        (weight, is_slanted) => format!("{weight}{}", if is_slanted { "Italic" } else { "" }),
    };
    format!("{family}-{style}")
}

/// The colours between two places of a gradient, which may lie before its first colour and after its last one.
fn within(stops: &[Stop], from: f64, to: f64) -> Vec<Stop> {
    const CLOSE: f64 = 1e-6;
    let color = |at: f64| {
        let next = stops.iter().position(|stop| stop.at > at).unwrap_or(stops.len());
        match (next.checked_sub(1).and_then(|before| stops.get(before)), stops.get(next)) {
            (Some(before), Some(after)) => before.color.toward(after.color, (at - before.at) / (after.at - before.at).max(CLOSE)),
            (Some(only), None) | (None, Some(only)) => only.color,
            (None, None) => Color::Gray(0.0),
        }
    };
    let place = |at: f64| (at - from) / (to - from);
    let inside = stops.iter().filter(|stop| stop.at > from + CLOSE && stop.at < to - CLOSE);
    let inside = inside.map(|stop| Stop { at: place(stop.at), color: stop.color });
    let first = stops.iter().find(|stop| (stop.at - from).abs() <= CLOSE).map_or_else(|| color(from), |stop| stop.color);
    let last = stops.iter().rfind(|stop| (stop.at - to).abs() <= CLOSE).map_or_else(|| color(to), |stop| stop.color);
    [Stop { at: 0.0, color: first }].into_iter().chain(inside).chain([Stop { at: 1.0, color: last }]).collect()
}
