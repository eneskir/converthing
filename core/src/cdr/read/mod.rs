//! Reads CorelDRAW drawings into the same pages that every other kind of drawing becomes.
//!
//! The records were understood from files that CorelDRAW saved, and from what our own writer has to put into them.

mod look;
mod picture;
mod shape;
mod text;
mod tree;

use std::cell::OnceCell;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;
use std::rc::Rc;

use crate::cdr::UNITS_PER_POINT;
use crate::cdr::read::look::{Paint, Pen};
use crate::cdr::read::tree::{Node, Span, Tree, f64_at, i32_at, leaves, list, lists, u16_at, u32_at};
use crate::document::{Loss, times};
use crate::error::Result;
use crate::fonts::Shelf;
use crate::matrix::{Bounds, Matrix};
use crate::pdf;
use crate::place::Part;
use crate::vector::{
    Clip, Color, Drawing, Fill, FillRule, Gradient, Group, Image, Item, Layer, Mix, Name, Page, Picture, Segment, Shape, Veil,
};

/// Deeper groups than anybody draws.
const DEEPEST: usize = 100;
const A4: (f64, f64) = (595.276, 841.89);

/// The kinds of objects.
const RECTANGLE: u32 = 1;
const ELLIPSE: u32 = 2;
const CURVE: u32 = 3;
const PICTURE: u32 = 5;
const POLYGON: u32 = 20;
const PATH: u32 = 37;

mod argument {
    pub const OUTLINE: u32 = 10;
    pub const FILL: u32 = 20;
    pub const COORDINATES: u32 = 30;
    pub const NAME: u32 = 1000;
    pub const TRANSPARENCY: u32 = 8000;
    pub const CLIP: u32 = 8005;
    pub const POLYGON: u32 = 11000;
    pub const NONZERO_FILL: u32 = 14001;
    pub const PAGE_SIZE: u32 = 19130;
}

const PALETTE_INK: &str = "palette colour that only CorelDRAW knows shown in black";
const OTHER_FILL: &str = "fill with a pattern, a texture or PostScript shown in one colour";
const OTHER_GRADIENT: &str = "conical or square gradient built from small pieces that look the same";
const BENT: &str = "envelope or perspective that bends an object left out";
const UNKNOWN: &str = "objects of an unknown kind left out";
const NO_PICTURE: &str = "picture that could not be read left out";
const OTHER_BLEND: &str = "blend mode that only CorelDRAW has left out";
const OLD_TRANSPARENCY: &str = "transparency left out: this old CorelDRAW version stores it in a way that is not known yet";
const NEW_PAGE: &str = "the page grew to the size of the drawing, which went far beyond it";

pub fn read(bytes: Vec<u8>, title: &str) -> Result<(Drawing, Vec<Loss>)> {
    let tree = Tree::open(bytes)?;
    let mut reader = Reader::new(&tree);
    let drawing = Drawing { title: title.to_owned(), pages: reader.pages() };
    let losses = reader.lost.into_iter().map(|((layer, what), count)| Loss { layer, what: times(what, count) });
    Ok((drawing, losses.collect()))
}

/// What an object record says about one thing: numbers with bytes.
struct Record<'t> {
    kind: u32,
    arguments: Vec<(u32, &'t [u8])>,
}

impl<'t> Record<'t> {
    /// A length, how many arguments there are, where their places and their numbers stand, and the kind. The numbers run
    /// backwards.
    fn read(bytes: &'t [u8]) -> Option<Self> {
        const MOST: usize = 1000;
        let [count, places, numbers] = [4, 8, 12].map(|at| u32_at(bytes, at).map(|value| value as usize));
        let (count, places, numbers) = (count?.min(MOST), places?, numbers?);
        let place = |index: usize| u32_at(bytes, places.checked_add(4 * index)?).map(|at| at as usize);
        let argument = |index: usize| {
            let number = u32_at(bytes, numbers.checked_add(4 * (count - 1 - index))?)?;
            let start = place(index)?;
            // The last one goes on to the end, or to the lists when they stand behind it.
            let lists = [places, numbers].into_iter().filter(|list| *list >= start).min();
            let end = if index + 1 < count { place(index + 1)? } else { lists.unwrap_or(bytes.len()) };
            Some((number, bytes.get(start..end.max(start).min(bytes.len()))?))
        };
        Some(Self { kind: u32_at(bytes, 16)?, arguments: (0..count).filter_map(argument).collect() })
    }

    fn get(&self, number: u32) -> Option<&'t [u8]> {
        self.arguments.iter().find(|(known, _)| *known == number).map(|(_, bytes)| *bytes)
    }

    fn number(&self, number: u32) -> Option<u32> {
        u32_at(self.get(number)?, 0)
    }

    fn name(&self, version: u32) -> Option<String> {
        let name = told(self.get(argument::NAME)?, version);
        (!name.trim().is_empty()).then_some(name)
    }
}

/// Words that end in a zero.
fn told(bytes: &[u8], version: u32) -> String {
    if version < 1200 {
        let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
        return text::narrow(&bytes[..end]);
    }
    let letters = bytes.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).take_while(|letter| *letter != 0);
    char::decode_utf16(letters).map(|letter| letter.unwrap_or('\u{fffd}')).collect()
}

/// How see-through an object is.
enum Clear<'r> {
    Even(Mix),
    /// From the first colour of a gradient to the last.
    Along(Mix, &'r look::Fountain, (f64, f64)),
}

struct Reader<'t> {
    tree: &'t Tree,
    paints: HashMap<u32, Paint>,
    pens: HashMap<u32, Pen>,
    images: HashMap<u32, Span>,
    made: HashMap<u32, Option<Rc<Image>>>,
    /// What each clipping frame shows.
    clips: HashMap<u32, &'t [Node]>,
    fonts: HashMap<u32, String>,
    /// The looks of text in files that keep them in a table.
    styles: HashMap<u32, text::Style>,
    shelf: OnceCell<Shelf>,
    /// The middle of the page, in points from its corner.
    centre: (f64, f64),
    layer: String,
    depth: usize,
    lost: BTreeMap<(String, &'static str), usize>,
}

impl<'t> Reader<'t> {
    fn new(tree: &'t Tree) -> Self {
        let document = list(&tree.nodes, b"doc ");
        let mut reader = Self {
            tree,
            paints: HashMap::new(),
            pens: HashMap::new(),
            images: HashMap::new(),
            made: HashMap::new(),
            clips: HashMap::new(),
            fonts: HashMap::new(),
            styles: HashMap::new(),
            shelf: OnceCell::new(),
            centre: (0.0, 0.0),
            layer: String::new(),
            depth: 0,
            lost: BTreeMap::new(),
        };
        let id = |bytes: &[u8]| u32_at(bytes, 0);
        // Each fill may lie in a list of its own.
        let fills = list(document, b"filt");
        let fills = leaves(fills, b"fild").chain(lists(fills, b"filc").flat_map(|one| leaves(one, b"fild")));
        for bytes in fills.map(|span| tree.bytes(span)) {
            if let (Some(id), Some((paint, is_named))) = (id(bytes), look::paint(bytes, tree.version)) {
                reader.paints.insert(id, if is_named { Paint::Named(Box::new(paint)) } else { paint });
            }
        }
        for bytes in leaves(list(document, b"otlt"), b"outl").map(|span| tree.bytes(span)) {
            if let (Some(id), Some(pen)) = (id(bytes), look::pen(bytes, tree.version)) {
                reader.pens.insert(id, pen);
            }
        }
        // The table of pictures stands beside the document in newer files and in it in older ones.
        for bitmaps in lists(&tree.nodes, b"bmpt").chain(lists(document, b"bmpt")) {
            reader.images.extend(leaves(bitmaps, b"bmp ").filter_map(|span| Some((id(tree.bytes(span))?, span))));
        }
        for frames in lists(document, b"clpt").chain(lists(&tree.nodes, b"clpt")) {
            for frame in lists(frames, b"grp ") {
                let number = leaves(frame, b"spnd").next().and_then(|span| id(tree.bytes(span)));
                reader.clips.extend(number.map(|number| (number, frame)));
            }
        }
        if tree.version < text::JSON {
            let named = |bytes: &'t [u8]| {
                /// More than a font has.
                const LONGEST: usize = 128;
                let name = bytes.get(if tree.version < 1000 { 4 } else { 18 }..)?;
                let name = &name[..name.len().min(LONGEST)];
                Some((id(bytes)?, told(name, tree.version)))
            };
            reader.fonts = leaves(list(document, b"fntt"), b"font").filter_map(|span| named(tree.bytes(span))).collect();
            let table = reader.bytes(document, b"stlt");
            reader.styles = text::styles(table, tree.version, &reader.fonts, &reader.paints).unwrap_or_default();
        }
        reader
    }

    fn lose(&mut self, what: &'static str) {
        *self.lost.entry((self.layer.clone(), what)).or_insert(0) += 1;
    }

    fn bytes(&self, nodes: &[Node], name: &[u8; 4]) -> &'t [u8] {
        leaves(nodes, name).next().map_or(&[], |span| self.tree.bytes(span))
    }

    fn record(&self, nodes: &'t [Node]) -> Option<(Record<'t>, &'t [Node])> {
        let look = list(nodes, b"lgob");
        Some((Record::read(self.bytes(look, b"loda"))?, look))
    }

    fn pages(&mut self) -> Vec<Page> {
        let settings = self.bytes(list(&self.tree.nodes, b"doc "), b"mcfg");
        let side = |bytes: &[u8], at: usize| Some(f64::from(i32_at(bytes, at)?) / UNITS_PER_POINT).filter(|side| *side > 0.0);
        let sides = |bytes: &[u8], at: usize| side(bytes, at).zip(side(bytes, at + 4));
        let settings_at = if self.tree.version < 1300 { 4 } else { 12 };
        let usual = sides(settings, settings_at).unwrap_or(A4);
        let pages: Vec<&'t [Node]> = lists(&self.tree.nodes, b"page").collect();
        // The first one is the master page: what lies on it shows on every other.
        let (master, pages) = if pages.len() > 1 { pages.split_at(1) } else { (&[][..], &pages[..]) };
        pages
            .iter()
            .map(|page| {
                let own = self.record(page).and_then(|(record, _)| sides(record.get(argument::PAGE_SIZE)?, 0));
                let (width, height) = own.unwrap_or(usual);
                self.centre = (width / 2.0, height / 2.0);
                let mut layers: Vec<Layer> = master.iter().flat_map(|page| self.layers(page)).collect();
                layers.retain(|layer| !layer.items.is_empty());
                layers.extend(self.layers(page));
                let mut page = Page { width, height, layers };
                if fit(&mut page) {
                    self.layer.clear();
                    self.lose(NEW_PAGE);
                }
                page
            })
            .collect()
    }

    /// From the lowest to the highest. Files list them the other way round.
    fn layers(&mut self, page: &'t [Node]) -> Vec<Layer> {
        const PLAIN: u32 = 0;
        const LOCK: u8 = 0x10;
        let layers: Vec<_> = lists(list(page, b"gobj"), b"layr").collect();
        let mut found = Vec::new();
        for layer in layers.into_iter().rev() {
            let Some((record, _)) = self.record(layer) else { continue };
            // Guides, the grid and the desktop are no part of the drawing.
            if record.kind != PLAIN {
                continue;
            }
            let flags = self.bytes(layer, b"flgs");
            let name = record.name(self.tree.version).unwrap_or_else(|| format!("Layer {}", found.len() + 1));
            self.layer.clone_from(&name);
            let items = self.items(layer);
            let flag = |at: usize| flags.get(at).copied().unwrap_or(0);
            found.push(Layer { name, visible: flag(1) == 0, locked: flag(0) & LOCK != 0, items });
        }
        found
    }

    fn items(&mut self, nodes: &'t [Node]) -> Vec<Item> {
        if self.depth >= DEEPEST {
            return Vec::new();
        }
        self.depth += 1;
        let mut items = Vec::new();
        for node in nodes.iter().rev() {
            match node {
                Node::List([b'o', b'b', b'j', b' '], inside) => items.extend(self.object(inside)),
                Node::List([b'g', b'r', b'p', b' '], inside) => items.extend(self.group(inside)),
                _ => {}
            }
        }
        self.depth -= 1;
        items
    }

    fn group(&mut self, nodes: &'t [Node]) -> Option<Item> {
        let items = self.items(nodes);
        if items.is_empty() {
            return None;
        }
        let record = self.record(nodes);
        let name = record.as_ref().and_then(|(record, _)| record.name(self.tree.version)).map(Name::from);
        let around = items.iter().filter_map(Bounds::of_item).reduce(Bounds::with);
        let group = Group { name, items, ..Group::default() };
        let clear = record.and_then(|(record, _)| record.get(argument::TRANSPARENCY));
        Some(self.veiled(group, clear, around))
    }

    /// A group that is as see-through as the bytes say.
    fn veiled(&mut self, mut group: Group, clear: Option<&[u8]>, around: Option<Bounds>) -> Item {
        let clear = clear.and_then(|bytes| self.clear(bytes));
        match (clear, around) {
            (Some(Clear::Even(mix)), _) => group.mix = mix,
            (Some(Clear::Along(mix, fountain, ends)), Some(bounds)) => {
                group.mix = mix;
                group.veil = Some(Rc::new(veil(&fountain.gradient(bounds), ends, bounds)));
            }
            _ => {}
        }
        Item::Group(group)
    }

    fn clear(&mut self, bytes: &[u8]) -> Option<Clear<'_>> {
        const LAYOUT_13: usize = 125;
        const GRADIENT: u32 = 1;
        if bytes.len() < LAYOUT_13 {
            self.lose(OLD_TRANSPARENCY);
            return None;
        }
        let part = |at: usize| Some(f64_at(bytes, at)?.clamp(0.0, 100.0) / 100.0);
        let (first, last, mode) = (part(69)?, part(77)?, u32_at(bytes, 85)?);
        let blend = look::blend(mode).unwrap_or_else(|| {
            self.lose(OTHER_BLEND);
            Mix::SOLID.blend
        });
        let mask = u32_at(bytes, 113).and_then(|id| self.paints.get(&id));
        let is_along = u32_at(bytes, 45)? == GRADIENT;
        if let Some(fountain) = mask.and_then(Paint::fountain).filter(|_| is_along) {
            return Some(Clear::Along(Mix { opacity: 1.0, blend }, fountain, (first, last)));
        }
        Some(Clear::Even(Mix { opacity: 1.0 - first, blend }))
    }

    /// From the units of an object to points on the page.
    fn matrix(&mut self, look: &'t [Node]) -> Matrix {
        const PLAIN: u16 = 8;
        const MOST: usize = 100;
        let mut whole = Matrix::IDENTITY;
        for span in lists(look, b"trfl").flat_map(|list| leaves(list, b"trfd")) {
            let bytes = self.tree.bytes(span);
            let (Some(count), Some(places)) = (u32_at(bytes, 4), u32_at(bytes, 8)) else { continue };
            for index in 0..(count as usize).min(MOST) {
                let Some(at) = u32_at(bytes, places as usize + 4 * index) else { break };
                let at = at as usize + if self.tree.version >= 1300 { 8 } else { 0 };
                if u16_at(bytes, at) != Some(PLAIN) {
                    self.lose(BENT);
                    continue;
                }
                let numbers: Option<Vec<f64>> = (0..6).map(|index| f64_at(bytes, at + 8 + 8 * index)).collect();
                if let Some([a, c, e, b, d, f]) = numbers.as_deref() {
                    whole = whole.then(Matrix([*a, *b, *c, *d, *e, *f]));
                }
            }
        }
        whole.then(self.on_page())
    }

    fn on_page(&self) -> Matrix {
        Matrix([1.0 / UNITS_PER_POINT, 0.0, 0.0, 1.0 / UNITS_PER_POINT, self.centre.0, self.centre.1])
    }

    /// The box that the file tells for an object, on the page.
    fn told_box(&self, nodes: &[Node]) -> Option<Bounds> {
        let bytes = self.bytes(nodes, b"bbox");
        let side = |at: usize| i32_at(bytes, at).map(f64::from);
        let ((x0, y0), (x1, y1)) = ((side(0)?, side(4)?), (side(8)?, side(12)?));
        Bounds::around([(x0, y0), (x1, y1)].map(|(x, y)| self.on_page().apply(x, y)))
    }

    fn object(&mut self, nodes: &'t [Node]) -> Vec<Item> {
        let Some((record, look)) = self.record(nodes) else { return Vec::new() };
        let matrix = self.matrix(look);
        let told = self.told_box(nodes);
        let name = record.name(self.tree.version).map(Name::from);
        let coordinates = record.get(argument::COORDINATES).unwrap_or_default();
        let path = match record.kind {
            _ if leaves(nodes, b"txsm").next().is_some() => {
                let items = self.text(nodes, &record, matrix, told);
                return self.finished(items, &record, name);
            }
            PICTURE => {
                let items = self.picture(coordinates, &record, matrix);
                return self.finished(items, &record, name);
            }
            RECTANGLE => shape::rectangle(coordinates, self.tree.version),
            ELLIPSE => shape::ellipse(coordinates, matrix, told),
            CURVE | PATH => shape::curve(coordinates),
            POLYGON => record.get(argument::POLYGON).and_then(|corners| shape::polygon(coordinates, corners)),
            _ => None,
        };
        let Some(path) = path else {
            self.lose(UNKNOWN);
            return Vec::new();
        };
        let path: Vec<Segment> = path.into_iter().map(|segment| segment.map(|point| matrix.apply(point.x, point.y))).collect();
        let items = self.painted(path, &record, matrix, None);
        self.finished(items, &record, name)
    }

    /// Gives what an object became its name and tells how see-through it is.
    fn finished(&mut self, mut items: Vec<Item>, record: &Record, name: Option<Name>) -> Vec<Item> {
        let clear = record.get(argument::TRANSPARENCY);
        let around = items.iter().filter_map(Bounds::of_item).reduce(Bounds::with);
        if let [Item::Shape(Shape { name: own, mix, .. }) | Item::Picture(Picture { name: own, mix, .. })] = &mut items[..] {
            *own = name;
            match clear.and_then(|bytes| self.clear(bytes)) {
                None => return items,
                Some(Clear::Even(told)) => {
                    *mix = told;
                    return items;
                }
                Some(Clear::Along(..)) => {
                    let group = Group { items, ..Group::default() };
                    return vec![self.veiled(group, clear, around)];
                }
            }
        }
        match clear.is_some() || name.is_some() && items.len() > 1 {
            _ if items.is_empty() => items,
            true => vec![self.veiled(Group { name, items, ..Group::default() }, clear, around)],
            false => items,
        }
    }

    /// The colour and gradient that an object names, in the box of its path.
    fn paint(&mut self, id: Option<u32>, path: &[Segment]) -> Option<(crate::vector::Paint, bool)> {
        use crate::vector::Paint as Found;
        let mut paint = self.paints.get(&id?)?;
        let mut lost = None;
        if let Paint::Named(inside) = paint {
            (paint, lost) = (inside, Some(PALETTE_INK));
        }
        let found = match paint {
            Paint::None | Paint::Named(_) => None,
            Paint::Flat { color, overprint } => Some((Found::Color(*color), *overprint)),
            Paint::Other(color) => {
                lost = Some(OTHER_FILL);
                Some((Found::Color(*color), false))
            }
            Paint::Fountain(fountain) => {
                let bounds = Bounds::of_path(path)?;
                Some((Found::Gradient(fountain.gradient(bounds)), fountain.overprint))
            }
        };
        if let Some(what) = lost {
            self.lose(what);
        }
        found
    }

    /// A path with its fill, its outline, and what shows in it. `color` takes the place of the fill.
    fn painted(&mut self, path: Vec<Segment>, record: &Record<'t>, matrix: Matrix, color: Option<Color>) -> Vec<Item> {
        let rule = if record.number(argument::NONZERO_FILL).unwrap_or(0) == 1 { FillRule::NonZero } else { FillRule::EvenOdd };
        let paint = match color {
            Some(color) => Some((crate::vector::Paint::Color(color), false)),
            None => self.paint(record.number(argument::FILL), &path),
        };
        let fill = paint.map(|(paint, overprint)| Fill { paint, rule, overprint });
        let fountain = record.number(argument::FILL).and_then(|id| self.paints.get(&id)).and_then(Paint::fountain);
        let fountain = fountain.filter(|fountain| color.is_none() && fountain.is_unlike());
        let pieces = fountain.and_then(|fountain| Some(fountain.pieces(Bounds::of_path(&path)?)));
        let pen = record.number(argument::OUTLINE).and_then(|id| self.pens.get(&id));
        let stroke = pen.map(|pen| pen.stroke(matrix));
        if pen.is_some_and(|pen| pen.is_named) {
            self.lose(PALETTE_INK);
        }
        let shape = |path, fill, stroke| Item::Shape(Shape { path, fill, stroke, mix: Mix::SOLID, name: None });
        // CorelDRAW fills a curve once any part of it is closed.
        let closed = if path.contains(&Segment::Close) { path.clone() } else { Vec::new() };
        let inside = record.get(argument::CLIP).and_then(|bytes| self.clips.get(&u32_at(bytes, 0)?).copied());
        let is_split = inside.is_some() || pieces.is_some() || fill.is_some() && closed.len() != path.len();
        if !is_split {
            return if fill.is_some() || stroke.is_some() { vec![shape(path, fill, stroke)] } else { Vec::new() };
        }
        let mut items = Vec::new();
        if let Some(pieces) = pieces {
            self.lose(OTHER_GRADIENT);
            items.push(Item::Clip(Clip { path: closed, rule, items: pieces }));
        } else if fill.is_some() && !closed.is_empty() {
            items.push(shape(closed, fill, None));
        }
        if let Some(inside) = inside {
            let inside = self.items(inside);
            if !inside.is_empty() {
                items.push(Item::Clip(Clip { path: path.clone(), rule, items: inside }));
            }
        }
        if stroke.is_some() {
            items.push(shape(path, None, stroke));
        }
        items
    }

    /// Two corners of the whole picture come first, then two of the part that shows, the number of the picture, and the outline
    /// of that part.
    fn picture(&mut self, bytes: &'t [u8], record: &Record<'t>, matrix: Matrix) -> Vec<Item> {
        let numbers: Option<Vec<f64>> = (0..8).map(|index| i32_at(bytes, 4 * index).map(f64::from)).collect();
        let is_old = self.tree.version < 1300;
        let id = u32_at(bytes, if is_old { 40 } else { 48 });
        let (Some(corners), Some(id)) = (numbers, id) else {
            self.lose(NO_PICTURE);
            return Vec::new();
        };
        let Some(image) = self.image(id) else {
            self.lose(NO_PICTURE);
            return Vec::new();
        };
        let [left, right] = [corners[0].min(corners[2]), corners[0].max(corners[2])];
        let [bottom, top] = [corners[1].min(corners[3]), corners[1].max(corners[3])];
        let lies = Matrix([right - left, 0.0, 0.0, top - bottom, left, bottom]).then(matrix);
        let shown = bytes.get(if is_old { 60 } else { 72 }..).and_then(shape::curve);
        let is_whole = shown.as_deref().and_then(Bounds::of_path).is_none_or(|bounds| {
            let is_box = shape::is_box(shown.as_deref().unwrap_or_default());
            let near = |a: f64, b: f64| (a - b).abs() <= 2.0;
            is_box && near(bounds.left, left) && near(bounds.bottom, bottom) && near(bounds.right, right) && near(bounds.top, top)
        });
        let crop = shown
            .filter(|_| !is_whole)
            .map(|path| path.into_iter().map(|segment| segment.map(|point| matrix.apply(point.x, point.y))).collect::<Vec<_>>());
        let picture = Picture { image, matrix: lies.0, crop, mix: Mix::SOLID, name: None };
        let mut items = vec![Item::Picture(picture)];
        // A line around a picture.
        if let Some(pen) = record.number(argument::OUTLINE).and_then(|id| self.pens.get(&id)) {
            let path = match &items[0] {
                Item::Picture(Picture { crop: Some(path), .. }) => path.clone(),
                _ => shape::square(lies),
            };
            let stroke = Some(pen.stroke(matrix));
            items.push(Item::Shape(Shape { path, fill: None, stroke, mix: Mix::SOLID, name: None }));
        }
        items
    }

    fn image(&mut self, id: u32) -> Option<Rc<Image>> {
        if let Some(known) = self.made.get(&id) {
            return known.clone();
        }
        let made = self.images.get(&id).and_then(|span| picture::image(self.tree.bytes(*span))).map(Rc::new);
        self.made.insert(id, made.clone());
        made
    }
}

/// A mask that lets as much through along a gradient as the two ends say.
fn veil(gradient: &Gradient, (first, last): (f64, f64), bounds: Bounds) -> Veil {
    // White lets everything through and black nothing. The two ends say how much that is.
    let light = |color: Color| f64::from(color.seen()[1]) / 255.0;
    let mut gradient = gradient.clone();
    for stop in &mut gradient.stops {
        stop.color = Color::Gray(first + (last - first) * light(stop.color));
    }
    let around = bounds.grown(1.0);
    let sides = Matrix([around.right - around.left, 0.0, 0.0, around.top - around.bottom, around.left, around.bottom]);
    let fill = Fill { paint: crate::vector::Paint::Gradient(gradient), rule: FillRule::NonZero, overprint: false };
    let shape = Shape { path: shape::square(sides), fill: Some(fill), stroke: None, mix: Mix::SOLID, name: None };
    Veil { items: vec![Item::Shape(shape)], by_light: true, ground: None }
}

/// When nothing lies on the page, or what lies there is much larger than it, the page goes to where the drawing is: many draw
/// without a thought for the page. Tells whether it did.
fn fit(page: &mut Page) -> bool {
    /// Times the area of the page.
    const MUCH: f64 = 2.0;
    let sides = Bounds { left: 0.0, bottom: 0.0, right: page.width, top: page.height };
    let boxes: Vec<Bounds> = page.layers.iter().flat_map(|layer| &layer.items).filter_map(Bounds::of_item).collect();
    let area = |bounds: Bounds| (bounds.right - bounds.left) * (bounds.top - bounds.bottom);
    let there = boxes.iter().copied().filter(|bounds| bounds.touches(sides)).reduce(Bounds::with);
    if boxes.is_empty() || there.is_some_and(|there| area(there) <= MUCH * area(sides)) {
        return false;
    }
    let Some(whole) = boxes.into_iter().reduce(Bounds::with) else { return false };
    if whole.right <= whole.left || whole.top <= whole.bottom {
        return false;
    }
    let by = Matrix([1.0, 0.0, 0.0, 1.0, -whole.left, -whole.bottom]);
    page.layers.iter_mut().flat_map(|layer| &mut layer.items).for_each(|item| moved(item, by));
    (page.width, page.height) = (whole.right - whole.left, whole.top - whole.bottom);
    true
}

fn moved(item: &mut Item, by: Matrix) {
    let along = |path: &mut Vec<Segment>| path.iter_mut().for_each(|part| *part = part.map(|point| by.apply(point.x, point.y)));
    let moved_gradient = |gradient: &mut Gradient| {
        gradient.start = by.apply(gradient.start.x, gradient.start.y);
        gradient.end = by.apply(gradient.end.x, gradient.end.y);
    };
    match item {
        Item::Group(group) => {
            group.items.iter_mut().for_each(|item| moved(item, by));
            if let Some(veil) = group.veil.as_mut().and_then(Rc::get_mut) {
                veil.items.iter_mut().for_each(|item| moved(item, by));
            }
        }
        Item::Clip(clip) => {
            along(&mut clip.path);
            clip.items.iter_mut().for_each(|item| moved(item, by));
        }
        Item::Shape(shape) => {
            along(&mut shape.path);
            if let Some(Fill { paint: crate::vector::Paint::Gradient(gradient), .. }) = &mut shape.fill {
                moved_gradient(gradient);
            }
        }
        Item::Picture(picture) => {
            picture.matrix = Matrix(picture.matrix).then(by).0;
            picture.crop.iter_mut().for_each(along);
        }
        Item::Text(line) => {
            line.matrix = Matrix(line.matrix).then(by).0;
            line.outline.iter_mut().for_each(along);
        }
    }
}

/// The drawing as a PDF of its own.
pub fn as_pdf(input: &Path, output: &Path) -> Result<Vec<Loss>> {
    let title = input.file_stem().unwrap_or_default().to_string_lossy();
    let (drawing, mut losses) = read(fs::read(input)?, &title)?;
    let (file, laid) = pdf::lay(&drawing)?;
    losses.extend(laid);
    fs::write(output, file)?;
    Ok(losses)
}

/// The same beside `output`, for every other way.
pub fn stand_in(input: &Path, output: &Path) -> Result<(Part, Vec<Loss>)> {
    if let Some(folder) = output.parent() {
        fs::create_dir_all(folder)?;
    }
    let part = Part::of(output)?;
    let losses = as_pdf(input, &part.0)?;
    Ok((part, losses))
}
