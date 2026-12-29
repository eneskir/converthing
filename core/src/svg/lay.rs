//! Lays an SVG drawing on the page of a PDF, the form in which the rest of the program takes drawings.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::Path;
use std::rc::Rc;

use super::label;
use super::paint::{Look, Ready};
use super::shape::{Room, Side, change, ellipse, fitted, moved, numbers, path, polygon, rectangle, scaled, turned};
use super::style::{Style, Tree, address};
use super::words::{self, Fonts, Letter};
use crate::matrix::{Bounds, Matrix};
use crate::pdf::{Id, LOCK, Writer, form_of_page, hash, moved as moved_path, put_string};
use crate::raster::{depends_on_rule, one_way_round};
use crate::sheet;
use crate::vector::Segment;
use crate::writing::{Picture, as_page};
use crate::xml::Element;

pub const HIDDEN: &str = "hidden objects are not in it";
pub const EFFECTS: &str = "effects of the drawing that only a browser knows are not in it";
const PICTURES: &str = "pictures that could not be read are not in it";
const MOVES: &str = "it does not move any more: it is drawn as it begins";
const PAGES: &str = "text of a web page inside the drawing is not in it";
const ELSEWHERE: &str = "parts that lie in other files are not in it";
const ENDLESS: &str = "the drawing repeats itself without an end: the rest is not in it";
const SIGNS: &str = "letters that no font of this computer has are not in it";

/// Everything that contents may name.
#[derive(Clone, Copy)]
pub enum List {
    State,
    Pattern,
    Object,
    Layer,
}

const LISTS: [(&str, char); 4] = [("ExtGState", 'G'), ("Pattern", 'P'), ("XObject", 'X'), ("Properties", 'L')];

/// Where the painting is at the moment.
#[derive(Clone)]
pub struct Spot {
    /// From here to where the contents that are being written begin.
    pub place: Matrix,
    /// From here to the page.
    pub page: Matrix,
    /// The words for the state of mixing that were written last.
    pub state: String,
}

/// The name of a picture in the file, and where it lies.
type Placed = (String, [f64; 4]);

pub struct Paper<'t, 'a> {
    pub tree: &'t Tree<'a>,
    /// Where the drawing lies, for its pictures, and where files may be made.
    pub beside: &'t Path,
    pub scratch: &'t Path,
    pub writer: Writer<Vec<u8>>,
    lists: [Vec<Id>; LISTS.len()],
    /// The names of what was written already, by what it says.
    pub known: HashMap<String, String>,
    pictures: HashMap<(u64, usize), Option<Placed>>,
    pub resources: Id,
    pub fonts: Fonts,
    /// The faces that text of the page is set in.
    set_in: BTreeMap<usize, bool>,
    pub spot: Spot,
    /// What can be seen, on the page.
    pub area: Bounds,
    /// Where the pages lie, when there are several.
    pages: Vec<Bounds>,
    /// What elements that are only used take over.
    pub base: Style,
    /// The elements that are being painted, as one may use itself.
    pub open: Vec<*const Element>,
    /// How many drawings this one stands in.
    pub depth: usize,
    /// How many elements may still come.
    pub left: usize,
    /// How many `use` are open. What is used by such that are used themselves counts for more, as it may never end.
    pub uses: usize,
    layers: Layers,
    pub losses: Vec<String>,
}

#[derive(Default)]
struct Layers {
    all: Vec<Id>,
    hidden: Vec<Id>,
    locked: Vec<Id>,
    /// As the list of layers has them, those of the innermost open layer last.
    orders: Vec<Vec<String>>,
}

pub struct Laid {
    pub file: Vec<u8>,
    pub losses: Vec<String>,
}

/// How large the drawing is in dots, and the box that its numbers fill.
pub fn size(tree: &Tree) -> ((f64, f64), Option<[f64; 4]>) {
    let room = Room { width: 300.0, height: 150.0, letters: 16.0, first_letters: 16.0 };
    let view = view_box(tree, tree.root);
    let told = |name: &str, side: Side| {
        let text = tree.get(tree.root, name).filter(|text| !text.contains('%'))?;
        room.length(text, side).filter(|length| *length > 0.0)
    };
    let size = match (told("width", Side::Across), told("height", Side::Down), view) {
        (Some(width), Some(height), _) => (width, height),
        (Some(width), None, Some([.., w, h])) => (width, width * h / w),
        (None, Some(height), Some([.., w, h])) => (height * w / h, height),
        (None, None, Some([.., w, h])) => (w, h),
        (width, height, None) => (width.unwrap_or(room.width), height.unwrap_or(room.height)),
    };
    (size, view)
}

fn view_box(tree: &Tree, element: &Element) -> Option<[f64; 4]> {
    let view: [f64; 4] = numbers(tree.get(element, "viewBox")?).try_into().ok()?;
    (view[2] > 0.0 && view[3] > 0.0).then_some(view)
}

pub fn lay(tree: &Tree, beside: &Path, scratch: &Path, depth: usize) -> io::Result<Laid> {
    /// Points in a dot, and the longest page that readers have to show.
    const POINTS: f64 = 0.75;
    const LONGEST: f64 = 14_400.0;
    let ((width, height), view) = size(tree);
    let scale = (LONGEST / width.max(height)).min(POINTS);
    let (wide, high) = (width * scale, height * scale);
    let first = Style::first();
    let usual = Room { width, height, letters: first.size, first_letters: first.size };
    let base = first.of(tree, tree.root, &usual);
    let room = Room { letters: base.size, first_letters: base.size, ..usual };
    let page = Matrix([scale, 0.0, 0.0, -scale, 0.0, high]);
    let area = Bounds { left: 0.0, bottom: 0.0, right: wide, top: high };
    let mut paper = Paper::new(tree, beside, scratch, base.clone(), page, area)?;
    paper.depth = depth;
    if tree.moves {
        paper.lose(MOVES);
    }
    let mut out = format!("{} cm\n", exact(page));
    if let Some(ground) = tree.get(tree.root, "background-color").or(tree.get(tree.root, "background"))
        && let Some(ready) = paper.tone(ground, &base)
    {
        paper.fill(&rectangle([0.0, 0.0, width, height], (0.0, 0.0)), false, &ready, &Look::default(), &mut out)?;
    }
    let how = tree.get(tree.root, "preserveAspectRatio").unwrap_or_default();
    let inside = view.map(|view| fitted(view, [0.0, 0.0, width, height], how).0);
    if depth == 0 {
        paper.pages = pages(tree, inside.unwrap_or(Matrix::IDENTITY).then(page));
        for page in &paper.pages {
            let Bounds { left, bottom, right, top } = &mut paper.area;
            (*left, *bottom) = (left.min(page.left), bottom.min(page.bottom));
            (*right, *top) = (right.max(page.right), top.max(page.top));
        }
    }
    let inner = view.map_or(room, |[.., w, h]| Room { width: w, height: h, ..room });
    paper.within(inside.unwrap_or(Matrix::IDENTITY), &mut out, |paper, out| {
        paper.mixed(tree.root, &base, &inner, out, |paper, _, out| paper.children(tree.root, &base, &inner, out))
    })?;
    paper.finish(&out)
}

/// The pages that Inkscape keeps in one drawing, when there are several.
fn pages(tree: &Tree, to_page: Matrix) -> Vec<Bounds> {
    const MOST: usize = 2000;
    let views = tree.root.children().filter(|child| child.is("namedview"));
    let pages = views.flat_map(Element::children).filter(|child| child.is("page")).take(MOST);
    let pages: Vec<_> = pages
        .filter_map(|page| {
            let told = |name: &str| page.get(name)?.trim().parse::<f64>().ok().filter(|value| value.is_finite());
            let (x, y) = (told("x").unwrap_or(0.0), told("y").unwrap_or(0.0));
            let (width, height) = (told("width").filter(|side| *side > 0.0)?, told("height").filter(|side| *side > 0.0)?);
            let (one, other) = (to_page.apply(x, y), to_page.apply(x + width, y + height));
            let (left, right) = (one.x.min(other.x), one.x.max(other.x));
            Some(Bounds { left, right, bottom: one.y.min(other.y), top: one.y.max(other.y) })
        })
        .collect();
    if pages.len() > 1 { pages } else { Vec::new() }
}

pub fn number(value: f64, digits: i32) -> String {
    let fine = 10_f64.powi(digits);
    ((value * fine).round() / fine + 0.0).to_string()
}

/// Matrices need every digit.
pub fn exact(matrix: Matrix) -> String {
    matrix.0.map(|value| (value + 0.0).to_string()).join(" ")
}

fn references(ids: &[Id]) -> String {
    ids.iter().map(|id| format!("{id} 0 R")).collect::<Vec<_>>().join(" ")
}

/// The path of a shape, as it lies in its own room.
pub fn outline(tree: &Tree, element: &Element, room: &Room) -> Option<Vec<Segment>> {
    let length = |name: &str, side: Side| tree.get(element, name).and_then(|text| room.length(text, side));
    let along = |name: &str, side: Side| length(name, side).unwrap_or(0.0);
    let path = match element.local() {
        "path" => {
            let data = tree.get(element, "d")?;
            let inside = data.strip_prefix("path(").map(|data| data.trim_end_matches(')').trim_matches(['"', '\'']));
            path(inside.unwrap_or(data))
        }
        "rect" => {
            let (width, height) = (length("width", Side::Across)?, length("height", Side::Down)?);
            if width <= 0.0 || height <= 0.0 {
                return None;
            }
            let round = (length("rx", Side::Across), length("ry", Side::Down));
            let round = (round.0.or(round.1).unwrap_or(0.0).max(0.0), round.1.or(round.0).unwrap_or(0.0).max(0.0));
            rectangle([along("x", Side::Across), along("y", Side::Down), width, height], round)
        }
        "circle" => {
            let radius = length("r", Side::Both).filter(|radius| *radius > 0.0)?;
            ellipse(along("cx", Side::Across), along("cy", Side::Down), radius, radius)
        }
        "ellipse" => {
            let (rx, ry) = (length("rx", Side::Across), length("ry", Side::Down));
            let (rx, ry) = (rx.or(ry)?, ry.or(rx)?);
            if rx <= 0.0 || ry <= 0.0 {
                return None;
            }
            ellipse(along("cx", Side::Across), along("cy", Side::Down), rx, ry)
        }
        "line" => {
            let at = |x: &str, y: &str| crate::vector::Point { x: along(x, Side::Across), y: along(y, Side::Down) };
            vec![Segment::Move(at("x1", "y1")), Segment::Line(at("x2", "y2"))]
        }
        "polyline" => polygon(tree.get(element, "points")?, false),
        "polygon" => polygon(tree.get(element, "points")?, true),
        _ => return None,
    };
    (!path.is_empty()).then_some(path)
}

/// `Layer_x0020_1` as Illustrator writes `Layer 1`.
fn plain_name(id: &str) -> String {
    let mut out = String::new();
    let mut rest = id;
    while let Some(at) = rest.find("_x") {
        out += &rest[..at];
        let code = rest[at + 2..].split_once('_').filter(|(code, _)| (2..=6).contains(&code.len()));
        match code.and_then(|(code, after)| Some((char::from_u32(u32::from_str_radix(code, 16).ok()?)?, after))) {
            Some((letter, after)) => {
                out.push(letter);
                rest = after;
            }
            None => {
                out += "_x";
                rest = &rest[at + 2..];
            }
        }
    }
    (out + rest).replace('_', " ").trim().to_owned()
}

/// Whether the element is only there to be used by others, or says nothing for the eye.
fn is_painted(element: &Element) -> bool {
    matches!(
        element.local(),
        "g" | "a"
            | "svg"
            | "use"
            | "switch"
            | "text"
            | "image"
            | "foreignObject"
            | "path"
            | "rect"
            | "circle"
            | "ellipse"
            | "line"
            | "polyline"
            | "polygon"
    )
}

/// What an area is cut out by.
enum Cut {
    /// Words that hide everything outside.
    Words(String),
    Mask(String),
    Nothing,
}

impl<'t, 'a> Paper<'t, 'a> {
    pub fn new(
        tree: &'t Tree<'a>,
        beside: &'t Path,
        scratch: &'t Path,
        base: Style,
        page: Matrix,
        area: Bounds,
    ) -> io::Result<Self> {
        const MOST_ELEMENTS: usize = 2_000_000;
        let mut writer = Writer::new(Vec::new())?;
        let resources = writer.reserve();
        Ok(Self {
            tree,
            beside,
            scratch,
            writer,
            lists: Default::default(),
            known: HashMap::new(),
            pictures: HashMap::new(),
            resources,
            fonts: Fonts::default(),
            set_in: BTreeMap::new(),
            spot: Spot { place: page, page, state: String::new() },
            area,
            pages: Vec::new(),
            base,
            open: Vec::new(),
            depth: 0,
            left: MOST_ELEMENTS,
            uses: 0,
            layers: Layers { orders: vec![Vec::new()], ..Layers::default() },
            losses: Vec::new(),
        })
    }

    /// The file with these contents on its page.
    fn finish(self, out: &str) -> io::Result<Laid> {
        let mut paper = self;
        for family in std::mem::take(&mut paper.fonts.missing) {
            paper.losses.push(format!("letters of {family} drawn with another font: the font is not on this computer"));
        }
        if paper.fonts.lacks_letters {
            paper.losses.push(SIGNS.to_owned());
        }
        let losses = std::mem::take(&mut paper.losses);
        let (file, _) = paper.closed(out)?;
        Ok(Laid { file, losses })
    }

    /// The file, and the fonts for the next one.
    pub fn closed(mut self, out: &str) -> io::Result<(Vec<u8>, Fonts)> {
        let mut fonts = String::new();
        let faces: Vec<usize> = self.set_in.iter().filter(|(_, is_inside)| **is_inside).map(|(face, _)| *face).collect();
        for at in faces {
            let face = &self.fonts.faces[at];
            if let Some(id) = sheet::font(&mut self.writer, face.font.face(), &face.used)? {
                fonts += &format!("/T{at} {id} 0 R");
            }
        }
        let mut resources = format!("<</Font<<{fonts}>>");
        for ((name, letter), ids) in LISTS.iter().zip(&self.lists) {
            let entries: String = ids.iter().enumerate().map(|(index, id)| format!("/{letter}{index} {id} 0 R")).collect();
            resources += &format!("/{name}<<{entries}>>");
        }
        self.writer.fill(self.resources, resources + ">>")?;
        let content = self.writer.stream("/Filter/FlateDecode", &self.writer.pressed(out.as_bytes()))?;
        let pages = self.writer.reserve();
        // Each page is another look at the same drawing.
        let sides = if self.pages.is_empty() { vec![self.area] } else { std::mem::take(&mut self.pages) };
        let mut kids = Vec::new();
        for Bounds { left, bottom, right, top } in sides {
            let sides = [left, bottom, right, top].map(|side| number(side, 5)).join(" ");
            kids.push(self.writer.object(format!(
                "<</Type/Page/Parent {pages} 0 R/MediaBox[{sides}]/Contents {content} 0 R/Resources {} 0 R\
                 /Group<</S/Transparency/CS/DeviceRGB/I false/K false>>>>",
                self.resources
            ))?);
        }
        self.writer.fill(pages, format!("<</Type/Pages/Count {}/Kids[{}]>>", kids.len(), references(&kids)))?;
        let Layers { all, hidden, locked, orders } = &self.layers;
        let order: String = orders.iter().flatten().rev().map(|told| format!("{told} ")).collect();
        let shown = format!("/Order[{order}]/OFF[{}]/Locked[{}]", references(hidden), references(locked));
        let layers =
            if all.is_empty() { String::new() } else { format!("/OCProperties<</OCGs[{}]/D<<{shown}>>>>", references(all)) };
        let catalog = self.writer.object(format!("<</Type/Catalog/Pages {pages} 0 R{layers}>>"))?;
        Ok((self.writer.closed(catalog, None)?, self.fonts))
    }

    fn count(&mut self) {
        self.left = self.left.saturating_sub(1 + self.uses * self.uses);
    }

    pub fn lose(&mut self, what: &str) {
        if !self.losses.iter().any(|known| known == what) {
            self.losses.push(what.to_owned());
        }
    }

    /// Gives a new part of the resources its name.
    pub fn name(&mut self, list: List, id: Id) -> String {
        let ids = &mut self.lists[list as usize];
        ids.push(id);
        format!("{}{}", LISTS[list as usize].1, ids.len() - 1)
    }

    /// The name of an object that may be there already.
    pub fn named(&mut self, list: List, body: String) -> io::Result<String> {
        if let Some(name) = self.known.get(&body) {
            return Ok(name.clone());
        }
        let id = self.writer.object(&body)?;
        let name = self.name(list, id);
        self.known.insert(body, name.clone());
        Ok(name)
    }

    /// How many digits behind the point make a difference on the page.
    pub fn digits(&self) -> i32 {
        const ON_PAGE: f64 = 4.0;
        let scale = self.spot.page.scale();
        if scale > 0.0 { (ON_PAGE + scale.log10()).ceil().clamp(0.0, 9.0) as i32 } else { 9 }
    }

    /// What can be seen, in the numbers used here.
    pub fn seen(&self) -> Bounds {
        const NOWHERE: Bounds = Bounds { left: 0.0, bottom: 0.0, right: 0.0, top: 0.0 };
        let Some(back) = self.spot.page.inverse() else { return NOWHERE };
        let Bounds { left, bottom, right, top } = self.area.grown(1.0);
        Bounds::around([(left, bottom), (right, bottom), (right, top), (left, top)].map(|(x, y)| back.apply(x, y)))
            .unwrap_or(NOWHERE)
    }

    pub fn put_path(&self, path: &[Segment], out: &mut String) {
        let digits = self.digits();
        let told = |point: crate::vector::Point| format!("{} {} ", number(point.x, digits), number(point.y, digits));
        for segment in path {
            match *segment {
                Segment::Move(to) => *out += &(told(to) + "m\n"),
                Segment::Line(to) => *out += &(told(to) + "l\n"),
                Segment::Curve(first, second, to) => *out += &(told(first) + &told(second) + &told(to) + "c\n"),
                Segment::Close => *out += "h\n",
            }
        }
    }

    /// Paints in numbers that this matrix leads out of. Nothing if they all fall together.
    pub fn within(
        &mut self,
        matrix: Matrix,
        out: &mut String,
        paint: impl FnOnce(&mut Self, &mut String) -> io::Result<()>,
    ) -> io::Result<()> {
        if matrix == Matrix::IDENTITY {
            return paint(self, out);
        }
        if matrix.inverse().is_none() {
            return Ok(());
        }
        let spot = self.spot.clone();
        self.spot.place = matrix.then(spot.place);
        self.spot.page = matrix.then(spot.page);
        *out += &format!("q {} cm\n", exact(matrix));
        paint(self, out)?;
        *out += "Q\n";
        self.spot = spot;
        Ok(())
    }

    /// Paints into an object of its own, which begins in the numbers used here.
    pub fn form(&mut self, group: &str, paint: impl FnOnce(&mut Self, &mut String) -> io::Result<()>) -> io::Result<Id> {
        let spot = self.spot.clone();
        self.spot.place = Matrix::IDENTITY;
        self.spot.state = String::new();
        let mut content = String::new();
        paint(self, &mut content)?;
        self.spot = spot;
        let Bounds { left, bottom, right, top } = self.seen();
        let digits = self.digits();
        let sides = [left, bottom, right, top].map(|side| number(side, digits)).join(" ");
        let entries = format!(
            "/Type/XObject/Subtype/Form/BBox[{sides}]/Resources {} 0 R/Group<</S/Transparency{group}>>/Filter/FlateDecode",
            self.resources
        );
        self.writer.stream(entries, &self.writer.pressed(content.as_bytes()))
    }

    /// Paints something that mixes as a whole with what lies under it.
    pub fn grouped(
        &mut self,
        look: &Look,
        out: &mut String,
        paint: impl FnOnce(&mut Self, &mut String) -> io::Result<()>,
    ) -> io::Result<()> {
        if look.is_plain() {
            return paint(self, out);
        }
        let id = self.form(if look.is_apart { "/I true/K false" } else { "/I false/K false" }, paint)?;
        let name = self.name(List::Object, id);
        self.set_state(look, 1.0, None, out)?;
        *out += &format!("/{name} Do\n");
        Ok(())
    }

    pub fn children(&mut self, element: &'a Element, style: &Style, room: &Room, out: &mut String) -> io::Result<()> {
        for child in element.children() {
            self.element(child, style, room, out)?;
        }
        Ok(())
    }

    pub fn element(&mut self, element: &'a Element, around: &Style, room: &Room, out: &mut String) -> io::Result<()> {
        const DEEPEST: usize = 200;
        if !is_painted(element) {
            return Ok(());
        }
        if self.left == 0 || self.open.len() > DEEPEST {
            self.lose(ENDLESS);
            return Ok(());
        }
        self.count();
        let is_top = self.open.is_empty() && element.is("g");
        let layer = if is_top || element.get("groupmode") == Some("layer") { layer_name(element) } else { None };
        let is_hidden = self.tree.get(element, "display") == Some("none");
        if is_hidden && layer.is_none() {
            self.lose(HIDDEN);
            return Ok(());
        }
        let style = around.of(self.tree, element, room);
        let room = Room { letters: style.size, ..*room };
        let id = std::ptr::from_ref(element);
        if self.open.contains(&id) {
            return Ok(());
        }
        self.open.push(id);
        let state = self.spot.state.clone();
        if let Some(name) = &layer {
            let mut body = b"<</Type/OCG/Name".to_vec();
            let wide: Vec<u8> = [0xFE, 0xFF].into_iter().chain(name.encode_utf16().flat_map(u16::to_be_bytes)).collect();
            put_string(if name.is_ascii() { name.as_bytes() } else { &wide }, &mut body);
            body.extend(b">>");
            let id = self.writer.object(body)?;
            let word = self.name(List::Layer, id);
            self.layers.all.push(id);
            self.layers.hidden.extend(is_hidden.then_some(id));
            self.layers.locked.extend((element.get("insensitive") == Some("true")).then_some(id));
            self.layers.orders.push(vec![id.to_string()]);
            *out += &format!("/OC /{word} BDC\n");
        }
        let is_locked = layer.is_none() && element.get("insensitive") == Some("true");
        if is_locked {
            *out += &format!("/{LOCK} BMC\n");
        }
        let matrix = self.change(element, &style, &room);
        self.within(matrix, out, |paper, out| {
            paper.mixed(element, &style, &room, out, |paper, look, out| paper.painted(element, &style, &room, look, out))
        })?;
        if is_locked {
            *out += "EMC\n";
        }
        if layer.is_some() {
            *out += "EMC\n";
            // Hidden parts are left out by some readers, with the state that they set.
            self.spot.state = state;
            if is_hidden {
                self.spot.state = "unknown".to_owned();
            }
            if let Some(mut parts) = self.layers.orders.pop() {
                let own = parts.remove(0);
                let inside: String = parts.iter().rev().map(|told| format!("{told} ")).collect();
                let told = if inside.is_empty() { format!("{own} 0 R") } else { format!("{own} 0 R[{inside}]") };
                self.layers.orders.last_mut().into_iter().for_each(|orders| orders.push(told.clone()));
            }
        }
        self.open.pop();
        Ok(())
    }

    /// How the element is moved, turned and scaled.
    fn change(&mut self, element: &'a Element, style: &Style, room: &Room) -> Matrix {
        let tree = self.tree;
        let Some(text) = tree.get(element, "transform") else { return Matrix::IDENTITY };
        let Some(matrix) = style.settled(text).and_then(|text| change(&text, room)) else { return Matrix::IDENTITY };
        let Some(origin) = tree.get(element, "transform-origin") else { return matrix };
        let of_box = matches!(tree.get(element, "transform-box"), Some("fill-box" | "content-box" | "stroke-box"));
        let around = if of_box { self.extent(element, style, room) } else { None };
        let (left, top, width, height) =
            around.map_or((0.0, 0.0, room.width, room.height), |b| (b.left, b.bottom, b.right - b.left, b.top - b.bottom));
        let own = Room { width, height, ..*room };
        let (mut x, mut y) = (None, None);
        for part in origin.split_ascii_whitespace() {
            match part {
                "left" => x = Some(0.0),
                "right" => x = Some(width),
                "top" => y = Some(0.0),
                "bottom" => y = Some(height),
                "center" if x.is_none() => x = Some(width / 2.0),
                "center" => y = Some(height / 2.0),
                _ if x.is_none() => x = own.length(part, Side::Across),
                _ if y.is_none() => y = own.length(part, Side::Down),
                _ => {}
            }
        }
        let (x, y) = (left + x.unwrap_or(width / 2.0), top + y.unwrap_or(height / 2.0));
        moved(-x, -y).then(matrix).then(moved(x, y))
    }

    /// Does what the element says of itself as a whole: how solid it is, what hides parts of it, how it mixes.
    pub fn mixed(
        &mut self,
        element: &'a Element,
        style: &Style,
        room: &Room,
        out: &mut String,
        paint: impl FnOnce(&mut Self, &Look, &mut String) -> io::Result<()>,
    ) -> io::Result<()> {
        let tree = self.tree;
        let mut look = Look { opacity: words::solid(tree, element), ..Look::default() };
        if look.opacity == 0.0 {
            return Ok(());
        }
        look.set_blend(tree.get(element, "mix-blend-mode"));
        look.is_apart = element.children().any(|child| has_blends(tree, child));
        if tree.get(element, "isolation") == Some("isolate") && look.is_apart {
            look.is_whole = true;
        }
        let state = self.spot.state.clone();
        let mut is_cut = false;
        if let Some(told) = tree.get(element, "clip-path").filter(|told| *told != "none") {
            match tree.link(told).filter(|clip| clip.is("clipPath")) {
                Some(clip) => match self.cut(clip, element, style, room)? {
                    Cut::Nothing => return Ok(()),
                    Cut::Words(words) => {
                        is_cut = true;
                        *out += "q\n";
                        *out += &words;
                    }
                    Cut::Mask(mask) => look.masks.push(mask),
                },
                None if address(told).is_none() => self.lose(EFFECTS),
                None => {}
            }
        }
        if let Some(mask) = tree.get(element, "mask").and_then(|told| tree.link(told)).filter(|mask| mask.is("mask")) {
            match self.mask(mask, element, style, room)? {
                Some(mask) => look.masks.push(mask),
                None => return self.uncut(is_cut, state, out),
            }
        }
        let filter = tree.get(element, "filter").filter(|told| *told != "none").map(str::to_owned);
        match filter {
            Some(told) if self.filtered(&told, element, style, room, &look, out)? => {}
            // Without its effect.
            _ => {
                // More masks than one need more groups than one.
                let outer = if look.masks.len() > 1 { look.masks.pop() } else { None };
                match outer {
                    Some(outer) => {
                        let outer = Look { masks: vec![outer], ..Look::default() };
                        self.grouped(&outer, out, |paper, out| paint(paper, &look, out))?;
                    }
                    None => paint(self, &look, out)?,
                }
            }
        }
        self.uncut(is_cut, state, out)
    }

    fn uncut(&mut self, is_cut: bool, state: String, out: &mut String) -> io::Result<()> {
        if is_cut {
            *out += "Q\n";
            self.spot.state = state;
        }
        Ok(())
    }

    /// Paints what the element shows.
    pub fn painted(&mut self, element: &'a Element, style: &Style, room: &Room, look: &Look, out: &mut String) -> io::Result<()> {
        let tree = self.tree;
        match element.local() {
            "g" | "a" => self.grouped(look, out, |paper, out| paper.children(element, style, room, out)),
            "svg" => self.grouped(look, out, |paper, out| paper.viewport(element, style, room, None, out)),
            "use" => {
                let Some(meant) = tree.linked(element) else {
                    if element.get("href").is_some_and(|address| !address.starts_with('#')) {
                        self.lose(ELSEWHERE);
                    }
                    return Ok(());
                };
                let length = |name: &str, side: Side| tree.get(element, name).and_then(|text| room.length(text, side));
                let place = moved(length("x", Side::Across).unwrap_or(0.0), length("y", Side::Down).unwrap_or(0.0));
                let size = (length("width", Side::Across), length("height", Side::Down));
                self.uses += 1;
                let done = self.grouped(look, out, |paper, out| {
                    paper.within(place, out, |paper, out| {
                        if meant.is("symbol") {
                            let own = style.of(tree, meant, room);
                            paper.mixed(meant, &own, room, out, |paper, look, out| {
                                paper.grouped(look, out, |paper, out| paper.viewport(meant, &own, room, Some(size), out))
                            })
                        } else if meant.is("svg") {
                            let own = style.of(tree, meant, room);
                            paper.viewport(meant, &own, room, Some(size), out)
                        } else {
                            paper.element(meant, style, room, out)
                        }
                    })
                });
                self.uses -= 1;
                done
            }
            "switch" => {
                let suits = |child: &&Element| {
                    let speaks = |told: &str| told.split(',').any(|one| one.trim().to_ascii_lowercase().starts_with("en"));
                    child.get("requiredExtensions").is_none_or(str::is_empty)
                        && !child.get("requiredFeatures").is_some_and(|told| told.contains("Extensibility"))
                        && child.get("systemLanguage").is_none_or(speaks)
                };
                let all = || element.children().filter(|child| is_painted(child));
                let plain = all().filter(suits).find(|child| !child.is("foreignObject"));
                let shown = plain.or_else(|| all().find(suits)).or_else(|| all().last());
                self.grouped(look, out, |paper, out| shown.map_or(Ok(()), |shown| paper.element(shown, style, room, out)))
            }
            "text" => self.text(element, style, room, look, out),
            "image" => self.image(element, style, room, look, out),
            "foreignObject" => self.page_text(element, style, room, look, out),
            _ => match outline(tree, element, room) {
                Some(path) => {
                    let has_markers = matches!(element.local(), "path" | "line" | "polyline" | "polygon");
                    let is_steady = tree.get(element, "vector-effect") == Some("non-scaling-stroke");
                    self.shape(&path, style, room, (has_markers, is_steady), look, out)
                }
                None => Ok(()),
            },
        }
    }

    /// A drawing in the drawing, with a room of its own.
    fn viewport(
        &mut self,
        element: &'a Element,
        style: &Style,
        room: &Room,
        size: Option<(Option<f64>, Option<f64>)>,
        out: &mut String,
    ) -> io::Result<()> {
        let tree = self.tree;
        let length = |name: &str, side: Side| tree.get(element, name).and_then(|text| room.length(text, side));
        let is_used = size.is_some();
        let (wide, high) = size.unwrap_or_default();
        let width = wide.or(length("width", Side::Across)).unwrap_or(room.width);
        let height = high.or(length("height", Side::Down)).unwrap_or(room.height);
        if width <= 0.0 || height <= 0.0 {
            return Ok(());
        }
        let place =
            |name: &str, side: Side| if is_used && element.is("symbol") { 0.0 } else { length(name, side).unwrap_or(0.0) };
        let (x, y) = (place("x", Side::Across), place("y", Side::Down));
        let view = view_box(tree, element);
        let how = tree.get(element, "preserveAspectRatio").unwrap_or_default();
        let matrix = view.map_or(moved(x, y), |view| fitted(view, [x, y, width, height], how).0);
        let inner = match view {
            Some([.., w, h]) => Room { width: w, height: h, ..*room },
            None => Room { width, height, ..*room },
        };
        let is_open = matches!(tree.get(element, "overflow"), Some("visible" | "auto"));
        let state = self.spot.state.clone();
        if !is_open {
            *out += "q\n";
            self.put_path(&rectangle([x, y, width, height], (0.0, 0.0)), out);
            *out += "W n\n";
        }
        self.within(matrix, out, |paper, out| paper.children(element, style, &inner, out))?;
        self.uncut(!is_open, state, out)
    }

    /// The box around what the element shows, without the width of its lines, in the numbers inside of it.
    pub fn extent(&mut self, element: &'a Element, style: &Style, room: &Room) -> Option<Bounds> {
        let tree = self.tree;
        const MOST_USES: usize = 50;
        if self.left == 0 || self.uses > MOST_USES || self.tree.get(element, "display") == Some("none") {
            return None;
        }
        self.count();
        let of_all = |paper: &mut Self, matrix: Matrix, children: &mut dyn Iterator<Item = &'a Element>, room: &Room| {
            let mut whole: Option<Bounds> = None;
            for child in children.filter(|child| is_painted(child) || child.is("symbol")) {
                let own = style.of(tree, child, room);
                let Some(inside) = paper.extent(child, &own, room) else { continue };
                let of_child =
                    if tree.get(child, "transform").is_some() { paper.change(child, &own, room) } else { Matrix::IDENTITY };
                let moved = boxed(inside, of_child.then(matrix));
                whole = Some(whole.map_or(moved, |whole| whole.with(moved)));
            }
            whole
        };
        match element.local() {
            "g" | "a" | "switch" | "symbol" => of_all(self, Matrix::IDENTITY, &mut element.children(), room),
            "use" => {
                let meant = tree.linked(element)?;
                let length =
                    |name: &str, side: Side| tree.get(element, name).and_then(|text| room.length(text, side)).unwrap_or(0.0);
                self.uses += 1;
                let whole =
                    of_all(self, moved(length("x", Side::Across), length("y", Side::Down)), &mut std::iter::once(meant), room);
                self.uses -= 1;
                whole
            }
            "svg" | "image" | "foreignObject" => {
                let length = |name: &str, side: Side| tree.get(element, name).and_then(|text| room.length(text, side));
                let (x, y) = (length("x", Side::Across).unwrap_or(0.0), length("y", Side::Down).unwrap_or(0.0));
                let (width, height) = (length("width", Side::Across)?, length("height", Side::Down)?);
                Some(Bounds { left: x, bottom: y, right: x + width, top: y + height })
            }
            "text" => {
                let letters = words::set(tree, &mut self.fonts, element, style, room);
                letters.iter().filter_map(|letter| letter.bounds(&self.fonts)).reduce(Bounds::with)
            }
            _ => Bounds::of_path(&outline(tree, element, room)?),
        }
    }

    /// The matrix from the unit square to the box of the element.
    pub fn box_of(&mut self, element: &'a Element, style: &Style, room: &Room) -> Option<Matrix> {
        self.extent(element, style, room).map(square)
    }

    fn cut(&mut self, clip: &'a Element, element: &'a Element, style: &Style, room: &Room) -> io::Result<Cut> {
        let tree = self.tree;
        let id = std::ptr::from_ref(clip);
        if self.open.contains(&id) {
            return Ok(Cut::Nothing);
        }
        let own = self.base.of(tree, clip, room);
        let mut matrix = self.change(clip, &own, room);
        if tree.get(clip, "clipPathUnits") == Some("objectBoundingBox") {
            let Some(square) = self.box_of(element, style, room) else { return Ok(Cut::Nothing) };
            matrix = matrix.then(square);
        }
        self.open.push(id);
        // What cuts out the cutter itself.
        let mut before = String::new();
        let mut mask = None;
        if let Some(outer) = tree.get(clip, "clip-path").and_then(|told| tree.link(told)).filter(|outer| outer.is("clipPath")) {
            match self.cut(outer, element, style, room)? {
                Cut::Words(words) => before = words,
                Cut::Mask(outer) => mask = Some(outer),
                Cut::Nothing => {
                    self.open.pop();
                    return Ok(Cut::Nothing);
                }
            }
        }
        let mut pieces = Vec::new();
        let is_simple = self.pieces(clip, &own, room, matrix, &mut pieces) && mask.is_none();
        let cut = if pieces.is_empty() && is_simple {
            Cut::Nothing
        } else if let Some((path, is_even_odd)) = is_simple.then(|| joined(pieces)).flatten() {
            self.put_path(&path, &mut before);
            Cut::Words(before + if is_even_odd { "W* n\n" } else { "W n\n" })
        } else {
            let look = Look { masks: mask.into_iter().collect(), ..Look::default() };
            let form = self.form("/I true", |paper, out| {
                *out += &before;
                paper.within(matrix, out, |paper, out| {
                    paper.grouped(&look, out, |paper, out| {
                        for child in clip.children().filter(|child| is_painted(child)) {
                            let own = own.of(tree, child, room).into_cutter();
                            let matrix = paper.change(child, &own, room);
                            paper.within(matrix, out, |paper, out| {
                                paper
                                    .mixed(child, &own, room, out, |paper, look, out| paper.painted(child, &own, room, look, out))
                            })?;
                        }
                        Ok(())
                    })
                })
            })?;
            Cut::Mask(format!("<</Type/Mask/S/Alpha/G {form} 0 R>>"))
        };
        self.open.pop();
        Ok(cut)
    }

    /// The paths of all that cuts, and whether these tell everything.
    fn pieces(
        &mut self,
        clip: &'a Element,
        style: &Style,
        room: &Room,
        matrix: Matrix,
        pieces: &mut Vec<(Vec<Segment>, bool)>,
    ) -> bool {
        const DEEPEST: usize = 32;
        let tree = self.tree;
        for child in clip.children().filter(|child| is_painted(child)) {
            if tree.get(child, "display") == Some("none") {
                continue;
            }
            if tree.get(child, "clip-path").is_some_and(|told| told != "none") {
                return false;
            }
            let own = style.of(tree, child, room);
            let matrix = self.change(child, &own, room).then(matrix);
            if !own.is_seen {
                continue;
            }
            match child.local() {
                "use" => {
                    let length =
                        |name: &str, side: Side| tree.get(child, name).and_then(|text| room.length(text, side)).unwrap_or(0.0);
                    let Some(meant) = tree.linked(child).filter(|_| self.open.len() < DEEPEST) else { continue };
                    let place = moved(length("x", Side::Across), length("y", Side::Down)).then(matrix);
                    let own = own.of(tree, meant, room);
                    let place = self.change(meant, &own, room).then(place);
                    if tree.get(meant, "clip-path").is_some_and(|told| told != "none") {
                        return false;
                    }
                    if let Some(path) = outline(tree, meant, room) {
                        pieces.push((moved_path(&path, place), own.clips_even_odd));
                    }
                }
                "text" => {
                    let letters = words::set(tree, &mut self.fonts, child, &own, room);
                    let path: Vec<Segment> = letters.iter().flat_map(|letter| letter.path(&self.fonts)).collect();
                    if !path.is_empty() {
                        pieces.push((moved_path(&path, matrix), false));
                    }
                }
                _ => {
                    if let Some(path) = outline(tree, child, room) {
                        pieces.push((moved_path(&path, matrix), own.clips_even_odd));
                    }
                }
            }
        }
        true
    }

    /// The words of a mask. None if it hides everything.
    fn mask(&mut self, mask: &'a Element, element: &'a Element, style: &Style, room: &Room) -> io::Result<Option<String>> {
        let tree = self.tree;
        let id = std::ptr::from_ref(mask);
        if self.open.contains(&id) {
            return Ok(None);
        }
        let is_of_box = tree.get(mask, "maskUnits") != Some("userSpaceOnUse");
        let is_inside_box = tree.get(mask, "maskContentUnits") == Some("objectBoundingBox");
        let square = if is_of_box || is_inside_box { self.box_of(element, style, room) } else { None };
        if (is_of_box || is_inside_box) && square.is_none() {
            return Ok(None);
        }
        let square = square.unwrap_or(Matrix::IDENTITY);
        let key = format!("mask {id:?} {} {}", exact(square), exact(self.spot.page));
        if let Some(known) = self.known.get(&key) {
            return Ok(Some(known.clone()));
        }
        let area = region(tree, mask, room, is_of_box.then_some(square), [-0.1, -0.1, 1.2, 1.2]);
        let own = self.base.of(tree, mask, room);
        self.open.push(id);
        let by_alpha = tree.get(mask, "mask-type") == Some("alpha");
        let form = self.form(if by_alpha { "/I true" } else { "/CS/DeviceRGB/I true" }, |paper, out| {
            paper.put_path(&area, out);
            *out += "W n\n";
            if let Some(clip) = tree.get(mask, "clip-path").and_then(|told| tree.link(told)).filter(|clip| clip.is("clipPath")) {
                match paper.cut(clip, element, style, room)? {
                    Cut::Words(words) => *out += &words,
                    Cut::Nothing => return Ok(()),
                    Cut::Mask(_) => {}
                }
            }
            paper.within(if is_inside_box { square } else { Matrix::IDENTITY }, out, |paper, out| {
                paper.children(mask, &own, room, out)
            })
        })?;
        self.open.pop();
        let told = format!("<</Type/Mask/S/{}/G {form} 0 R>>", if by_alpha { "Alpha" } else { "Luminosity" });
        self.known.insert(key, told.clone());
        Ok(Some(told))
    }

    fn text(&mut self, element: &'a Element, style: &Style, room: &Room, look: &Look, out: &mut String) -> io::Result<()> {
        let letters = words::set(self.tree, &mut self.fonts, element, style, room);
        self.letters(&letters, room, look, out)
    }

    pub fn letters(&mut self, letters: &[Letter], room: &Room, look: &Look, out: &mut String) -> io::Result<()> {
        let Some(around) = letters.iter().filter_map(|letter| letter.bounds(&self.fonts)).reduce(Bounds::with) else {
            return Ok(());
        };
        let runs: Vec<&[Letter]> = letters.chunk_by(|one, next| Rc::ptr_eq(&one.style, &next.style)).collect();
        let mut painted = Vec::new();
        for run in runs {
            let style = &run[0].style;
            if !style.is_seen {
                continue;
            }
            let fill = self.ready(&style.fill, style.fill_opacity, Some(around), around, room, false)?;
            let stroke = if style.width > 0.0 {
                self.ready(&style.stroke, style.stroke_opacity, Some(around), around.grown(style.width), room, true)?
            } else {
                None
            };
            painted.push((run, fill, stroke));
        }
        let is_mixed = |(_, fill, stroke): &(&[Letter], Option<Ready>, Option<Ready>)| {
            fill.is_some() && stroke.is_some()
                || !look.masks.is_empty() && [fill, stroke].into_iter().flatten().any(|ready| ready.mask.is_some())
        };
        let is_group = !look.is_plain() && painted.iter().any(is_mixed);
        let (outer, inner) = if is_group { (look.clone(), Look::default()) } else { (Look::default(), look.clone()) };
        self.grouped(&outer, out, |paper, out| {
            for (run, fill, stroke) in &painted {
                let style = &run[0].style;
                let lines = words::lines(run);
                for (_, path) in &lines {
                    if let Some(fill) = fill {
                        paper.fill(path, false, fill, &inner, out)?;
                    }
                }
                let line = paper.line_words(style, style.width);
                match (fill, stroke) {
                    (Some(fill), Some(stroke)) if fill.is_solid() && stroke.is_solid() && !style.is_stroke_first => {
                        paper.set_state(&inner, 1.0, None, out)?;
                        *out += &(fill.words.clone() + &stroke.words + &line);
                        paper.set(run, 2, out);
                    }
                    _ => {
                        let mut parts = vec![(fill, 0), (stroke, 1)];
                        if style.is_stroke_first {
                            parts.reverse();
                        }
                        for (ready, mode) in parts {
                            let Some(ready) = ready else { continue };
                            paper.set_state(&inner, ready.alpha, ready.mask.as_deref(), out)?;
                            *out += &ready.words;
                            if mode == 1 {
                                *out += &line;
                            }
                            paper.set(run, mode, out);
                        }
                    }
                }
            }
            Ok(())
        })
    }

    /// Writes letters with the paints that are set: 0 fills them, 1 draws their lines, 2 does both.
    fn set(&mut self, run: &[Letter], mode: usize, out: &mut String) {
        /// Of a thousandth of the size of the letters.
        const FARTHEST: f64 = 4000.0;
        let mut at = 0;
        while at < run.len() {
            let first = &run[at];
            let face = &self.fonts.faces[first.face].font;
            let is_inside = *self
                .set_in
                .entry(first.face)
                .or_insert_with(|| face.may_travel() && face.face().part(&[first.glyph].into()).is_some());
            if !is_inside {
                let path = first.path(&self.fonts);
                if !path.is_empty() {
                    self.put_path(&path, out);
                    *out += ["f\n", "S\n", "B\n"][mode];
                }
                at += 1;
                continue;
            }
            let size = first.style.size;
            let mut words = String::new();
            let mut end = at;
            while let Some(letter) = run.get(end) {
                words += &format!("<{:04X}>", letter.glyph);
                self.fonts.faces[letter.face].used.insert((letter.glyph, letter.letter));
                end += 1;
                let Some(next) = run.get(end) else { break };
                if next.face != first.face || next.angle != first.angle || next.stretch != first.stretch {
                    break;
                }
                let step = turned(-first.angle).apply(next.x - letter.x, next.y - letter.y);
                let own = self.fonts.faces[letter.face].font.width(letter.glyph);
                let back = (own - step.x / (size * first.stretch)) * 1000.0;
                if step.y.abs() > size * 1e-4 || back.abs() > FARTHEST {
                    break;
                }
                if back.abs() >= 0.05 {
                    words += &number(back, 2);
                }
            }
            let matrix = scaled(first.stretch, -1.0).then(turned(first.angle)).then(moved(first.x, first.y));
            *out += &format!("BT {mode} Tr /T{} {} Tf {} Tm [{words}] TJ ET\n", first.face, number(size, 6), exact(matrix));
            at = end;
        }
    }

    /// The text of a web page that stands in the drawing, as programs for diagrams write their labels.
    fn page_text(&mut self, element: &'a Element, style: &Style, room: &Room, look: &Look, out: &mut String) -> io::Result<()> {
        let (letters, is_whole) = label::on_page(self.tree, &mut self.fonts, element, style, room);
        if !is_whole {
            self.lose(PAGES);
        }
        self.letters(&letters, room, look, out)
    }

    fn image(&mut self, element: &'a Element, style: &Style, room: &Room, look: &Look, out: &mut String) -> io::Result<()> {
        let tree = self.tree;
        let Some(told) = element.get("href").map(str::trim).filter(|told| !told.is_empty()) else { return Ok(()) };
        if !style.is_seen {
            return Ok(());
        }
        let Some((name, [left, bottom, w, h])) = self.known_picture(told)? else { return Ok(()) };
        let length = |name: &str, side: Side| tree.get(element, name).and_then(|text| room.length(text, side));
        let (x, y) = (length("x", Side::Across).unwrap_or(0.0), length("y", Side::Down).unwrap_or(0.0));
        let (width, height) = match (length("width", Side::Across), length("height", Side::Down)) {
            (Some(width), Some(height)) => (width, height),
            (Some(width), None) => (width, width * h / w),
            (None, Some(height)) => (height * w / h, height),
            (None, None) => (w, h),
        };
        if width <= 0.0 || height <= 0.0 {
            return Ok(());
        }
        let how = tree.get(element, "preserveAspectRatio").unwrap_or_default();
        let (matrix, is_cut) = fitted([0.0, 0.0, w, h], [x, y, width, height], how);
        let state = self.spot.state.clone();
        if is_cut {
            *out += "q\n";
            self.put_path(&rectangle([x, y, width, height], (0.0, 0.0)), out);
            *out += "W n\n";
        }
        self.set_state(look, 1.0, None, out)?;
        let matrix = Matrix([1.0, 0.0, 0.0, -1.0, -left, h + bottom]).then(matrix);
        *out += &format!("q {} cm /{name} Do Q\n", exact(matrix));
        self.uncut(is_cut, state, out)
    }

    /// The name of a picture among the objects, with where it lies there and how large it is.
    pub fn known_picture(&mut self, told: &str) -> io::Result<Option<(String, [f64; 4])>> {
        let key = (hash(told.as_bytes()), told.len());
        if !self.pictures.contains_key(&key) {
            let picture = self.picture(told)?;
            self.pictures.insert(key, picture);
        }
        let known = self.pictures.get(&key).cloned().flatten();
        if known.is_none() {
            self.lose(PICTURES);
        }
        Ok(known)
    }

    fn picture(&mut self, told: &str) -> io::Result<Option<(String, [f64; 4])>> {
        let picture = Picture::of_address(told).or_else(|| Picture::beside(self.beside, told));
        let Some(picture) = picture else { return Ok(None) };
        let page = if picture.kind == crate::kind::Kind::Svg {
            let text = crate::xml::text_of(&picture.bytes);
            super::laid(&text, self.beside, self.scratch, self.depth + 1).map(|laid| laid.file)
        } else {
            as_page(&picture, self.scratch)
        };
        let Ok(page) = page else { return Ok(None) };
        let Some((id, Bounds { left, bottom, right, top })) = form_of_page(&mut self.writer, page)? else { return Ok(None) };
        let name = self.name(List::Object, id);
        Ok(Some((name, [left, bottom, right - left, top - bottom])))
    }
}

/// The name of a group that programs show in their list of layers.
fn layer_name(element: &Element) -> Option<String> {
    let whole = |wanted: &str| element.attributes.iter().find(|(name, _)| name == wanted).map(|(_, value)| value.as_str());
    let own = whole("inkscape:label").or(element.get("label")).or(whole("serif:id")).or(whole("data-name"));
    let name = own.map(str::to_owned).or_else(|| whole("id").map(plain_name));
    name.filter(|name| !name.trim().is_empty())
}

fn has_blends(tree: &Tree, element: &Element) -> bool {
    tree.get(element, "mix-blend-mode").is_some_and(|mode| mode != "normal")
        || element.children().any(|child| has_blends(tree, child))
}

/// The unit square laid over the box.
pub fn square(around: Bounds) -> Matrix {
    Matrix([around.right - around.left, 0.0, 0.0, around.top - around.bottom, around.left, around.bottom])
}

pub fn boxed(Bounds { left, bottom, right, top }: Bounds, matrix: Matrix) -> Bounds {
    let corners = [(left, bottom), (right, bottom), (right, top), (left, top)].map(|(x, y)| matrix.apply(x, y));
    Bounds::around(corners).unwrap_or(Bounds::EMPTY)
}

/// The rectangle that `x`, `y`, `width` and `height` tell, in parts of a box if there is one.
pub fn region(tree: &Tree, element: &Element, room: &Room, square: Option<Matrix>, usual: [f64; 4]) -> Vec<Segment> {
    let names = [("x", Side::Across), ("y", Side::Down), ("width", Side::Across), ("height", Side::Down)];
    let of_box = square.is_some();
    let sides = [0, 1, 2, 3].map(|at| {
        let (name, side) = names[at];
        let told = tree.get(element, name).and_then(|text| if of_box { part_of(text) } else { room.length(text, side) });
        told.unwrap_or_else(|| if of_box { usual[at] } else { usual[at] * room.side(side) })
    });
    moved_path(&rectangle(sides, (0.0, 0.0)), square.unwrap_or(Matrix::IDENTITY))
}

/// `0.5` or `50%`, also below nothing and above all.
pub fn part_of(text: &str) -> Option<f64> {
    let whole = Room { width: 1.0, height: 1.0, letters: 1.0, first_letters: 1.0 };
    whole.length(text, Side::Across)
}

/// One path for all pieces, if one can show the same area, and whether it is by the even-odd rule.
fn joined(mut pieces: Vec<(Vec<Segment>, bool)>) -> Option<(Vec<Segment>, bool)> {
    if pieces.len() == 1 {
        return pieces.pop();
    }
    let mut whole = Vec::new();
    for (path, is_even_odd) in pieces {
        if is_even_odd && depends_on_rule(&path) {
            return None;
        }
        // An area without any width shows nothing.
        let Some(around) = Bounds::of_path(&path).filter(|b| b.right > b.left && b.top > b.bottom) else { continue };
        debug_assert!(around.left.is_finite());
        whole.extend(one_way_round(&path)?);
    }
    Some((whole, false))
}
