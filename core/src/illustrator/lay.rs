//! Lays a drawing on the pages of a PDF, the form in which the rest of the program takes drawings.

use std::collections::HashMap;
use std::io;

use super::art::{Art, Clip, Color, Gradient, Group, Layer, Line, Look, Paint, Picture, Shape, Spot, SpotLook, Stamp, Text};
use super::document::Value;
use super::letters::{Letters, Ready};
use super::read::{Drawing, Model, Ramp};
use super::text::Ink;
use crate::matrix::{Bounds, Matrix};
use crate::pdf::{GROUP, Id, LOCK, Writer, form_of_page, hash, put_name, put_string};
use crate::profile::Profile;
use crate::vector::Segment;

const A4: Bounds = Bounds { left: 0.0, bottom: 0.0, right: 595.276, top: 841.89 };
/// Larger than any drawing: what lies outside a page is hidden by the page alone.
const EVERYWHERE: &str = "/BBox[-40000 -40000 40000 40000]";

/// How far the objects reach, in the form of the tree that they make.
struct Reach {
    bounds: Bounds,
    inside: Vec<Self>,
}

impl Reach {
    fn of_all(items: &[Art], letters: &Letters) -> Vec<Self> {
        items.iter().map(|item| Self::of(item, letters)).collect()
    }

    fn of(item: &Art, letters: &Letters) -> Self {
        let group = |items: &[Art], clip: &Option<Clip>| {
            let inside = Self::of_all(items, letters);
            let whole = inside.iter().map(|reach| reach.bounds).fold(Bounds::EMPTY, Bounds::with);
            let bounds = clip.as_ref().and_then(|clip| Bounds::of_path(&clip.path)).map_or(whole, |clip| whole.common(clip));
            Self { bounds, inside }
        };
        let leaf = |bounds: Option<Bounds>| Self { bounds: bounds.unwrap_or(Bounds::EMPTY), inside: Vec::new() };
        match item {
            Art::Layer(layer) => group(&layer.items, &layer.clip),
            Art::Group(inner) => group(&inner.items, &inner.clip),
            Art::Shape(shape) => {
                let line = shape.stroke.as_ref().map_or(0.0, |(_, line)| line.width / 2.0);
                leaf(Bounds::of_path(&shape.path).map(|bounds| bounds.grown(line)))
            }
            Art::Picture(picture) => leaf(Bounds::of_square(square(picture))),
            Art::Stamp(Stamp { bounds: [x0, y0, x1, y1], .. }) => {
                leaf(Some(Bounds { left: x0.min(*x1), bottom: y0.min(*y1), right: x0.max(*x1), top: y0.max(*y1) }))
            }
            Art::Text(text) => leaf(letters.bounds(text)),
        }
    }

    /// Objects that stand for themselves.
    fn leaves<'a>(reaches: &'a [Self], found: &mut Vec<&'a Bounds>) {
        for reach in reaches {
            if reach.inside.is_empty() { found.push(&reach.bounds) } else { Self::leaves(&reach.inside, found) }
        }
    }
}

fn touch(a: Bounds, b: Bounds) -> bool {
    a.left <= b.right && a.right >= b.left && a.bottom <= b.top && a.top >= b.bottom
}

/// Leads a square of side 1 to where the picture lies. Its rows run down from the origin.
fn square(picture: &Picture) -> Matrix {
    let (width, height) = (picture.width as f64, picture.height as f64);
    Matrix([width, 0.0, 0.0, height, 0.0, -height]).then(picture.matrix)
}

/// The pages: Illustrator's artboards. Other programs write one that the drawing may have nothing to do with, and then the page
/// becomes as large as the drawing. Tells whether it did.
fn boards(drawing: &Drawing, reaches: &[Reach]) -> (Vec<Bounds>, bool) {
    const MOST: usize = 1000;
    let list = drawing.notes.find("ArtboardArray");
    let corners = |board: &Value| {
        let corner = |name: &str| board.get(name).map(|corner| corner.numbers().to_vec());
        let ([x0, y0], [x1, y1]) =
            (corner("PositionPoint1")?[..].try_into().ok()?, corner("PositionPoint2")?[..].try_into().ok()?);
        let (x0, y0, x1, y1): (f64, f64, f64, f64) = (x0, y0, x1, y1);
        let board = Bounds { left: x0.min(x1), bottom: y0.min(y1), right: x0.max(x1), top: y0.max(y1) };
        (board.right > board.left && board.top > board.bottom).then_some(board)
    };
    let mut boards: Vec<_> = list.iter().flat_map(|list| list.values()).filter_map(corners).take(MOST).collect();
    if boards.is_empty() {
        boards.extend(drawing.crop.or(drawing.extent));
    }
    let mut leaves = Vec::new();
    Reach::leaves(reaches, &mut leaves);
    leaves.retain(|leaf| leaf.left <= leaf.right);
    let outside = leaves.iter().filter(|leaf| !boards.iter().any(|board| touch(***leaf, *board))).count();
    let is_beside = if drawing.is_from_illustrator { outside == leaves.len() } else { outside * 2 > leaves.len() };
    if is_beside && !leaves.is_empty() {
        let whole = leaves.into_iter().copied().fold(Bounds::EMPTY, Bounds::with);
        if whole.right > whole.left && whole.top > whole.bottom {
            return (vec![whole], true);
        }
    }
    (if boards.is_empty() { vec![A4] } else { boards }, false)
}

/// What the page is painted with at the moment.
#[derive(Clone, Default)]
struct Pen {
    fill: String,
    stroke: String,
    line: String,
    state: String,
}

/// Everything that contents may name.
#[derive(Clone, Copy)]
enum List {
    State,
    Space,
    Pattern,
    Object,
    Layer,
    Font,
}

const LISTS: [(&str, char); 6] =
    [("ExtGState", 'G'), ("ColorSpace", 'C'), ("Pattern", 'P'), ("XObject", 'X'), ("Properties", 'L'), ("Font", 'F')];

struct Paper<'a> {
    drawing: &'a Drawing,
    letters: Letters,
    writer: Writer<&'a mut Vec<u8>>,
    /// Names and numbers of what contents use, by its kind.
    lists: [Vec<Id>; LISTS.len()],
    /// The names of what was written already, by what it says.
    known: HashMap<String, String>,
    layers: HashMap<*const Layer, String>,
    fonts: HashMap<Id, String>,
    /// The name of the drawing's own profile among the colour spaces, and for how many parts it is.
    own_space: Option<(usize, String)>,
    resources: Id,
    pen: Pen,
    /// Which of the pages is being painted.
    page: usize,
    boards: Vec<Bounds>,
    /// The outermost layer around what is being painted.
    layer: String,
    losses: Vec<Loss>,
}

/// The layers of the drawing for the list that other programs show.
#[derive(Default)]
struct Layers {
    all: Vec<Id>,
    hidden: Vec<Id>,
    locked: Vec<Id>,
}

/// What was left out, by layer.
type Loss = (String, String);

/// The drawing as a PDF, and what of it is missing there.
pub fn lay(drawing: &Drawing, is_hasty: bool) -> io::Result<(Vec<u8>, Vec<Loss>)> {
    let letters = Letters::new(drawing);
    let reaches = Reach::of_all(&drawing.items, &letters);
    let (boards, is_new) = boards(drawing, &reaches);
    let mut file = Vec::new();
    let mut writer = if is_hasty { Writer::hasty(&mut file)? } else { Writer::new(&mut file)? };
    let resources = writer.reserve();
    let paper = Paper {
        drawing,
        letters,
        writer,
        lists: Default::default(),
        known: HashMap::new(),
        layers: HashMap::new(),
        fonts: HashMap::new(),
        own_space: None,
        resources,
        pen: Pen::default(),
        page: 0,
        boards,
        layer: String::new(),
        losses: Vec::new(),
    };
    let mut losses = paper.write(&reaches)?;
    if is_new {
        losses.push((String::new(), "the page is as large as the drawing now: it lay beside its own page".to_owned()));
    }
    Ok((file, losses))
}

fn number(value: f64) -> String {
    /// Finer than a thousandth of a millimetre.
    const FINE: f64 = 1e5;
    ((value * FINE).round() / FINE + 0.0).to_string()
}

fn numbers(values: &[f64]) -> String {
    values.iter().map(|value| number(*value)).collect::<Vec<_>>().join(" ")
}

/// Matrices of large gradients and small pictures need every digit.
fn exact(matrix: Matrix) -> String {
    matrix.0.map(|value| (value + 0.0).to_string()).join(" ")
}

fn references(ids: &[Id]) -> String {
    ids.iter().map(|id| format!("{id} 0 R")).collect::<Vec<_>>().join(" ")
}

impl Paper<'_> {
    fn write(mut self, reaches: &[Reach]) -> io::Result<Vec<Loss>> {
        let drawing = self.drawing;
        self.tell_profile()?;
        let mut layers = Layers::default();
        let order = self.list_layers(&drawing.items, &mut layers)?;
        // Viewers turn every colour of a page into those of its group.
        let group = match drawing.model {
            _ if drawing.is_mixed => "",
            Model::Rgb => "/Group<</S/Transparency/CS/DeviceRGB/I false/K false>>",
            Model::Cmyk => "/Group<</S/Transparency/CS/DeviceCMYK/I false/K false>>",
        };
        let unit = if drawing.scale == 1.0 { String::new() } else { format!("/UserUnit {}", drawing.scale) };
        let pages = self.writer.reserve();
        let mut kids = Vec::new();
        for page in 0..self.boards.len() {
            self.page = page;
            self.pen = Pen::default();
            let mut content = String::new();
            self.items(&drawing.items, reaches, &mut content)?;
            let content = self.writer.stream("/Filter/FlateDecode", &self.writer.pressed(content.as_bytes()))?;
            let Bounds { left, bottom, right, top } = self.boards[page];
            let sides = numbers(&[left, bottom, right, top]);
            kids.push(self.writer.object(format!(
                "<</Type/Page/Parent {pages} 0 R/MediaBox[{sides}]{unit}/Contents {content} 0 R/Resources {} 0 R{group}>>",
                self.resources,
            ))?);
        }
        self.letters.finish(&mut self.writer)?;
        self.writer.fill(pages, format!("<</Type/Pages/Count {}/Kids[{}]>>", kids.len(), references(&kids)))?;
        let mut resources = String::from("<<");
        for ((name, letter), ids) in LISTS.iter().zip(&self.lists) {
            let entries: String = ids.iter().enumerate().map(|(index, id)| format!("/{letter}{index} {id} 0 R")).collect();
            resources += &format!("/{name}<<{entries}>>");
        }
        self.writer.fill(self.resources, resources + ">>")?;
        let Layers { all, hidden, locked } = layers;
        let shown = format!("/Order[{order}]/OFF[{}]/Locked[{}]", references(&hidden), references(&locked));
        let layers =
            if all.is_empty() { String::new() } else { format!("/OCProperties<</OCGs[{}]/D<<{shown}>>>>", references(&all)) };
        let catalog = self.writer.object(format!("<</Type/Catalog/Pages {pages} 0 R{layers}>>"))?;
        self.writer.finish(catalog, None)?;
        Ok(self.losses)
    }

    fn lose(&mut self, what: impl Into<String>) {
        self.losses.push((self.layer.clone(), what.into()));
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

    fn tell_profile(&mut self) -> io::Result<()> {
        let Some(profile) = self.drawing.notes.find("AI12 Document Profile Data").and_then(Value::data) else { return Ok(()) };
        let Some(parts) = Profile::read(profile).map(|profile| profile.numbers()) else { return Ok(()) };
        let usual = match parts {
            3 => "RGB",
            4 => "CMYK",
            _ => return Ok(()),
        };
        let entries = format!("/N {parts}/Alternate/Device{usual}/Filter/FlateDecode");
        let id = self.writer.stream(entries, &self.writer.pressed(profile))?;
        self.own_space = Some((parts, self.named(List::Space, format!("[/ICCBased {id} 0 R]"))?));
        Ok(())
    }

    /// Gives every layer its number, and tells their order from the top.
    fn list_layers(&mut self, items: &[Art], layers: &mut Layers) -> io::Result<String> {
        let mut orders = Vec::new();
        for item in items {
            let Art::Layer(layer) = item else { continue };
            let mut body = b"<</Type/OCG/Name".to_vec();
            put_text(&layer.name, &mut body);
            body.extend(b">>");
            let id = self.writer.object(body)?;
            let name = self.name(List::Layer, id);
            self.layers.insert(layer, name);
            layers.all.push(id);
            layers.hidden.extend((!layer.is_shown).then_some(id));
            layers.locked.extend(layer.is_locked.then_some(id));
            let inside = self.list_layers(&layer.items, layers)?;
            orders.push(if inside.is_empty() { format!("{id} 0 R") } else { format!("{id} 0 R[{inside}]") });
        }
        orders.reverse();
        Ok(orders.join(" "))
    }

    /// Whether an object belongs on the page being painted. What lies beside all pages goes with the first one.
    fn is_here(&self, reach: &Reach) -> bool {
        let is_on = |board: &Bounds| touch(reach.bounds, *board);
        self.boards.len() == 1 || is_on(&self.boards[self.page]) || self.page == 0 && !self.boards.iter().any(is_on)
    }

    fn items(&mut self, items: &[Art], reaches: &[Reach], out: &mut String) -> io::Result<()> {
        for (item, reach) in items.iter().zip(reaches) {
            // Empty layers stay in the list.
            if !matches!(item, Art::Layer(_)) && !self.is_here(reach) {
                continue;
            }
            match item {
                Art::Layer(layer) => self.layer(layer, &reach.inside, out)?,
                Art::Group(group) => self.group(group, &reach.inside, out)?,
                Art::Shape(shape) => self.shape(shape, out)?,
                Art::Picture(picture) => self.picture(picture, out)?,
                Art::Stamp(stamp) => self.stamp(stamp, out)?,
                Art::Text(text) => self.text(text, out)?,
            }
        }
        Ok(())
    }

    fn layer(&mut self, layer: &Layer, reaches: &[Reach], out: &mut String) -> io::Result<()> {
        let around = self.layer.clone();
        if around.is_empty() {
            self.layer.clone_from(&layer.name);
        }
        let name = self.layers.get(&std::ptr::from_ref(layer)).cloned().unwrap_or_default();
        *out += &format!("/OC /{name} BDC\n");
        *out += &format!("/{LOCK} BMC EMC\n").repeat(layer.locks);
        self.mixed(layer.look, out, |paper, out| paper.items(&layer.items, reaches, out))?;
        *out += "EMC\n";
        self.layer = around;
        Ok(())
    }

    fn group(&mut self, group: &Group, reaches: &[Reach], out: &mut String) -> io::Result<()> {
        self.mixed(group.look, out, |paper, out| {
            let pen = paper.pen.clone();
            if let Some(clip) = &group.clip {
                *out += "q\n";
                put_path(&clip.path, out);
                *out += if clip.is_even_odd { "W* n\n" } else { "W n\n" };
            }
            let is_one = group.items.len() < 2;
            if !is_one {
                *out += &format!("/{GROUP} BMC\n");
            }
            paper.items(&group.items, reaches, out)?;
            if !is_one {
                *out += "EMC\n";
            }
            if group.clip.is_some() {
                *out += "Q\n";
                paper.pen = pen;
            }
            Ok(())
        })
    }

    /// Paints something that mixes as a whole with what lies under it.
    fn mixed(
        &mut self,
        look: Look,
        out: &mut String,
        paint: impl FnOnce(&mut Self, &mut String) -> io::Result<()>,
    ) -> io::Result<()> {
        if look == Look::PLAIN {
            return paint(self, out);
        }
        let pen = std::mem::take(&mut self.pen);
        let mut content = String::new();
        paint(self, &mut content)?;
        self.pen = pen;
        let entries = format!(
            "/Type/XObject/Subtype/Form{EVERYWHERE}/Resources {} 0 R/Group<</S/Transparency/I {}/K {}>>/Filter/FlateDecode",
            self.resources, look.is_isolated, look.is_knockout
        );
        let id = self.writer.stream(entries, &self.writer.pressed(content.as_bytes()))?;
        let name = self.name(List::Object, id);
        self.set_state(look, (false, false), None, out)?;
        *out += &format!("/{name} Do\n");
        Ok(())
    }

    /// How the next objects mix with what lies under them.
    fn set_state(&mut self, look: Look, is_over: (bool, bool), mask: Option<Id>, out: &mut String) -> io::Result<()> {
        let mask = mask.map_or("/None".to_owned(), |form| format!("<</Type/Mask/S/Luminosity/G {form} 0 R>>"));
        let state = format!(
            "<</Type/ExtGState/ca {0}/CA {0}/BM/{1}/op {2}/OP {3}/OPM 1/AIS false/SMask{mask}>>",
            number(look.opacity),
            BLENDS.get(usize::from(look.blend)).unwrap_or(&BLENDS[0]),
            is_over.0,
            is_over.1,
        );
        if self.pen.state != state {
            let name = self.named(List::State, state.clone())?;
            *out += &format!("/{name} gs\n");
            self.pen.state = state;
        }
        Ok(())
    }

    fn shape(&mut self, shape: &Shape, out: &mut String) -> io::Result<()> {
        let mask = match shape.fill.as_ref().or(shape.stroke.as_ref().map(|(paint, _)| paint)) {
            Some(Paint::Gradient(gradient)) => self.mask_of(gradient)?,
            _ => None,
        };
        self.set_state(shape.look, shape.is_over, mask, out)?;
        let (fill, stroke) = self.set_paints(shape.fill.as_ref(), shape.stroke.as_ref(), out)?;
        let word = match (fill, stroke, shape.is_even_odd) {
            (false, false, _) => return Ok(()),
            (true, false, false) => "f\n",
            (true, false, true) => "f*\n",
            (false, true, _) => "S\n",
            (true, true, false) => "B\n",
            (true, true, true) => "B*\n",
        };
        put_path(&shape.path, out);
        *out += word;
        Ok(())
    }

    /// Whether there is anything to fill and to outline with.
    fn set_paints(&mut self, fill: Option<&Paint>, line: Option<&(Paint, Line)>, out: &mut String) -> io::Result<(bool, bool)> {
        let fill = fill.map(|paint| self.paint(paint, false)).transpose()?.flatten();
        let stroke = line.map(|(paint, _)| self.paint(paint, true)).transpose()?.flatten();
        let lines = line.filter(|_| stroke.is_some()).map(|(_, line)| line_words(line));
        let has = (fill.is_some(), stroke.is_some());
        let pen = &mut self.pen;
        for (words, known) in [(fill, &mut pen.fill), (stroke, &mut pen.stroke), (lines, &mut pen.line)] {
            if let Some(words) = words.filter(|words| words != known) {
                *out += &words;
                *known = words;
            }
        }
        Ok(has)
    }

    /// The words that set a paint, if there is anything to paint with.
    fn paint(&mut self, paint: &Paint, is_stroke: bool) -> io::Result<Option<String>> {
        let (space, set) = if is_stroke { ("CS", "SCN") } else { ("cs", "scn") };
        Ok(match paint {
            Paint::Color(color) => Some(self.color(color, is_stroke)?),
            Paint::Gradient(gradient) => self.gradient(gradient)?.map(|name| format!("/Pattern {space} /{name} {set}\n")),
            Paint::Pattern { name, matrix } => self.tiles(name, *matrix)?.map(|name| format!("/Pattern {space} /{name} {set}\n")),
        })
    }

    fn color(&mut self, color: &Color, is_stroke: bool) -> io::Result<String> {
        let (space, set) = if is_stroke { ("CS", "SCN") } else { ("cs", "scn") };
        let own = |parts: usize| self.own_space.as_ref().filter(|(own, _)| *own == parts).map(|(_, name)| name);
        Ok(match color {
            Color::Gray(light) => format!("{} {}\n", number(*light), if is_stroke { 'G' } else { 'g' }),
            Color::Cmyk(parts) => match own(4) {
                Some(name) => format!("/{name} {space} {} {set}\n", numbers(parts)),
                None => format!("{} {}\n", numbers(parts), if is_stroke { 'K' } else { 'k' }),
            },
            Color::Rgb(parts) => match own(3) {
                Some(name) => format!("/{name} {space} {} {set}\n", numbers(parts)),
                None => format!("{} {}\n", numbers(parts), if is_stroke { "RG" } else { "rg" }),
            },
            Color::Spot(spot, tint) => format!("/{} {space} {} {set}\n", self.spot(spot)?, number(*tint)),
        })
    }

    fn spot(&mut self, spot: &Spot) -> io::Result<String> {
        let (space, none, full) = match spot.look {
            SpotLook::Cmyk(parts) => ("/DeviceCMYK", "0 0 0 0", numbers(&parts)),
            SpotLook::Rgb(parts) => ("/DeviceRGB", "1 1 1", numbers(&parts)),
            SpotLook::Lab { lab, .. } => {
                ("[/Lab<</WhitePoint[.9642 1 .8249]/Range[-128 127 -128 127]>>]", "100 0 0", numbers(&lab))
            }
        };
        let name = if spot.name == "[Registration]" { "All" } else { &spot.name };
        let mut body = b"[/Separation".to_vec();
        put_name(name, &mut body);
        body.extend(format!("{space}<</FunctionType 2/Domain[0 1]/C0[{none}]/C1[{full}]/N 1>>]").as_bytes());
        // Names that are not text were written as bytes above.
        self.named(List::Space, String::from_utf8_lossy(&body).into_owned())
    }

    fn gradient(&mut self, gradient: &Gradient) -> io::Result<Option<String>> {
        let (Some(ramp), Some(matrix)) = (self.drawing.ramps.get(&gradient.name), gradient.matrix) else { return Ok(None) };
        let colors: Vec<_> = ramp.stops.iter().map(|stop| flat(&stop.color, self.drawing.model)).collect();
        let (space, parts) = match self.drawing.model {
            Model::Rgb => ("/DeviceRGB".to_owned(), 3),
            Model::Cmyk => ("/DeviceCMYK".to_owned(), 4),
        };
        let space = match &self.own_space {
            Some((own, name)) if *own == parts => {
                let place: usize = name[1..].parse().unwrap_or_default();
                format!("{} 0 R", self.lists[List::Space as usize][place])
            }
            _ => space,
        };
        if ramp.stops.iter().any(|stop| matches!(stop.color, Color::Spot(..))) {
            self.lose("spot colour in a gradient written as a mix of other colours");
        }
        let Some(function) = function(ramp, &colors) else { return Ok(None) };
        self.shading(ramp, matrix, &space, &function).map(Some)
    }

    fn shading(&mut self, ramp: &Ramp, matrix: Matrix, space: &str, function: &str) -> io::Result<String> {
        let kind = if ramp.is_round { "/ShadingType 3/Coords[0 0 0 0 0 1]" } else { "/ShadingType 2/Coords[0 0 1 0]" };
        let shading = format!("<<{kind}/ColorSpace {space}/Extend[true true]/Function {function}>>");
        self.named(List::Pattern, format!("<</Type/Pattern/PatternType 2/Matrix[{}]/Shading {shading}>>", exact(matrix)))
    }

    /// Hides the clear parts of a gradient.
    fn mask_of(&mut self, gradient: &Gradient) -> io::Result<Option<Id>> {
        let (Some(ramp), Some(matrix)) = (self.drawing.ramps.get(&gradient.name), gradient.matrix) else { return Ok(None) };
        if ramp.stops.iter().all(|stop| stop.opacity == 1.0) {
            return Ok(None);
        }
        let lights: Vec<_> = ramp.stops.iter().map(|stop| vec![stop.opacity]).collect();
        let Some(function) = function(ramp, &lights) else { return Ok(None) };
        let pattern = self.shading(ramp, matrix, "/DeviceGray", &function)?;
        let content = format!("/Pattern cs /{pattern} scn -40000 -40000 80000 80000 re f\n");
        let entries = format!(
            "/Type/XObject/Subtype/Form{EVERYWHERE}/Resources {} 0 R/Group<</S/Transparency/CS/DeviceGray/I true>>",
            self.resources
        );
        self.writer.stream(entries, content.as_bytes()).map(Some)
    }

    fn tiles(&mut self, name: &[u8], matrix: Matrix) -> io::Result<Option<String>> {
        let drawing = self.drawing;
        let Some(tile) = drawing.tiles.get(name).filter(|tile| !tile.items.is_empty()) else {
            self.lose("damaged pattern left out");
            return Ok(None);
        };
        let key = format!("tile {} {}", String::from_utf8_lossy(name), exact(matrix));
        if let Some(name) = self.known.get(&key) {
            return Ok(Some(name.clone()));
        }
        // Noted before its content is read: a pattern may use itself.
        let id = self.writer.reserve();
        let place = self.name(List::Pattern, id);
        self.known.insert(key, place.clone());
        let pen = std::mem::take(&mut self.pen);
        let mut content = String::new();
        let boards = std::mem::replace(&mut self.boards, vec![tile.bounds]);
        let page = std::mem::take(&mut self.page);
        let reaches = Reach::of_all(&tile.items, &self.letters);
        self.items(&tile.items, &reaches, &mut content)?;
        (self.pen, self.boards, self.page) = (pen, boards, page);
        let Bounds { left, bottom, right, top } = tile.bounds;
        let entries = format!(
            "/Type/Pattern/PatternType 1/PaintType 1/TilingType 1/BBox[{}]/XStep {}/YStep {}/Matrix[{}]/Resources {} 0 R\
             /Filter/FlateDecode",
            numbers(&[left, bottom, right, top]),
            number(right - left),
            number(top - bottom),
            exact(matrix),
            self.resources
        );
        self.writer.fill_stream(id, entries, &self.writer.pressed(content.as_bytes()))?;
        Ok(Some(place))
    }

    fn text(&mut self, text: &Text, out: &mut String) -> io::Result<()> {
        let drawing = self.drawing;
        if !self.letters.knows(text) {
            self.lose("text left out");
        }
        if self.letters.is_unusual(text) {
            self.lose("text along a path or from top to bottom may lie elsewhere");
        }
        for run in self.letters.runs(text) {
            let style = |ink: &Ink| ink.style.as_ref().and_then(|name| drawing.styles.get(name));
            // Gradients on letters would need the extent of the text as it was set.
            let known = |paint: Option<&Paint>| paint.filter(|paint| matches!(paint, Paint::Color(_))).cloned();
            let is_lost = |paint: Option<&Paint>| paint.is_some_and(|paint| !matches!(paint, Paint::Color(_)));
            let plain = |ink: &Ink| Paint::Color(ink.color.clone().unwrap_or(Color::Gray(0.0)));
            let fill = run
                .fill
                .as_ref()
                .map(|ink| known(style(ink).and_then(|style| style.fill.as_ref())).unwrap_or_else(|| plain(ink)));
            let stroke = run.stroke.as_ref().map(|ink| {
                let paint = style(ink).and_then(|style| style.stroke.as_ref()).map(|(paint, _)| paint);
                let line = Line { width: run.line, cap: 0, join: 0, miter_limit: 4.0, dashes: Vec::new(), dash_start: 0.0 };
                (known(paint).unwrap_or_else(|| plain(ink)), line)
            });
            let painted = [
                run.fill.as_ref().and_then(style).and_then(|style| style.fill.as_ref()),
                run.stroke.as_ref().and_then(style).and_then(|style| style.stroke.as_ref()).map(|(paint, _)| paint),
            ];
            if painted.into_iter().any(is_lost) {
                self.lose("text with a gradient or pattern painted in one colour");
            }
            let of_letters = run.fill.as_ref().and_then(style);
            let look = if text.look == Look::PLAIN { of_letters.map_or(Look::PLAIN, |style| style.look) } else { text.look };
            let Some(Ready { font, words, missing }) = self.letters.ready(text, &run, &mut self.writer) else {
                if run.size > 0.0 && !run.text.trim().is_empty() {
                    self.lose("text left out");
                }
                continue;
            };
            if let Some(missing) = missing {
                self.lose(format!("letters of {missing} drawn with Arial: the font is not on this computer"));
            }
            self.set_state(look, of_letters.map_or((false, false), |style| style.is_over), None, out)?;
            let mode = match self.set_paints(fill.as_ref(), stroke.as_ref(), out)? {
                (false, false) => continue,
                (true, false) => 0,
                (false, true) => 1,
                (true, true) => 2,
            };
            let name = match self.fonts.get(&font) {
                Some(name) => name.clone(),
                None => {
                    let name = self.name(List::Font, font);
                    self.fonts.insert(font, name.clone());
                    name
                }
            };
            *out += &format!("BT {mode} Tr /{name} {words} ET\n");
        }
        Ok(())
    }

    fn picture(&mut self, picture: &Picture, out: &mut String) -> io::Result<()> {
        self.set_state(picture.look, (false, false), None, out)?;
        if let Some(ink) = &picture.ink {
            let words = self.color(ink, false)?;
            if self.pen.fill != words {
                *out += &words;
                self.pen.fill = words;
            }
        }
        let name = self.image(picture)?;
        *out += &format!("q {} cm /{name} Do Q\n", exact(square(picture)));
        Ok(())
    }

    fn image(&mut self, picture: &Picture) -> io::Result<String> {
        // The same dots may lie in many places.
        let digest = |bytes: &[u8]| (hash(bytes), bytes.len());
        let alpha = picture.alpha.as_ref().map(|alpha| digest(alpha));
        let is_mask = picture.ink.is_some();
        let key = format!("picture {:?} {alpha:?} {} {} {is_mask}", digest(&picture.pixels), picture.width, picture.channels);
        if let Some(name) = self.known.get(&key) {
            return Ok(name.clone());
        }
        let size = format!("/Type/XObject/Subtype/Image/Width {}/Height {}/Filter/FlateDecode", picture.width, picture.height);
        let mask = match &picture.alpha {
            Some(alpha) => {
                let id = self
                    .writer
                    .stream(format!("{size}/ColorSpace/DeviceGray/BitsPerComponent 8"), &self.writer.pressed(alpha))?;
                format!("/SMask {id} 0 R")
            }
            None => String::new(),
        };
        let own = self.own_space.as_ref().filter(|(parts, _)| *parts == picture.channels);
        let place = own.and_then(|(_, name)| name[1..].parse::<usize>().ok());
        let space = match (place, picture.channels) {
            (Some(place), _) => format!(" {} 0 R", self.lists[List::Space as usize][place]),
            (None, 4) => "/DeviceCMYK".to_owned(),
            (None, 3) => "/DeviceRGB".to_owned(),
            (None, _) => "/DeviceGray".to_owned(),
        };
        let kind = if is_mask { "/ImageMask true".to_owned() } else { format!("/ColorSpace{space}") };
        let entries = format!("{size}{kind}/BitsPerComponent {}{mask}", picture.bits);
        let id = self.writer.stream(entries, &self.writer.pressed(&picture.pixels))?;
        let name = self.name(List::Object, id);
        self.known.insert(key, name.clone());
        Ok(name)
    }

    fn stamp(&mut self, stamp: &Stamp, out: &mut String) -> io::Result<()> {
        let Some((id, area)) = form_of_page(&mut self.writer, stamp.file.to_vec())? else {
            self.lose("damaged object left out");
            return Ok(());
        };
        self.set_state(stamp.look, (false, false), None, out)?;
        let [x0, y0, x1, y1] = stamp.bounds;
        let (width, height) = ((x1 - x0) / (area.right - area.left), (y1 - y0) / (area.top - area.bottom));
        let matrix = Matrix([width, 0.0, 0.0, height, x0 - area.left * width, y0 - area.bottom * height]);
        let name = self.name(List::Object, id);
        *out += &format!("q {} cm /{name} Do Q\n", exact(matrix));
        Ok(())
    }
}

/// How objects mix, by Illustrator's number.
const BLENDS: [&str; 16] = [
    "Normal",
    "Multiply",
    "Screen",
    "Overlay",
    "SoftLight",
    "HardLight",
    "ColorDodge",
    "ColorBurn",
    "Darken",
    "Lighten",
    "Difference",
    "Exclusion",
    "Hue",
    "Saturation",
    "Color",
    "Luminosity",
];

fn put_text(text: &str, out: &mut Vec<u8>) {
    if text.is_ascii() {
        return put_string(text.as_bytes(), out);
    }
    let wide: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
    put_string(&[&[0xFE, 0xFF], &wide[..]].concat(), out);
}

fn put_path(path: &[Segment], out: &mut String) {
    for segment in path {
        *out += &match *segment {
            Segment::Move(to) => format!("{} m\n", numbers(&[to.x, to.y])),
            Segment::Line(to) => format!("{} l\n", numbers(&[to.x, to.y])),
            Segment::Curve(first, second, to) => format!("{} c\n", numbers(&[first.x, first.y, second.x, second.y, to.x, to.y])),
            Segment::Close => "h\n".to_owned(),
        };
    }
}

fn line_words(line: &Line) -> String {
    format!(
        "{} w {} J {} j {} M [{}] {} d\n",
        number(line.width),
        line.cap.min(2),
        line.join.min(2),
        number(line.miter_limit),
        numbers(&line.dashes),
        number(line.dash_start)
    )
}

/// The parts of a colour in the colours of the drawing.
fn flat(color: &Color, model: Model) -> Vec<f64> {
    let to_rgb = |[c, m, y, k]: [f64; 4]| [c, m, y].map(|ink| (1.0 - ink) * (1.0 - k)).to_vec();
    let to_cmyk = |[r, g, b]: [f64; 3]| {
        let k = 1.0 - r.max(g).max(b);
        let rest = |light: f64| if k < 1.0 { (1.0 - light - k) / (1.0 - k) } else { 0.0 };
        vec![rest(r), rest(g), rest(b), k]
    };
    match (color, model) {
        (Color::Gray(light), Model::Rgb) => vec![*light; 3],
        (Color::Gray(light), Model::Cmyk) => vec![0.0, 0.0, 0.0, 1.0 - light],
        (Color::Rgb(parts), Model::Rgb) => parts.to_vec(),
        (Color::Rgb(parts), Model::Cmyk) => to_cmyk(*parts),
        (Color::Cmyk(parts), Model::Rgb) => to_rgb(*parts),
        (Color::Cmyk(parts), Model::Cmyk) => parts.to_vec(),
        (Color::Spot(spot, tint), model) => {
            let look = match spot.look {
                SpotLook::Rgb(parts) => Color::Rgb(parts.map(|light| 1.0 - (1.0 - light) * tint)),
                SpotLook::Cmyk(parts) | SpotLook::Lab { cmyk: parts, .. } => Color::Cmyk(parts.map(|ink| ink * tint)),
            };
            flat(&look, model)
        }
    }
}

/// The function that leads through the stops of a gradient.
fn function(ramp: &Ramp, values: &[Vec<f64>]) -> Option<String> {
    let (first, last) = (ramp.stops.first()?, ramp.stops.last()?);
    let (start, end) = (&values[0], values.last()?);
    // Nothing changes before the first stop and after the last one.
    let mut pieces = Vec::new();
    if first.at > 0.0 {
        pieces.push((first.at, start, start, 1.0));
    }
    for (pair, colors) in ramp.stops.windows(2).zip(values.windows(2)) {
        if pair[1].at > pair[0].at {
            pieces.push((pair[1].at, &colors[0], &colors[1], 0.5_f64.ln() / pair[0].middle.ln()));
        }
    }
    if last.at < 1.0 || pieces.is_empty() {
        pieces.push((1.0, end, end, 1.0));
    }
    let piece = |(_, from, to, bend): &(f64, &Vec<f64>, &Vec<f64>, f64)| {
        format!("<</FunctionType 2/Domain[0 1]/C0[{}]/C1[{}]/N {}>>", numbers(from), numbers(to), number(*bend))
    };
    if let [only] = &pieces[..] {
        return Some(piece(only));
    }
    let bounds: Vec<_> = pieces[..pieces.len() - 1].iter().map(|(at, ..)| at.to_string()).collect();
    Some(format!(
        "<</FunctionType 3/Domain[0 1]/Bounds[{}]/Encode[{}]/Functions[{}]>>",
        bounds.join(" "),
        "0 1 ".repeat(pieces.len()),
        pieces.iter().map(piece).collect::<String>()
    ))
}
