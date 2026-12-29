//! Effects: shadows, blurs, light and whatever else a filter does with what an element shows. Where the element itself
//! lies unchanged on top of its shadow, it stays a drawing and only the shadow becomes dots.

use std::collections::{BTreeSet, HashMap};
use std::io;
use std::mem::take;
use std::rc::Rc;

use super::effects::{CLEAR, Clouds, Dots, Edge, Lamp, Lead, Shine, Weave, thinned, whole};
use super::lay::{EFFECTS, List, Paper, boxed, exact, part_of, region};
use super::paint::Look;
use super::shape::{Room, Side, fitted, numbers, rectangle};
use super::style::{Style, Tone, Tree, share};
use crate::document::Blend;
use crate::matrix::{Bounds, Matrix};
use crate::pdf::{Choices, read};
use crate::profile::light;
use crate::raster::{Canvas, Space, pixels_of};
use crate::vector::Point;
use crate::xml::Element;

/// What a step of an effect gave.
#[derive(Clone)]
struct Shown {
    dots: Rc<Dots>,
    /// Whether the element as it is lies on top of them.
    has_top: bool,
    /// Where it may be, in dots.
    area: [f64; 4],
}

/// One effect after the other.
enum Step<'a> {
    Filter(&'a Element),
    Named(String, String),
}

/// Where the dots of an effect lie.
#[derive(Clone, Copy)]
struct Grid {
    /// In the numbers of the element.
    area: Bounds,
    width: usize,
    height: usize,
}

impl Grid {
    /// How many dots one of the numbers has, across and down.
    fn fine(&self) -> (f64, f64) {
        let Bounds { left, bottom, right, top } = self.area;
        (self.width as f64 / (right - left), self.height as f64 / (top - bottom))
    }

    fn dots_of(&self, Bounds { left, bottom, right, top }: Bounds) -> [f64; 4] {
        let (across, down) = self.fine();
        let (x, y) = (self.area.left, self.area.bottom);
        [(left - x) * across, (bottom - y) * down, (right - x) * across, (top - y) * down]
    }

    fn whole(&self) -> [f64; 4] {
        [0.0, 0.0, self.width as f64, self.height as f64]
    }
}

fn functions<'a>(tree: &Tree<'a>, told: &str) -> Option<Vec<Step<'a>>> {
    let mut steps = Vec::new();
    let mut rest = told.trim();
    while !rest.is_empty() {
        let (name, after) = rest.split_once('(')?;
        let mut depth = 1;
        let end = after.find(|sign: char| {
            depth += i32::from(sign == '(') - i32::from(sign == ')');
            depth == 0
        })?;
        let (inside, name) = (&after[..end], name.trim().to_ascii_lowercase());
        rest = after[end + 1..].trim_start();
        if name == "url" {
            let inside = inside.trim().trim_matches(['"', '\'']);
            steps.push(Step::Filter(tree.by_id(inside.strip_prefix('#')?).filter(|filter| filter.is("filter"))?));
        } else {
            steps.push(Step::Named(name, inside.to_owned()));
        }
    }
    (!steps.is_empty()).then_some(steps)
}

/// `2px 4px 3px red` in any order of the colour and the lengths: the way, the softness and the colour.
fn shadow(told: &str, room: &Room, own: Tone) -> ([f64; 3], Tone) {
    let mut lengths = Vec::new();
    let mut colour = String::new();
    let mut depth = 0;
    for part in told.split_ascii_whitespace() {
        let length = if depth == 0 && colour.is_empty() || lengths.is_empty() { room.length(part, Side::Both) } else { None };
        match length {
            Some(length) if depth == 0 && lengths.len() < 3 => lengths.push(length),
            _ => {
                depth += part.matches('(').count() as i32 - part.matches(')').count() as i32;
                colour += part;
                colour.push(' ');
            }
        }
    }
    lengths.resize(3, 0.0);
    ([lengths[0], lengths[1], lengths[2].max(0.0)], Tone::read(&colour, own).unwrap_or(own))
}

/// The table for one of the short names that style sheets have for a change of colours.
fn table(name: &str, by: f64) -> Option<[f64; 20]> {
    let grey = |r: [f64; 3], g: [f64; 3], b: [f64; 3]| {
        let row = |[x, y, z]: [f64; 3]| [x, y, z, 0.0, 0.0];
        let mut all = [0.0; 20];
        [row(r), row(g), row(b), [0.0, 0.0, 0.0, 1.0, 0.0]].concat().into_iter().zip(&mut all).for_each(|(from, to)| *to = from);
        all
    };
    Some(match name {
        "saturate" => grey(
            [0.213 + 0.787 * by, 0.715 - 0.715 * by, 0.072 - 0.072 * by],
            [0.213 - 0.213 * by, 0.715 + 0.285 * by, 0.072 - 0.072 * by],
            [0.213 - 0.213 * by, 0.715 - 0.715 * by, 0.072 + 0.928 * by],
        ),
        "grayscale" => return table("saturate", 1.0 - by.min(1.0)),
        "sepia" => {
            let less = 1.0 - by.min(1.0);
            let part = |own: f64, all: f64| all + (own - all) * less;
            grey(
                [part(1.0, 0.393), part(0.0, 0.769), part(0.0, 0.189)],
                [part(0.0, 0.349), part(1.0, 0.686), part(0.0, 0.168)],
                [part(0.0, 0.272), part(0.0, 0.534), part(1.0, 0.131)],
            )
        }
        // In degrees.
        "hue-rotate" => {
            let (sin, cos) = by.to_radians().sin_cos();
            grey(
                [0.213 + cos * 0.787 - sin * 0.213, 0.715 - cos * 0.715 - sin * 0.715, 0.072 - cos * 0.072 + sin * 0.928],
                [0.213 - cos * 0.213 + sin * 0.143, 0.715 + cos * 0.285 + sin * 0.14, 0.072 - cos * 0.072 - sin * 0.283],
                [0.213 - cos * 0.213 - sin * 0.787, 0.715 - cos * 0.715 + sin * 0.715, 0.072 + cos * 0.928 + sin * 0.072],
            )
        }
        _ => return None,
    })
}

fn degrees(told: &str) -> f64 {
    let number = numbers(told).first().copied().unwrap_or(0.0);
    let unit = told.trim().trim_start_matches(|sign: char| !sign.is_ascii_alphabetic());
    match unit {
        "rad" => number.to_degrees(),
        "turn" => number * 360.0,
        "grad" => number * 0.9,
        _ => number,
    }
}

fn blend_of(name: &str) -> Blend {
    match name {
        "multiply" => Blend::Multiply,
        "screen" => Blend::Screen,
        "overlay" => Blend::Overlay,
        "darken" => Blend::Darken,
        "lighten" => Blend::Lighten,
        "color-dodge" => Blend::ColorDodge,
        "color-burn" => Blend::ColorBurn,
        "hard-light" => Blend::HardLight,
        "soft-light" => Blend::SoftLight,
        "difference" => Blend::Difference,
        "exclusion" => Blend::Exclusion,
        "hue" => Blend::Hue,
        "saturation" => Blend::Saturation,
        "color" => Blend::Color,
        "luminosity" => Blend::Luminosity,
        _ => Blend::Normal,
    }
}

impl<'a> Paper<'_, 'a> {
    /// Paints the element with its effect. False if there is none, and the element should be painted as it is.
    pub fn filtered(
        &mut self,
        told: &str,
        element: &'a Element,
        style: &Style,
        room: &Room,
        look: &Look,
        out: &mut String,
    ) -> io::Result<bool> {
        let tree = self.tree;
        let Some(steps) = style.settled(told).and_then(|told| functions(tree, &told)) else { return Ok(false) };
        let around = self.extent(element, style, room);
        let Some(grid) = self.grid(&steps, around, style, room) else {
            // An effect without a place shows nothing.
            return Ok(true);
        };
        let Some(source) = self.alone(grid, |paper, out| paper.painted(element, style, room, &Look::default(), out))? else {
            self.lose(EFFECTS);
            return Ok(false);
        };
        let source = Rc::new(source);
        let clear = Rc::new(Dots::new(grid.width, grid.height, false, CLEAR));
        let mut shown = Shown { dots: Rc::clone(&clear), has_top: true, area: grid.whole() };
        let mut is_cut = false;
        for step in steps {
            let effect = Effect { source: &source, before: shown, grid, around, room, style };
            shown = match step {
                Step::Filter(filter) => {
                    let square = around.map(super::lay::square);
                    let of_box = tree.get(filter, "filterUnits") != Some("userSpaceOnUse");
                    let area = region(tree, filter, room, if of_box { square } else { None }, [-0.1, -0.1, 1.2, 1.2]);
                    let area = grid.dots_of(Bounds::of_path(&area).unwrap_or(grid.area));
                    is_cut = true;
                    self.steps(filter, &effect, area)?
                }
                Step::Named(name, told) => effect.named(&name, &told),
            };
        }
        if !shown.has_top && shown.dots.is_clear() {
            return Ok(true);
        }
        let under = (!shown.dots.is_clear()).then(|| shown.dots.counted(false));
        let reaches_edge = is_cut && {
            let [left, top, right, bottom] = shown.area;
            let has = |x: f64, y: f64| source.at(x as isize, y as isize)[3] > 0.0;
            let (right, bottom) = (right.min(grid.width as f64) - 1.0, bottom.min(grid.height as f64) - 1.0);
            let (left, top) = (left.max(0.0), top.max(0.0));
            (left as usize..=right.max(0.0) as usize).any(|x| has(x as f64, top) || has(x as f64, bottom))
                || (top as usize..=bottom.max(0.0) as usize).any(|y| has(left, y as f64) || has(right, y as f64))
        };
        let (outer, inner) = if under.is_some() && shown.has_top || reaches_edge {
            (look.clone(), Look::default())
        } else {
            (Look::default(), look.clone())
        };
        self.grouped(&outer, out, |paper, out| {
            if let Some(under) = under {
                paper.dots(&under, grid, &inner, out)?;
            }
            if !shown.has_top {
                return Ok(());
            }
            if !reaches_edge {
                return paper.painted(element, style, room, &inner, out);
            }
            let state = paper.spot.state.clone();
            let (across, down) = grid.fine();
            let [left, top, right, bottom] = shown.area;
            let sides =
                [left / across + grid.area.left, top / down + grid.area.bottom, (right - left) / across, (bottom - top) / down];
            *out += "q\n";
            paper.put_path(&rectangle(sides, (0.0, 0.0)), out);
            *out += "W n\n";
            paper.painted(element, style, room, &inner, out)?;
            *out += "Q\n";
            paper.spot.state = state;
            Ok(())
        })?;
        Ok(true)
    }

    /// Where the effect can be seen, and how many dots it gets there.
    fn grid(&self, steps: &[Step], around: Option<Bounds>, style: &Style, room: &Room) -> Option<Grid> {
        const DOTS_AN_INCH: f64 = 300.0;
        const MOST_DOTS: f64 = 6e6;
        let tree = self.tree;
        let mut area: Option<Bounds> = None;
        // How far a dot has an effect.
        let mut reach = 0.0;
        for step in steps {
            match step {
                Step::Filter(filter) => {
                    let of_box = tree.get(filter, "filterUnits") != Some("userSpaceOnUse");
                    let square = if of_box { Some(super::lay::square(around?)) } else { None };
                    let own = Bounds::of_path(&region(tree, filter, room, square, [-0.1, -0.1, 1.2, 1.2]))?;
                    area = Some(area.map_or(own, |area| area.with(own)));
                    reach += (own.right - own.left).max(own.top - own.bottom);
                }
                Step::Named(name, told) => match name.as_str() {
                    "blur" => reach += 3.0 * room.length(told, Side::Both).unwrap_or(0.0),
                    "drop-shadow" => {
                        let ([across, down, soft], _) = shadow(told, room, style.tone);
                        reach += across.abs().max(down.abs()) + 3.0 * soft;
                    }
                    _ => {}
                },
            }
        }
        let area = match area {
            Some(area) => area,
            None => {
                let around = around?;
                // Lines of what stands inside may reach beyond its box.
                let more = (around.right - around.left).max(around.top - around.bottom) * 0.1 + style.width * style.miter_limit;
                around.grown(more + reach)
            }
        };
        let area = area.common(self.seen().grown(reach));
        let (wide, high) = (area.right - area.left, area.top - area.bottom);
        if wide <= 0.0 || high <= 0.0 {
            return None;
        }
        let Matrix([a, b, c, d, ..]) = self.spot.page;
        let (across, down) = (a.hypot(b) * DOTS_AN_INCH / 72.0, c.hypot(d) * DOTS_AN_INCH / 72.0);
        let less = (MOST_DOTS / (wide * across * high * down)).sqrt().min(1.0);
        let count = |side: f64, fine: f64| (side * fine * less).ceil().max(1.0) as usize;
        Some(Grid { area, width: count(wide, across), height: count(high, down) })
    }

    /// Something painted for itself, as dots.
    fn alone(&mut self, grid: Grid, paint: impl FnOnce(&mut Self, &mut String) -> io::Result<()>) -> io::Result<Option<Dots>> {
        let Bounds { left, bottom, right, top } = grid.area;
        let scale = self.spot.page.scale();
        let (wide, high) = ((right - left) * scale, (top - bottom) * scale);
        let page = Matrix([scale, 0.0, 0.0, -scale, -left * scale, top * scale]);
        let area = Bounds { left: 0.0, bottom: 0.0, right: wide, top: high };
        let mut paper = Self::new(self.tree, self.beside, self.scratch, self.base.clone(), page, area)?;
        paper.fonts = take(&mut self.fonts);
        let used: Vec<_> = paper.fonts.faces.iter_mut().map(|face| take(&mut face.used)).collect();
        paper.open.clone_from(&self.open);
        (paper.depth, paper.left, paper.uses) = (self.depth, self.left, self.uses);
        let mut content = format!("{} cm\n", exact(page));
        paint(&mut paper, &mut content)?;
        self.left = paper.left;
        for what in take(&mut paper.losses) {
            self.lose(&what);
        }
        let (file, fonts) = paper.closed(&content)?;
        self.fonts = fonts;
        let used = used.into_iter().chain(std::iter::repeat_with(BTreeSet::new));
        self.fonts.faces.iter_mut().zip(used).for_each(|(face, used)| face.used = used);
        let Ok((drawing, _)) = read(file, "", Choices { text_as_curves: true, ..Choices::default() }) else {
            // A page on which nothing is painted.
            return Ok(Some(Dots::new(grid.width, grid.height, false, CLEAR)));
        };
        let size = (grid.width as u32, grid.height as u32);
        let Some(mut canvas) = Canvas::new(pixels_of(area, size), size, Space::Rgb) else { return Ok(None) };
        for layer in drawing.pages.iter().flat_map(|page| &page.layers).filter(|layer| layer.visible) {
            canvas.draw(&layer.items);
        }
        let all = canvas.dots().iter().map(|[r, g, b, _, a]| [*r, *g, *b, *a]).collect();
        Ok(Some(Dots { width: grid.width, height: grid.height, all, is_light: false }))
    }

    /// Paints dots where they lie.
    fn dots(&mut self, dots: &Dots, grid: Grid, look: &Look, out: &mut String) -> io::Result<()> {
        let is_seen = |x: usize, y: usize| dots.all[y * dots.width + x][3] >= 0.5 / 255.0;
        let rows: Vec<usize> = (0..dots.height).filter(|y| (0..dots.width).any(|x| is_seen(x, *y))).collect();
        let columns: Vec<usize> = (0..dots.width).filter(|x| (0..dots.height).any(|y| is_seen(*x, y))).collect();
        let (Some(&left), Some(&right), Some(&top), Some(&bottom)) = (columns.first(), columns.last(), rows.first(), rows.last())
        else {
            return Ok(());
        };
        let (width, height) = (right + 1 - left, bottom + 1 - top);
        let (mut colours, mut covers) = (Vec::with_capacity(width * height * 3), Vec::with_capacity(width * height));
        let level = |part: f32| (part * 255.0 + 0.5) as u8;
        let mut last = [0; 3];
        for y in top..=bottom {
            for dot in &dots.all[y * dots.width + left..][..width] {
                // The colour goes on into what is clear, as some readers mix it with what lies beside.
                if dot[3] >= 0.5 / 255.0 {
                    last = whole(*dot).map(level);
                }
                colours.extend(last);
                covers.push(level(dot[3]));
            }
        }
        let entries = |space: &str| {
            format!(
                "/Type/XObject/Subtype/Image/Width {width}/Height {height}/ColorSpace/{space}/BitsPerComponent 8/Filter/FlateDecode"
            )
        };
        let mask = if covers.iter().all(|cover| *cover == 255) {
            String::new()
        } else {
            let id = self.writer.stream(entries("DeviceGray"), &self.writer.pressed(&covers))?;
            format!("/SMask {id} 0 R")
        };
        let id = self.writer.stream(entries("DeviceRGB") + &mask, &self.writer.pressed(&colours))?;
        let name = self.name(List::Object, id);
        let (across, down) = grid.fine();
        let place = Matrix([
            width as f64 / across,
            0.0,
            0.0,
            -(height as f64) / down,
            grid.area.left + left as f64 / across,
            grid.area.bottom + (top + height) as f64 / down,
        ]);
        self.set_state(look, 1.0, None, out)?;
        *out += &format!("q {} cm /{name} Do Q\n", exact(place));
        Ok(())
    }

    /// Goes through the steps of a filter.
    fn steps(&mut self, filter: &'a Element, effect: &Effect, area: [f64; 4]) -> io::Result<Shown> {
        const MOST: usize = 200;
        let tree = self.tree;
        // What it does not say itself, another may say.
        let filter = if filter.children().next().is_none() { tree.linked(filter).unwrap_or(filter) } else { filter };
        let of_filter = self.base.of(tree, filter, effect.room);
        let own = effect.before.cut(effect, area);
        let mut names: HashMap<String, Shown> = HashMap::new();
        let mut last = own.clone();
        for step in filter.children().filter(|step| step.local().starts_with("fe")).take(MOST) {
            let maker = Maker {
                tree,
                filter,
                step,
                effect,
                own: &own,
                names: &names,
                last: &last,
                area,
                style: of_filter.of(tree, step, effect.room),
            };
            let place = maker.place();
            let made = if step.is("feImage") { self.brought(&maker, place)? } else { maker.make(place) };
            let Some(made) = made else {
                self.lose(EFFECTS);
                continue;
            };
            let made = Shown { area: place, ..made.cut(effect, place) };
            if let Some(name) = tree.get(step, "result") {
                names.insert(name.to_owned(), made.clone());
            }
            last = made;
        }
        Ok(last)
    }

    /// A picture or another element as a step.
    fn brought(&mut self, maker: &Maker, place: [f64; 4]) -> io::Result<Option<Shown>> {
        let Effect { grid, room, .. } = *maker.effect;
        let step = maker.step;
        let (across, down) = grid.fine();
        let [left, top, right, bottom] = place;
        let sides =
            [left / across + grid.area.left, top / down + grid.area.bottom, (right - left) / across, (bottom - top) / down];
        let base = self.base.clone();
        let dots = if let Some(meant) = self.tree.linked(step) {
            self.alone(grid, |paper, out| paper.element(meant, &base, room, out))?
        } else {
            let Some(told) = step.get("href") else { return Ok(None) };
            let how = step.get("preserveAspectRatio").unwrap_or_default();
            self.alone(grid, |paper, out| {
                let Some((name, [x, y, w, h])) = paper.known_picture(told)? else { return Ok(()) };
                let (matrix, _) = fitted([0.0, 0.0, w, h], sides, how);
                let matrix = Matrix([1.0, 0.0, 0.0, -1.0, -x, h + y]).then(matrix);
                *out += &format!("q {} cm /{name} Do Q\n", exact(matrix));
                Ok(())
            })?
        };
        Ok(dots.map(|dots| Shown { dots: Rc::new(dots), has_top: false, area: place }))
    }
}

/// What an effect starts from.
struct Effect<'e> {
    source: &'e Rc<Dots>,
    before: Shown,
    grid: Grid,
    around: Option<Bounds>,
    room: &'e Room,
    style: &'e Style,
}

impl Shown {
    fn of(dots: Dots) -> Self {
        let area = [0.0, 0.0, dots.width as f64, dots.height as f64];
        Self { dots: Rc::new(dots), has_top: false, area }
    }

    /// As dots alone.
    fn flat(&self, effect: &Effect, is_light: bool) -> Rc<Dots> {
        if !self.has_top {
            return if self.dots.is_light == is_light { Rc::clone(&self.dots) } else { Rc::new(self.dots.counted(is_light)) };
        }
        let source = effect.source.cut(self.area).counted(is_light);
        Rc::new(if self.dots.is_clear() { source } else { self.dots.counted(is_light).under(&source) })
    }

    fn cut(&self, effect: &Effect, area: [f64; 4]) -> Self {
        let [left, top, right, bottom] = area;
        let is_whole = left <= 0.0 && top <= 0.0 && right >= effect.grid.width as f64 && bottom >= effect.grid.height as f64;
        if is_whole {
            return self.clone();
        }
        let common = [left.max(self.area[0]), top.max(self.area[1]), right.min(self.area[2]), bottom.min(self.area[3])];
        Self { dots: Rc::new(self.dots.cut(area)), has_top: self.has_top, area: common }
    }

    /// `above` laid over it.
    fn under(&self, above: &Self, effect: &Effect, is_light: bool) -> Self {
        if self.dots.is_clear() && !self.has_top {
            return above.clone();
        }
        let below = self.flat(effect, is_light);
        let dots =
            if above.has_top && above.dots.is_clear() { below } else { Rc::new(below.under(&above.dots.counted(is_light))) };
        Self { dots, ..above.clone() }
    }
}

impl Effect<'_> {
    /// The effects that style sheets have a word for. They count in the steps of a screen.
    fn named(&self, name: &str, told: &str) -> Shown {
        let dots = self.before.flat(self, false);
        let by = |usual: f64| {
            let number = numbers(told).first().copied().unwrap_or(usual);
            (if told.contains('%') { number / 100.0 } else { number }).max(0.0)
        };
        let (across, down) = self.grid.fine();
        let lines = |slope: f64, start: f64| {
            let line = || Lead::Line(slope, start);
            dots.led(&[line(), line(), line(), Lead::Same])
        };
        Shown::of(match name {
            "blur" => {
                let soft = self.room.length(told, Side::Both).unwrap_or(0.0).max(0.0);
                dots.soft(soft * across, soft * down)
            }
            "drop-shadow" => {
                let ([right, below, soft], tone) = shadow(told, self.room, self.style.tone);
                let shade = shade(&dots, tone, (right * across, below * down), (soft * across, soft * down), false);
                return Shown { area: self.grid.whole(), ..Shown::of(shade).under(&self.before, self, false) };
            }
            "brightness" => lines(by(1.0), 0.0),
            "contrast" => lines(by(1.0), 0.5 - 0.5 * by(1.0)),
            "invert" => {
                let by = by(1.0).min(1.0);
                lines(1.0 - 2.0 * by, by)
            }
            "opacity" => dots.led(&[Lead::Same, Lead::Same, Lead::Same, Lead::Line(by(1.0).min(1.0), 0.0)]),
            "hue-rotate" => table(name, degrees(told)).map_or_else(|| (*dots).clone(), |table| dots.turned_over(&table)),
            _ => match table(name, by(1.0)) {
                Some(table) => dots.turned_over(&table),
                None => return self.before.clone(),
            },
        })
    }
}

/// The shadow of dots in one colour.
fn shade(dots: &Dots, tone: Tone, (across, down): (f64, f64), soft: (f64, f64), is_light: bool) -> Dots {
    let colour = tone.colour.seen().map(|part| if is_light { light(part) } else { part });
    let mut made = dots.moved(across, down).soft(soft.0, soft.1).made(|_, _, dot| thinned(colour, dot[3] * tone.alpha as f32));
    made.is_light = is_light;
    made
}

/// Makes one step of a filter.
struct Maker<'m, 'a> {
    tree: &'m Tree<'a>,
    filter: &'a Element,
    step: &'a Element,
    effect: &'m Effect<'m>,
    /// What the filter begins with.
    own: &'m Shown,
    names: &'m HashMap<String, Shown>,
    last: &'m Shown,
    area: [f64; 4],
    style: Style,
}

impl Maker<'_, '_> {
    fn get(&self, name: &str) -> Option<&str> {
        self.tree.get(self.step, name)
    }

    fn number(&self, name: &str) -> Option<f64> {
        numbers(self.get(name)?).first().copied()
    }

    fn is_of_box(&self) -> bool {
        self.tree.get(self.filter, "primitiveUnits") == Some("objectBoundingBox")
    }

    /// How many dots one of the numbers is, across and down.
    fn unit(&self) -> (f64, f64) {
        let (across, down) = self.effect.grid.fine();
        match self.effect.around.filter(|_| self.is_of_box()) {
            Some(around) => (across * (around.right - around.left), down * (around.top - around.bottom)),
            None => (across, down),
        }
    }

    /// Two numbers, of which the second may be missing, as dots.
    fn pair(&self, name: &str, usual: f64) -> (f64, f64) {
        let told = self.get(name).map(numbers).unwrap_or_default();
        let first = told.first().copied().unwrap_or(usual);
        let (across, down) = self.unit();
        (first * across, told.get(1).copied().unwrap_or(first) * down)
    }

    fn counts_light(&self) -> bool {
        const NAME: &str = "color-interpolation-filters";
        self.get(NAME).or_else(|| self.tree.get(self.filter, NAME)) != Some("sRGB")
    }

    /// Where the step may paint.
    fn place(&self) -> [f64; 4] {
        let names = [("x", Side::Across), ("y", Side::Down), ("width", Side::Across), ("height", Side::Down)];
        if names.iter().all(|(name, _)| self.get(name).is_none()) {
            return self.area;
        }
        let Effect { grid, around, room, .. } = *self.effect;
        let square = around.filter(|_| self.is_of_box()).map(super::lay::square).unwrap_or(Matrix::IDENTITY);
        let is_of_box = self.is_of_box();
        let sides = names
            .map(|(name, side)| self.get(name).and_then(|text| if is_of_box { part_of(text) } else { room.length(text, side) }));
        let start = boxed(
            Bounds {
                left: sides[0].unwrap_or(0.0),
                bottom: sides[1].unwrap_or(0.0),
                right: sides[0].unwrap_or(0.0),
                top: sides[1].unwrap_or(0.0),
            },
            square,
        );
        let [left, top, ..] = grid.dots_of(start);
        let (across, down) = self.unit();
        let left = if sides[0].is_some() { left } else { self.area[0] };
        let top = if sides[1].is_some() { top } else { self.area[1] };
        let right = sides[2].map_or(self.area[2], |width| left + width * across);
        let bottom = sides[3].map_or(self.area[3], |height| top + height * down);
        [left.max(self.area[0]), top.max(self.area[1]), right.min(self.area[2]), bottom.min(self.area[3])]
    }

    fn named(&self, name: Option<&str>) -> Shown {
        let grid = self.effect.grid;
        match name {
            None => self.last.clone(),
            Some(name) => match self.names.get(name) {
                Some(known) => known.clone(),
                None => match name {
                    "SourceGraphic" => self.own.clone(),
                    "SourceAlpha" => Shown::of(self.own.flat(self.effect, false).alone()),
                    "FillPaint" | "StrokePaint" => {
                        let paint = if name == "FillPaint" { &self.effect.style.fill } else { &self.effect.style.stroke };
                        let tone = match paint {
                            super::style::Paint::Tone(tone) => *tone,
                            _ => Tone::CLEAR,
                        };
                        Shown::of(Dots::new(grid.width, grid.height, false, thinned(tone.colour.seen(), tone.alpha as f32)))
                    }
                    "BackgroundImage" | "BackgroundAlpha" => Shown::of(Dots::new(grid.width, grid.height, false, CLEAR)),
                    _ => self.last.clone(),
                },
            },
        }
    }

    fn input(&self, name: &str) -> Shown {
        self.named(self.get(name))
    }

    /// The colour of a step with how solid it is.
    fn tone(&self, name: &str, opacity: &str) -> Tone {
        let settled = self.get(name).and_then(|text| self.style.settled(text));
        let usual = if name == "lighting-color" {
            Tone { colour: crate::palette::Colour::Rgb([1.0; 3]), alpha: 1.0 }
        } else {
            Tone::BLACK
        };
        let tone = settled.and_then(|text| Tone::read(&text, self.style.tone)).unwrap_or(usual);
        Tone { alpha: tone.alpha * self.get(opacity).and_then(share).unwrap_or(1.0), ..tone }
    }

    fn make(&self, place: [f64; 4]) -> Option<Shown> {
        let (effect, is_light) = (self.effect, self.counts_light());
        let grid = effect.grid;
        let flat = |name: &str| self.input(name).flat(effect, is_light);
        let colour_of = |tone: Tone| tone.colour.seen().map(|part| if is_light { light(part) } else { part });
        Some(match self.step.local() {
            "feGaussianBlur" => {
                let (across, down) = self.pair("stdDeviation", 0.0);
                if across <= 0.0 && down <= 0.0 || across < 0.0 || down < 0.0 {
                    return Some(self.input("in"));
                }
                Shown::of(flat("in").soft(across, down))
            }
            "feOffset" => {
                let (across, down) = self.unit();
                let (x, y) = (self.number("dx").unwrap_or(0.0) * across, self.number("dy").unwrap_or(0.0) * down);
                if x == 0.0 && y == 0.0 { self.input("in") } else { Shown::of(flat("in").moved(x, y)) }
            }
            "feFlood" => {
                let tone = self.tone("flood-color", "flood-opacity");
                Shown::of(Dots::new(grid.width, grid.height, is_light, thinned(colour_of(tone), tone.alpha as f32)))
            }
            "feDropShadow" => {
                let (across, down) = self.unit();
                let way = (self.number("dx").unwrap_or(2.0) * across, self.number("dy").unwrap_or(2.0) * down);
                let tone = self.tone("flood-color", "flood-opacity");
                let dots = shade(&flat("in"), tone, way, self.pair("stdDeviation", 2.0), is_light);
                Shown::of(dots).under(&self.input("in"), effect, is_light)
            }
            "feMerge" => {
                let nodes = self.step.children().filter(|node| node.is("feMergeNode"));
                let clear = Shown::of(Dots::new(grid.width, grid.height, is_light, CLEAR));
                nodes.fold(clear, |below, node| below.under(&self.named(self.tree.get(node, "in")), effect, is_light))
            }
            "feBlend" => match blend_of(self.get("mode").unwrap_or_default()) {
                Blend::Normal => self.input("in2").under(&self.input("in"), effect, is_light),
                blend => Shown::of(flat("in2").blended(&flat("in"), blend)),
            },
            "feComposite" => {
                let how = self.get("operator").unwrap_or("over");
                if how == "over" {
                    return Some(self.input("in2").under(&self.input("in"), effect, is_light));
                }
                let k = ["k1", "k2", "k3", "k4"].map(|name| self.number(name).unwrap_or(0.0));
                Shown::of(flat("in").composed(&flat("in2"), how, k))
            }
            "feColorMatrix" => {
                let values = self.get("values").map(numbers).unwrap_or_default();
                let first = values.first().copied();
                let table = match self.get("type").unwrap_or("matrix") {
                    "saturate" => table("saturate", first.unwrap_or(1.0))?,
                    "hueRotate" => table("hue-rotate", first.unwrap_or(0.0))?,
                    "luminanceToAlpha" => {
                        let mut table = [0.0; 20];
                        table[15..18].copy_from_slice(&[0.2126, 0.7152, 0.0722]);
                        table
                    }
                    _ => match values.try_into() {
                        Ok(table) => table,
                        Err(_) => return Some(self.input("in")),
                    },
                };
                Shown::of(flat("in").turned_over(&table))
            }
            "feComponentTransfer" => {
                let lead = |name: &str| {
                    let Some(told) = self.step.children().filter(|child| child.is(name)).last() else { return Lead::Same };
                    let number = |name: &str, usual: f64| {
                        self.tree.get(told, name).and_then(|text| numbers(text).first().copied()).unwrap_or(usual)
                    };
                    let values = self.tree.get(told, "tableValues").map(numbers).unwrap_or_default();
                    match self.tree.get(told, "type") {
                        Some("table") if !values.is_empty() => Lead::Table(values),
                        Some("discrete") if !values.is_empty() => Lead::Steps(values),
                        Some("linear") => Lead::Line(number("slope", 1.0), number("intercept", 0.0)),
                        Some("gamma") => Lead::Power(number("amplitude", 1.0), number("exponent", 1.0), number("offset", 0.0)),
                        _ => Lead::Same,
                    }
                };
                Shown::of(flat("in").led(&["feFuncR", "feFuncG", "feFuncB", "feFuncA"].map(lead)))
            }
            "feMorphology" => {
                let (across, down) = self.pair("radius", 0.0);
                if across <= 0.0 && down <= 0.0 {
                    return Some(self.input("in"));
                }
                Shown::of(flat("in").grown(across, down, self.get("operator") == Some("dilate")))
            }
            "feTile" => Shown::of(flat("in").tiled(self.input("in").area)),
            "feTurbulence" => {
                let told = self.get("baseFrequency").map(numbers).unwrap_or_default();
                let first = told.first().copied().unwrap_or(0.0).max(0.0);
                let frequency = [first, told.get(1).copied().unwrap_or(first).max(0.0)];
                let octaves = self.number("numOctaves").unwrap_or(1.0).clamp(0.0, 12.0) as usize;
                let is_fractal = self.get("type") == Some("fractalNoise");
                let clouds = Clouds::new(self.number("seed").unwrap_or(0.0));
                let (across, down) = grid.fine();
                let Bounds { left, bottom, .. } = grid.area;
                let tile = (self.get("stitchTiles") == Some("stitch")).then(|| {
                    let [x, y, right, end] = place;
                    [x / across + left, y / down + bottom, (right - x) / across, (end - y) / down]
                });
                let blank = Dots::new(grid.width, grid.height, is_light, CLEAR);
                Shown::of(blank.made(|x, y, _| {
                    let place = [(x as f64 + 0.5) / across + left, (y as f64 + 0.5) / down + bottom];
                    clouds.dot(place, frequency, octaves, is_fractal, tile)
                }))
            }
            "feDisplacementMap" => {
                let part = |name: &str| ["R", "G", "B", "A"].iter().position(|part| self.get(name) == Some(part)).unwrap_or(3);
                let (across, down) = self.unit();
                let far = self.number("scale").unwrap_or(0.0);
                let by = flat("in2");
                Shown::of(flat("in").shoved(
                    &by,
                    (far * across, far * down),
                    [part("xChannelSelector"), part("yChannelSelector")],
                ))
            }
            "feConvolveMatrix" => Shown::of(self.woven(&flat("in"))?),
            "feDiffuseLighting" | "feSpecularLighting" => {
                let lamp = self.lamp()?;
                let shine = if self.step.is("feDiffuseLighting") {
                    Shine::Dull(self.number("diffuseConstant").unwrap_or(1.0))
                } else {
                    let power = self.number("specularExponent").unwrap_or(1.0).clamp(1.0, 128.0);
                    Shine::Bright(self.number("specularConstant").unwrap_or(1.0), power)
                };
                let colour = colour_of(self.tone("lighting-color", "lighting-opacity"));
                let (across, down) = grid.fine();
                let place = |x: f64, y: f64| [x / across + grid.area.left, y / down + grid.area.bottom];
                let high = self.number("surfaceScale").unwrap_or(1.0);
                Shown::of(flat("in").lit(&lamp, shine, colour, high, place, across))
            }
            _ => return None,
        })
    }

    fn woven(&self, dots: &Dots) -> Option<Dots> {
        const MOST: usize = 25;
        let order = self.get("order").map(numbers).unwrap_or_default();
        let first = order.first().copied().unwrap_or(3.0);
        let side = |number: f64| (number >= 1.0 && number.fract() == 0.0).then_some(number as usize).filter(|side| *side <= MOST);
        let (columns, rows) = (side(first)?, side(order.get(1).copied().unwrap_or(first))?);
        let numbers = numbers(self.get("kernelMatrix")?);
        if numbers.len() != columns * rows {
            return None;
        }
        let sum: f64 = numbers.iter().sum();
        let divisor = self.number("divisor").filter(|divisor| *divisor != 0.0).unwrap_or(if sum == 0.0 { 1.0 } else { sum });
        let target = |name: &str, side: usize| self.number(name).unwrap_or((side / 2) as f64);
        let weave = Weave {
            columns,
            rows,
            numbers,
            divisor,
            bias: self.number("bias").unwrap_or(0.0),
            target: (target("targetX", columns), target("targetY", rows)),
            edge: match self.get("edgeMode") {
                Some("wrap") => Edge::Round,
                Some("none") => Edge::Clear,
                _ => Edge::Last,
            },
            keeps_alpha: self.get("preserveAlpha") == Some("true"),
        };
        Some(dots.woven(&weave, self.effect.grid.fine().0))
    }

    fn lamp(&self) -> Option<Lamp> {
        let lamp = self.step.children().find(|child| child.local().ends_with("Light"))?;
        let number = |name: &str| self.tree.get(lamp, name).and_then(|text| numbers(text).first().copied());
        let square = self.effect.around.filter(|_| self.is_of_box()).map(super::lay::square).unwrap_or(Matrix::IDENTITY);
        let place = |names: [&str; 3]| {
            let [x, y, z] = names.map(|name| number(name).unwrap_or(0.0));
            let Point { x, y } = square.apply(x, y);
            [x, y, z * square.scale()]
        };
        Some(match lamp.local() {
            "feDistantLight" => Lamp::sun(number("azimuth").unwrap_or(0.0), number("elevation").unwrap_or(0.0)),
            "fePointLight" => Lamp::Bulb(place(["x", "y", "z"])),
            _ => Lamp::Spot(
                place(["x", "y", "z"]),
                place(["pointsAtX", "pointsAtY", "pointsAtZ"]),
                number("specularExponent").unwrap_or(1.0),
                number("limitingConeAngle").map(|angle| angle.abs().to_radians().cos()),
            ),
        })
    }
}
