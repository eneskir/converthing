//! What shapes are filled and drawn with: colours, gradients, patterns, and the signs at the ends of lines.

use std::io;
use std::rc::Rc;

use super::lay::{List, Paper, exact, number, part_of, square};
use super::shape::{Room, Side, change, fitted, moved, numbers, rectangle, scaled, turned};
use super::style::{Paint, Style, Tone, share};
use crate::matrix::{Bounds, Matrix};
use crate::palette::Colour;
use crate::vector::{Cap, Join, Point, Segment};
use crate::xml::Element;

/// How something mixes with what lies under it.
#[derive(Clone, Debug)]
pub struct Look {
    pub opacity: f64,
    /// As a PDF calls it.
    pub blend: &'static str,
    /// The words of masks.
    pub masks: Vec<String>,
    /// Whether its parts mix among themselves alone.
    pub is_apart: bool,
    /// Whether it has to be painted as one, however plain it is.
    pub is_whole: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self { opacity: 1.0, blend: "Normal", masks: Vec::new(), is_apart: false, is_whole: false }
    }
}

const BLENDS: [(&str, &str); 15] = [
    ("multiply", "Multiply"),
    ("screen", "Screen"),
    ("overlay", "Overlay"),
    ("darken", "Darken"),
    ("lighten", "Lighten"),
    ("color-dodge", "ColorDodge"),
    ("color-burn", "ColorBurn"),
    ("hard-light", "HardLight"),
    ("soft-light", "SoftLight"),
    ("difference", "Difference"),
    ("exclusion", "Exclusion"),
    ("hue", "Hue"),
    ("saturation", "Saturation"),
    ("color", "Color"),
    ("luminosity", "Luminosity"),
];

impl Look {
    pub fn is_plain(&self) -> bool {
        self.opacity == 1.0 && self.blend == "Normal" && self.masks.is_empty() && !self.is_whole
    }

    pub fn set_blend(&mut self, name: Option<&str>) {
        if let Some((_, blend)) = name.and_then(|name| BLENDS.iter().find(|(known, _)| *known == name)) {
            self.blend = blend;
        }
    }
}

/// A paint that can be used at once.
#[derive(Clone, Debug)]
pub struct Ready {
    /// These choose it.
    pub words: String,
    pub alpha: f64,
    /// Hides the clear parts of a gradient.
    pub mask: Option<String>,
}

impl Ready {
    pub fn is_solid(&self) -> bool {
        self.alpha == 1.0 && self.mask.is_none()
    }
}

/// A place in a gradient with its colour, and how solid it is there.
type Stop = (f64, [f64; 3], f64);

impl<'a> Paper<'_, 'a> {
    /// How the next objects mix with what lies under them.
    pub fn set_state(&mut self, look: &Look, alpha: f64, mask: Option<&str>, out: &mut String) -> io::Result<()> {
        const USUAL: &str = "<</Type/ExtGState/ca 1/CA 1/BM/Normal/SMask/None>>";
        let mask = mask.or(look.masks.first().map(String::as_str)).unwrap_or("/None");
        let opacity = number(look.opacity * alpha, 5);
        let state = format!("<</Type/ExtGState/ca {opacity}/CA {opacity}/BM/{}/SMask{mask}>>", look.blend);
        let known = if self.spot.state.is_empty() { USUAL } else { &self.spot.state };
        // A mask lies where the numbers are when it is set, so the same words may mean another place.
        if known != state || mask != "/None" {
            let name = self.named(List::State, state.clone())?;
            *out += &format!("/{name} gs\n");
            self.spot.state = state;
        }
        Ok(())
    }

    pub fn fill(&mut self, path: &[Segment], is_even_odd: bool, ready: &Ready, look: &Look, out: &mut String) -> io::Result<()> {
        self.set_state(look, ready.alpha, ready.mask.as_deref(), out)?;
        *out += &ready.words;
        self.put_path(path, out);
        *out += if is_even_odd { "f*\n" } else { "f\n" };
        Ok(())
    }

    pub fn line_words(&self, style: &Style, width: f64) -> String {
        let digits = self.digits();
        let cap = match style.cap {
            Cap::Butt => 0,
            Cap::Round => 1,
            Cap::Square => 2,
        };
        let join = match style.join {
            Join::Miter => 0,
            Join::Round => 1,
            Join::Bevel => 2,
        };
        let dashes: Vec<String> = style.dashes.iter().map(|dash| number(*dash, digits)).collect();
        format!(
            "{} w {cap} J {join} j {} M [{}] {} d\n",
            number(width, digits),
            number(style.miter_limit, 4),
            dashes.join(" "),
            number(style.dash_start, digits)
        )
    }

    pub fn shape(
        &mut self,
        path: &[Segment],
        style: &Style,
        room: &Room,
        (has_markers, is_steady): (bool, bool),
        look: &Look,
        out: &mut String,
    ) -> io::Result<()> {
        /// Dots of the page, as the root has them.
        const POINTS: f64 = 0.75;
        if !style.is_seen {
            return Ok(());
        }
        let around = Bounds::of_path(path);
        let Some(reach) = around else { return Ok(()) };
        // One that stays as wide on the page, however large the drawing is shown.
        let scale = self.spot.page.scale();
        let steady = if is_steady && scale > 0.0 { POINTS / scale } else { 1.0 };
        let width = style.width * steady;
        let fill = self.ready(&style.fill, style.fill_opacity, around, reach, room, false)?;
        let stroke = if width > 0.0 {
            let tips = if style.join == Join::Miter { style.miter_limit } else { 1.5 };
            self.ready(&style.stroke, style.stroke_opacity, around, reach.grown(width * tips), room, true)?
        } else {
            None
        };
        let markers = if has_markers { self.markers(path, style, width) } else { Vec::new() };
        let parts = usize::from(fill.is_some()) + usize::from(stroke.is_some()) + usize::from(!markers.is_empty());
        if parts == 0 {
            return Ok(());
        }
        let has_two_masks = !look.masks.is_empty() && [&fill, &stroke].into_iter().flatten().any(|ready| ready.mask.is_some());
        let is_group = !look.is_plain() && (parts > 1 || has_two_masks);
        let (outer, inner) = if is_group { (look.clone(), Look::default()) } else { (Look::default(), look.clone()) };
        let mut lines = style.clone();
        if is_steady {
            lines.dashes.iter_mut().for_each(|dash| *dash *= steady);
            lines.dash_start *= steady;
        }
        self.grouped(&outer, out, |paper, out| {
            let line = paper.line_words(&lines, width);
            let draw = |paper: &mut Self, out: &mut String| -> io::Result<()> {
                let Some(stroke) = &stroke else { return Ok(()) };
                paper.set_state(&inner, stroke.alpha, stroke.mask.as_deref(), out)?;
                *out += &(stroke.words.clone() + &line);
                paper.put_path(path, out);
                *out += "S\n";
                Ok(())
            };
            match (&fill, &stroke) {
                (Some(fill), Some(stroke)) if fill.is_solid() && stroke.is_solid() && !style.is_stroke_first => {
                    paper.set_state(&inner, 1.0, None, out)?;
                    *out += &(fill.words.clone() + &stroke.words + &line);
                    paper.put_path(path, out);
                    *out += if style.is_even_odd { "B*\n" } else { "B\n" };
                }
                _ => {
                    if style.is_stroke_first {
                        draw(paper, out)?;
                    }
                    if let Some(fill) = &fill {
                        paper.fill(path, style.is_even_odd, fill, &inner, out)?;
                    }
                    if !style.is_stroke_first {
                        draw(paper, out)?;
                    }
                }
            }
            for (marker, matrix) in markers {
                paper.marker(marker, matrix, style, room, &inner, out)?;
            }
            Ok(())
        })
    }

    /// A paint for something in the box `around` that reaches as far as `reach`. None if there is nothing to paint with.
    pub fn ready(
        &mut self,
        paint: &Paint,
        opacity: f64,
        around: Option<Bounds>,
        reach: Bounds,
        room: &Room,
        is_stroke: bool,
    ) -> io::Result<Option<Ready>> {
        let of_tone = |tone: Tone| {
            let alpha = tone.alpha * opacity;
            (alpha > 0.0).then(|| Ready { words: colour_words(tone.colour, is_stroke), alpha, mask: None })
        };
        let (name, other) = match paint {
            Paint::None => return Ok(None),
            Paint::Tone(tone) => return Ok(of_tone(*tone)),
            Paint::Link(name, other) => (name, other),
        };
        let found = match self.tree.by_id(name) {
            Some(gradient) if matches!(gradient.local(), "linearGradient" | "radialGradient") => {
                self.gradient(gradient, around, reach, room, is_stroke)?
            }
            Some(pattern) if pattern.is("pattern") => self.pattern(pattern, around, room, is_stroke)?,
            _ => return Ok(other.and_then(of_tone)),
        };
        Ok(found.map(|ready| Ready { alpha: ready.alpha * opacity, ..ready }).filter(|ready| ready.alpha > 0.0))
    }

    pub fn tone(&mut self, text: &str, style: &Style) -> Option<Ready> {
        let tone = Tone::read(&style.settled(text)?, style.tone).filter(|tone| tone.alpha > 0.0)?;
        Some(Ready { words: colour_words(tone.colour, false), alpha: tone.alpha, mask: None })
    }

    /// The elements that say what this one does not say itself, one after the other.
    fn chain(&self, first: &'a Element) -> Vec<&'a Element> {
        const LONGEST: usize = 32;
        let mut chain = vec![first];
        while let Some(next) = self.tree.linked(chain[chain.len() - 1]) {
            if chain.len() == LONGEST || chain.iter().any(|known| std::ptr::eq(*known, next)) {
                break;
            }
            chain.push(next);
        }
        chain
    }

    fn stops(&self, gradient: &'a Element, room: &Room) -> Vec<Stop> {
        let around = self.base.of(self.tree, gradient, room);
        let mut last = 0.0_f64;
        let mut stops = Vec::new();
        for stop in gradient.children().filter(|child| child.is("stop")) {
            let style = around.of(self.tree, stop, room);
            let get = |name: &str| self.tree.get(stop, name).and_then(|text| style.settled(text));
            let at = get("offset").and_then(|text| part_of(&text)).unwrap_or(0.0).clamp(0.0, 1.0);
            last = last.max(at);
            let tone = get("stop-color").and_then(|text| Tone::read(&text, style.tone)).unwrap_or(Tone::BLACK);
            let opacity = get("stop-opacity").and_then(|text| share(&text)).unwrap_or(1.0);
            stops.push((last, tone.colour.seen().map(f64::from), tone.alpha * opacity));
        }
        stops
    }

    fn gradient(
        &mut self,
        gradient: &'a Element,
        around: Option<Bounds>,
        reach: Bounds,
        room: &Room,
        is_stroke: bool,
    ) -> io::Result<Option<Ready>> {
        /// More rounds than eyes can tell apart.
        const MOST_ROUNDS: f64 = 400.0;
        let tree = self.tree;
        let chain = self.chain(gradient);
        let get = |name: &str| chain.iter().find_map(|element| tree.get(element, name));
        let holder = chain.iter().find(|element| element.children().any(|child| child.is("stop")));
        let stops = holder.map(|holder| self.stops(holder, room)).unwrap_or_default();
        let Some(&(_, last, last_alpha)) = stops.last() else { return Ok(None) };
        let plain = || {
            let words = colour_words(Colour::Rgb(last.map(|part| part as f32)), is_stroke);
            Ok(Some(Ready { words, alpha: last_alpha, mask: None }))
        };
        if stops.len() == 1 {
            return plain();
        }
        let of_box = get("gradientUnits") != Some("userSpaceOnUse");
        let own = get("gradientTransform").and_then(|text| change(text, room)).unwrap_or(Matrix::IDENTITY);
        let matrix = if of_box {
            let Some(around) = around.filter(|b| b.right > b.left && b.top > b.bottom) else { return Ok(None) };
            own.then(square(around))
        } else {
            own
        };
        let length = |name: &str, side: Side, usual: f64| {
            let told = get(name).and_then(|text| if of_box { part_of(text) } else { room.length(text, side) });
            told.unwrap_or_else(|| if of_box { usual } else { usual * room.side(side) })
        };
        let Some(back) = matrix.inverse() else { return plain() };
        let corners =
            [(reach.left, reach.bottom), (reach.right, reach.bottom), (reach.right, reach.top), (reach.left, reach.top)]
                .map(|(x, y)| back.apply(x, y));
        let is_repeated = matches!(get("spreadMethod"), Some("repeat" | "reflect"));
        let (kind, coordinates, rounds) = if gradient.is("linearGradient") {
            let (x1, y1) = (length("x1", Side::Across, 0.0), length("y1", Side::Down, 0.0));
            let (x2, y2) = (length("x2", Side::Across, 1.0), length("y2", Side::Down, 0.0));
            let (across, down) = (x2 - x1, y2 - y1);
            let square = across * across + down * down;
            if square == 0.0 {
                return plain();
            }
            let places = corners.map(|corner| ((corner.x - x1) * across + (corner.y - y1) * down) / square);
            let first = places.into_iter().fold(0.0, f64::min).floor();
            let last = places.into_iter().fold(1.0, f64::max).ceil();
            let rounds = if is_repeated { (first, last) } else { (0.0, 1.0) };
            let at = |part: f64| [x1 + across * part, y1 + down * part];
            (2, [at(rounds.0), at(rounds.1)].concat(), rounds)
        } else {
            let (cx, cy, r) = (length("cx", Side::Across, 0.5), length("cy", Side::Down, 0.5), length("r", Side::Both, 0.5));
            if r <= 0.0 {
                return plain();
            }
            let told = |name: &str| get(name).is_some();
            let fx = if told("fx") { length("fx", Side::Across, 0.5) } else { cx };
            let fy = if told("fy") { length("fy", Side::Down, 0.5) } else { cy };
            let fr = if told("fr") { length("fr", Side::Both, 0.0).clamp(0.0, r) } else { 0.0 };
            // A middle that lies outside is taken to the edge, as browsers do it.
            let far = (fx - cx).hypot(fy - cy);
            let most = (r - fr) * 0.999;
            let pull = if far > most { most / far } else { 1.0 };
            let (fx, fy) = (cx + (fx - cx) * pull, cy + (fy - cy) * pull);
            let growth = r - fr - (fx - cx).hypot(fy - cy);
            let farthest = corners.into_iter().map(|corner| (corner.x - fx).hypot(corner.y - fy)).fold(0.0, f64::max);
            let last = if is_repeated && growth > 0.0 { ((farthest - fr) / growth).ceil().clamp(1.0, MOST_ROUNDS) } else { 1.0 };
            let end = [fx + (cx - fx) * last, fy + (cy - fy) * last, fr + (r - fr) * last];
            (3, vec![fx, fy, fr, end[0], end[1], end[2]], (0.0, last))
        };
        let stops = if rounds == (0.0, 1.0) || rounds.1 - rounds.0 > MOST_ROUNDS {
            stops
        } else {
            repeated(&stops, rounds, get("spreadMethod") == Some("reflect"))
        };
        let coordinates = coordinates.iter().map(|value| (value + 0.0).to_string()).collect::<Vec<_>>().join(" ");
        let shading = |space: &str, function: String| {
            format!("<</ShadingType {kind}/Coords[{coordinates}]/ColorSpace/{space}/Extend[true true]/Function {function}>>")
        };
        let colours: Vec<(f64, Vec<f64>)> = stops.iter().map(|(at, colour, _)| (*at, colour.to_vec())).collect();
        let seen = shading("DeviceRGB", function(&colours));
        let is_even = stops.iter().all(|(.., alpha)| *alpha == stops[0].2);
        let mask = if is_even {
            None
        } else {
            let lights: Vec<(f64, Vec<f64>)> = stops.iter().map(|(at, _, alpha)| (*at, vec![*alpha])).collect();
            Some(self.shading_mask(&shading("DeviceGray", function(&lights)), matrix)?)
        };
        let place = exact(matrix.then(self.spot.place));
        let name = self.named(List::Pattern, format!("<</Type/Pattern/PatternType 2/Matrix[{place}]/Shading {seen}>>"))?;
        let words = pattern_words(&name, is_stroke);
        Ok(Some(Ready { words, alpha: if is_even { stops[0].2 } else { 1.0 }, mask }))
    }

    /// The words of a mask that is as light as the shading.
    fn shading_mask(&mut self, shading: &str, matrix: Matrix) -> io::Result<String> {
        let form = self.form("/CS/DeviceGray/I true", |paper, out| {
            let place = exact(matrix.then(paper.spot.place));
            let name =
                paper.named(List::Pattern, format!("<</Type/Pattern/PatternType 2/Matrix[{place}]/Shading {shading}>>"))?;
            let Bounds { left, bottom, right, top } = paper.seen();
            *out += &pattern_words(&name, false);
            paper.put_path(&rectangle([left, bottom, right - left, top - bottom], (0.0, 0.0)), out);
            *out += "f\n";
            Ok(())
        })?;
        Ok(format!("<</Type/Mask/S/Luminosity/G {form} 0 R>>"))
    }

    fn pattern(
        &mut self,
        pattern: &'a Element,
        around: Option<Bounds>,
        room: &Room,
        is_stroke: bool,
    ) -> io::Result<Option<Ready>> {
        let tree = self.tree;
        let chain = self.chain(pattern);
        let get = |name: &str| chain.iter().find_map(|element| tree.get(element, name));
        let Some(holder) = chain.iter().find(|element| element.children().next().is_some()).copied() else { return Ok(None) };
        let of_box = get("patternUnits") != Some("userSpaceOnUse");
        let is_inside_box = get("patternContentUnits") == Some("objectBoundingBox");
        let around = around.filter(|b| b.right > b.left && b.top > b.bottom);
        if around.is_none() && (of_box || is_inside_box) {
            return Ok(None);
        }
        let box_matrix = around.map_or(Matrix::IDENTITY, square);
        let length = |name: &str, side: Side| {
            get(name).and_then(|text| if of_box { part_of(text) } else { room.length(text, side) }).unwrap_or(0.0)
        };
        let sides =
            [length("x", Side::Across), length("y", Side::Down), length("width", Side::Across), length("height", Side::Down)];
        let Matrix([w, _, _, h, left, top]) = box_matrix;
        let [x, y, width, height] =
            if of_box { [left + sides[0] * w, top + sides[1] * h, sides[2] * w, sides[3] * h] } else { sides };
        if width <= 0.0 || height <= 0.0 {
            return Ok(None);
        }
        let own = get("patternTransform").and_then(|text| change(text, room)).unwrap_or(Matrix::IDENTITY);
        let view: Option<[f64; 4]> =
            get("viewBox").and_then(|text| numbers(text).try_into().ok()).filter(|v: &[f64; 4]| v[2] > 0.0 && v[3] > 0.0);
        let inside = match view {
            Some(view) => fitted(view, [x, y, width, height], get("preserveAspectRatio").unwrap_or_default()).0,
            None if is_inside_box => scaled(w, h).then(moved(x, y)),
            // Browsers count from where the tile begins.
            None => moved(x, y),
        };
        let place = own.then(self.spot.place);
        let key = format!("tile {:?} {x} {y} {width} {height} {} {}", std::ptr::from_ref(pattern), exact(inside), exact(place));
        if let Some(name) = self.known.get(&key) {
            return Ok(Some(Ready { words: pattern_words(name, is_stroke), alpha: 1.0, mask: None }));
        }
        // Noted before its content is painted: a pattern may use itself.
        let id = self.writer.reserve();
        let name = self.name(List::Pattern, id);
        self.known.insert(key, name.clone());
        let spot = self.spot.clone();
        let area = self.area;
        self.spot.place = Matrix::IDENTITY;
        self.spot.page = own.then(spot.page);
        self.spot.state = String::new();
        self.area = super::lay::boxed(Bounds { left: x, bottom: y, right: x + width, top: y + height }, self.spot.page);
        let style = self.base.of(tree, holder, room);
        let inner = view.map_or(*room, |[.., w, h]| Room { width: w, height: h, ..*room });
        let mut content = String::new();
        self.within(inside, &mut content, |paper, out| paper.children(holder, &style, &inner, out))?;
        let digits = self.digits();
        (self.spot, self.area) = (spot, area);
        let told = |values: &[f64]| values.iter().map(|value| number(*value, digits.max(5))).collect::<Vec<_>>().join(" ");
        let entries = format!(
            "/Type/Pattern/PatternType 1/PaintType 1/TilingType 1/BBox[{}]/XStep {}/YStep {}/Matrix[{}]/Resources {} 0 R\
             /Filter/FlateDecode",
            told(&[x, y, x + width, y + height]),
            told(&[width]),
            told(&[height]),
            exact(place),
            self.resources
        );
        self.writer.fill_stream(id, entries, &self.writer.pressed(content.as_bytes()))?;
        Ok(Some(Ready { words: pattern_words(&name, is_stroke), alpha: 1.0, mask: None }))
    }

    /// The signs along a line, each with the matrix out of its own room.
    fn markers(&self, path: &[Segment], style: &Style, width: f64) -> Vec<(&'a Element, Matrix)> {
        const MOST: usize = 20_000;
        let markers =
            [0, 1, 2].map(|at| style.markers[at].as_ref().and_then(|name| self.tree.by_id(name)).filter(|m| m.is("marker")));
        if markers.iter().all(Option::is_none) {
            return Vec::new();
        }
        let corners = corners(path);
        let last = corners.len().saturating_sub(1);
        let mut found = Vec::new();
        for (at, (point, angle)) in corners.into_iter().enumerate() {
            let places = [(at == 0, 0), (at > 0 && at < last, 1), (at == last, 2)];
            for (_, which) in places.into_iter().filter(|(is_here, _)| *is_here) {
                let Some(marker) = markers[which] else { continue };
                let angle = match self.tree.get(marker, "orient").map(str::trim) {
                    Some("auto") => angle,
                    Some("auto-start-reverse") => angle + if which == 0 { std::f64::consts::PI } else { 0.0 },
                    Some(told) => {
                        change(&format!("rotate({told})"), &Room { width: 1.0, height: 1.0, letters: 1.0, first_letters: 1.0 })
                            .map_or(0.0, |Matrix([cos, sin, ..])| sin.atan2(cos))
                    }
                    None => 0.0,
                };
                let size = if self.tree.get(marker, "markerUnits") == Some("userSpaceOnUse") { 1.0 } else { width };
                found.push((marker, scaled(size, size).then(turned(angle)).then(moved(point.x, point.y))));
            }
            if found.len() > MOST {
                break;
            }
        }
        found
    }

    fn marker(
        &mut self,
        marker: &'a Element,
        matrix: Matrix,
        style: &Style,
        room: &Room,
        look: &Look,
        out: &mut String,
    ) -> io::Result<()> {
        let tree = self.tree;
        let mut around = self.base.of(tree, marker, room);
        around.context = Some(Rc::new((style.fill.clone(), style.stroke.clone())));
        let length = |name: &str, side: Side| tree.get(marker, name).and_then(|text| room.length(text, side));
        let (width, height) =
            (length("markerWidth", Side::Across).unwrap_or(3.0), length("markerHeight", Side::Down).unwrap_or(3.0));
        if width <= 0.0 || height <= 0.0 {
            return Ok(());
        }
        let view: Option<[f64; 4]> = tree.get(marker, "viewBox").and_then(|text| numbers(text).try_into().ok());
        let view = view.filter(|view| view[2] > 0.0 && view[3] > 0.0);
        let how = tree.get(marker, "preserveAspectRatio").unwrap_or_default();
        let inside = view.map_or(Matrix::IDENTITY, |view| fitted(view, [0.0, 0.0, width, height], how).0);
        let [left, top, wide, high] = view.unwrap_or([0.0, 0.0, width, height]);
        let place = |name: &str, side: Side, start: f64, long: f64| match tree.get(marker, name) {
            Some("left" | "top") => start,
            Some("center") => start + long / 2.0,
            Some("right" | "bottom") => start + long,
            Some(text) => Room { width: wide, height: high, ..*room }.length(text, side).unwrap_or(0.0),
            None => 0.0,
        };
        let point = inside.apply(place("refX", Side::Across, left, wide), place("refY", Side::Down, top, high));
        let is_open = matches!(tree.get(marker, "overflow"), Some("visible" | "auto"));
        let inner = Room { width: wide, height: high, ..*room };
        self.within(moved(-point.x, -point.y).then(matrix), out, |paper, out| {
            if !is_open {
                paper.put_path(&rectangle([0.0, 0.0, width, height], (0.0, 0.0)), out);
                *out += "W n\n";
            }
            paper.within(inside, out, |paper, out| {
                paper.grouped(look, out, |paper, out| paper.children(marker, &around, &inner, out))
            })
        })
    }
}

fn pattern_words(name: &str, is_stroke: bool) -> String {
    if is_stroke { format!("/Pattern CS /{name} SCN\n") } else { format!("/Pattern cs /{name} scn\n") }
}

fn colour_words(colour: Colour, is_stroke: bool) -> String {
    let told = |parts: &[f32]| parts.iter().map(|part| number(f64::from(*part), 5)).collect::<Vec<_>>().join(" ");
    let (parts, small, large) = match colour {
        Colour::Cmyk(inks) => (told(&inks), "k", "K"),
        Colour::Grey(light) => (told(&[light]), "g", "G"),
        Colour::Rgb(_) | Colour::Lab(_) => (told(&colour.seen()), "rg", "RG"),
    };
    format!("{parts} {}\n", if is_stroke { large } else { small })
}

/// The stops of several rounds as those of one.
fn repeated(stops: &[Stop], (first, last): (f64, f64), is_mirrored: bool) -> Vec<Stop> {
    let mut all = Vec::new();
    let whole = last - first;
    let mut round = first;
    while round < last {
        let is_back = is_mirrored && round.rem_euclid(2.0) == 1.0;
        let put = |(at, colour, alpha): &Stop| {
            let at = if is_back { 1.0 - at } else { *at };
            ((round + at - first) / whole, *colour, *alpha)
        };
        // The colour before the first stop and behind the last one belongs to the round.
        let (one, other) = (stops[0], stops[stops.len() - 1]);
        let mut of_round = vec![(0.0, one.1, one.2)];
        of_round.extend_from_slice(stops);
        of_round.push((1.0, other.1, other.2));
        let mut of_round: Vec<Stop> = of_round.iter().map(put).collect();
        if is_back {
            of_round.reverse();
        }
        all.extend(of_round);
        round += 1.0;
    }
    all
}

/// The function that leads through the stops of a gradient.
fn function(stops: &[(f64, Vec<f64>)]) -> String {
    let told = |values: &[f64]| values.iter().map(|value| number(*value, 5)).collect::<Vec<_>>().join(" ");
    let (first, last) = (&stops[0], &stops[stops.len() - 1]);
    let mut pieces: Vec<(f64, &[f64], &[f64])> = Vec::new();
    if first.0 > 0.0 {
        pieces.push((first.0, &first.1, &first.1));
    }
    for pair in stops.windows(2) {
        if pair[1].0 > pair[0].0 {
            pieces.push((pair[1].0, &pair[0].1, &pair[1].1));
        }
    }
    if last.0 < 1.0 || pieces.is_empty() {
        pieces.push((1.0, &last.1, &last.1));
    }
    let piece = |(_, from, to): &(f64, &[f64], &[f64])| {
        format!("<</FunctionType 2/Domain[0 1]/C0[{}]/C1[{}]/N 1>>", told(from), told(to))
    };
    if let [only] = &pieces[..] {
        return piece(only);
    }
    let bounds: Vec<_> = pieces[..pieces.len() - 1].iter().map(|(at, ..)| at.to_string()).collect();
    format!(
        "<</FunctionType 3/Domain[0 1]/Bounds[{}]/Encode[{}]/Functions[{}]>>",
        bounds.join(" "),
        "0 1 ".repeat(pieces.len()),
        pieces.iter().map(piece).collect::<String>()
    )
}

/// Every place where a part of the path ends, and the way it goes there: between the way in and the way out.
fn corners(path: &[Segment]) -> Vec<(Point, f64)> {
    struct Corner {
        at: Point,
        before: Option<f64>,
        after: Option<f64>,
    }
    let way = |from: Point, to: Point| {
        let (x, y) = (to.x - from.x, to.y - from.y);
        (x.hypot(y) > 1e-9).then(|| y.atan2(x))
    };
    let mut corners: Vec<Corner> = Vec::new();
    let mut start = 0;
    for segment in path {
        let here = corners.last().map(|corner| corner.at);
        let (at, leaves, comes) = match *segment {
            Segment::Move(at) => {
                start = corners.len();
                corners.push(Corner { at, before: None, after: None });
                continue;
            }
            Segment::Line(at) => (at, here.and_then(|here| way(here, at)), here.and_then(|here| way(here, at))),
            Segment::Curve(one, other, at) => {
                let leaves = here.and_then(|here| way(here, one).or_else(|| way(here, other)).or_else(|| way(here, at)));
                let comes = way(other, at).or_else(|| way(one, at)).or_else(|| here.and_then(|here| way(here, at)));
                (at, leaves, comes)
            }
            Segment::Close => {
                let Some(first) = corners.get(start) else { continue };
                let (at, first_way) = (first.at, first.after);
                let along = here.and_then(|here| way(here, at));
                if let Some(last) = corners.last_mut() {
                    last.after = last.after.or(along);
                }
                let along = along.or_else(|| corners.last().and_then(|corner| corner.before));
                if let Some(first) = corners.get_mut(start) {
                    first.before = along;
                }
                corners.push(Corner { at, before: along, after: first_way });
                continue;
            }
        };
        if let Some(last) = corners.last_mut() {
            last.after = last.after.or(leaves);
        }
        corners.push(Corner { at, before: comes, after: None });
    }
    let middle = |corner: &Corner| match (corner.before, corner.after) {
        (Some(one), Some(other)) => {
            let turn = (other - one + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
            one + turn / 2.0
        }
        (one, other) => one.or(other).unwrap_or(0.0),
    };
    corners.iter().map(|corner| (corner.at, middle(corner))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::svg::shape::path;

    #[test]
    fn signs_look_along_the_line() {
        let angles = |text: &str| corners(&path(text)).iter().map(|(_, angle)| angle.to_degrees().round()).collect::<Vec<_>>();
        assert_eq!(angles("M0 0 L10 0 L10 10"), [0.0, 45.0, 90.0]);
        assert_eq!(angles("M0 0 H10 V10 H0 Z"), [-45.0, 45.0, 135.0, 225.0, -45.0]);
        assert_eq!(angles("M0 0 C0 0 10 0 10 10"), [0.0, 90.0]);
    }

    #[test]
    fn rounds_of_a_gradient_follow_each_other() {
        let stops = [(0.0, [0.0; 3], 1.0), (1.0, [1.0; 3], 1.0)];
        let lights = |stops: Vec<Stop>| stops.iter().map(|(at, colour, _)| (*at, colour[0])).collect::<Vec<_>>();
        let mut there = lights(repeated(&stops, (0.0, 2.0), true));
        there.dedup();
        assert_eq!(there, [(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)]);
        let mut again = lights(repeated(&stops, (0.0, 2.0), false));
        again.dedup();
        assert_eq!(again, [(0.0, 0.0), (0.5, 1.0), (0.5, 0.0), (1.0, 1.0)]);
    }
}
