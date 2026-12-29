//! A Photoshop picture as pages of a drawing, its layers as layers.
//!
//! A drawing knows neither masks nor layers that change the colours of others, and can hide only whole layers. So what lies
//! above a layer is gathered on the way down: what changes its colours, and how much of it shows. The dots of a layer are
//! changed by it once they are reached, so that each layer stays by itself and all together look as in Photoshop.

use std::collections::HashMap;
use std::rc::Rc;

use crate::document::{self, Loss};
use crate::error::{Error, Result};
use crate::hands::{beside, fill};
use crate::kind::Kind;
use crate::matrix::{Bounds, Matrix};
use crate::media::labels;
use crate::media::raw::{Hue, Raw};
use crate::profile::{self, Profile};
use crate::raster::spread;
use crate::vector::{
    self, Blend, Color, Drawing, FillRule, Image, Item, Mix, Name, Page, Picture, Pixels, Point, Segment, layer_path,
};

use super::blend::thin;
use super::change::Change;
use super::compose::{Composer, Key, board_place, clipped, cuts, key, left_beside, open_group};
use super::effects::{Drawn, DrawnAll, Effects, on_dot};
use super::sheet::{MOST, Sheet, Stuff, Within};
use super::text::{Fonts, Not, Set, Story};
use super::{Group, Layer, Photo, Place, Plane, What, colour, shape};

/// Reads the drawing and what of it could not be carried over.
pub fn read(data: &[u8], title: &str) -> Result<(Drawing, Vec<Loss>)> {
    const USUAL_DOTS: f64 = 72.0;
    let photo = Photo::read(data)?;
    let step = labels::dots_an_inch(Kind::Psd, data).unwrap_or([USUAL_DOTS; 2]).map(|dots| 72.0 / dots);
    let own = labels::own_profile(Kind::Psd, data).as_deref().and_then(Profile::read);
    let colours = Colours::new(photo.hue, photo.bits == 32, own);
    if photo.layers.is_empty() || is_only_in_its_picture(&photo.layers, data) {
        return flat(data, title, colours, step);
    }

    let mut drawer = Drawer::new(&photo, colours, step);
    drawer.mix_with_below()?;
    let mut losses = Vec::new();
    let (boards, loose): (Vec<_>, Vec<_>) = photo.layers.iter().partition(|layer| board_of(layer).is_some());
    let many = boards.len() + usize::from(!loose.is_empty()) > 1;
    let mut pages = Vec::new();
    for layer in &boards {
        if let Some((group, place)) = board_of(layer) {
            pages.push(drawer.board(layer, group, place)?);
            losses.extend(drawer.told(many, pages.len() - 1));
        }
    }
    if !loose.is_empty() {
        // Layers beside artboards are few and not clipped to one.
        let page = if boards.is_empty() { drawer.page(&photo.layers)? } else { drawer.page_of(&loose)? };
        pages.push(page);
        losses.extend(drawer.told(many, pages.len() - 1));
    }
    losses.extend(whole(&photo));
    let inks = labels::own_inks(Kind::Psd, data).filter(|inks| !inks.is_duotone());
    let lost = |name| Loss { layer: String::new(), what: format!("its own ink {name} is not there") };
    losses.extend(inks.iter().flat_map(|inks| inks.own_names()).map(lost));
    Ok((Drawing { title: title.to_owned(), pages }, losses))
}

/// The same of a file that has layers; None for one that is a single picture, or that has inks of its own: whoever prints
/// it needs those more than the layers, and only the picture keeps them.
pub fn layered(data: &[u8], title: &str) -> Result<Option<(Drawing, Vec<Loss>)>> {
    let layers = Photo::read(data)?.layers;
    let has_inks = labels::own_inks(Kind::Psd, data).is_some_and(|inks| !inks.is_duotone() && inks.has_own());
    let is_picture = layers.is_empty() || has_inks || is_only_in_its_picture(&layers, data);
    if is_picture { Ok(None) } else { read(data, title).map(Some) }
}

/// Whether the layers hold nothing at all, but the finished picture is there.
fn is_only_in_its_picture(layers: &[Layer], data: &[u8]) -> bool {
    layers.iter().all(is_bare) && !labels::lacks_its_picture(Kind::Psd, data)
}

fn is_bare(layer: &Layer) -> bool {
    match &layer.what {
        What::Dots => layer.place.left >= layer.place.right || layer.place.top >= layer.place.bottom,
        What::Group(group) => group.board.is_none() && group.layers.iter().all(is_bare),
        What::Change(_) => true,
        _ => false,
    }
}

/// What holds for all layers.
fn whole(photo: &Photo) -> Vec<Loss> {
    let facts = [
        (photo.bits > 8, "colours with more than 8 bits written with 8".to_owned()),
        (photo.hue == Hue::Lab, "Lab colours written as screen colours".to_owned()),
    ];
    facts.into_iter().filter(|(lost, _)| *lost).map(|(_, what)| Loss { layer: String::new(), what }).collect()
}

/// A file without layers.
fn flat(data: &[u8], title: &str, colours: Colours, step: [f64; 2]) -> Result<(Drawing, Vec<Loss>)> {
    if labels::lacks_its_picture(Kind::Psd, data) {
        return Err(Error::NoFinishedPicture);
    }
    let raw = Raw::read(Kind::Psd, data).ok_or_else(|| Error::Unsupported("the picture of this Photoshop file".into()))?;
    let own = colours.own;
    let (raw, own) = if raw.inks.is_some() {
        let profile = labels::own_profile(Kind::Psd, data).as_deref().and_then(Profile::read);
        (raw.shown(profile.as_ref()).ok_or(Error::Broken)?, None)
    } else {
        (raw, own)
    };
    let place = Place { left: 0, top: 0, right: raw.width as i32, bottom: raw.height as i32 };
    let paper = Paper { place, step };
    // Its fractions follow the curve of a screen already.
    let colours = Colours { hue: raw.hue, is_light: false, own: own.filter(|_| !raw.has_table && !raw.was_light) };
    let image = colours.image(place, |at, _, dot| {
        let numbers = raw.hue.numbers();
        let number = |dots: &[u8], at: usize| match raw.bytes {
            1 => f32::from(dots[at]) / 255.0,
            _ => f32::from(u16::from_be_bytes([dots[at * 2], dots[at * 2 + 1]])) / 65535.0,
        };
        for (channel, to) in dot[..numbers].iter_mut().enumerate() {
            let own = number(&raw.dots, at * numbers + channel);
            *to = if raw.hue == Hue::Inks { 1.0 - own } else { own };
        }
        dot[numbers] = raw.cover.as_ref().map_or(1.0, |cover| number(cover, at));
    })?;
    let name: Name = "Background".into();
    let picture = paper.picture(image, place, Mix::SOLID, Some(name.clone()));
    let layer = vector::Layer { name: name.to_string(), visible: true, locked: false, items: vec![picture] };
    let page = Page { width: paper.width(), height: paper.height(), layers: vec![layer] };
    let lost = |what: &str| Loss { layer: String::new(), what: what.to_owned() };
    let facts = [
        (raw.is_cut, "parts of the file could not be read: it ends before the picture does"),
        (raw.bytes > 1, "colours with more than 8 bits written with 8"),
        (raw.hue == Hue::Lab, "Lab colours written as screen colours"),
    ];
    let of_inks = labels::lost_of_inks(Kind::Psd, data, Kind::Cdr);
    let facts = facts.into_iter().filter(|(is, _)| *is).map(|(_, what)| lost(what));
    let losses = facts.chain(of_inks.iter().map(|what| lost(what))).collect();
    Ok((Drawing { title: title.to_owned(), pages: vec![page] }, losses))
}

fn board_of<'b, 'a>(layer: &'b Layer<'a>) -> Option<(&'b Group<'a>, Place)> {
    let What::Group(group) = &layer.what else { return None };
    Some((group, board_place(group.board.as_ref()?).filter(|place| !place.is_empty())?))
}

/// The part of the picture that a page shows, and how large a dot is on it, in points.
#[derive(Clone, Copy)]
pub struct Paper {
    pub place: Place,
    pub step: [f64; 2],
}

impl Paper {
    fn width(self) -> f64 {
        self.place.width() as f64 * self.step[0]
    }

    fn height(self) -> f64 {
        self.place.height() as f64 * self.step[1]
    }

    /// From dots to the page.
    pub fn matrix(self) -> Matrix {
        let ([wide, high], Place { left, bottom, .. }) = (self.step, self.place);
        Matrix([wide, 0.0, 0.0, -high, -f64::from(left) * wide, f64::from(bottom) * high])
    }

    pub fn square(self, place: Place) -> Vec<Segment> {
        let matrix = self.matrix();
        let corner = |x: i32, y: i32| matrix.apply(f64::from(x), f64::from(y));
        let Place { left, top, right, bottom } = place;
        let [first, rest @ ..]: [Point; 4] = [corner(left, bottom), corner(right, bottom), corner(right, top), corner(left, top)];
        [Segment::Move(first)].into_iter().chain(rest.map(Segment::Line)).chain([Segment::Close]).collect()
    }

    /// What hangs over the edge of the page does not show, and stays in the picture.
    fn picture(self, image: Image, place: Place, mix: Mix, name: Option<Name>) -> Item {
        let Point { x, y } = self.matrix().apply(f64::from(place.left), f64::from(place.bottom));
        let matrix = [place.width() as f64 * self.step[0], 0.0, 0.0, place.height() as f64 * self.step[1], x, y];
        let seen = place.common(self.place);
        let crop = (seen != place && !seen.is_empty()).then(|| self.square(seen));
        Item::Picture(Picture { image: Rc::new(image), matrix, crop, mix, name })
    }
}

/// How the numbers of the picture become colours of the drawing.
pub struct Colours {
    hue: Hue,
    /// The numbers are light itself, and do not follow the curve of a screen.
    is_light: bool,
    own: Option<Profile>,
}

impl Colours {
    fn new(hue: Hue, is_light: bool, own: Option<Profile>) -> Self {
        let own = own.filter(|own| hue == Hue::Lights && own.numbers() == 3 && (is_light || !own.is_ordinary()));
        Self { hue, is_light, own }
    }

    /// Grey goes to press as black ink alone.
    pub fn is_ink(&self) -> bool {
        matches!(self.hue, Hue::Grey | Hue::Inks)
    }

    /// Red, green and blue, or cyan, magenta, yellow and black.
    fn numbers(&self, dot: &[f32]) -> [f32; 4] {
        match (self.hue, dot) {
            (Hue::Grey, _) => [0.0, 0.0, 0.0, 1.0 - if self.is_light { profile::on_screen(dot[0]) } else { dot[0] }],
            (Hue::Inks, [c, m, y, k, ..]) => [c, m, y, k].map(|number| 1.0 - number),
            (Hue::Lab, [light, red, yellow, ..]) => {
                let [r, g, b] = profile::of_lab([light * 100.0, red * 255.0 - 128.0, yellow * 255.0 - 128.0]);
                [r, g, b, 0.0]
            }
            (_, [r, g, b, ..]) => {
                let [r, g, b] = match &self.own {
                    Some(own) => own.seen(&[*r, *g, *b]),
                    None if self.is_light => [*r, *g, *b].map(|light| profile::on_screen(light.clamp(0.0, 1.0))),
                    None => [*r, *g, *b],
                };
                [r, g, b, 0.0]
            }
            _ => [0.0; 4],
        }
        .map(|number| number.clamp(0.0, 1.0))
    }

    /// Whether whole bytes of the file are what the drawing holds.
    fn are_kept(&self) -> bool {
        self.own.is_none() && matches!(self.hue, Hue::Lights | Hue::Inks | Hue::Grey)
    }

    /// A picture out of bytes that stay what they are.
    fn kept(&self, place: Place, planes: &[Plane], solid: Option<&Plane>) -> Result<Image> {
        let (width, height) = (place.width(), place.height());
        let channels = if self.is_ink() { 4 } else { 3 };
        let (mut pixels, mut alpha) = (Vec::new(), Vec::new());
        reserve(&mut pixels, width * height * channels)?;
        reserve(&mut alpha, width * height)?;
        pixels.resize(width * height * channels, 0);
        alpha.resize(width * height, 255);
        let is_grey = self.hue == Hue::Grey;
        fill(&mut pixels, width * channels, |row, line| {
            for (channel, plane) in planes.iter().enumerate() {
                let to = line.iter_mut().skip(if is_grey { 3 } else { channel }).step_by(channels);
                let own = plane.line(place.top + row as i32, place.left..place.right);
                if self.is_ink() {
                    to.zip(own).for_each(|(to, own)| *to = 255 - own);
                } else {
                    to.zip(own).for_each(|(to, own)| *to = *own);
                }
            }
            // The file may hold any colour where nothing shows.
            let solid = solid.map_or(&[][..], |solid| solid.line(place.top + row as i32, place.left..place.right));
            for (dot, _) in line.chunks_exact_mut(channels).zip(solid).filter(|(_, solid)| **solid == 0) {
                dot.fill(0);
            }
        });
        if let Some(solid) = solid {
            fill(&mut alpha, width, |row, line| {
                line.copy_from_slice(solid.line(place.top + row as i32, place.left..place.right))
            });
        }
        Ok(self.finished(place, pixels, alpha))
    }

    fn finished(&self, place: Place, mut pixels: Vec<u8>, alpha: Vec<u8>) -> Image {
        let (width, height) = (place.width(), place.height());
        let is_solid = alpha.iter().all(|level| *level == 255);
        if !is_solid {
            spread(&mut pixels, &alpha, width, if self.is_ink() { 4 } else { 3 });
        }
        let pixels = if self.is_ink() { Pixels::Cmyk(pixels) } else { Pixels::Rgb(pixels) };
        Image { width: width as u32, height: height as u32, pixels, alpha: (!is_solid).then_some(alpha) }
    }

    pub fn color(&self, dot: &[f32]) -> Color {
        let numbers = self.numbers(dot).map(f64::from);
        match self.hue {
            Hue::Grey => Color::Gray(1.0 - numbers[3]),
            Hue::Inks => Color::Cmyk(numbers),
            _ => Color::Rgb([numbers[0], numbers[1], numbers[2]]),
        }
    }

    /// A picture out of dots: of each it is told the number, where it lies, and where its numbers go.
    pub fn image(&self, place: Place, dot: impl Fn(usize, (i32, i32), &mut [f32]) + Sync) -> Result<Image> {
        let (width, height) = (place.width(), place.height());
        let mut made = Making::new(self, place)?;
        for from in (0..height).step_by(BAND) {
            let band = band(place, from);
            let mut sheet = vec![0.0; band.width() * band.height() * (self.hue.numbers() + 1)];
            let step = self.hue.numbers() + 1;
            fill(&mut sheet, width * step, |row, dots| {
                for (x, to) in dots.chunks_exact_mut(step).enumerate() {
                    dot((from + row) * width + x, (band.left + x as i32, band.top + row as i32), to);
                }
            });
            made.add(&sheet);
        }
        Ok(made.finish())
    }
}

fn reserve(bytes: &mut Vec<u8>, count: usize) -> Result<()> {
    bytes.try_reserve_exact(count).map_err(|_| Error::NoMemory)
}

/// So many rows are made at a time.
const BAND: usize = 256;

fn band(place: Place, from: usize) -> Place {
    let top = place.top + from as i32;
    Place { top, bottom: place.bottom.min(top + BAND as i32), ..place }
}

/// A picture that grows downwards.
struct Making<'a> {
    colours: &'a Colours,
    place: Place,
    pixels: Vec<u8>,
    alpha: Vec<u8>,
}

impl<'a> Making<'a> {
    fn new(colours: &'a Colours, place: Place) -> Result<Self> {
        let dots = place.width() * place.height();
        let (mut pixels, mut alpha) = (Vec::new(), Vec::new());
        reserve(&mut pixels, dots * if colours.is_ink() { 4 } else { 3 })?;
        reserve(&mut alpha, dots)?;
        Ok(Self { colours, place, pixels, alpha })
    }

    fn add(&mut self, dots: &[f32]) {
        let step = self.colours.hue.numbers() + 1;
        let channels = if self.colours.is_ink() { 4 } else { 3 };
        let level = |part: f32| (part * 255.0 + 0.5) as u8;
        let width = self.place.width();
        let line = width * step;
        for (pixels, alpha) in beside(dots.len() / line.max(1), |row| {
            let (mut pixels, mut alpha) = (Vec::with_capacity(width * channels), Vec::with_capacity(width));
            for dot in dots[row * line..][..line].chunks_exact(step) {
                pixels.extend(self.colours.numbers(dot)[..channels].iter().map(|number| level(*number)));
                alpha.push(level(dot[step - 1].clamp(0.0, 1.0)));
            }
            (pixels, alpha)
        }) {
            self.pixels.extend(pixels);
            self.alpha.extend(alpha);
        }
    }

    fn finish(self) -> Image {
        self.colours.finished(self.place, self.pixels, self.alpha)
    }
}

/// What changes the colours of everything that is reached after it.
enum Veil<'a> {
    Change {
        change: Change,
        layer: &'a Layer<'a>,
        /// Groups that it lies in and works out of, with their own masks and opacities.
        under: Vec<&'a Layer<'a>>,
    },
    /// Effects that lie on the layers of a group, or on those that are clipped to one.
    Within(Vec<Drawn>, Place),
}

/// Layers that are mixed with each other before all of them go onto what lies below.
struct Share {
    /// How much of them shows: everywhere the same, or for each dot of the picture. More than 1 where they are not solid
    /// but have to become so.
    shown: f32,
    cover: Option<Vec<f32>>,
    /// How much of what lies below them is still seen, once something was put there.
    rest: Option<Vec<f32>>,
    places: Vec<Place>,
    /// Something was cut out where others hide it.
    has_cut: bool,
}

impl Share {
    fn at(&self, at: usize) -> f32 {
        self.cover.as_ref().map_or(self.shown, |cover| cover[at])
    }

    /// How solid a dot has to be to show, put straight onto what lies below, as much as within the others.
    fn solid(&self, at: usize, own: f32) -> f32 {
        let (shown, rest) = (self.at(at), self.rest.as_ref().map_or(1.0, |rest| rest[at]));
        let left = 1.0 - shown * (1.0 - rest);
        // All of it is hidden, and may as well stay whole.
        if left <= 1e-4 { own * shown.min(1.0) } else { (shown * rest * own / left).clamp(0.0, 1.0) }
    }
}

/// Dots on their way into a picture.
struct Painted<'s> {
    place: Place,
    /// How solid each is.
    cover: &'s [f32],
    /// Given the number of a dot and where it lies: its colour, and how solid it is before the cover comes into it.
    dot: Within<'s>,
}

struct Drawer<'a> {
    photo: &'a Photo<'a>,
    composer: Composer<'a>,
    colours: Colours,
    paper: Paper,
    fonts: Fonts,
    /// Layers that were mixed with what lies below them.
    mixed: HashMap<Key, Stuff>,
    /// What was gathered on the way down, the last one nearest.
    veils: Vec<Veil<'a>>,
    shares: Vec<Share>,
    /// Those before this one are of layers that show, while one that does not is drawn.
    first_unseen: usize,
    /// Hidden layers out of groups, the highest first.
    aside: Vec<vector::Layer>,
}

impl<'a> Drawer<'a> {
    fn new(photo: &'a Photo<'a>, colours: Colours, step: [f64; 2]) -> Self {
        Self {
            photo,
            composer: Composer::new(photo),
            colours,
            paper: Paper { place: photo.place(), step },
            fonts: Fonts::default(),
            mixed: HashMap::new(),
            veils: Vec::new(),
            shares: Vec::new(),
            first_unseen: 0,
            aside: Vec::new(),
        }
    }

    /// The dots of the layers whose look depends on what lies below them, where a drawing knows no way to mix them so.
    fn mix_with_below(&mut self) -> Result<()> {
        let has_text = self.photo.hue == Hue::Lights && self.photo.bits < 32;
        mark(&self.photo.layers, Marking { has_text, ..Marking::default() }, &mut self.composer.wanted);
        if self.composer.wanted.is_empty() {
            return Ok(());
        }
        let mut sheet = Sheet::clear(self.photo.place(), self.photo.hue.numbers())?;
        self.composer.layers(&self.photo.layers, &mut sheet, "")?;
        self.composer.wanted.clear();
        self.mixed = std::mem::take(&mut self.composer.found);
        Ok(())
    }

    /// What was lost on the page that was just drawn.
    fn told(&mut self, many: bool, page: usize) -> Vec<Loss> {
        let losses = std::mem::take(&mut self.composer.losses).into_iter();
        losses.map(|loss| Loss { layer: layer_path(many, page, &loss.layer), what: loss.what }).collect()
    }

    fn page(&mut self, layers: &'a [Layer<'a>]) -> Result<Page> {
        let mut layers = self.layers(layers, "")?;
        layers.reverse();
        Ok(Page { width: self.paper.width(), height: self.paper.height(), layers })
    }

    fn page_of(&mut self, layers: &[&'a Layer<'a>]) -> Result<Page> {
        self.paper.place = self.photo.place();
        let mut made = Vec::new();
        for layer in layers.iter().rev() {
            made.extend(self.layers(std::slice::from_ref(*layer), "")?);
        }
        made.reverse();
        Ok(Page { width: self.paper.width(), height: self.paper.height(), layers: made })
    }

    /// An artboard is a page of its own.
    fn board(&mut self, layer: &'a Layer<'a>, group: &'a Group<'a>, place: Place) -> Result<Page> {
        self.paper.place = place;
        let mut page = self.page(&group.layers)?;
        if let Some(color) = group.board.as_ref().and_then(|board| colour::of_board(board, self.photo)) {
            let paint = vector::Paint::Color(self.colours.color(&color));
            let fill = Some(vector::Fill { paint, rule: vector::FillRule::EvenOdd, overprint: false });
            let name = Some(layer.name.as_str().into());
            let sheet = vector::Shape { path: self.paper.square(place), fill, stroke: None, mix: Mix::SOLID, name };
            page.layers.insert(
                0,
                vector::Layer { name: layer.name.clone(), visible: true, locked: false, items: vec![Item::Shape(sheet)] },
            );
        }
        page.layers.iter_mut().for_each(|part| part.locked |= layer.is_locked);
        if layer.is_hidden {
            page.layers.iter_mut().for_each(|layer| layer.visible = false);
        }
        Ok(page)
    }

    fn lose(&mut self, layer: &str, what: &str) {
        self.composer.lose(layer, what);
    }

    /// The highest first.
    fn layers(&mut self, layers: &'a [Layer<'a>], path: &str) -> Result<Vec<vector::Layer>> {
        let mut runs = Vec::new();
        let mut at = 0;
        while at < layers.len() {
            let count = clipped(layers, at);
            runs.push((&layers[at], &layers[at + 1..][..count]));
            at += 1 + count;
        }
        let mut made = Vec::new();
        for (layer, clipped) in runs.into_iter().rev() {
            let run = self.run(layer, clipped, path)?;
            if path.is_empty() {
                made.append(&mut self.aside);
            }
            made.extend(run);
        }
        Ok(made)
    }

    /// A layer and those that are clipped to it. What is hidden leaves no trace on the others.
    fn run(&mut self, layer: &'a Layer<'a>, clipped: &'a [Layer<'a>], path: &str) -> Result<Vec<vector::Layer>> {
        if !layer.is_hidden {
            return self.seen_run(layer, clipped, path);
        }
        let (veils, unseen) = (self.veils.len(), self.first_unseen);
        self.first_unseen = self.shares.len();
        let made = self.seen_run(layer, clipped, path);
        self.first_unseen = unseen;
        self.veils.truncate(veils);
        let mut made = made?;
        made.iter_mut().for_each(|layer| layer.visible = false);
        Ok(made)
    }

    fn seen_run(&mut self, layer: &'a Layer<'a>, clipped: &'a [Layer<'a>], path: &str) -> Result<Vec<vector::Layer>> {
        let own = join(path, &layer.name);
        let named = |items: Vec<Item>| vector::Layer { name: layer.name.clone(), visible: true, locked: layer.is_locked, items };
        if let What::Change(name) = layer.what {
            let mut made = self.each(clipped, path)?;
            let what = match Change::read(name, layer, self.photo) {
                _ if layer.is_hidden => "hidden adjustment left out",
                None => "adjustment left out",
                Some(change) => {
                    self.veils.push(Veil::Change { change, layer, under: Vec::new() });
                    "adjustment written into the colours of the layers below it"
                }
            };
            self.lose(&own, what);
            made.retain(|layer| !layer.items.is_empty());
            return Ok(made);
        }
        let has_clipped = clipped.iter().any(|layer| !layer.is_hidden);
        if is_one(layer, has_clipped) {
            if has_clipped {
                self.lose(&own, "what is clipped to it written into its picture");
            }
            let mut made = Vec::new();
            for hidden in clipped.iter().rev().filter(|layer| layer.is_hidden) {
                made.extend(self.run(hidden, &[], path)?);
            }
            made.push(named(self.one(layer, clipped, &own)?));
            return Ok(made);
        }
        if !has_clipped {
            let mut made = self.each(clipped, path)?;
            let items = match &layer.what {
                What::Group(group) => self.group(layer, group, &own)?,
                _ => self.one(layer, &[], &own)?,
            };
            made.push(named(items));
            return Ok(made);
        }
        self.clipped(layer, clipped, path, &own)
    }

    fn each(&mut self, layers: &'a [Layer<'a>], path: &str) -> Result<Vec<vector::Layer>> {
        let mut made = Vec::new();
        for layer in layers.iter().rev() {
            made.extend(self.run(layer, &[], path)?);
        }
        Ok(made)
    }

    /// Layers that show only where the one below them does.
    fn clipped(&mut self, layer: &'a Layer<'a>, clipped: &'a [Layer<'a>], path: &str, own: &str) -> Result<Vec<vector::Layer>> {
        let named = |items: Vec<Item>| vector::Layer { name: layer.name.clone(), visible: true, locked: layer.is_locked, items };
        self.tell(layer, own);
        let Some(ready) = self.composer.ready(layer, &[], self.photo.place(), own)? else {
            // Nothing of the lowest one shows, and so nothing of the others.
            let mut hidden = self.each(clipped, path)?;
            hidden.iter_mut().for_each(|layer| layer.visible = false);
            hidden.push(named(Vec::new()));
            return Ok(hidden);
        };
        let (stuff, mut drawn) = (ready.stuff, ready.drawn);
        let within = std::mem::take(&mut drawn.within);
        let veils = self.veils.len();
        if !within.is_empty() {
            self.veils.push(Veil::Within(within, stuff.place));
        }
        let cover = self.over_the_picture(&stuff, layer.opacity * layer.fill);
        self.shares.push(Share { shown: 1.0, cover: Some(cover), rest: None, places: Vec::new(), has_cut: false });
        let mut made = self.each(clipped, path)?;
        let mut items = match &layer.what {
            What::Group(group) => {
                // The layers of the group take what is left as if they were one solid layer.
                let solid = self.over_the_picture(&stuff, 1.0).iter().map(|solid| 1.0 / solid.max(1e-3)).collect();
                self.shares.push(Share { shown: 1.0, cover: Some(solid), rest: None, places: Vec::new(), has_cut: false });
                let inside = self.inside(group, own);
                self.shares.pop();
                inside?
            }
            _ => {
                let numbers = self.photo.hue.numbers();
                let solid: Vec<_> = stuff.cover.iter().map(|cover| f32::from(*cover > 0.0)).collect();
                let dot = |_: usize, (x, y): (i32, i32), dot: &mut [f32]| {
                    stuff.paint.dot(x, y, &mut dot[..numbers]);
                    dot[numbers] = 1.0;
                };
                let painted = Painted { place: stuff.place, cover: &solid, dot: &dot };
                self.put(&painted, Mix::SOLID, Some(layer.name.as_str().into()))?.into_iter().collect()
            }
        };
        self.shares.pop();
        self.veils.truncate(veils);
        let under = self.below(layer, &drawn, &stuff, &stuff.thinned(layer.fill), None, own)?;
        items.splice(0..0, under);
        made.push(named(items));
        Ok(made)
    }

    /// How solid something is at each dot of the picture.
    fn over_the_picture(&self, stuff: &Stuff, opacity: f32) -> Vec<f32> {
        let whole = self.photo.place();
        let mut cover = vec![0.0; whole.width() * whole.height()];
        fill(&mut cover, whole.width(), |y, row| {
            if !(stuff.place.top..stuff.place.bottom).contains(&(y as i32)) {
                return;
            }
            let line = (y as i32 - stuff.place.top) as usize * stuff.place.width();
            for (x, cover) in row.iter_mut().enumerate() {
                if (stuff.place.left..stuff.place.right).contains(&(x as i32)) {
                    *cover = stuff.cover[line + (x as i32 - stuff.place.left) as usize] * opacity;
                }
            }
        });
        cover
    }

    /// The layers of a group, the lowest first.
    fn inside(&mut self, group: &'a Group<'a>, own: &str) -> Result<Vec<Item>> {
        let mut items = Vec::new();
        for layer in self.layers(&group.layers, own)? {
            if layer.items.is_empty() {
                continue;
            }
            if layer.visible {
                if layer.locked {
                    self.lose(&join(own, &layer.name), "lock of a layer left out");
                }
                items.push(together(layer.name.as_str().into(), layer.items));
            } else {
                let name = join(own, &layer.name);
                self.lose(&name, "hidden layer in a group written as a layer of its own");
                self.aside.push(vector::Layer { name, ..layer });
            }
        }
        items.reverse();
        Ok(items)
    }

    fn group(&mut self, layer: &'a Layer<'a>, group: &'a Group<'a>, own: &str) -> Result<Vec<Item>> {
        self.tell(layer, own);
        let first = self.veils.len();
        let place = self.photo.place();
        let has_effects = Effects::of(layer).is_some();
        let ready = if has_effects { self.composer.ready(layer, &[], place, own)? } else { None };
        let (stuff, mut drawn) = ready.map(|ready| (Some(ready.stuff), ready.drawn)).unwrap_or_default();
        if let Some(stuff) = &stuff
            && !drawn.within.is_empty()
        {
            self.veils.push(Veil::Within(std::mem::take(&mut drawn.within), stuff.place));
        }
        let shown = layer.opacity * layer.fill;
        let cover = self.composer.masked(layer, place)?;
        let is_share = shown < 1.0 || cover.is_some();
        if is_share {
            let cover = cover.map(|cover| cover.into_iter().map(|cover| cover * shown).collect());
            self.shares.push(Share { shown, cover, rest: None, places: Vec::new(), has_cut: false });
        }
        let items = self.inside(group, own);
        if is_share && self.shares.pop().is_some_and(|share| share.has_cut) {
            self.lose(own, "its opacity or mask written into its layers, which are cut out where others hide them");
        }
        if group.is_through && !has_effects {
            for veil in &mut self.veils[first..] {
                if let (Veil::Change { under, .. }, true) = (veil, is_share) {
                    under.push(layer);
                }
            }
        } else {
            self.veils.truncate(first);
        }
        let mut items = items?;
        if let Some(stuff) = &stuff {
            let under = self.below(layer, &drawn, stuff, &stuff.thinned(layer.fill), None, own)?;
            items.splice(0..0, under);
        }
        Ok(items)
    }

    /// Says what a layer cannot keep.
    fn tell(&mut self, layer: &Layer, own: &str) {
        match layer.what {
            What::Text => self.lose(own, "text written as a picture"),
            What::Placed => self.lose(own, "smart object written as a picture"),
            _ => {}
        }
        if layer.mask.as_ref().is_some_and(|mask| !mask.is_off) {
            self.lose(own, "mask written into the picture");
        }
    }

    /// A layer that becomes one object, together with what is clipped to it.
    fn one(&mut self, layer: &'a Layer<'a>, clipped: &'a [Layer<'a>], own: &str) -> Result<Vec<Item>> {
        let mixed = self.mixed.remove(&key(layer));
        let is_free = clipped.is_empty() && self.shares.iter().all(|share| share.cover.is_none() && share.places.is_empty());
        if is_free
            && mixed.is_none()
            && let Some(shapes) = self.shape(layer, own)?
        {
            return Ok(shapes);
        }
        // The edges of text mix in a way of their own, which is no reason to give up the text.
        if is_free
            && (mixed.is_none() || layer.blend == document::Blend::Normal && !cuts(layer))
            && let Some(lines) = self.text(layer, own)?
        {
            return Ok(lines);
        }
        self.tell(layer, own);
        if mixed.is_none()
            && clipped.is_empty()
            && let Some(picture) = self.unchanged(layer, own)?
        {
            return Ok(picture.into_iter().collect());
        }
        if let What::Group(group) = &layer.what
            && clipped.is_empty()
        {
            let is_open = open_group(&group.layers, true);
            let blend = "group written as one picture: its blend mode works on all of it";
            self.lose(own, if is_open { "group written as one picture: a layer in it cuts a hole into it" } else { blend });
        }
        let Some(ready) = self.composer.ready(layer, clipped, self.around(layer), own)? else { return Ok(Vec::new()) };
        let (stuff, drawn) = (ready.stuff, ready.drawn);
        let numbers = self.photo.hue.numbers();
        let name: Name = layer.name.as_str().into();
        if !drawn.below.is_empty() || !drawn.within.is_empty() {
            self.lose(own, "effects written as pictures");
        }

        let (picture, solid) = if let Some(mixed) = mixed {
            if cuts(layer) {
                self.lose(own, "what shows through it written into its picture");
            } else if layer.blend != document::Blend::Normal || layer.ranges.is_some() {
                self.lose(own, "blend mode written into its colours, which fit only what lies below it now");
            }
            let dot = |_: usize, (x, y): (i32, i32), dot: &mut [f32]| {
                mixed.paint.dot(x, y, &mut dot[..numbers]);
                dot[numbers] = 1.0;
            };
            let painted = Painted { place: mixed.place, cover: &mixed.cover, dot: &dot };
            (self.put(&painted, Mix::SOLID, Some(name))?, stuff.thinned(1.0))
        } else {
            let blend = known(layer.blend).unwrap_or_else(|| {
                self.composer.lose(own, "blend mode written as one that comes near to it");
                near(layer.blend)
            });
            let has_thin_mode = thin(layer.blend, layer.fill, &mut [0.0; 4]);
            let is_plain = drawn.within.is_empty() && !has_thin_mode;
            let dot = |at: usize, place: (i32, i32), dot: &mut [f32]| {
                stuff.paint.dot(place.0, place.1, &mut dot[..numbers]);
                dot[numbers] = if is_plain || thin(layer.blend, layer.fill, &mut dot[..numbers]) { 1.0 } else { layer.fill };
                on_dot(&drawn.within, at, place, dot);
            };
            let opacity = layer.opacity * if is_plain { layer.fill } else { 1.0 };
            let mix = Mix { opacity: f64::from(opacity), blend };
            let picture = self.put(&Painted { place: stuff.place, cover: &stuff.cover, dot: &dot }, mix, Some(name))?;
            let mut solid = stuff.thinned(if is_plain { layer.fill } else { 1.0 });
            if !is_plain && !drawn.below.is_empty() {
                fill(&mut solid, stuff.place.width(), |row, solid| {
                    for (x, solid) in solid.iter_mut().enumerate() {
                        let mut own = [0.0; MOST];
                        let place = (stuff.place.left + x as i32, stuff.place.top + row as i32);
                        dot(row * stuff.place.width() + x, place, &mut own[..=numbers]);
                        *solid *= own[numbers];
                    }
                });
            }
            (picture, solid)
        };
        let mut items: Vec<_> = picture.into_iter().collect();
        let under = self.below(layer, &drawn, &stuff, &solid, None, own)?;
        items.splice(0..0, under);
        Ok(items)
    }

    /// Most layers are dots that nothing changes, and need no counting. Outside of these: `None`.
    fn unchanged(&mut self, layer: &Layer, own: &str) -> Result<Option<Option<Item>>> {
        let numbers = self.photo.hue.numbers();
        let has_mask = layer.mask.as_ref().is_some_and(|mask| !mask.is_off) || layer.outline.is_some();
        let is_plain = layer.blend == document::Blend::Normal || layer.fill >= 1.0;
        let blend = known(layer.blend).filter(|_| is_plain && layer.ranges.is_none());
        let has_dots = !matches!(layer.what, What::Group(_) | What::Change(_)) && !layer.place.is_empty() && layer.has_channel(0);
        let is_bare = self.veils.is_empty() && self.shares.is_empty() && !has_mask && Effects::of(layer).is_none();
        let (Some(blend), true) = (blend, has_dots && is_bare && self.photo.bits == 8 && self.colours.are_kept()) else {
            return Ok(None);
        };
        let area = layer.place.common(self.around(layer));
        let solid = self.photo.plane(layer, -1)?;
        let Some(place) = shown_in(area, |x, y| solid.as_ref().is_none_or(|solid| solid.line(y, x..x + 1)[0] > 0)) else {
            return Ok(Some(None));
        };
        let mut planes = Vec::new();
        for channel in 0..numbers as i16 {
            planes.extend(self.photo.plane(layer, channel)?);
        }
        if planes.len() < numbers {
            return Ok(None);
        }
        if planes.iter().chain(&solid).any(|plane| plane.is_cut) {
            self.lose(own, "the file ends before this layer does");
        }
        let image = self.colours.kept(place, &planes, solid.as_ref())?;
        let mix = Mix { opacity: f64::from(layer.opacity * layer.fill), blend };
        Ok(Some(Some(self.paper.picture(image, place, mix, Some(layer.name.as_str().into())))))
    }

    /// What hangs over the picture stays, but nothing far larger is made.
    fn around(&self, layer: &Layer) -> Place {
        let whole = self.photo.place();
        if matches!(layer.what, What::Fill(_)) && layer.place.is_empty() || !self.shares.is_empty() {
            return whole;
        }
        let (wide, high) = (whole.right, whole.bottom);
        Place { left: -wide, top: -high, right: 2 * wide, bottom: 2 * high }
    }

    /// The effects that lie under a layer, the lowest first. `solid` tells how solid the layer is at each dot, but for its
    /// opacity. With the outline of the layer, lines around it become lines.
    fn below(
        &mut self,
        layer: &Layer,
        drawn: &DrawnAll,
        stuff: &Stuff,
        solid: &[f32],
        outline: Option<(&[Segment], FillRule)>,
        own: &str,
    ) -> Result<Vec<Item>> {
        let DrawnAll { below, seen_through, .. } = drawn;
        let numbers = self.photo.hue.numbers();
        let mut items = Vec::new();
        // From the top down, as everything.
        for (number, drawn) in below.iter().enumerate().rev() {
            let blend = known(drawn.blend).unwrap_or_else(|| {
                self.composer.lose(own, "blend mode of an effect written as one that comes near to it");
                near(drawn.blend)
            });
            if let (Some(width), Some((path, rule))) = (drawn.line, outline)
                && layer.fill >= 1.0
                && layer.opacity >= 1.0
                // Else the line shows through what lies on it.
                && self.shares.iter().all(|share| share.shown >= 1.0)
            {
                let mut dot = (drawn.shade)(0, 0).0;
                self.change(&mut dot[..numbers]);
                let color = self.colours.color(&dot);
                let mix = Mix { opacity: f64::from(drawn.opacity), blend };
                items.push(Item::Shape(self.around_it(path, rule, width, color, mix)));
                continue;
            }
            let hides = if number < *seen_through { solid } else { &stuff.cover };
            let left = solid.iter().zip(hides).map(|(solid, hidden)| left_beside(*solid, *hidden, layer.opacity));
            let cover: Vec<_> = drawn.cover.iter().zip(left).map(|(cover, left)| cover * left).collect();
            let dot = |_: usize, (x, y): (i32, i32), dot: &mut [f32]| {
                let (color, solid) = (drawn.shade)(x, y);
                dot[..numbers].copy_from_slice(&color[..numbers]);
                dot[numbers] = solid;
            };
            let mix = Mix { opacity: f64::from(drawn.opacity * layer.opacity), blend };
            items.extend(self.put(&Painted { place: stuff.place, cover: &cover, dot: &dot }, mix, None)?);
        }
        items.reverse();
        Ok(items)
    }

    /// A line around a path, to lie under what the path itself is filled with.
    fn around_it(&self, path: &[Segment], rule: FillRule, width: f32, color: Color, mix: Mix) -> vector::Shape {
        let stroke = vector::Stroke {
            color,
            width: 2.0 * f64::from(width) * f64::midpoint(self.paper.step[0], self.paper.step[1]),
            cap: vector::Cap::Round,
            join: vector::Join::Round,
            miter_limit: 4.0,
            dashes: Vec::new(),
            dash_start: 0.0,
            overprint: false,
        };
        // Both parts of it would show where it is half clear.
        let fill = vector::Fill { paint: vector::Paint::Color(color), rule, overprint: false };
        vector::Shape { path: path.to_vec(), fill: (mix == Mix::SOLID).then_some(fill), stroke: Some(stroke), mix, name: None }
    }

    /// What the layers above make of a colour.
    fn change(&self, dot: &mut [f32]) {
        for veil in self.veils.iter().rev() {
            if let Veil::Change { change, layer, under } = veil {
                let mut laying = self.composer.laying(layer);
                under.iter().for_each(|group| laying.opacity *= group.opacity * group.fill);
                change.on(dot, laying);
            }
        }
    }

    /// How a layer is mixed with what lies below, if nothing changes it dot by dot.
    fn evenly(&self, layer: &Layer<'a>) -> Option<Mix> {
        let is_painted = |mask: &super::Mask| !mask.is_off && (!mask.is_from_outline || mask.is_painted());
        let is_soft = |mask: &super::Mask| mask.outline_feather > 0.0 || mask.outline_density < 1.0;
        let has_mask = layer.mask.as_ref().is_some_and(|mask| is_painted(mask) || is_soft(mask));
        let effects = Effects::of(layer);
        let blend = known(layer.blend)?;
        let has_special_fill = layer.fill < 1.0 && thin(layer.blend, layer.fill, &mut [0.0; 4]);
        if has_mask
            || has_special_fill
            || layer.ranges.is_some()
            || effects.as_ref().is_some_and(Effects::are_within)
            || !self.veils.iter().all(is_everywhere)
        {
            return None;
        }
        let shown: f32 = self.shares.iter().map(|share| share.shown).product();
        Some(Mix { opacity: f64::from(layer.opacity * layer.fill * shown), blend })
    }

    /// A text layer as lines of text, if they look like it.
    fn text(&mut self, layer: &'a Layer<'a>, own: &str) -> Result<Option<Vec<Item>>> {
        let (What::Text, Some(mix), Some(story)) = (&layer.what, self.evenly(layer), Story::read(layer)) else { return Ok(None) };
        let Some(ready) = self.composer.ready(layer, &[], self.around(layer), own)? else { return Ok(None) };
        let mut found = None;
        for story in story.ways() {
            match story.lines(&mut self.fonts, self.paper, &ready.stuff, Mix::SOLID) {
                Ok(sets) if self.is_text_like(&sets, layer, &ready.stuff, mix) => {
                    found = Some(sets);
                    break;
                }
                Err(Not::Found) => {
                    self.lose(own, "the layer's font is not on this computer");
                    return Ok(None);
                }
                Ok(_) | Err(Not::Followed) => {}
            }
        }
        let Some(sets) = found else { return Ok(None) };
        let numbers = self.photo.hue.numbers();
        let outline: Vec<Segment> = sets.iter().flat_map(|set| set.outline()).copied().collect();
        let mut items = Vec::new();
        for mut set in sets {
            self.change(&mut set.dot[..numbers]);
            items.push(Item::Text(vector::TextLine { color: self.colours.color(&set.dot), mix, ..set.line }));
        }
        if mix.blend == Blend::Normal {
            self.cover_below(&ready.stuff);
        }
        let outline = Some((&outline[..], FillRule::NonZero));
        let under = self.below(layer, &ready.drawn, &ready.stuff, &ready.stuff.thinned(layer.fill), outline, own)?;
        self.tell_below(&under, own);
        items.splice(0..0, under);
        Ok(Some(items))
    }

    /// Whether these lines look like the text that Photoshop drew, and none of them lies outside of it.
    fn is_text_like(&self, sets: &[Set], layer: &Layer, stuff: &Stuff, mix: Mix) -> bool {
        const BESIDE: f64 = 2.0;
        let (place, back) = (stuff.place, self.paper.matrix().inverse());
        let is_inside = |set: &Set| {
            Bounds::of_path(set.outline()).zip(back).is_some_and(|(area, back)| {
                let (first, last) = (back.apply(area.left, area.top), back.apply(area.right, area.bottom));
                first.x > f64::from(place.left) - BESIDE
                    && first.y > f64::from(place.top) - BESIDE
                    && last.x < f64::from(place.right) + BESIDE
                    && last.y < f64::from(place.bottom) + BESIDE
            })
        };
        let name = layer.name.as_str().into();
        let drawing = shape::Drawing { photo: self.photo, colours: &self.colours, paper: self.paper, mix, name };
        let items: Vec<Item> = sets
            .iter()
            .map(|set| Item::Text(vector::TextLine { color: self.colours.color(&set.dot), ..set.line.clone() }))
            .collect();
        !items.is_empty() && sets.iter().all(is_inside) && drawing.is_text_like(&items, stuff)
    }

    /// Says what the effects under a layer became.
    fn tell_below(&mut self, under: &[Item], own: &str) {
        if under.iter().any(|item| matches!(item, Item::Picture(_))) {
            self.lose(own, "effects written as pictures");
        }
        if under.iter().any(|item| matches!(item, Item::Shape(_))) {
            self.lose(own, "line around the layer written as a shape of its own");
        }
    }

    /// A layer as curves, if it is a shape and nothing changes it dot by dot.
    fn shape(&mut self, layer: &'a Layer<'a>, own: &str) -> Result<Option<Vec<Item>>> {
        let (What::Fill(_), Some(mix)) = (&layer.what, self.evenly(layer)) else { return Ok(None) };
        let Some(ready) = self.composer.ready(layer, &[], self.around(layer), own)? else { return Ok(None) };
        let drawing = shape::Drawing {
            photo: self.photo,
            colours: &self.colours,
            paper: self.paper,
            mix,
            name: layer.name.as_str().into(),
        };
        let Some(mut items) = drawing.curves(layer, &ready.stuff, &|dot: &mut [f32]| self.change(dot)) else { return Ok(None) };
        if mix.blend == Blend::Normal {
            self.cover_below(&ready.stuff);
        }
        let outline = match &items[..] {
            [Item::Shape(vector::Shape { path, fill: Some(fill), stroke: None, .. })] => Some((path.clone(), fill.rule)),
            _ => None,
        };
        let outline = outline.as_ref().map(|(path, rule)| (&path[..], *rule));
        let under = self.below(layer, &ready.drawn, &ready.stuff, &ready.stuff.thinned(layer.fill), outline, own)?;
        self.tell_below(&under, own);
        items.splice(0..0, under);
        Ok(Some(items))
    }

    /// Notes for the groups around it that something lies here.
    fn cover_below(&mut self, stuff: &Stuff) {
        let whole = self.photo.place();
        let Some(place) = (Painted { place: stuff.place, cover: &stuff.cover, dot: &|_, _, _| {} }).shown(whole) else { return };
        let mut solid = if self.shares.len() > self.first_unseen { self.over_the_picture(stuff, 1.0) } else { return };
        for share in self.shares.iter_mut().skip(self.first_unseen).rev() {
            let rest = share.rest.get_or_insert_with(|| vec![1.0; whole.width() * whole.height()]);
            rest.iter_mut().zip(&mut solid).for_each(|(rest, solid)| {
                *rest *= 1.0 - *solid;
                *solid *= share.shown;
            });
            share.places.push(place);
        }
    }

    /// Makes a picture of dots, with everything that was gathered on the way down.
    fn put(&mut self, painted: &Painted, mix: Mix, name: Option<Name>) -> Result<Option<Item>> {
        let whole = self.photo.place();
        let area = if self.shares.is_empty() { painted.place } else { painted.place.common(whole) };
        let Some(place) = painted.shown(area) else { return Ok(None) };
        let numbers = self.photo.hue.numbers();
        let step = numbers + 1;

        // One opacity will do as long as nothing lies above in the same group.
        let mut opacity = mix.opacity as f32;
        let is_free = |other: &Place| other.common(place).is_empty();
        let is_even = self.shares.iter().all(|share| share.cover.is_none() && share.places.iter().all(is_free));
        self.shares.iter().filter(|_| is_even).for_each(|share| opacity *= share.shown);
        let hides = mix.blend == Blend::Normal;
        for share in self.shares.iter_mut().skip(self.first_unseen).filter(|share| hides && share.rest.is_none()) {
            share.rest = Some(vec![1.0; whole.width() * whole.height()]);
        }

        let mut veils = Vec::new();
        for veil in self.veils.iter().rev() {
            veils.push(match veil {
                Veil::Change { change, layer, under } => {
                    let mut laying = self.composer.laying(layer);
                    let mut cover = self.composer.masked(layer, place)?;
                    for group in under {
                        laying.opacity *= group.opacity * group.fill;
                        if let Some(more) = self.composer.masked(group, place)? {
                            match &mut cover {
                                Some(cover) => cover.iter_mut().zip(more).for_each(|(cover, more)| *cover *= more),
                                None => cover = Some(more),
                            }
                        }
                    }
                    Ok((change, cover, laying))
                }
                Veil::Within(drawn, place) => Err((drawn, *place)),
            });
        }

        let mut making = Making::new(&self.colours, place)?;
        let (wide, high) = (painted.place.width(), place.height());
        for from in (0..high).step_by(BAND) {
            let band = band(place, from);
            let mut sheet = Sheet::clear(band, numbers)?;
            sheet.rows(|x, y, dot| {
                let at = (y - painted.place.top) as usize * wide + (x - painted.place.left) as usize;
                if painted.cover[at] > 0.0 {
                    (painted.dot)(at, (x, y), dot);
                    dot[numbers] *= painted.cover[at];
                }
            });
            for veil in &veils {
                match veil {
                    Ok((change, cover, laying)) => {
                        let first = from * band.width();
                        let cover = cover.as_ref().map(|cover| &cover[first..first + band.width() * band.height()]);
                        change.apply(&mut sheet, cover, *laying);
                    }
                    Err((drawn, place)) => sheet.each(*place, |at, spot, dot| {
                        let solid = std::mem::replace(&mut dot[numbers], 1.0);
                        on_dot(drawn, at, spot, dot);
                        dot[numbers] = solid;
                    }),
                }
            }
            let first = self.first_unseen;
            let has_shares = !self.shares.is_empty();
            for (spot, dot) in sheet.dots.chunks_exact_mut(step).enumerate().filter(|_| has_shares) {
                let (x, y) = (band.left as usize + spot % band.width(), band.top as usize + spot / band.width());
                let at = y * whole.width() + x;
                // How solid it is within each group, the innermost first.
                let mut solid = dot[numbers] * mix.opacity as f32;
                for (number, share) in self.shares.iter_mut().enumerate().rev().filter(|_| dot[numbers] > 0.0) {
                    let after = share.solid(at, solid);
                    if let (true, true, Some(rest)) = (hides, number >= first, &mut share.rest) {
                        rest[at] *= 1.0 - solid;
                    }
                    solid = after;
                }
                if !is_even {
                    dot[numbers] = solid;
                }
            }
            making.add(&sheet.dots);
        }
        self.shares.iter_mut().for_each(|share| share.has_cut |= !share.places.iter().all(is_free));
        for share in self.shares.iter_mut().skip(self.first_unseen).filter(|_| hides) {
            share.places.push(place);
        }
        let image = making.finish();
        let mix = Mix { opacity: f64::from(if is_even { opacity } else { 1.0 }), blend: mix.blend };
        Ok(Some(self.paper.picture(image, place, mix, name)))
    }
}

impl Painted<'_> {
    /// The box around everything that shows in a place.
    fn shown(&self, area: Place) -> Option<Place> {
        let Place { left, top, .. } = self.place;
        // Less than half a step of 255 does not show.
        let shows = |x: i32, y: i32| self.cover[(y - top) as usize * self.place.width() + (x - left) as usize] > 0.5 / 255.0;
        shown_in(area.common(self.place), shows)
    }
}

/// The box around everything that shows in a place.
fn shown_in(area: Place, shows: impl Fn(i32, i32) -> bool + Sync) -> Option<Place> {
    let ends = beside(area.height(), |row| {
        let shows = |x: &i32| shows(*x, area.top + row as i32);
        Some(((area.left..area.right).find(shows)?, (area.left..area.right).rev().find(shows)?))
    });
    let shown = |(row, ends): (usize, &Option<(i32, i32)>)| ends.map(|_| area.top + row as i32);
    let top = ends.iter().enumerate().find_map(shown)?;
    let bottom = ends.iter().enumerate().rev().find_map(shown)? + 1;
    let left = ends.iter().flatten().map(|(left, _)| *left).min()?;
    let right = ends.iter().flatten().map(|(_, right)| *right).max()? + 1;
    Some(Place { left, top, right, bottom })
}

/// Whether it changes every dot in the same way.
fn is_everywhere(veil: &Veil) -> bool {
    let is_bare = |layer: &Layer| layer.mask.as_ref().is_none_or(|mask| mask.is_off) && layer.outline.is_none();
    match veil {
        Veil::Change { layer, under, .. } => is_bare(layer) && under.iter().all(|group| is_bare(group)),
        Veil::Within(..) => false,
    }
}

/// What is known on the way down about the layers above.
#[derive(Clone, Copy, Default)]
struct Marking {
    /// One of them changes the colours below it.
    is_changed: bool,
    /// They lie in a group that is half clear.
    is_thin: bool,
    /// They lie in a group that is mixed by itself first.
    is_apart: bool,
    /// Text mixes in a way of its own.
    has_text: bool,
}

/// Finds the layers that have to be mixed with what lies below them, as a drawing would mix them otherwise. Says whether
/// colours are changed below these layers too.
fn mark(layers: &[Layer], mut state: Marking, wanted: &mut HashMap<Key, bool>) -> bool {
    let mut runs = Vec::new();
    let mut at = 0;
    while at < layers.len() {
        let count = clipped(layers, at);
        runs.push((&layers[at], &layers[at + 1..][..count]));
        at += 1 + count;
    }
    for (layer, clipped) in runs.into_iter().rev().filter(|(layer, _)| !layer.is_hidden) {
        let each = |mut state: Marking, wanted: &mut HashMap<Key, bool>| {
            for layer in clipped.iter().rev() {
                state.is_changed = mark(std::slice::from_ref(layer), state, wanted);
            }
            state.is_changed
        };
        if let What::Change(_) = layer.what {
            each(state, wanted);
            state.is_changed = true;
            continue;
        }
        let has_clipped = clipped.iter().any(|layer| !layer.is_hidden);
        let group = if let What::Group(group) = &layer.what { Some(group) } else { None };
        if is_one(layer, has_clipped) || group.is_none() && !has_clipped {
            let is_odd = known(layer.blend).is_none()
                || layer.blend != document::Blend::Normal && (state.is_changed || state.is_thin || has_effects_within(layer));
            let is_text = state.has_text && matches!(layer.what, What::Text);
            if is_odd || is_text || layer.ranges.is_some() || cuts(layer) {
                wanted.insert(key(layer), false);
            } else if layer.blend != document::Blend::Normal && state.is_apart {
                wanted.insert(key(layer), true);
            }
            continue;
        }
        let is_thin = state.is_thin || layer.opacity * layer.fill < 1.0;
        let mut inner = Marking { is_thin, is_apart: false, ..state };
        if has_clipped {
            inner.is_changed = each(inner, wanted);
        }
        if let Some(group) = group {
            let is_through = is_through(layer, group) && !has_clipped;
            let is_changed = mark(&group.layers, Marking { is_apart: state.is_apart || !is_through, ..inner }, wanted);
            state.is_changed |= is_changed && is_through;
        }
    }
    state.is_changed
}

/// Whether the layers of a group lie on what is below it, as if there were no group.
fn is_through(layer: &Layer, group: &Group) -> bool {
    group.is_through && !cuts(layer) && Effects::of(layer).is_none()
}

fn has_effects_within(layer: &Layer) -> bool {
    Effects::of(layer).is_some_and(|effects| effects.are_within())
}

/// Whether a group, or a layer with others clipped to it, only looks right as a single picture.
fn is_one(layer: &Layer, has_clipped: bool) -> bool {
    let is_through = matches!(&layer.what, What::Group(group) if is_through(layer, group));
    if matches!(&layer.what, What::Group(group) if !is_through && open_group(&group.layers, true)) {
        return true;
    }
    let has_parts = has_clipped || matches!(layer.what, What::Group(_));
    let has_mode = layer.blend != document::Blend::Normal && !is_through;
    has_parts && (layer.ranges.is_some() || has_mode || cuts(layer))
        || has_clipped && layer.fill < 1.0 && has_effects_within(layer)
}

/// The same way of mixing in a drawing.
fn known(blend: document::Blend) -> Option<Blend> {
    use document::Blend as Own;
    Some(match blend {
        Own::Normal => Blend::Normal,
        Own::Multiply => Blend::Multiply,
        Own::Screen => Blend::Screen,
        Own::Overlay => Blend::Overlay,
        Own::Darken => Blend::Darken,
        Own::Lighten => Blend::Lighten,
        Own::ColorDodge => Blend::ColorDodge,
        Own::ColorBurn => Blend::ColorBurn,
        Own::HardLight => Blend::HardLight,
        Own::SoftLight => Blend::SoftLight,
        Own::Difference => Blend::Difference,
        Own::Exclusion => Blend::Exclusion,
        Own::Hue => Blend::Hue,
        Own::Saturation => Blend::Saturation,
        Own::Color => Blend::Color,
        Own::Luminosity => Blend::Luminosity,
        _ => return None,
    })
}

fn near(blend: document::Blend) -> Blend {
    use document::Blend as Own;
    match blend {
        Own::LinearBurn | Own::Subtract => Blend::Multiply,
        Own::Add => Blend::Screen,
        Own::Divide => Blend::ColorDodge,
        Own::VividLight | Own::LinearLight | Own::PinLight | Own::HardMix => Blend::HardLight,
        Own::DarkerColor => Blend::Darken,
        Own::LighterColor => Blend::Lighten,
        _ => known(blend).unwrap_or(Blend::Normal),
    }
}

fn join(path: &str, name: &str) -> String {
    if path.is_empty() { name.to_owned() } else { format!("{path}/{name}") }
}

/// One object that is called like the layer.
fn together(name: Name, items: Vec<Item>) -> Item {
    match <[Item; 1]>::try_from(items) {
        Ok([Item::Picture(picture)]) => Item::Picture(Picture { name: Some(name), ..picture }),
        Ok([Item::Shape(shape)]) => Item::Shape(vector::Shape { name: Some(name), ..shape }),
        Ok(items) => Item::Group(vector::Group { name: Some(name), items: items.into(), ..vector::Group::default() }),
        Err(items) => Item::Group(vector::Group { name: Some(name), items, ..vector::Group::default() }),
    }
}
