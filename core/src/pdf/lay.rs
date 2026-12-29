//! Lays a drawing on the pages of a PDF: layers can be turned off, text stays text, colours stay what they are.

use std::collections::HashMap;
use std::io;
use std::rc::Rc;

use crate::document::{Loss, times};
use crate::fonts::words::Words;
use crate::fonts::{Font, Shelf};
use crate::matrix::Matrix;
use crate::pdf::embed::Embedded;
use crate::pdf::write::{Id, Writer, put_string};
use crate::pdf::{GROUP, LOCK};
use crate::vector::{
    Blend, Cap, Clip, Color, Drawing, FillRule, Gradient, GradientKind, Group, Image, Item, Join, Layer, Mix, Paint, Picture,
    Pixels, Segment, Shape, Stroke, TextLine, Typeface, Veil, layer_path,
};

const OTHER_FONT: &str = "text shown with another font: its own is not on this computer";
const NO_FONT: &str = "text left out: no font on this computer can stand in for its own";
const MAY_NOT: &str = "text drawn as curves but still searchable: its font may not be put into other files";
const FOR_SCREENS: &str = "gradient between screen and print colours written in screen colours";

/// Stand in for fonts that are missing.
const OTHERS: [&str; 2] = ["Arial", "Segoe UI"];
/// Larger than any drawing: what lies outside a page is hidden by the page alone.
const EVERYWHERE: &str = "/BBox[-40000 -40000 40000 40000]";

/// Everything that contents may name.
#[derive(Clone, Copy)]
enum List {
    State,
    Pattern,
    Object,
    Layer,
    Font,
}

const LISTS: [(&str, char); 5] = [("ExtGState", 'G'), ("Pattern", 'P'), ("XObject", 'X'), ("Properties", 'L'), ("Font", 'F')];

/// What the page is painted with at the moment.
#[derive(Clone, Default)]
struct Pen {
    fill: String,
    stroke: String,
    line: String,
    state: String,
}

/// A font of the drawing, and what the file uses of it.
struct Set {
    font: Font,
    embedded: Embedded,
    id: Id,
    name: String,
}

struct Paper<'a> {
    writer: Writer<&'a mut Vec<u8>>,
    /// Numbers of what contents use, by its kind.
    lists: [Vec<Id>; LISTS.len()],
    /// The names of what was written already, by what it says.
    known: HashMap<String, String>,
    images: HashMap<*const Image, String>,
    shelf: Option<Shelf>,
    sets: Vec<Set>,
    /// Which of the sets letters of a typeface are taken from.
    faces: Vec<(Typeface, Option<usize>)>,
    resources: Id,
    pen: Pen,
    lost: Vec<(&'static str, usize)>,
}

pub fn number(value: f64) -> String {
    /// Finer than a thousandth of a millimetre.
    const FINE: f64 = 1e5;
    ((value * FINE).round() / FINE + 0.0).to_string()
}

pub fn numbers(values: &[f64]) -> String {
    values.iter().map(|value| number(*value)).collect::<Vec<_>>().join(" ")
}

/// Matrices of large gradients and small pictures need every digit.
pub fn exact(matrix: Matrix) -> String {
    matrix.0.map(|value| (value + 0.0).to_string()).join(" ")
}

fn references(ids: &[Id]) -> String {
    ids.iter().map(|id| format!("{id} 0 R")).collect::<Vec<_>>().join(" ")
}

fn put_text(text: &str, out: &mut Vec<u8>) {
    if text.is_ascii() {
        return put_string(text.as_bytes(), out);
    }
    let wide: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
    put_string(&[&[0xFE, 0xFF], &wide[..]].concat(), out);
}

/// The drawing as a PDF, and what of it is missing or different there.
pub fn lay(drawing: &Drawing) -> io::Result<(Vec<u8>, Vec<Loss>)> {
    let mut file = Vec::new();
    let mut writer = Writer::new(&mut file)?;
    let resources = writer.reserve();
    let paper = Paper {
        writer,
        lists: Default::default(),
        known: HashMap::new(),
        images: HashMap::new(),
        shelf: None,
        sets: Vec::new(),
        faces: Vec::new(),
        resources,
        pen: Pen::default(),
        lost: Vec::new(),
    };
    let losses = paper.write(drawing)?;
    Ok((file, losses))
}

impl Paper<'_> {
    fn write(mut self, drawing: &Drawing) -> io::Result<Vec<Loss>> {
        let many = drawing.pages.len() > 1;
        let (mut losses, mut kids) = (Vec::new(), Vec::new());
        // Layers of the same name on several pages are one in the list.
        let mut layers: Vec<(&Layer, Id, String)> = Vec::new();
        let pages = self.writer.reserve();
        for (index, page) in drawing.pages.iter().enumerate() {
            self.pen = Pen::default();
            let mut content = String::new();
            for layer in &page.layers {
                let same = |known: &&(&Layer, Id, String)| {
                    let known = known.0;
                    known.name == layer.name && known.visible == layer.visible && known.locked == layer.locked
                };
                let place = match layers.iter().find(same) {
                    Some((_, _, place)) => place.clone(),
                    None => {
                        let mut body = b"<</Type/OCG/Name".to_vec();
                        put_text(&layer.name, &mut body);
                        body.extend(b">>");
                        let id = self.writer.object(body)?;
                        let place = self.name(List::Layer, id);
                        layers.push((layer, id, place.clone()));
                        place
                    }
                };
                content += &format!("/OC /{place} BDC\n");
                self.items(&layer.items, &mut content)?;
                content += "EMC\n";
                let path = layer_path(many, index, &layer.name);
                losses.extend(self.lost.drain(..).map(|(what, count)| Loss { layer: path.clone(), what: times(what, count) }));
            }
            let content = self.writer.stream("/Filter/FlateDecode", &self.writer.pressed(content.as_bytes()))?;
            let sides = numbers(&[0.0, 0.0, page.width, page.height]);
            // Viewers turn every colour of a page into those of its group.
            let group = match is_for_print(&page.layers) {
                Some(true) => "/Group<</S/Transparency/CS/DeviceCMYK/I false/K false>>",
                Some(false) => "/Group<</S/Transparency/CS/DeviceRGB/I false/K false>>",
                None => "",
            };
            kids.push(self.writer.object(format!(
                "<</Type/Page/Parent {pages} 0 R/MediaBox[{sides}]/Contents {content} 0 R/Resources {} 0 R{group}>>",
                self.resources,
            ))?);
        }
        for set in &self.sets {
            set.embedded.write(set.id, &set.font, &mut self.writer)?;
        }
        self.writer.fill(pages, format!("<</Type/Pages/Count {}/Kids[{}]>>", kids.len(), references(&kids)))?;
        let mut resources = String::from("<<");
        for ((name, letter), ids) in LISTS.iter().zip(&self.lists) {
            let entries: String = ids.iter().enumerate().map(|(index, id)| format!("/{letter}{index} {id} 0 R")).collect();
            resources += &format!("/{name}<<{entries}>>");
        }
        self.writer.fill(self.resources, resources + ">>")?;
        let some = |is_so: fn(&Layer) -> bool| {
            references(&layers.iter().filter(|(layer, ..)| is_so(layer)).map(|(_, id, _)| *id).collect::<Vec<_>>())
        };
        // The list begins with what lies on top.
        let order: Vec<Id> = layers.iter().rev().map(|(_, id, _)| *id).collect();
        let shown = format!(
            "/Order[{}]/OFF[{}]/Locked[{}]",
            references(&order),
            some(|layer| !layer.visible),
            some(|layer| layer.locked)
        );
        let shown =
            if layers.is_empty() { String::new() } else { format!("/OCProperties<</OCGs[{}]/D<<{shown}>>>>", some(|_| true)) };
        let catalog = self.writer.object(format!("<</Type/Catalog/Pages {pages} 0 R{shown}>>"))?;
        let info = if drawing.title.is_empty() {
            None
        } else {
            let mut body = b"<</Title".to_vec();
            put_text(&drawing.title, &mut body);
            body.extend(b">>");
            Some(self.writer.object(body)?)
        };
        self.writer.finish(catalog, info)?;
        Ok(losses)
    }

    fn lose(&mut self, what: &'static str) {
        match self.lost.iter_mut().find(|(known, _)| *known == what) {
            Some((_, count)) => *count += 1,
            None => self.lost.push((what, 1)),
        }
    }

    /// Gives a new part of the resources its name.
    fn name(&mut self, list: List, id: Id) -> String {
        let ids = &mut self.lists[list as usize];
        ids.push(id);
        format!("{}{}", LISTS[list as usize].1, ids.len() - 1)
    }

    /// The name of an object that may be there already.
    fn named(&mut self, list: List, body: String) -> io::Result<String> {
        if let Some(name) = self.known.get(&body) {
            return Ok(name.clone());
        }
        let id = self.writer.object(&body)?;
        let name = self.name(list, id);
        self.known.insert(body, name.clone());
        Ok(name)
    }

    fn items(&mut self, items: &[Item], out: &mut String) -> io::Result<()> {
        for item in items {
            match item {
                Item::Group(group) => self.group(group, out)?,
                Item::Clip(clip) => self.clip(clip, out)?,
                Item::Shape(shape) => self.shape(shape, out)?,
                Item::Picture(picture) => self.picture(picture, out)?,
                Item::Text(line) => self.text(line, out)?,
            }
        }
        Ok(())
    }

    fn group(&mut self, group: &Group, out: &mut String) -> io::Result<()> {
        if group.locked {
            *out += &format!("/{LOCK} BMC EMC\n");
        }
        if !group.is_one() {
            let is_many = group.items.len() > 1;
            if is_many {
                *out += &format!("/{GROUP} BMC\n");
            }
            self.items(&group.items, out)?;
            if is_many {
                *out += "EMC\n";
            }
            return Ok(());
        }
        let veil = group.veil.as_ref().map(|veil| self.veil(veil)).transpose()?;
        let form = self.form(&group.items, &format!("/I {}/K false", group.is_apart))?;
        let name = self.name(List::Object, form);
        self.set_state(group.mix, (false, false), veil.as_deref(), out)?;
        *out += &format!("/{name} Do\n");
        Ok(())
    }

    /// Items that are painted by themselves first.
    fn form(&mut self, items: &[Item], manner: &str) -> io::Result<Id> {
        let pen = std::mem::take(&mut self.pen);
        let mut content = String::new();
        self.items(items, &mut content)?;
        self.pen = pen;
        let entries = format!(
            "/Type/XObject/Subtype/Form{EVERYWHERE}/Resources {} 0 R/Group<</S/Transparency{manner}>>/Filter/FlateDecode",
            self.resources
        );
        self.writer.stream(entries, &self.writer.pressed(content.as_bytes()))
    }

    fn veil(&mut self, veil: &Veil) -> io::Result<String> {
        if !veil.by_light {
            let form = self.form(&veil.items, "/I true/K false")?;
            return Ok(format!("<</Type/Mask/S/Alpha/G {form} 0 R>>"));
        }
        let (space, ground) = match veil.ground {
            Some(Color::Cmyk(inks)) => ("/DeviceCMYK", format!("/BC[{}]", numbers(&inks))),
            Some(Color::Rgb(parts)) => ("/DeviceRGB", format!("/BC[{}]", numbers(&parts))),
            Some(Color::Gray(light)) => ("/DeviceGray", format!("/BC[{}]", number(light))),
            None => ("/DeviceRGB", String::new()),
        };
        let form = self.form(&veil.items, &format!("/CS{space}/I true/K false"))?;
        Ok(format!("<</Type/Mask/S/Luminosity/G {form} 0 R{ground}>>"))
    }

    fn clip(&mut self, clip: &Clip, out: &mut String) -> io::Result<()> {
        let pen = self.pen.clone();
        *out += "q\n";
        put_path(&clip.path, out);
        *out += if clip.rule == FillRule::EvenOdd { "W* n\n" } else { "W n\n" };
        self.items(&clip.items, out)?;
        *out += "Q\n";
        self.pen = pen;
        Ok(())
    }

    /// How the next objects mix with what lies under them.
    fn set_state(&mut self, mix: Mix, is_over: (bool, bool), veil: Option<&str>, out: &mut String) -> io::Result<()> {
        let state = format!(
            "<</Type/ExtGState/ca {0}/CA {0}/BM/{1}/op {2}/OP {3}/OPM 1/AIS false/SMask{4}>>",
            number(mix.opacity),
            blend(mix.blend),
            is_over.0,
            is_over.1,
            veil.unwrap_or("/None"),
        );
        if self.pen.state != state {
            let name = self.named(List::State, state.clone())?;
            *out += &format!("/{name} gs\n");
            self.pen.state = state;
        }
        Ok(())
    }

    /// Sets what to fill and to draw lines with, where that is not set yet.
    fn set_paints(&mut self, fill: Option<String>, stroke: Option<&Stroke>, out: &mut String) {
        let lines = stroke.map(|stroke| (color_words(stroke.color, true), line_words(stroke)));
        let (stroke, lines) = lines.unzip();
        let pen = &mut self.pen;
        for (words, known) in [(fill, &mut pen.fill), (stroke, &mut pen.stroke), (lines, &mut pen.line)] {
            if let Some(words) = words.filter(|words| words != known) {
                *out += &words;
                *known = words;
            }
        }
    }

    fn shape(&mut self, shape: &Shape, out: &mut String) -> io::Result<()> {
        let is_over =
            (shape.fill.as_ref().is_some_and(|fill| fill.overprint), shape.stroke.as_ref().is_some_and(|line| line.overprint));
        let is_even_odd = shape.fill.as_ref().is_some_and(|fill| fill.rule == FillRule::EvenOdd);
        let word = match (&shape.fill, &shape.stroke, is_even_odd) {
            (None, None, _) => return Ok(()),
            (Some(_), None, false) => "f\n",
            (Some(_), None, true) => "f*\n",
            (None, Some(_), _) => "S\n",
            (Some(_), Some(_), false) => "B\n",
            (Some(_), Some(_), true) => "B*\n",
        };
        let fill = match shape.fill.as_ref().map(|fill| &fill.paint) {
            Some(Paint::Color(solid)) => Some(color_words(*solid, false)),
            Some(Paint::Gradient(gradient)) => Some(format!("/Pattern cs /{} scn\n", self.gradient(gradient)?)),
            None => None,
        };
        self.set_state(shape.mix, is_over, None, out)?;
        self.set_paints(fill, shape.stroke.as_ref(), out);
        put_path(&shape.path, out);
        *out += word;
        Ok(())
    }

    fn gradient(&mut self, gradient: &Gradient) -> io::Result<String> {
        let (shading, place, is_mixed) = shading(gradient);
        if is_mixed {
            self.lose(FOR_SCREENS);
        }
        self.named(List::Pattern, format!("<</Type/Pattern/PatternType 2/Matrix[{}]/Shading {shading}>>", exact(place)))
    }

    fn picture(&mut self, picture: &Picture, out: &mut String) -> io::Result<()> {
        let name = self.image(&picture.image)?;
        self.set_state(picture.mix, (false, false), None, out)?;
        *out += "q\n";
        if let Some(crop) = &picture.crop {
            put_path(crop, out);
            *out += "W n\n";
        }
        *out += &format!("{} cm /{name} Do Q\n", exact(Matrix(picture.matrix)));
        Ok(())
    }

    fn image(&mut self, image: &Rc<Image>) -> io::Result<String> {
        // The same dots may lie in many places.
        if let Some(name) = self.images.get(&Rc::as_ptr(image)) {
            return Ok(name.clone());
        }
        let size = format!(
            "/Type/XObject/Subtype/Image/Width {}/Height {}/BitsPerComponent 8/Filter/FlateDecode",
            image.width, image.height
        );
        let mask = match image.alpha.as_ref().filter(|alpha| alpha.iter().any(|solid| *solid < 255)) {
            Some(alpha) => {
                let id = self.writer.stream(format!("{size}/ColorSpace/DeviceGray"), &self.writer.pressed(alpha))?;
                format!("/SMask {id} 0 R")
            }
            None => String::new(),
        };
        let (space, dots) = match &image.pixels {
            Pixels::Rgb(dots) => ("/DeviceRGB", dots),
            Pixels::Cmyk(dots) => ("/DeviceCMYK", dots),
        };
        let id = self.writer.stream(format!("{size}/ColorSpace{space}{mask}"), &self.writer.pressed(dots))?;
        let name = self.name(List::Object, id);
        self.images.insert(Rc::as_ptr(image), name.clone());
        Ok(name)
    }

    /// The set that has the letters of a typeface.
    fn set(&mut self, face: &Typeface) -> Option<usize> {
        if let Some((_, set)) = self.faces.iter().find(|(known, _)| known == face) {
            return *set;
        }
        let shelf = self.shelf.get_or_insert_with(Shelf::new);
        let find = |family: &str| shelf.find(family, face.weight, 100.0, face.italic);
        let own = find(&face.family);
        let is_other = own.is_none();
        let set = own.or_else(|| OTHERS.iter().find_map(|name| find(name))).map(|font| {
            let slant = if face.italic { "Italic" } else { "" };
            let family: String = face.family.chars().filter(|letter| !letter.is_whitespace()).collect();
            let id = self.writer.reserve();
            let name = self.name(List::Font, id);
            let embedded = Embedded::new(format!("{family}-{}{slant}", face.weight), is_other);
            self.sets.push(Set { font, embedded, id, name });
            self.sets.len() - 1
        });
        self.faces.push((face.clone(), set));
        set
    }

    fn text(&mut self, line: &TextLine, out: &mut String) -> io::Result<()> {
        if line.text.trim().is_empty() {
            return Ok(());
        }
        let Some(place) = self.set(&line.face) else {
            match &line.outline {
                Some(outline) => self.curves(outline, line, out)?,
                None => self.lose(NO_FONT),
            }
            return Ok(());
        };
        let set = &mut self.sets[place];
        let font = &set.font;
        let words = Words::of(line, font);
        let is_other = set.embedded.is_other;
        let mut shown = String::new();
        for (glyph, letter, more) in &words.glyphs {
            shown += &format!("{:04X}", set.embedded.uses(font, *glyph, letter));
            if more.abs() > 1e-5 {
                shown += &format!("> {} <", number(-more * 1000.0));
            }
        }
        // Where the look would change, curves show the letters, and the text lies behind them unseen.
        let outline = if is_other { line.outline.clone() } else { None };
        let outline = outline.or_else(|| (!is_other && !font.may_travel()).then(|| words.outline(line, font)));
        let name = set.name.clone();
        let may_travel = font.may_travel();
        match &outline {
            Some(outline) => {
                if !is_other && !may_travel {
                    self.lose(MAY_NOT);
                }
                self.curves(outline, line, out)?;
            }
            None => {
                if is_other {
                    self.lose(OTHER_FONT);
                }
                self.set_state(line.mix, (line.overprint, line.overprint), None, out)?;
                self.set_paints(Some(color_words(line.color, false)), None, out);
            }
        }
        let mode = if outline.is_some() { 3 } else { 0 };
        *out += &format!(
            "BT {mode} Tr /{name} {} Tf {} Tz {} Tm [<{shown}>] TJ ET\n",
            number(line.size),
            number(words.stretch * 100.0),
            exact(Matrix(line.matrix))
        );
        Ok(())
    }

    fn curves(&mut self, outline: &[Segment], line: &TextLine, out: &mut String) -> io::Result<()> {
        self.set_state(line.mix, (line.overprint, line.overprint), None, out)?;
        self.set_paints(Some(color_words(line.color, false)), None, out);
        put_path(outline, out);
        *out += "f\n";
        Ok(())
    }
}

fn blend(blend: Blend) -> String {
    // Named as in PDF.
    format!("{blend:?}")
}

/// Whether all colours are print ones, or none is. Nothing if both are there.
fn is_for_print(layers: &[Layer]) -> Option<bool> {
    fn gather(items: &[Item], found: &mut [bool; 2]) {
        for item in items {
            let mut note = |color: &Color| match color {
                Color::Cmyk(_) => found[0] = true,
                Color::Rgb(_) => found[1] = true,
                Color::Gray(_) => {}
            };
            match item {
                Item::Shape(shape) => {
                    match shape.fill.as_ref().map(|fill| &fill.paint) {
                        Some(Paint::Color(color)) => note(color),
                        Some(Paint::Gradient(gradient)) => gradient.stops.iter().for_each(|stop| note(&stop.color)),
                        None => {}
                    }
                    shape.stroke.iter().for_each(|stroke| note(&stroke.color));
                }
                Item::Text(line) => note(&line.color),
                Item::Picture(picture) => found[usize::from(matches!(picture.image.pixels, Pixels::Rgb(_)))] = true,
                Item::Group(group) => gather(&group.items, found),
                Item::Clip(clip) => gather(&clip.items, found),
            }
        }
    }
    let mut found = [false; 2];
    layers.iter().for_each(|layer| gather(&layer.items, &mut found));
    match found {
        [true, false] => Some(true),
        [false, true] => Some(false),
        _ => None,
    }
}

/// Sets a colour.
pub fn color_words(color: Color, is_stroke: bool) -> String {
    let (parts, words) = match color {
        Color::Gray(light) => (vec![light], ["g", "G"]),
        Color::Rgb(parts) => (parts.to_vec(), ["rg", "RG"]),
        Color::Cmyk(inks) => (inks.to_vec(), ["k", "K"]),
    };
    format!("{} {}\n", numbers(&parts), words[usize::from(is_stroke)])
}

pub fn put_path(path: &[Segment], out: &mut String) {
    for segment in path {
        *out += &match *segment {
            Segment::Move(to) => format!("{} m\n", numbers(&[to.x, to.y])),
            Segment::Line(to) => format!("{} l\n", numbers(&[to.x, to.y])),
            Segment::Curve(first, second, to) => format!("{} c\n", numbers(&[first.x, first.y, second.x, second.y, to.x, to.y])),
            Segment::Close => "h\n".to_owned(),
        };
    }
}

pub fn line_words(line: &Stroke) -> String {
    let cap = match line.cap {
        Cap::Butt => 0,
        Cap::Round => 1,
        Cap::Square => 2,
    };
    let join = match line.join {
        Join::Miter => 0,
        Join::Round => 1,
        Join::Bevel => 2,
    };
    format!(
        "{} w {cap} J {join} j {} M [{}] {} d\n",
        number(line.width),
        number(line.miter_limit.max(1.0)),
        numbers(&line.dashes),
        number(line.dash_start)
    )
}

/// A gradient in the box from 0 to 1, how that box lies on the page, and whether print and screen colours meet in it.
pub fn shading(gradient: &Gradient) -> (String, Matrix, bool) {
    let Gradient { kind, start, end, across, focus, stops } = gradient;
    let (x, y) = (end.x - start.x, end.y - start.y);
    let mut side = [across.x, across.y];
    if (x * side[1] - y * side[0]).abs() < 1e-9 * (x * x + y * y) {
        side = [-y, x];
    }
    let place = Matrix([x, y, side[0], side[1], start.x, start.y]);
    let is_mixed = stops.windows(2).any(|pair| {
        let kinds = |color: Color| std::mem::discriminant(&color);
        kinds(pair[0].color) != kinds(pair[1].color)
    });
    let parts = |color: Color| match color {
        _ if is_mixed => color.seen().map(|part| f64::from(part) / 255.0).to_vec(),
        Color::Cmyk(inks) => inks.to_vec(),
        Color::Rgb(parts) => parts.to_vec(),
        Color::Gray(light) => vec![light],
    };
    let values: Vec<(f64, Vec<f64>)> = stops.iter().map(|stop| (stop.at, parts(stop.color))).collect();
    let space = match values.first().map_or(0, |(_, parts)| parts.len()) {
        4 => "/DeviceCMYK",
        1 => "/DeviceGray",
        _ => "/DeviceRGB",
    };
    let kind = match kind {
        GradientKind::Linear => "/ShadingType 2/Coords[0 0 1 0]".to_owned(),
        GradientKind::Round => {
            let (along, aside) = focus.unwrap_or_default();
            format!("/ShadingType 3/Coords[{} {} 0 0 0 1]", number(along), number(aside))
        }
    };
    let shading = format!("<<{kind}/ColorSpace{space}/Extend[true true]/Function {}>>", function(&values));
    (shading, place, is_mixed)
}

/// The function that leads through the stops of a gradient.
fn function(stops: &[(f64, Vec<f64>)]) -> String {
    let piece =
        |from: &[f64], to: &[f64]| format!("<</FunctionType 2/Domain[0 1]/C0[{}]/C1[{}]/N 1>>", numbers(from), numbers(to));
    let (Some((first, start)), Some((last, end))) = (stops.first(), stops.last()) else { return piece(&[0.0], &[0.0]) };
    // Nothing changes before the first stop and after the last one.
    let mut pieces = Vec::new();
    if *first > 0.0 {
        pieces.push((*first, piece(start, start)));
    }
    let pairs = stops.windows(2).filter(|pair| pair[1].0 > pair[0].0);
    pieces.extend(pairs.map(|pair| (pair[1].0, piece(&pair[0].1, &pair[1].1))));
    if *last < 1.0 || pieces.is_empty() {
        pieces.push((1.0, piece(end, end)));
    }
    if let [(_, only)] = &pieces[..] {
        return only.clone();
    }
    let bounds: Vec<_> = pieces[..pieces.len() - 1].iter().map(|(at, _)| at.to_string()).collect();
    format!(
        "<</FunctionType 3/Domain[0 1]/Bounds[{}]/Encode[{}]/Functions[{}]>>",
        bounds.join(" "),
        "0 1 ".repeat(pieces.len()),
        pieces.into_iter().map(|(_, piece)| piece).collect::<String>()
    )
}
