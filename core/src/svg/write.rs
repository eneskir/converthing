//! Writes a page as an SVG that looks the same in every program: letters are curves that still tell their text, layers keep
//! their names as Illustrator and Inkscape write them, and pictures lie in the file.

use std::collections::HashMap;
use std::fmt::Write;
use std::rc::Rc;

use crate::document::{Loss, times};
use crate::matrix::Matrix;
use crate::media;
use crate::profile::{Profile, Screen};
use crate::vector::{
    Blend, Cap, Color, Fill, FillRule, Gradient, GradientKind, Image, Item, Join, Layer, Mix, Page, Paint, Picture, Pixels,
    Point, Segment, Shape, Stop, Stroke, TextLine, Veil,
};
use crate::writing::base64;
use crate::xml::{escaped, quoted};

const NO_OVERPRINT: &str = "overprint left out";
const FOR_PRINT: &str = "print colours (CMYK) became screen colours";
const OTHER_FONT: &str = "text left as text: the file does not bring its font along";

/// The page, and what is missing in it. Losses tell the layer as `named` calls it.
pub fn write(page: &Page, title: &str, named: impl Fn(&str) -> String) -> (String, Vec<Loss>) {
    let mut paper = Paper { width: page.width, height: page.height, ..Paper::default() };
    let mut losses = Vec::new();
    for layer in &page.layers {
        paper.layer(layer);
        let layer = named(&layer.name);
        for (what, count) in [(NO_OVERPRINT, &mut paper.overprints), (OTHER_FONT, &mut paper.loose)] {
            if *count > 0 {
                losses.push(Loss { layer: layer.clone(), what: times(what, std::mem::take(count)) });
            }
        }
    }
    if paper.is_for_print {
        losses.push(Loss { layer: String::new(), what: FOR_PRINT.into() });
    }
    let (width, height) = (short(page.width), short(page.height));
    let title = if title.is_empty() { String::new() } else { format!("<title>{}</title>\n", escaped(title)) };
    let defs = if paper.defs.is_empty() { String::new() } else { format!("<defs>\n{}</defs>\n", paper.defs) };
    let has_links = if paper.pictures.is_empty() && !paper.defs.contains("xlink:href") {
        ""
    } else {
        " xmlns:xlink=\"http://www.w3.org/1999/xlink\""
    };
    let text = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\"{has_links} \
         xmlns:inkscape=\"http://www.inkscape.org/namespaces/inkscape\" \
         xmlns:sodipodi=\"http://sodipodi.sourceforge.net/DTD/sodipodi-0.dtd\" \
         width=\"{width}pt\" height=\"{height}pt\" viewBox=\"0 0 {width} {height}\">\n{title}{defs}{}</svg>\n",
        paper.out
    );
    (text, losses)
}

/// What colours become in an opacity mask.
#[derive(Clone, Copy)]
enum Tone {
    White,
    Light,
}

impl Tone {
    fn of(self, color: Color) -> f64 {
        match (self, color) {
            (Self::White, _) => 1.0,
            (Self::Light, Color::Gray(light)) => light,
            (Self::Light, Color::Rgb([red, green, blue])) => 0.3 * red + 0.59 * green + 0.11 * blue,
            (Self::Light, Color::Cmyk([cyan, magenta, yellow, black])) => {
                (1.0 - 0.3 * cyan - 0.59 * magenta - 0.11 * yellow - black).max(0.0)
            }
        }
    }
}

#[derive(Default)]
struct Paper {
    width: f64,
    height: f64,
    out: String,
    /// What is told once and used by its name.
    defs: String,
    /// The names of those that are there, by what they hold.
    known: HashMap<String, String>,
    pictures: HashMap<*const Image, String>,
    veils: HashMap<*const Veil, String>,
    /// While a mask is written.
    tone: Option<Tone>,
    /// How often a name was given.
    names: HashMap<String, usize>,
    print: Option<Screen<'static>>,
    is_for_print: bool,
    overprints: usize,
    loose: usize,
}

impl Paper {
    fn layer(&mut self, layer: &Layer) {
        let id = self.name(&layer.name, "layer");
        let hidden = if layer.visible { "" } else { " style=\"display:none\"" };
        let locked = if layer.locked { " sodipodi:insensitive=\"true\"" } else { "" };
        let name = quoted(&layer.name);
        _ = writeln!(self.out, "<g id=\"{id}\" inkscape:groupmode=\"layer\" inkscape:label=\"{name}\"{hidden}{locked}>");
        self.items(&layer.items, None);
        self.out += "</g>\n";
    }

    /// A name that nothing else has, as Illustrator writes such.
    fn name(&mut self, name: &str, other: &str) -> String {
        let mut id = String::new();
        for (at, letter) in name.trim().chars().enumerate() {
            match letter {
                letter if letter.is_alphabetic() || letter == '_' => id.push(letter),
                letter if at > 0 && (letter.is_ascii_digit() || matches!(letter, '-' | '.')) => id.push(letter),
                letter => _ = write!(id, "_x{:04X}_", u32::from(letter)),
            }
        }
        if id.is_empty() {
            id = other.into();
        }
        loop {
            let count = self.names.entry(id.clone()).or_default();
            *count += 1;
            if *count == 1 {
                return id;
            }
            id = format!("{id}-{count}");
        }
    }

    /// What `text` says with its name in place of the sign `@`, told only once.
    fn told(&mut self, kind: &str, text: &str) -> String {
        if let Some(id) = self.known.get(text) {
            return id.clone();
        }
        let id = self.name(kind, kind);
        self.defs += &text.replacen('@', &id, 1);
        self.defs.push('\n');
        self.known.insert(text.into(), id.clone());
        id
    }

    /// With `inside`, each object is cut by that path by itself, because one of them mixes with what lies under them all.
    fn items(&mut self, items: &[Item], inside: Option<&str>) {
        for item in items {
            match item {
                Item::Group(group) if group.is_empty() => {}
                Item::Group(group) => {
                    let id = group.name.as_ref().map(|name| self.name(name, "group"));
                    let id = id.map_or(String::new(), |id| format!(" id=\"{id}\""));
                    let locked = if group.locked { " sodipodi:insensitive=\"true\"" } else { "" };
                    if group.is_one() {
                        let veil =
                            group.veil.as_ref().map(|veil| format!(" mask=\"url(#{})\"", self.veil(veil))).unwrap_or_default();
                        // All others are kept apart by what they have.
                        let is_plain = group.mix == Mix::SOLID && veil.is_empty();
                        let apart = if is_plain { " style=\"isolation:isolate\"" } else { "" };
                        _ = writeln!(self.out, "<g{id}{locked}{apart}{veil}{}>", mixed(group.mix) + &cut(inside));
                        self.items(group, None);
                    } else {
                        _ = writeln!(self.out, "<g{id}{locked}>");
                        self.items(group, inside);
                    }
                    self.out += "</g>\n";
                }
                Item::Clip(clip) => {
                    let id = self.cutter(&clip.path, clip.rule, inside);
                    if clip.items.iter().any(mixes) {
                        self.items(&clip.items, Some(&id));
                    } else {
                        _ = writeln!(self.out, "<g clip-path=\"url(#{id})\">");
                        self.items(&clip.items, None);
                        self.out += "</g>\n";
                    }
                }
                Item::Shape(shape) => self.shape(shape, inside),
                Item::Picture(picture) => self.picture(picture, inside),
                Item::Text(line) => self.text(line, inside),
            }
        }
    }

    fn cutter(&mut self, path: &[Segment], rule: FillRule, inside: Option<&str>) -> String {
        let around = inside.map_or(String::new(), |id| format!(" clip-path=\"url(#{id})\""));
        // One part alone looks the same by both.
        let is_one = path.iter().filter(|segment| matches!(segment, Segment::Move(_))).count() < 2 && path.len() < 6;
        let rule = if rule == FillRule::EvenOdd && !is_one { " clip-rule=\"evenodd\"" } else { "" };
        let text = format!("<clipPath id=\"@\"{around}><path d=\"{}\"{rule}/></clipPath>", self.path(path));
        self.told("clip", &text)
    }

    /// The name of an opacity mask. Not every program knows those that go by what is painted, so all of them go by light: what
    /// is painted becomes white then, and colours as light as a PDF counts them.
    fn veil(&mut self, veil: &Rc<Veil>) -> String {
        if let Some(id) = self.veils.get(&Rc::as_ptr(veil)) {
            return id.clone();
        }
        let tone = Some(if veil.by_light { Tone::Light } else { Tone::White });
        let outer = (std::mem::take(&mut self.out), std::mem::replace(&mut self.tone, tone), self.overprints);
        let [wide, high] = [self.width, self.height].map(short);
        let area = format!("x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"", -wide, -high, 3.0 * wide, 3.0 * high);
        if let Some(ground) = veil.ground {
            let color = self.color(ground);
            _ = writeln!(self.out, "<rect {area} fill=\"{color}\"/>");
        }
        self.items(&veil.items, None);
        let inside = std::mem::replace(&mut self.out, outer.0);
        (self.tone, self.overprints) = (outer.1, outer.2);
        let id = self.name("mask", "mask");
        _ = writeln!(self.defs, "<mask id=\"{id}\" maskUnits=\"userSpaceOnUse\" {area}>\n{inside}</mask>");
        self.veils.insert(Rc::as_ptr(veil), id.clone());
        id
    }

    fn shape(&mut self, shape: &Shape, inside: Option<&str>) {
        let id = shape.name.as_ref().map(|name| self.name(name, "object"));
        let id = id.map_or(String::new(), |id| format!(" id=\"{id}\""));
        let look = self.fill(shape.fill.as_ref()) + &self.stroke(shape.stroke.as_ref());
        let look = look + &mixed(shape.mix) + &cut(inside);
        let path = self.path(&shape.path);
        _ = writeln!(self.out, "<path{id} d=\"{path}\"{look}/>");
    }

    fn fill(&mut self, fill: Option<&Fill>) -> String {
        let Some(fill) = fill else { return " fill=\"none\"".into() };
        self.overprints += usize::from(fill.overprint);
        let rule = if fill.rule == FillRule::EvenOdd { " fill-rule=\"evenodd\"" } else { "" };
        match &fill.paint {
            Paint::Color(color) => format!(" fill=\"{}\"{rule}", self.color(*color)),
            Paint::Gradient(gradient) => format!(" fill=\"url(#{})\"{rule}", self.gradient(gradient)),
        }
    }

    fn stroke(&mut self, stroke: Option<&Stroke>) -> String {
        /// As every program takes it when it is not told.
        const MITER: f64 = 4.0;
        let Some(stroke) = stroke else { return String::new() };
        self.overprints += usize::from(stroke.overprint);
        let mut look = format!(" stroke=\"{}\" stroke-width=\"{}\"", self.color(stroke.color), short(stroke.width));
        look += match stroke.cap {
            Cap::Butt => "",
            Cap::Round => " stroke-linecap=\"round\"",
            Cap::Square => " stroke-linecap=\"square\"",
        };
        look += match stroke.join {
            Join::Miter => "",
            Join::Round => " stroke-linejoin=\"round\"",
            Join::Bevel => " stroke-linejoin=\"bevel\"",
        };
        if stroke.join == Join::Miter && stroke.miter_limit != MITER {
            _ = write!(look, " stroke-miterlimit=\"{}\"", short(stroke.miter_limit.max(1.0)));
        }
        if !stroke.dashes.is_empty() {
            let dashes: Vec<_> = stroke.dashes.iter().map(|length| short(*length).to_string()).collect();
            _ = write!(look, " stroke-dasharray=\"{}\"", dashes.join(" "));
            if stroke.dash_start != 0.0 {
                _ = write!(look, " stroke-dashoffset=\"{}\"", short(stroke.dash_start));
            }
        }
        look
    }

    fn color(&mut self, color: Color) -> String {
        let shown = self.tone.map_or_else(|| self.seen(color), |tone| [tone.of(color); 3]);
        let [red, green, blue] = shown.map(|part| (part.clamp(0.0, 1.0) * 255.0).round() as u8);
        format!("#{red:02x}{green:02x}{blue:02x}")
    }

    fn seen(&mut self, color: Color) -> [f64; 3] {
        match color {
            Color::Rgb(parts) => parts,
            Color::Gray(light) => [light; 3],
            Color::Cmyk(inks) => {
                self.is_for_print = true;
                Profile::coated().seen(&inks.map(|ink| ink.clamp(0.0, 1.0) as f32)).map(f64::from)
            }
        }
    }

    fn gradient(&mut self, gradient: &Gradient) -> String {
        let Gradient { kind, start, end, across, focus, stops } = gradient;
        let (x, y) = (end.x - start.x, end.y - start.y);
        let mut side = [across.x, across.y];
        if (x * side[1] - y * side[0]).abs() < 1e-9 * (x * x + y * y) {
            side = [-y, x];
        }
        let place = Matrix([x, y, side[0], side[1], start.x, start.y]).then(self.turn());
        let (name, mut shape) = match kind {
            GradientKind::Linear => ("linearGradient", "x1=\"0\" y1=\"0\" x2=\"1\" y2=\"0\"".to_owned()),
            GradientKind::Round => ("radialGradient", "cx=\"0\" cy=\"0\" r=\"1\"".to_owned()),
        };
        if let Some((x, y)) = focus {
            _ = write!(shape, " fx=\"{}\" fy=\"{}\"", short(*x), short(*y));
        }
        let mut text =
            format!("<{name} id=\"@\" gradientUnits=\"userSpaceOnUse\" {shape} gradientTransform=\"{}\">", matrix(place));
        for stop in between(stops) {
            _ = write!(text, "<stop offset=\"{}\" stop-color=\"{}\"/>", short(stop.at), self.color(stop.color));
        }
        _ = write!(text, "</{name}>");
        self.told("gradient", &text)
    }

    /// From a page that grows upwards onto one that grows downwards.
    fn turn(&self) -> Matrix {
        Matrix([1.0, 0.0, 0.0, -1.0, 0.0, self.height])
    }

    fn picture(&mut self, picture: &Picture, inside: Option<&str>) {
        let known = Rc::as_ptr(&picture.image);
        let image = &picture.image;
        let content = if self.tone.is_some() {
            let Some(png) = self.png(image) else { return };
            let (width, height, data) = (image.width, image.height, base64(&png));
            format!("<image width=\"{width}\" height=\"{height}\" xlink:href=\"data:image/png;base64,{data}\"/>")
        } else if let Some(id) = self.pictures.get(&known) {
            format!("<use xlink:href=\"#{id}\"/>")
        } else {
            let Some(png) = self.png(image) else { return };
            let id = self.name("picture", "picture");
            self.pictures.insert(known, id.clone());
            let (width, height) = (image.width, image.height);
            let data = base64(&png);
            format!("<image id=\"{id}\" width=\"{width}\" height=\"{height}\" xlink:href=\"data:image/png;base64,{data}\"/>")
        };
        // Its dots count from the top, the page and the picture grow upwards.
        let dots = Matrix([1.0 / f64::from(image.width), 0.0, 0.0, -1.0 / f64::from(image.height), 0.0, 1.0]);
        let place = matrix(dots.then(Matrix(picture.matrix)).then(self.turn()));
        let id = picture.name.as_ref().map(|name| self.name(name, "picture"));
        let id = id.map_or(String::new(), |id| format!(" id=\"{id}\""));
        let cutter = picture.crop.as_ref().map(|path| self.cutter(path, FillRule::EvenOdd, inside));
        let around = mixed(picture.mix) + &cut(cutter.as_deref().or(inside));
        if around.is_empty() {
            _ = writeln!(self.out, "<g{id} transform=\"{place}\">{content}</g>");
        } else {
            _ = writeln!(self.out, "<g{id}{around}><g transform=\"{place}\">{content}</g></g>");
        }
    }

    fn png(&mut self, image: &Image) -> Option<Vec<u8>> {
        const DOTS_AN_INCH: f64 = 72.0;
        let shown;
        let colours = match &image.pixels {
            pixels if let Some(tone) = self.tone => {
                let light = |color: Color| (tone.of(color).clamp(0.0, 1.0) * 255.0).round() as u8;
                let part = |byte: u8| f64::from(byte) / 255.0;
                shown = match pixels {
                    Pixels::Rgb(dots) => {
                        dots.as_chunks::<3>().0.iter().flat_map(|dot| [light(Color::Rgb(dot.map(part))); 3]).collect()
                    }
                    Pixels::Cmyk(dots) => {
                        dots.as_chunks::<4>().0.iter().flat_map(|dot| [light(Color::Cmyk(dot.map(part))); 3]).collect()
                    }
                };
                &shown
            }
            Pixels::Rgb(dots) => dots,
            Pixels::Cmyk(dots) => {
                self.is_for_print = true;
                shown = self.print.get_or_insert_with(|| Screen::new(Profile::coated())).show(dots);
                &shown
            }
        };
        let width = image.width as usize;
        match image.alpha.as_ref().filter(|alpha| alpha.iter().any(|solid| *solid < 255)) {
            None => media::png_of(width, 3, colours, DOTS_AN_INCH),
            Some(alpha) => {
                let dots: Vec<u8> =
                    colours.chunks_exact(3).zip(alpha).flat_map(|(dot, solid)| [dot[0], dot[1], dot[2], *solid]).collect();
                media::png_of(width, 4, &dots, DOTS_AN_INCH)
            }
        }
    }

    fn text(&mut self, line: &TextLine, inside: Option<&str>) {
        self.overprints += usize::from(line.overprint);
        let look = format!(" fill=\"{}\"", self.color(line.color)) + &mixed(line.mix) + &cut(inside);
        if let Some(outline) = &line.outline {
            let path = self.path(outline);
            _ = writeln!(self.out, "<path role=\"img\" aria-label=\"{}\" d=\"{path}\"{look}/>", quoted(&line.text));
            return;
        }
        self.loose += 1;
        let upright = Matrix([1.0, 0.0, 0.0, -1.0, 0.0, 0.0]);
        let place = matrix(upright.then(Matrix(line.matrix)).then(self.turn()));
        let slant = if line.face.italic { " font-style=\"italic\"" } else { "" };
        _ = writeln!(
            self.out,
            "<g{look}><text transform=\"{place}\" font-family=\"{}\" font-size=\"{}\" font-weight=\"{}\"{slant} textLength=\"{}\" \
             xml:space=\"preserve\">{}</text></g>",
            quoted(&line.face.family),
            short(line.size),
            line.face.weight,
            short(line.width),
            escaped(&line.text)
        );
    }

    fn path(&self, path: &[Segment]) -> String {
        let mut out = String::new();
        let mut put = |sign: char, points: &[Point]| {
            out.push(sign);
            for (at, point) in points.iter().enumerate() {
                if at > 0 {
                    out.push(' ');
                }
                _ = write!(out, "{} {}", short(point.x), short(self.height - point.y));
            }
        };
        for segment in path {
            match segment {
                Segment::Move(point) => put('M', &[*point]),
                Segment::Line(point) => put('L', &[*point]),
                Segment::Curve(first, second, point) => put('C', &[*first, *second, *point]),
                Segment::Close => put('Z', &[]),
            }
        }
        out
    }
}

/// Whether something in it mixes its colours with what lies under it. A cut around such would keep it from that.
fn mixes(item: &Item) -> bool {
    match item {
        Item::Group(group) if group.is_one() => group.mix.blend != Blend::Normal,
        Item::Group(group) => group.iter().any(mixes),
        Item::Clip(clip) => clip.items.iter().any(mixes),
        Item::Shape(shape) => shape.mix.blend != Blend::Normal,
        Item::Picture(picture) => picture.mix.blend != Blend::Normal,
        Item::Text(line) => line.mix.blend != Blend::Normal,
    }
}

fn cut(by: Option<&str>) -> String {
    by.map_or(String::new(), |id| format!(" clip-path=\"url(#{id})\""))
}

fn mixed(mix: Mix) -> String {
    let mut look = String::new();
    if mix.opacity < 1.0 {
        _ = write!(look, " opacity=\"{}\"", short(mix.opacity.max(0.0)));
    }
    let blend = match mix.blend {
        Blend::Normal => return look,
        Blend::Multiply => "multiply",
        Blend::Screen => "screen",
        Blend::Overlay => "overlay",
        Blend::Darken => "darken",
        Blend::Lighten => "lighten",
        Blend::ColorDodge => "color-dodge",
        Blend::ColorBurn => "color-burn",
        Blend::HardLight => "hard-light",
        Blend::SoftLight => "soft-light",
        Blend::Difference => "difference",
        Blend::Exclusion => "exclusion",
        Blend::Hue => "hue",
        Blend::Saturation => "saturation",
        Blend::Color => "color",
        Blend::Luminosity => "luminosity",
    };
    _ = write!(look, " style=\"mix-blend-mode:{blend}\"");
    look
}

/// Inks do not change as evenly on a screen as on paper, so the way between two of them is told in steps.
fn between(stops: &[Stop]) -> Vec<Stop> {
    const STEPS: usize = 8;
    let mut all: Vec<Stop> = stops.first().into_iter().copied().collect();
    for pair in stops.windows(2) {
        let [from, to] = pair else { continue };
        if matches!((from.color, to.color), (Color::Cmyk(one), Color::Cmyk(other)) if one != other) && to.at > from.at {
            all.extend((1..STEPS).map(|step| {
                let part = step as f64 / STEPS as f64;
                Stop { at: from.at + (to.at - from.at) * part, color: from.color.toward(to.color, part) }
            }));
        }
        all.push(*to);
    }
    all
}

/// Fine enough for a poster: a thousandth of a point.
fn short(value: f64) -> f64 {
    let value = (value * 1000.0).round() / 1000.0;
    // No sign before a zero.
    if value == 0.0 { 0.0 } else { value }
}

fn matrix(place: Matrix) -> String {
    let [a, b, c, d, e, f] = place.0;
    let turn = [a, b, c, d].map(|part| ((part * 1e8).round() / 1e8 + 0.0).to_string()).join(" ");
    format!("matrix({turn} {} {})", short(e), short(f))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector::{Clip, Group};

    fn at(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    fn square(mix: Mix) -> Shape {
        let path = vec![Segment::Move(at(1.0, 2.0)), Segment::Line(at(4.0, 2.0)), Segment::Line(at(4.0, 6.0)), Segment::Close];
        let fill = Fill { paint: Paint::Color(Color::Rgb([1.0, 0.0, 0.0])), rule: FillRule::NonZero, overprint: true };
        Shape { path, fill: Some(fill), stroke: None, mix, name: Some("1 kırmızı".into()) }
    }

    fn page(items: Vec<Item>) -> Page {
        let layer = Layer { name: "Ön & arka".into(), visible: false, locked: true, items };
        Page { width: 100.0, height: 50.0, layers: vec![layer] }
    }

    #[test]
    fn a_page_keeps_its_layers_names_and_places() {
        let twice = vec![Item::Shape(square(Mix::SOLID)), Item::Shape(square(Mix { opacity: 0.25, blend: Blend::Normal }))];
        let (text, losses) = write(&page(twice), "Deneme", str::to_owned);
        assert!(text.contains("width=\"100pt\" height=\"50pt\" viewBox=\"0 0 100 50\""), "{text}");
        assert!(
            text.contains("<g id=\"Ön_x0020__x0026__x0020_arka\" inkscape:groupmode=\"layer\" inkscape:label=\"Ön &amp; arka\"")
        );
        assert!(text.contains("style=\"display:none\" sodipodi:insensitive=\"true\""), "{text}");
        assert!(text.contains("<path id=\"_x0031__x0020_kırmızı\" d=\"M1 48L4 48L4 44Z\" fill=\"#ff0000\"/>"), "{text}");
        assert!(text.contains("id=\"_x0031__x0020_kırmızı-2\"") && text.contains("opacity=\"0.25\""), "{text}");
        assert_eq!(losses, [Loss { layer: "Ön & arka".into(), what: "overprint left out (2 times)".into() }]);
    }

    #[test]
    fn a_cut_does_not_keep_objects_from_mixing() {
        let path = square(Mix::SOLID).path;
        let clip = |blend| {
            let group = Group { items: vec![Item::Shape(square(Mix { opacity: 1.0, blend }))], ..Group::default() };
            vec![Item::Clip(Clip { path: path.clone(), rule: FillRule::NonZero, items: vec![Item::Group(group)] })]
        };
        let (plain, _) = write(&page(clip(Blend::Normal)), "", str::to_owned);
        assert!(plain.contains("<g clip-path=\"url(#clip)\">"), "{plain}");
        let (mixed, _) = write(&page(clip(Blend::Multiply)), "", str::to_owned);
        assert!(!mixed.contains("<g clip-path"), "{mixed}");
        assert!(mixed.contains("style=\"mix-blend-mode:multiply\" clip-path=\"url(#clip)\"/>"), "{mixed}");
    }

    #[test]
    fn the_way_between_inks_is_told_in_steps() {
        let ink = |black: f64| Color::Cmyk([0.0, 0.0, 0.0, black]);
        let stops = [Stop { at: 0.0, color: ink(0.0) }, Stop { at: 1.0, color: ink(1.0) }];
        assert_eq!(between(&stops).len(), 9);
        let grey = [Stop { at: 0.0, color: Color::Gray(0.0) }, Stop { at: 1.0, color: Color::Gray(1.0) }];
        assert_eq!(between(&grey), grey);
    }
}
