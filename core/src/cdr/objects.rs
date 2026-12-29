//! Pages, layers and the objects on them.

use std::f64::consts::FRAC_PI_2;
use std::rc::Rc;

use crate::block::Block;
use crate::cdr::bitmap::RESOLUTION;
use crate::cdr::record::{Record, utf16z};
use crate::cdr::style::{self, BLACK, Charsets, Face, Fountain, Ink, Paint, Pen, TextLook, merge_mode};
use crate::cdr::tables::identity;
use crate::cdr::tree::{Node, chunk, list};
use crate::cdr::{UNITS_PER_POINT, units};
use crate::error::{Error, Result};
use crate::matrix::Matrix;
use crate::pdf::order;
use crate::vector::{
    self, Clip, Drawing, Fill, FillRule, Gradient, GradientKind, Group, Image, Item, Layer, Mix, Name, Page, Picture, Point,
    Segment, Shape, TextLine, turning_points,
};

/// What an object record says it describes.
const GROUP: u32 = 0;
const CURVE: u32 = 3;
const TEXT: u32 = 4;
const PICTURE: u32 = 5;
const PLAIN_LAYER: u32 = 0;
const GRID: u32 = 11;
const GUIDES: u32 = 12;
const DESKTOP: u32 = 17;

/// In the first flag of a layer that is locked.
const LOCK: u8 = 0x10;

/// The arguments of an object record.
mod argument {
    pub const OUTLINE: u32 = 10;
    pub const FILL: u32 = 20;
    pub const COORDINATES: u32 = 30;
    pub const OBJECT: u32 = 100;
    pub const STYLE: u32 = 201;
    pub const NAME: u32 = 1000;
    pub const LAYER_COLOR: u32 = 2000;
    pub const CLIP_CONTENTS: u32 = 3500;
    pub const TRANSPARENCY: u32 = 8000;
    /// On a clipping frame: which contents it shows.
    pub const CLIP: u32 = 8005;
    /// Zero on everything; its meaning is not known.
    pub const ZERO: u32 = 12000;
    pub const GRADIENT_ENDS: u32 = 12010;
    pub const NONZERO_FILL: u32 = 14001;
    pub const IS_GUIDES: u32 = 16001;
    /// One on every line of text; its meaning is not known.
    pub const IS_TEXT: u32 = 16015;
    pub const PAGE_SIZE: u32 = 19130;
    pub const CLIP_ID: u32 = 40001;
    pub const LAYER_ID: u32 = 40050;
    /// Zero on a clipping frame; its meaning is not known.
    pub const CLIP_ZERO: u32 = 40200;
}

const MASTER_GUIDES_ID: u64 = 1;
const MASTER_DESKTOP_ID: u64 = 2;
const MASTER_GRID_ID: u64 = 3;
const FIRST_FREE_LAYER_ID: u64 = 4;

/// Clipping frames have ids of their own, far from those of the layers.
const FIRST_CLIP_ID: u64 = 1 << 32;

/// What the objects refer to.
pub struct Written {
    pub first_page_box: Vec<u8>,
    pub fills: Vec<Option<Paint>>,
    pub outlines: Vec<Option<Pen>>,
    pub looks: Vec<TextLook>,
    pub images: Vec<Rc<Image>>,
}

pub struct Content {
    pub master_page: Node,
    pub pages: Vec<Node>,
    /// What each clipping frame shows.
    pub clips: Vec<Node>,
}

impl Written {
    /// Numbers in the tables start at 1.
    pub fn fill_id(&self, paint: &Option<Paint>) -> u32 {
        position(&self.fills, paint).expect("every used fill is in the table")
    }

    pub fn outline_id(&self, pen: &Option<Pen>) -> u32 {
        position(&self.outlines, pen).expect("every used outline is in the table")
    }
}

fn position<T: PartialEq>(table: &[T], entry: &T) -> Option<u32> {
    table.iter().position(|known| known == entry).map(|index| index as u32 + 1)
}

pub fn number_of<T: PartialEq>(table: &mut Vec<T>, entry: T) -> u32 {
    position(table, &entry).unwrap_or_else(|| {
        table.push(entry);
        table.len() as u32
    })
}

/// A box in file units from the centre of the page.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Bounds {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl Bounds {
    /// What CorelDRAW stores for a page without objects.
    const NOTHING: Self = Self { left: -2, top: 2, right: 2, bottom: -2 };

    fn around(points: impl IntoIterator<Item = (f64, f64)>) -> Option<Self> {
        let point = |(x, y): (f64, f64)| {
            let (x, y) = (x.round() as i32, y.round() as i32);
            Self { left: x, top: y, right: x, bottom: y }
        };
        Self::union(points.into_iter().map(point))
    }

    fn union(boxes: impl IntoIterator<Item = Self>) -> Option<Self> {
        boxes.into_iter().reduce(|a, b| Self {
            left: a.left.min(b.left),
            top: a.top.max(b.top),
            right: a.right.max(b.right),
            bottom: a.bottom.min(b.bottom),
        })
    }

    fn grown(self, by: i32) -> Self {
        Self { left: self.left - by, top: self.top + by, right: self.right + by, bottom: self.bottom - by }
    }

    fn record(self) -> Vec<u8> {
        Record::default().i32(self.left).i32(self.top).i32(self.right).i32(self.bottom).0
    }

    /// The box itself, then the box with the outline.
    fn chunks(self, outline_width: i32) -> [Node; 2] {
        let drawn = self.grown(outline_width / 2);
        [chunk(b"bbox", self.record()), chunk(b"obbx", [self.record(), drawn.record()].concat())]
    }
}

struct Placed {
    node: Node,
    bounds: Bounds,
}

/// An object before it has its numbers.
struct Object {
    kind: u32,
    arguments: Vec<(u32, Vec<u8>)>,
    paint: Option<Paint>,
    pen: Option<Pen>,
    mix: Mix,
    bounds: Bounds,
    matrix: [f64; 6],
    /// The number of the clip whose contents this object shows.
    clip: Option<u32>,
    text: Option<(u32, [Node; 2])>,
}

impl Object {
    fn new(kind: u32, bounds: Bounds) -> Self {
        let (paint, pen, clip, text) = (None, None, None, None);
        Self { kind, arguments: Vec::new(), paint, pen, mix: Mix::SOLID, bounds, matrix: IN_PLACE, clip, text }
    }
}

#[derive(Default)]
struct Writer {
    fills: Vec<Option<Paint>>,
    outlines: Vec<Option<Pen>>,
    looks: Vec<TextLook>,
    images: Vec<Rc<Image>>,
    clips: Vec<Node>,
    objects: u32,
    /// Texts and clips share one run of numbers.
    texts: u32,
    gradients: u32,
    transparencies: u32,
    /// How many clipping frames the objects being written lie in.
    depth: usize,
    /// The middle of the page being written, in points.
    centre: (f64, f64),
}

pub fn write_pages(drawing: &Drawing) -> Result<(Written, Content)> {
    let mut writer = Writer::default();
    let mut layer_id = FIRST_FREE_LAYER_ID;
    let first_size = page_size(&drawing.pages[0]);
    let mut pages = Vec::new();
    let mut first_page_box = Bounds::NOTHING.record();
    for page in &drawing.pages {
        let (node, bounds) = writer.page(page, (page_size(page) != first_size).then(|| page_size(page)), &mut layer_id)?;
        if pages.is_empty() {
            first_page_box = bounds.record();
        }
        pages.push(node);
    }
    let Writer { fills, outlines, looks, images, clips, .. } = writer;
    let written = Written { first_page_box, fills, outlines, looks, images };
    Ok((written, Content { master_page: master_page(), pages, clips }))
}

fn page_size(page: &Page) -> (i32, i32) {
    (units(page.width), units(page.height))
}

fn master_page() -> Node {
    let [bbox, obbx] = Bounds::NOTHING.chunks(0);
    let layers = vec![
        layer([0x0a, 0, 1, 0x98], GUIDES, MASTER_GUIDES_ID, Some("Guides"), Vec::new()),
        layer([0x08, 0, 1, 0x98], DESKTOP, MASTER_DESKTOP_ID, Some("Desktop"), Vec::new()),
        layer([0x5a, 1, 1, 0x98], GRID, MASTER_GRID_ID, Some("Document Grid"), Vec::new()),
    ];
    list(b"page", vec![chunk(b"flgs", vec![0x40, 0, 1, 0x90]), bbox, obbx, list(b"gobj", layers)])
}

/// A page repeats the layers of the master page by their ids, without a name.
fn layer(flags: [u8; 4], kind: u32, id: u64, name: Option<&str>, objects: Vec<Node>) -> Node {
    let color = match kind {
        GUIDES => Ink::Rgb([0, 0, 255]),
        GRID => Ink::Rgb([194, 194, 193]),
        _ => BLACK,
    };
    let mut arguments = vec![(argument::LAYER_ID, uuid(id).to_vec())];
    if kind == GUIDES {
        arguments.push((argument::IS_GUIDES, 2_u32.to_le_bytes().to_vec()));
    }
    arguments.push((argument::ZERO, vec![0; 4]));
    arguments.push((argument::LAYER_COLOR, color.properties()));
    if let Some(name) = name {
        arguments.push((argument::NAME, utf16z(name)));
    }
    let head = [chunk(b"flgs", flags.to_vec()), list(b"lgob", vec![object_record(kind, arguments)])];
    list(b"layr", head.into_iter().chain(objects).collect())
}

/// A version 4 UUID that is the same in every run, so equal input gives equal files.
fn uuid(number: u64) -> [u8; 16] {
    let mix = |seed: u64| {
        let mut bits = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        bits = (bits ^ (bits >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        bits ^ (bits >> 31)
    };
    let mut bytes = [0; 16];
    bytes[..8].copy_from_slice(&mix(number * 2).to_le_bytes());
    bytes[8..].copy_from_slice(&mix(number * 2 + 1).to_le_bytes());
    // The version sits in the high byte of a little-endian field.
    bytes[7] = bytes[7] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    bytes
}

/// The `loda` chunk: a table of offsets, a table of types in the reverse order, then the arguments, highest type first.
fn object_record(kind: u32, mut arguments: Vec<(u32, Vec<u8>)>) -> Node {
    const HEAD: usize = 5 * 4;
    arguments.sort_by_key(|(name, _)| std::cmp::Reverse(*name));
    let count = arguments.len();
    let types_at = HEAD + (count + 1) * 4;
    let mut end = types_at + count * 4;
    let mut offsets = Record::default().u32(end as u32);
    for (_, value) in &arguments {
        end += value.len();
        offsets = offsets.u32(end as u32);
    }
    let head = Record::default().u32(end as u32).u32(count as u32).u32(HEAD as u32).u32(types_at as u32).u32(kind);
    let types = arguments.iter().rev().fold(head.bytes(&offsets.0), |record, (name, _)| record.u32(*name));
    chunk(b"loda", arguments.iter().fold(types, |record, (_, value)| record.bytes(value)).0)
}

/// Places an object: `[a, b, c, d, e, f]` as in PDF, with the move in file units.
fn transform([a, b, c, d, e, f]: [f64; 6]) -> Node {
    const LENGTH: u32 = 96;
    const LAYOUT_13: u32 = 1300;
    const MATRIX: u16 = 8;
    let head = Record::default().u32(LENGTH).u32(1).u32(16).u32(0xffff).u32(24).u32(LENGTH);
    let body = head.u32(LAYOUT_13).u32(0).u16(MATRIX).zeros(6);
    let rows = [a, c, e, b, d, f].into_iter().fold(body, Record::f64);
    list(b"trfl", vec![chunk(b"trfd", rows.zeros(8).0)])
}

const IN_PLACE: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

impl Writer {
    fn page(&mut self, page: &Page, own_size: Option<(i32, i32)>, layer_id: &mut u64) -> Result<(Node, Bounds)> {
        self.centre = (page.width / 2.0, page.height / 2.0);
        let mut next_id = || {
            *layer_id += 1;
            *layer_id - 1
        };
        let mut boxes = Vec::new();
        let mut layers = vec![
            layer([0x0a, 0, 1, 0x98], GUIDES, MASTER_GUIDES_ID, None, Vec::new()),
            layer([0x08, 0, 1, 0x98], DESKTOP, MASTER_DESKTOP_ID, None, Vec::new()),
            layer([0x0a, 0, 0, 0x98], GUIDES, next_id(), Some("Guides"), Vec::new()),
        ];
        // The file lists layers and objects from the top down.
        for Layer { name, visible, locked, items } in page.layers.iter().rev() {
            let placed = self.items(items)?;
            boxes.extend(placed.iter().map(|object| object.bounds));
            let objects = placed.into_iter().map(|object| object.node).collect();
            let lock = if *locked { LOCK } else { 0 };
            layers.push(layer([lock, u8::from(!visible), 0, 0x98], PLAIN_LAYER, next_id(), Some(name), objects));
        }
        layers.push(layer([0x5a, 1, 1, 0x98], GRID, MASTER_GRID_ID, None, Vec::new()));

        let bounds = Bounds::union(boxes).unwrap_or(Bounds::NOTHING);
        let [bbox, obbx] = bounds.chunks(0);
        let mut children = vec![chunk(b"flgs", vec![0x40, 0, 0, 0x90]), bbox, obbx, list(b"gobj", layers)];
        if let Some((width, height)) = own_size {
            let size = Record::default().i32(width).i32(height).zeros(8).0;
            let arguments = vec![(argument::PAGE_SIZE, size), (argument::ZERO, vec![0; 4]), (argument::STYLE, style_text("{}"))];
            children.push(list(b"lgob", vec![object_record(0, arguments)]));
        }
        Ok((list(b"page", children), bounds))
    }

    /// The items from the top down.
    fn items(&mut self, items: &[Item]) -> Result<Vec<Placed>> {
        let mut parts = Vec::new();
        let mut rest = items;
        while let Some((item, after)) = rest.split_first() {
            let block = Block::first_of(rest);
            rest = block.as_ref().map_or(after, |block| &rest[block.lines.len()..]);
            parts.push((item, block));
        }
        let mut placed = Vec::new();
        for (item, block) in parts.into_iter().rev() {
            if let Some(block) = block {
                placed.extend(self.text(&block)?);
                continue;
            }
            match item {
                Item::Group(group) => placed.extend(self.group(group)?),
                Item::Clip(clip) => placed.extend(self.clip(clip)?),
                Item::Shape(shape) => placed.extend(self.shape(shape)),
                Item::Picture(picture) => placed.extend(self.picture(picture)),
                Item::Text(_) => {}
            }
        }
        Ok(placed)
    }

    fn next_object(&mut self) -> u32 {
        self.objects += 1;
        self.objects
    }

    fn group(&mut self, group: &Group) -> Result<Option<Placed>> {
        let number = self.next_object();
        let placed = self.items(group)?;
        let Some(bounds) = Bounds::union(placed.iter().map(|child| child.bounds)) else { return Ok(None) };
        let mut arguments = vec![(argument::STYLE, style_text("{}")), (argument::OBJECT, number.to_le_bytes().to_vec())];
        arguments.extend(named(group.name.as_ref()));
        let mut children = vec![chunk(b"flgs", vec![0, 0, 0, 0x10])];
        children.extend(bounds.chunks(0));
        self.number(number, &mut arguments, &mut children);
        children.push(list(b"lgob", vec![object_record(GROUP, arguments), transform(IN_PLACE)]));
        children.extend(placed.into_iter().map(|child| child.node));
        Ok(Some(Placed { node: list(b"grp ", children), bounds }))
    }

    /// Objects on the page carry their number in a chunk and a zero argument; those inside a clipping frame have neither.
    fn number(&self, number: u32, arguments: &mut Vec<(u32, Vec<u8>)>, children: &mut Vec<Node>) {
        if self.depth == 0 {
            arguments.push((argument::ZERO, vec![0; 4]));
            children.push(chunk(b"usdn", number.to_le_bytes().to_vec()));
        }
    }

    /// A PowerClip: the contents lie in a list of the document, and the frame on the page names them.
    fn clip(&mut self, clip: &Clip) -> Result<Option<Placed>> {
        let frame: Vec<_> = subpaths(&clip.path, self.centre).iter().map(Subpath::closed).collect();
        let Some(frame_bounds) = Bounds::union(frame.iter().filter_map(Subpath::bounds)) else { return Ok(None) };
        self.depth += 1;
        let placed = self.items(&clip.items);
        self.depth -= 1;
        let placed = placed?;
        let Some(bounds) = Bounds::union(placed.iter().map(|child| child.bounds)) else { return Ok(None) };

        // CorelDRAW leaves the number after a clip's own to no other object.
        let number = self.texts + 1;
        self.texts += 2;
        let arguments = vec![(argument::CLIP_CONTENTS, (number + 1).to_le_bytes().to_vec())];
        let [bbox, obbx] = bounds.chunks(0);
        let head = [
            chunk(b"spnd", number.to_le_bytes().to_vec()),
            chunk(b"flgs", vec![0, 8, 0x80, 0x10]),
            bbox,
            obbx,
            list(b"lgob", vec![object_record(GROUP, arguments)]),
        ];
        self.clips.push(list(b"grp ", head.into_iter().chain(placed.into_iter().map(|child| child.node)).collect()));

        let mut object = Object::new(CURVE, frame_bounds);
        object.clip = Some(number);
        object.arguments = vec![
            (argument::STYLE, style_text(&style::shape(None, None, Mix::SOLID))),
            (argument::COORDINATES, nodes(&frame)),
            (argument::CLIP, Record::default().u32(number).u32(1).u32(0).u32(1).0),
            (argument::CLIP_ID, uuid(FIRST_CLIP_ID + u64::from(number)).to_vec()),
            (argument::CLIP_ZERO, vec![0; 4]),
        ];
        Ok(Some(self.object(object)))
    }

    fn picture(&mut self, picture: &Picture) -> Option<Placed> {
        let image = &picture.image;
        let natural = |pixels: u32| f64::from(pixels) * 254_000.0 / RESOLUTION;
        let (width, height) = (natural(image.width), natural(image.height));
        let [a, b, c, d, e, f] = picture.matrix;
        let (x, y) = ((e - self.centre.0) * UNITS_PER_POINT, (f - self.centre.1) * UNITS_PER_POINT);
        let side = |length: f64, of: f64| length * UNITS_PER_POINT / of;
        let matrix = Matrix([side(a, width), side(b, width), side(c, height), side(d, height), x, y]);
        let back = matrix.inverse()?;
        let place = |matrix: Matrix, (x, y): (f64, f64)| {
            let point = matrix.apply(x, y);
            (point.x, point.y)
        };

        let whole = Subpath {
            start: (0.0, height),
            steps: [(width, height), (width, 0.0), (0.0, 0.0), (0.0, height)].map(Step::Line).to_vec(),
            closed: true,
        };
        let crop = picture.crop.as_ref().map(|path| subpaths(path, self.centre).iter().map(Subpath::closed).collect::<Vec<_>>());
        let is_cropped = crop.is_some();
        let (outline, bounds) = match crop {
            Some(parts) => {
                let bounds = Bounds::union(parts.iter().filter_map(Subpath::bounds))?;
                (parts.iter().map(|part| part.changed(|point| place(back, point))).collect(), bounds)
            }
            None => (vec![whole.clone()], whole.changed(|point| place(matrix, point)).bounds()?),
        };

        let known = self.images.iter().position(|known| Rc::ptr_eq(known, image));
        let id = known.unwrap_or_else(|| {
            self.images.push(image.clone());
            self.images.len() - 1
        }) as u32
            + 1;
        let (right, top) = node_position((width, height));
        let corners = Record::default().i32(0).i32(top).i32(right).i32(0).i32(0).i32(top).i32(right).i32(0);
        let head = corners.u16(2).u16(24).u32(image.width).u32(image.height).u32(id).u32(id);
        let head = head.u32(0).u32(is_cropped.into()).u32(u32::MAX).u32(0).u32(0);

        let mut object = Object::new(PICTURE, bounds);
        object.arguments = vec![
            (argument::STYLE, style_text(&style::shape(None, None, picture.mix))),
            (argument::COORDINATES, head.bytes(&nodes(&outline)).zeros(4).0),
        ];
        object.arguments.extend(named(picture.name.as_ref()));
        object.mix = picture.mix;
        object.matrix = matrix.0;
        Some(self.object(object))
    }

    fn shape(&mut self, shape: &Shape) -> Vec<Placed> {
        let parts = subpaths(&shape.path, self.centre);
        // CorelDRAW fills closed curves only, while PDF fills an open path as if it were closed. Closing it would draw its
        // outline along the added side, so an outlined one becomes two objects.
        let (fill, pen) = (shape.fill.as_ref(), shape.stroke.as_ref().map(Pen::from));
        let look = (shape.mix, shape.name.as_ref());
        if fill.is_none() || parts.iter().all(|part| part.closed) {
            return self.curve(&parts, fill, pen, look).into_iter().collect();
        }
        let closed: Vec<_> = parts.iter().map(Subpath::closed).collect();
        let outline = self.curve(&parts, None, pen, look);
        outline.into_iter().chain(self.curve(&closed, fill, None, look)).collect()
    }

    fn curve(
        &mut self,
        parts: &[Subpath],
        fill: Option<&Fill>,
        pen: Option<Pen>,
        (mix, name): (Mix, Option<&Name>),
    ) -> Option<Placed> {
        if fill.is_none() && pen.is_none() {
            return None;
        }
        let bounds = Bounds::union(parts.iter().filter_map(Subpath::bounds))?;
        let mut object = Object::new(CURVE, bounds);
        if let Some(fill) = fill {
            let paint = match &fill.paint {
                vector::Paint::Color(color) => Paint::Ink { ink: (*color).into(), overprint: fill.overprint },
                vector::Paint::Gradient(gradient) => self.gradient(gradient, fill.overprint, &mut object),
            };
            object.paint = Some(paint);
            if fill.rule == FillRule::NonZero {
                object.arguments.push((argument::NONZERO_FILL, 1_u32.to_le_bytes().to_vec()));
            }
        }
        let style = style::shape(object.paint.as_ref().zip(fill), pen.as_ref(), mix);
        object.arguments.extend([(argument::STYLE, style_text(&style)), (argument::COORDINATES, nodes(parts))]);
        object.arguments.extend(named(name));
        object.pen = pen;
        object.mix = mix;
        Some(self.object(object))
    }

    /// The gradient as this object holds it. An object without an area takes one colour.
    fn gradient(&mut self, gradient: &Gradient, overprint: bool, object: &mut Object) -> Paint {
        let Bounds { left, top, right, bottom } = object.bounds;
        let (width, height) = (f64::from(right) - f64::from(left), f64::from(top) - f64::from(bottom));
        let place = |point: Point| ((point.x - self.centre.0) * UNITS_PER_POINT, (point.y - self.centre.1) * UNITS_PER_POINT);
        let (start, end) = (place(gradient.start), place(gradient.end));
        let last = Ink::from(gradient.stops[gradient.stops.len() - 1].color);
        if width == 0.0 || height == 0.0 || node_position(start) == node_position(end) {
            return Paint::Ink { ink: last, overprint };
        }
        let run = ((end.0 - start.0) / width, (end.1 - start.1) / height);
        let across = (gradient.across.x * UNITS_PER_POINT / width, gradient.across.y * UNITS_PER_POINT / height);
        let (middle, run, across) = match gradient.kind {
            GradientKind::Linear => {
                let same_length = run.0.hypot(run.1) / across.0.hypot(across.1);
                let middle = (f64::midpoint(start.0, end.0), f64::midpoint(start.1, end.1));
                (middle, run, (across.0 * same_length, across.1 * same_length))
            }
            GradientKind::Round => {
                let (run, across) = axes((2.0 * run.0, 2.0 * run.1), (2.0 * across.0, 2.0 * across.1));
                (start, run, across)
            }
        };
        // Rings as thin as a line show only the colour around them.
        if across.0.hypot(across.1) < 1e-9 {
            return Paint::Ink { ink: last, overprint };
        }

        // Places are whole percents. Two colours at one place, a hard edge, move apart by one.
        let mut stops: Vec<(u16, Ink)> = Vec::new();
        let count = gradient.stops.len() as u16;
        let mut from_first = gradient.stops.clone();
        if gradient.kind == GradientKind::Round {
            // CorelDRAW counts rings from the outside.
            from_first.reverse();
            from_first.iter_mut().for_each(|stop| stop.at = 1.0 - stop.at);
        }
        for (index, stop) in (0..).zip(from_first) {
            let least = stops.last().map_or(0, |(at, _)| at + 1);
            let most = 100_u16.saturating_sub(count - 1 - index).max(least);
            stops.push((((stop.at * 100.0).round() as u16).clamp(least, most), stop.color.into()));
        }
        stops[0].0 = 0;
        if let Some(last) = stops.last_mut() {
            last.0 = 100;
        }

        let end = match gradient.kind {
            GradientKind::Linear => end,
            GradientKind::Round => (start.0 + run.0 * width / 2.0, start.1 + run.1 * height / 2.0),
        };
        let fountain = Fountain {
            kind: gradient.kind,
            centre: (
                (middle.0 - f64::midpoint(left.into(), right.into())) / width,
                (middle.1 - f64::midpoint(bottom.into(), top.into())) / height,
            ),
            run,
            across,
            stops,
            overprint,
        };
        self.gradients += 1;
        let ends = Record::default().u32(self.gradients).u32(fountain.code().into());
        let ends = [node_position(start), node_position(end)].into_iter().fold(ends, |record, (x, y)| record.i32(x).i32(y));
        object.arguments.push((argument::GRADIENT_ENDS, ends.0));
        Paint::Fountain(fountain)
    }

    fn text(&mut self, block: &Block) -> Result<Option<Placed>> {
        let line = block.lines[0];
        // CorelDRAW hangs on a text record without letters.
        if line.text.trim().is_empty() {
            return Ok(None);
        }
        let texts = block.lines.iter().map(|line| {
            let text: String = line.text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
            order::held(&text)
        });
        let texts: Vec<_> = texts.collect();
        if texts.iter().any(|text| text.encode_utf16().count() >= usize::from(u16::MAX)) {
            return Err(Error::Unsupported("a line of text over 65,000 letters".into()));
        }
        let [a, b, c, d, e, f] = line.matrix;
        let place = |x: f64, y: f64| {
            let (x, y) = (a * x + c * y + e, b * x + d * y + f);
            ((x - self.centre.0) * UNITS_PER_POINT, (y - self.centre.1) * UNITS_PER_POINT)
        };
        let anchor = block.side.part() * line.width;
        let (x, y) = place(anchor, 0.0);
        let matrix = [a, b, c, d, x, y];
        let width = block.lines.iter().map(|line| line.width).fold(0.0, f64::max);
        let left = anchor - block.side.part() * width;
        let low = -line.descent - block.pitch.unwrap_or(0.0) * line.size * (block.lines.len() - 1) as f64;
        let corners =
            [(left, line.ascent), (left + width, line.ascent), (left, low), (left + width, low)].map(|(x, y)| place(x, y));
        let Some(bounds) = Bounds::around(corners) else { return Ok(None) };

        let look = |(line, text): (&&TextLine, &String)| TextLook {
            family: line.face.family.clone(),
            face: Face::from(&line.face),
            size: units(line.size),
            ink: line.color.into(),
            overprint: line.overprint,
            spacing: line.spacing.into(),
            charsets: Charsets::of(text),
            side: block.side,
            pitch: block.pitch.map(|pitch| (pitch * 1e6).round() as i32),
        };
        let looks: Vec<_> = block.lines.iter().zip(&texts).map(look).collect();
        let paragraphs: Vec<_> =
            looks.iter().zip(&texts).map(|(look, text)| (number_of(&mut self.looks, look.clone()), look, &**text)).collect();
        let look = &looks[0];
        self.texts += 1;
        let mut object = Object::new(TEXT, bounds);
        object.arguments = vec![
            (argument::IS_TEXT, 1_u32.to_le_bytes().to_vec()),
            (argument::STYLE, style_text(&style::text_object(look, units(width), line.mix))),
            (argument::COORDINATES, vec![0; 8]),
        ];
        let content = [chunk(b"txsm", text_record(self.texts, matrix, &paragraphs)), chunk(b"txtj", line_break_tables())];
        object.paint = Some(Paint::Ink { ink: look.ink, overprint: look.overprint });
        object.mix = line.mix;
        object.matrix = matrix;
        object.text = Some((self.texts, content));
        Ok(Some(self.object(object)))
    }

    /// How see-through an object is, as CorelDRAW repeats it beside the style text.
    fn transparency(&mut self, mix: Mix) -> Vec<u8> {
        const LAYOUT_13: u32 = 1300;
        const LENGTH: u32 = 117;
        const TRANSPARENCY: u8 = 5;
        const NONE: u32 = u32::MAX;
        self.transparencies += 1;
        let mask = number_of(&mut self.fills, Some(Paint::Ink { ink: BLACK, overprint: false }));
        let head = Record::default().u32(LAYOUT_13).u32(LENGTH).u8(TRANSPARENCY).u32(self.transparencies).zeros(24);
        let amount = head.u32(1).u32(NONE).zeros(24).f64((1.0 - mix.opacity) * 100.0).f64(0.0);
        amount.u32(merge_mode(mix.blend)).u32(2).zeros(20).u32(mask).zeros(8).0
    }

    fn object(&mut self, object: Object) -> Placed {
        const IS_CLIP: u8 = 0x10;
        const IS_TRANSPARENT: u8 = 0x08;
        let Object { kind, mut arguments, paint, pen, mix, bounds, matrix, clip, text } = object;
        let number = self.next_object();
        let mut flags = [0, 2, 0, 8];
        let mut children = Vec::new();
        if let Some((number, _)) = &text {
            children.push(chunk(b"spnd", number.to_le_bytes().to_vec()));
        }
        let mut record = vec![chunk(b"ftil", identity())];
        if clip.is_some() {
            flags[2] |= IS_CLIP;
        }
        if mix != Mix::SOLID {
            flags[2] |= IS_TRANSPARENT;
            arguments.push((argument::TRANSPARENCY, self.transparency(mix)));
            record.push(chunk(b"ttil", identity()));
        }
        children.push(chunk(b"flgs", flags.to_vec()));
        children.extend(bounds.chunks(pen.as_ref().map_or(0, |pen| pen.width)));
        self.number(number, &mut arguments, &mut children);
        let fill_id = number_of(&mut self.fills, paint);
        let outline_id = number_of(&mut self.outlines, pen);
        arguments.extend([
            (argument::OBJECT, number.to_le_bytes().to_vec()),
            (argument::FILL, fill_id.to_le_bytes().to_vec()),
            (argument::OUTLINE, outline_id.to_le_bytes().to_vec()),
        ]);
        record.insert(0, object_record(kind, arguments));
        record.push(transform(matrix));
        children.push(list(b"lgob", record));
        children.extend(text.into_iter().flat_map(|(_, content)| content));
        Placed { node: list(b"obj ", children), bounds }
    }
}

/// The argument that holds what somebody called an object.
fn named(name: Option<&Name>) -> Option<(u32, Vec<u8>)> {
    name.map(|name| (argument::NAME, utf16z(name)))
}

fn style_text(json: &str) -> Vec<u8> {
    Record::default().u32(1).string(json).0
}

/// A run of nodes in file units from the centre of the page.
#[derive(Clone)]
struct Subpath {
    start: (f64, f64),
    steps: Vec<Step>,
    closed: bool,
}

#[derive(Clone, Copy)]
enum Step {
    Line((f64, f64)),
    Curve((f64, f64), (f64, f64), (f64, f64)),
}

impl Step {
    fn end(self) -> (f64, f64) {
        match self {
            Self::Line(end) | Self::Curve(_, _, end) => end,
        }
    }
}

fn node_position((x, y): (f64, f64)) -> (i32, i32) {
    (x.round() as i32, y.round() as i32)
}

/// The long and the short way through an ellipse, from any two that belong together. The first stays within 45 degrees of
/// level, as CorelDRAW's own do.
fn axes(first: (f64, f64), second: (f64, f64)) -> ((f64, f64), (f64, f64)) {
    // The matrix with both as columns is a turn, two lengths and a turn.
    let (sum, difference) = ((first.0 + second.1) / 2.0, (first.0 - second.1) / 2.0);
    let (up, turn) = ((first.1 + second.0) / 2.0, (first.1 - second.0) / 2.0);
    let (even, uneven) = (sum.hypot(turn), difference.hypot(up));
    let angle = f64::midpoint(up.atan2(difference), turn.atan2(sum));
    let quarters = (angle / FRAC_PI_2).round();
    let (sin, cos) = (angle - quarters * FRAC_PI_2).sin_cos();
    let (long, short) = (even + uneven, (even - uneven).abs());
    let (level, upright) = if quarters.rem_euclid(2.0) == 0.0 { (long, short) } else { (short, long) };
    ((level * cos, level * sin), (-upright * sin, upright * cos))
}

impl Subpath {
    fn end(&self) -> (f64, f64) {
        self.steps.last().map_or(self.start, |step| step.end())
    }

    /// Closed, with the last node on the first one as CorelDRAW stores it.
    fn closed(&self) -> Self {
        let mut part = Self { closed: true, ..self.clone() };
        if node_position(part.end()) != node_position(part.start) {
            part.steps.push(Step::Line(part.start));
        }
        part
    }

    /// The same nodes at other places.
    fn changed(&self, place: impl Fn((f64, f64)) -> (f64, f64)) -> Self {
        let step = |step: &Step| match *step {
            Step::Line(end) => Step::Line(place(end)),
            Step::Curve(first, second, end) => Step::Curve(place(first), place(second), place(end)),
        };
        Self { start: place(self.start), steps: self.steps.iter().map(step).collect(), closed: self.closed }
    }

    fn bounds(&self) -> Option<Bounds> {
        let mut points = vec![self.start];
        let mut from = self.start;
        for step in &self.steps {
            if let Step::Curve(first, second, end) = *step {
                let [from, first, second, end] = [from, first, second, end].map(|(x, y)| Point { x, y });
                points.extend(turning_points(from, first, second, end).into_iter().map(|point| (point.x, point.y)));
            }
            from = step.end();
            points.push(from);
        }
        Bounds::around(points)
    }
}

/// The path in file units, without segments of no length: CorelDRAW does not draw them and can close on them.
fn subpaths(path: &[Segment], centre: (f64, f64)) -> Vec<Subpath> {
    let place = |point: Point| ((point.x - centre.0) * UNITS_PER_POINT, (point.y - centre.1) * UNITS_PER_POINT);
    let mut parts: Vec<Subpath> = Vec::new();
    for segment in path {
        // A segment after a closed subpath starts at that subpath's start.
        if let Some(last) = parts.last()
            && last.closed
            && !matches!(segment, Segment::Move(_) | Segment::Close)
        {
            parts.push(Subpath { start: last.start, steps: Vec::new(), closed: false });
        }
        match (*segment, parts.last_mut()) {
            (Segment::Move(point), _) => parts.push(Subpath { start: place(point), steps: Vec::new(), closed: false }),
            (Segment::Line(end), Some(part)) => {
                let end = place(end);
                if node_position(end) != node_position(part.end()) {
                    part.steps.push(Step::Line(end));
                }
            }
            (Segment::Curve(first, second, end), Some(part)) => {
                let (first, second, end) = (place(first), place(second), place(end));
                let from = node_position(part.end());
                if [first, second, end].iter().any(|point| node_position(*point) != from) {
                    part.steps.push(Step::Curve(first, second, end));
                }
            }
            (Segment::Close, Some(part)) if !part.closed => *part = part.closed(),
            // A path has to begin with a move; anything before it has no place.
            (Segment::Close | Segment::Line(_) | Segment::Curve(..), _) => {}
        }
    }
    parts.retain(|part| !part.steps.is_empty());
    parts
}

/// The number of nodes, their positions, then a byte for each.
fn nodes(parts: &[Subpath]) -> Vec<u8> {
    const START: u8 = 0x00;
    const LINE: u8 = 0x40;
    const CURVE: u8 = 0x80;
    const CONTROL: u8 = 0xc0;
    const CLOSED: u8 = 0x08;
    /// CorelDRAW 2019 sets this on every node but control points and the one that closes a subpath.
    const FREE: u8 = 0x04;
    let mut positions = Vec::new();
    let mut kinds = Vec::new();
    for part in parts {
        positions.push(part.start);
        kinds.push(START | FREE | if part.closed { CLOSED } else { 0 });
        for step in &part.steps {
            match *step {
                Step::Line(end) => {
                    positions.push(end);
                    kinds.push(LINE | FREE);
                }
                Step::Curve(first, second, end) => {
                    positions.extend([first, second, end]);
                    kinds.extend([CONTROL, CONTROL, CURVE | FREE]);
                }
            }
        }
        if part.closed
            && let Some(last) = kinds.last_mut()
        {
            *last = *last & !FREE | CLOSED;
        }
    }
    let count = Record::default().u32(positions.len() as u32);
    let placed = positions.into_iter().map(node_position).fold(count, |record, (x, y)| record.i32(x).i32(y));
    placed.bytes(&kinds).0
}

/// The `txsm` record: a frame, and paragraphs of one line, each in its look and with its letters.
fn text_record(number: u32, [a, b, c, d, x, y]: [f64; 6], paragraphs: &[(u32, &TextLook, &str)]) -> Vec<u8> {
    const NONE: u32 = u32::MAX;
    const LAYOUT: u16 = 1700;
    const HAS_LANGUAGE: u16 = 4;
    let head = Record::default().u32(NONE).u32(NONE).u32(0).u32(NONE).u32(8).u32(13).u32(0).u32(3).u32(0);
    let frame = head.u16(LAYOUT).zeros(3).u32(1).u32(number);
    // The last four fields: not on a path, two unknown words.
    let frame = [a, c, x, b, d, y].into_iter().fold(frame, Record::f64).zeros(4 + 8);
    let mut record = frame.u32(paragraphs.len() as u32);
    for (look_id, look, text) in paragraphs {
        let letters: Vec<_> = text.encode_utf16().collect();
        let paragraph = record.u32(*look_id).zeros(2).string(&style::text_paragraph(look));
        // One run in the paragraph's own look. It counts the end of the paragraph as a letter.
        let run = paragraph.u32(1).u16(letters.len() as u16 + 1).u16(0).u16(HAS_LANGUAGE);
        let run = run.u32(3).bytes(&crate::cdr::record::utf16("ENU")).string(r#"{"character":{}}"#);
        record = run.u32(letters.len() as u32);
        let mut bytes = Vec::new();
        for letter in letters {
            // Code points from U+0080 to U+009F are control characters, so CorelDRAW reads those bytes as Windows-1252.
            let narrow = u8::try_from(letter).ok().filter(|byte| !(0x80..0xa0).contains(byte));
            record = record.u16(narrow.is_none().into()).zeros(6);
            match narrow {
                Some(byte) => bytes.push(byte),
                None => bytes.extend(letter.to_le_bytes()),
            }
        }
        record = record.u32(bytes.len() as u32).bytes(&bytes).u8(0);
    }
    record.0
}

/// The letters that may not start or end a line, the same after every text CorelDRAW saves.
fn line_break_tables() -> Vec<u8> {
    const LENGTH: usize = 528;
    let tables: [(usize, usize, &str); 3] = [
        (4, 81, "!%),.?]}??????????????????,.\u{b7}:;?!???????\u{97}\u{92}\u{94})?]}>\u{bb}???\u{b0}'\u{a8}??%\u{89}"),
        (312, 20, "$([\u{5c}{?\u{91}\u{93}(?[{<\u{ab}????$?"),
        (420, 8, ",.????,."),
    ];
    let mut record = Record::default().u32(14).zeros(LENGTH - 4);
    for (at, count, letters) in tables {
        let filled = letters.chars().chain(std::iter::repeat('?')).take(count).map(|c| c as u16);
        record.put(at, &(count as u32).to_le_bytes());
        record.put(at + 4, &filled.flat_map(u16::to_le_bytes).collect::<Vec<_>>());
    }
    record.0
}

#[cfg(test)]
mod tests {
    use super::*;

    const CENTRE: (f64, f64) = (0.0, 0.0);

    fn at(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    fn kinds(path: &[Segment]) -> Vec<u8> {
        let record = nodes(&subpaths(path, CENTRE));
        let count = u32::from_le_bytes([record[0], record[1], record[2], record[3]]) as usize;
        record[4 + count * 8..].to_vec()
    }

    #[test]
    fn a_closed_square_ends_on_its_first_node() {
        let open_side = [Segment::Move(at(0.0, 0.0)), Segment::Line(at(9.0, 0.0)), Segment::Line(at(9.0, 9.0)), Segment::Close];
        assert_eq!(kinds(&open_side), [0x0c, 0x44, 0x44, 0x48]);
        let drawn_side = [&open_side[..3], &[Segment::Line(at(0.0, 0.0)), Segment::Close]].concat();
        assert_eq!(kinds(&drawn_side), kinds(&open_side));
    }

    #[test]
    fn segments_of_no_length_are_left_out() {
        let path = [Segment::Move(at(1.0, 1.0)), Segment::Line(at(1.0, 1.0)), Segment::Close, Segment::Move(at(5.0, 5.0))];
        assert!(subpaths(&path, CENTRE).is_empty());
    }

    #[test]
    fn an_ellipse_is_the_same_from_any_two_ways_through_it() {
        let (sin, cos) = 30_f64.to_radians().sin_cos();
        // 0.8 by 0.5, turned by 30 degrees.
        let (level, upright) = ((0.8 * cos, 0.8 * sin), (-0.5 * sin, 0.5 * cos));
        for step in 0..24 {
            let (up, right) = (f64::from(step) * 15.0).to_radians().sin_cos();
            let mixed = |a: f64, b: f64| (a * level.0 + b * upright.0, a * level.1 + b * upright.1);
            let (first, second) = axes(mixed(right, up), mixed(-up, right));
            let is_near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).hypot(a.1 - b.1) < 1e-9;
            assert!(is_near(first, level) && is_near(second, upright), "{step}: {first:?} {second:?}");
        }
        assert_eq!(axes((2.0, 0.0), (0.0, 0.5)), ((2.0, 0.0), (0.0, 0.5)));
    }

    #[test]
    fn the_box_follows_the_curve_and_not_its_control_points() {
        let arch = [Segment::Move(at(0.0, 0.0)), Segment::Curve(at(0.0, 72.0), at(72.0, 72.0), at(72.0, 0.0))];
        let bounds = subpaths(&arch, CENTRE)[0].bounds();
        assert_eq!(bounds, Some(Bounds { left: 0, top: 190_500, right: 254_000, bottom: 0 }));
    }
}
