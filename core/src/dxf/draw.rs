//! Draws the objects of a DXF file, seen from above.

use std::collections::HashMap;
use std::f64::consts::TAU;
use std::fmt::Write;

use super::curve::{arc, bent, placed, spline, through, turned, within_a_turn};
use super::hatch::{Fill as HatchFill, Hatch, in_turn};
use super::tags::{Entity, points};
use super::text::{self, CAPITAL, Look as Letters, Run, width};
use super::{BLACK, File, Layer, Style, color};
use crate::error::{Error, Result};
use crate::matrix::{Bounds, Matrix};
use crate::vector::{Color, Point, Segment};
use crate::xml::{escaped, quoted};

const IN_MILLIMETRES: &str = "the file does not name its unit: taken as millimetres";
const IN_INCHES: &str = "the file does not name its unit: taken as inches";
const BODIES: &str = "3D bodies left out";
const PICTURES: &str = "linked pictures left out";
const ENDLESS: &str = "lines without an end go to the edge of the drawing";
const FINE: &str = "a pattern of very fine lines is drawn as an even grey";
const OWN_LETTERS: &str = "letters that only CAD programs have are drawn with Arial";
const TOO_MUCH: &str = "parts of a drawing that repeats itself without end left out";
const OTHERS: &str = "objects of an unknown kind left out";

const MILLIMETRES_AN_INCH: f64 = 25.4;
/// How far the lines of a text stand from each other, in heights of a capital letter.
const LINE_STEP: f64 = 5.0 / 3.0;

struct Item {
    layer: usize,
    what: What,
}

enum What {
    Shape { path: Vec<Segment>, fill: Option<Paint>, line: Option<Line> },
    Lines { edge: Vec<Segment>, families: Vec<(Vec<Segment>, Line)> },
    Words { place: Matrix, anchor: Anchor, runs: Vec<Run>, color: Color, room: Option<f64> },
}

enum Paint {
    Color(Color, f64),
    Blend([u32; 2], f64),
}

#[derive(Clone)]
struct Line {
    color: Color,
    width: Width,
    dashes: Vec<f64>,
}

#[derive(Clone, Copy)]
enum Width {
    Millimetres(f64),
    /// In the numbers of the drawing.
    Own(f64),
}

#[derive(Clone, Copy, PartialEq)]
enum Anchor {
    Start,
    Middle,
    End,
}

/// What an object takes from the block that it stands in.
#[derive(Clone)]
struct Around {
    place: Matrix,
    layer: Option<Layer>,
    color: Color,
    weight: i64,
    lines: String,
    depth: usize,
}

/// A line that goes on for ever, on one side or on both.
struct Endless {
    layer: Layer,
    line: Line,
    from: Point,
    way: Point,
    is_both: bool,
}

struct Painter<'a> {
    file: &'a File<'a>,
    items: Vec<Item>,
    endless: Vec<Endless>,
    layers: Vec<Layer>,
    places: HashMap<String, usize>,
    losses: Vec<String>,
    /// How many more objects may be drawn.
    left: usize,
}

pub fn whole(file: &File) -> Result<(String, Vec<String>)> {
    const MOST: usize = 1_000_000;
    let mut painter = Painter {
        file,
        items: Vec::new(),
        endless: Vec::new(),
        layers: Vec::new(),
        places: HashMap::new(),
        losses: Vec::new(),
        left: MOST,
    };
    let around = Around { place: Matrix::IDENTITY, layer: None, color: BLACK, weight: -3, lines: String::new(), depth: 0 };
    let is_on_paper = |entity: &Entity| entity.whole(67) == 1;
    // The drawing itself, or the page for printing it when there is nothing else.
    let (paper, model): (Vec<Entity>, Vec<Entity>) = {
        let mut last = false;
        file.entities.iter().partition(|entity| {
            if !matches!(entity.kind, "VERTEX" | "SEQEND" | "ATTRIB") {
                last = is_on_paper(entity);
            }
            last
        })
    };
    painter.all(if model.is_empty() { &paper } else { &model }, &around);
    painter.told()
}

impl<'a> Painter<'a> {
    fn lose(&mut self, what: &str) {
        if !self.losses.iter().any(|known| known == what) {
            self.losses.push(what.to_owned());
        }
    }

    fn all(&mut self, entities: &[Entity<'a>], around: &Around) {
        let mut at = 0;
        while let Some(entity) = entities.get(at) {
            at += 1;
            if self.left == 0 {
                self.lose(TOO_MUCH);
                return;
            }
            self.left -= 1;
            // What belongs to it comes after it.
            let own = match entity.kind {
                "POLYLINE" | "INSERT" => {
                    entities[at..].iter().take_while(|next| matches!(next.kind, "VERTEX" | "ATTRIB")).count()
                }
                _ => 0,
            };
            let parts = &entities[at..at + own];
            at += own;
            if entity.whole(60) != 1 {
                self.one(*entity, parts, around);
            }
        }
    }

    fn layer(&mut self, entity: Entity, around: &Around) -> Layer {
        let name = entity.text(8).unwrap_or("0").trim();
        match &around.layer {
            Some(layer) if name == "0" || layer.is_hidden => layer.clone(),
            _ => self.file.layers.get(&name.to_lowercase()).cloned().unwrap_or_else(|| Layer {
                name: text::numbered(name),
                color: BLACK,
                is_hidden: false,
                is_locked: false,
                lines: String::new(),
                weight: -3,
            }),
        }
    }

    fn place_of(&mut self, layer: &Layer) -> usize {
        let key = layer.name.to_lowercase();
        *self.places.entry(key).or_insert_with(|| {
            self.layers.push(layer.clone());
            self.layers.len() - 1
        })
    }

    fn look(&self, entity: Entity, layer: &Layer, around: &Around) -> Line {
        /// As thick as programs draw a line whose width nobody set, in millimetres.
        const USUAL: f64 = 0.25;
        const THINNEST: f64 = 0.05;
        let index = entity.or(62, 256.0) as i64;
        let color = match index {
            0 if entity.number(420).is_none() => around.color,
            _ => color(entity.number(420), index).unwrap_or(layer.color),
        };
        let weight = match entity.or(370, -1.0) as i64 {
            -1 => layer.weight,
            -2 => around.weight,
            weight => weight,
        };
        let weight = if weight < 0 { USUAL } else { (weight as f64 / 100.0).max(THINNEST) };
        let lines = match entity.text(6).map_or_else(|| "bylayer".into(), |name| name.trim().to_lowercase()).as_str() {
            "bylayer" => layer.lines.clone(),
            "byblock" => around.lines.clone(),
            name => name.to_owned(),
        };
        let scale = self.file.number("$LTSCALE").filter(|scale| *scale > 0.0).unwrap_or(1.0) * entity.or(48, 1.0).abs();
        let dashes = self.file.lines.get(&lines).map(|told| in_turn(told).0).unwrap_or_default();
        Line { color, width: Width::Millimetres(weight), dashes: dashes.iter().map(|length| length * scale).collect() }
    }

    fn one(&mut self, entity: Entity<'a>, parts: &[Entity<'a>], around: &Around) {
        let layer = self.layer(entity, around);
        let line = self.look(entity, &layer, around);
        let flat = |code: i32| from_above(entity, entity.or(code, 0.0)).then(around.place);
        let mut path = Vec::new();
        match entity.kind {
            "LINE" | "3DLINE" => {
                let (Some(from), Some(to)) = (entity.point(10), entity.point(11)) else { return };
                let path = [Segment::Move(from), Segment::Line(to)];
                self.stroke(&layer, placed(&path, around.place), line);
            }
            "CIRCLE" | "ARC" => {
                let (Some(center), Some(radius)) = (entity.point(10), entity.number(40)) else { return };
                let is_whole = entity.kind == "CIRCLE";
                let (from, to) = if is_whole { (0.0, TAU) } else { turned(entity.or(50, 0.0), entity.or(51, 360.0)) };
                arc(center, Point { x: radius, y: 0.0 }, Point { x: 0.0, y: radius }, from, to, &mut path);
                path.extend(is_whole.then_some(Segment::Close));
                self.stroke(&layer, placed(&path, flat(30)), line);
            }
            "ELLIPSE" => {
                let (Some(center), Some(across), Some(share)) = (entity.point(10), entity.point(11), entity.number(40)) else {
                    return;
                };
                let is_turned = entity.or(230, 1.0) < 0.0;
                let share = if is_turned { -share } else { share };
                let up = Point { x: -across.y * share, y: across.x * share };
                let (from, mut to) = (entity.or(41, 0.0), entity.or(42, TAU));
                if to <= from + 1e-9 {
                    to = from + within_a_turn(to - from);
                }
                arc(center, across, up, from, to, &mut path);
                path.extend((to - from > TAU - 1e-6).then_some(Segment::Close));
                self.stroke(&layer, placed(&path, around.place), line);
            }
            "SPLINE" | "HELIX" => {
                let weights = entity.numbers(41);
                let all: Vec<[f64; 3]> = entity
                    .points(10)
                    .iter()
                    .enumerate()
                    .map(|(at, point)| {
                        let weight = weights.get(at).copied().filter(|weight| *weight > 0.0).unwrap_or(1.0);
                        [point.x * weight, point.y * weight, weight]
                    })
                    .collect();
                path = if all.is_empty() {
                    through(&entity.points(11))
                } else {
                    spline(entity.or(71, 3.0).clamp(1.0, 30.0) as usize, &entity.numbers(40), &all)
                };
                path.extend((entity.whole(70) & 1 != 0).then_some(Segment::Close));
                self.stroke(&layer, placed(&path, around.place), line);
            }
            "LWPOLYLINE" => {
                let steps = steps(entity);
                self.row(&layer, &steps, entity.whole(70) & 1 != 0, flat(38), line);
            }
            "POLYLINE" => self.old_row(entity, parts, &layer, flat(30), line),
            "HATCH" => match Hatch::read(entity) {
                Some((hatch, is_whole)) => self.hatch(&layer, hatch, is_whole, flat(30), line),
                None => self.lose(OTHERS),
            },
            "SOLID" | "TRACE" => {
                let corners: Vec<Point> = [10, 11, 13, 12].into_iter().filter_map(|code| entity.point(code)).collect();
                let path = closed(&corners);
                self.fill(&layer, placed(&path, flat(30)), Paint::Color(line.color, 1.0));
            }
            "3DFACE" => {
                let hidden = entity.whole(70);
                let corners: Vec<Point> = [10, 11, 12, 13].into_iter().filter_map(|code| entity.point(code)).collect();
                for side in 0..corners.len() {
                    let (from, to) = (corners[side], corners[(side + 1) % corners.len()]);
                    if hidden >> side & 1 == 0 && from != to {
                        path.extend([Segment::Move(from), Segment::Line(to)]);
                    }
                }
                self.stroke(&layer, placed(&path, around.place), line);
            }
            "POINT" => {
                let Some(point) = entity.point(10) else { return };
                let Width::Millimetres(wide) = line.width else { return };
                let path = [Segment::Move(point), Segment::Line(point)];
                self.stroke(
                    &layer,
                    placed(&path, around.place),
                    Line { width: Width::Millimetres(wide * 2.0), dashes: Vec::new(), ..line },
                );
            }
            "TEXT" | "ATTRIB" => self.words(entity, &layer, flat(30), line.color),
            "MTEXT" => self.many_words(entity, &layer, flat(30), line.color),
            "INSERT" => {
                self.block(entity, &layer, &line, around);
                for part in parts.iter().filter(|part| part.whole(70) & 1 == 0) {
                    self.one(*part, &[], around);
                }
            }
            "MLINE" => self.side_by_side(entity, &layer, around.place, &line),
            "DIMENSION" | "ARC_DIMENSION" | "LARGE_RADIAL_DIMENSION" | "ACAD_TABLE" => {
                let is_there = entity.text(2).is_some_and(|name| self.file.blocks.contains_key(&name.trim().to_lowercase()));
                if is_there { self.block(entity, &layer, &line, around) } else { self.lose(OTHERS) }
            }
            "LEADER" => {
                let all = entity.points(10);
                self.stroke(&layer, placed(&open(&all), around.place), line.clone());
                if entity.or(71, 1.0) != 0.0 {
                    self.arrow(&layer, &all, around.place, line.color);
                }
            }
            "MULTILEADER" | "MLEADER" => self.note(entity, &layer, &line, around),
            "3DSOLID" | "BODY" | "REGION" | "SURFACE" | "MESH" | "EXTRUDEDSURFACE" | "LOFTEDSURFACE" | "REVOLVEDSURFACE"
            | "SWEPTSURFACE" | "PLANESURFACE" => self.lose(BODIES),
            "IMAGE" | "OLE2FRAME" | "OLEFRAME" | "PDFUNDERLAY" | "DWFUNDERLAY" | "DGNUNDERLAY" => self.lose(PICTURES),
            "RAY" | "XLINE" => {
                let (Some(from), Some(way)) = (entity.point(10), entity.point(11)) else { return };
                let to = around.place.apply(from.x + way.x, from.y + way.y);
                let from = around.place.apply(from.x, from.y);
                let way = Point { x: to.x - from.x, y: to.y - from.y };
                self.endless.push(Endless { layer, line, from, way, is_both: entity.kind == "XLINE" });
            }
            // They say nothing for the eye.
            "VIEWPORT" | "ATTDEF" | "SEQEND" | "VERTEX" | "WIPEOUT" | "LIGHT" | "SUN" | "ENDTAB" => {}
            _ => self.lose(OTHERS),
        }
    }

    fn put(&mut self, layer: &Layer, what: What) {
        let layer = self.place_of(layer);
        self.items.push(Item { layer, what });
    }

    fn stroke(&mut self, layer: &Layer, path: Vec<Segment>, line: Line) {
        if path.len() > 1 {
            self.put(layer, What::Shape { path, fill: None, line: Some(line) });
        }
    }

    fn fill(&mut self, layer: &Layer, path: Vec<Segment>, paint: Paint) {
        if path.len() > 2 {
            self.put(layer, What::Shape { path, fill: Some(paint), line: None });
        }
    }

    /// A line through points, which may be bent and have a width between each two.
    fn row(&mut self, layer: &Layer, steps: &[Step], is_closed: bool, place: Matrix, line: Line) {
        let Some(first) = steps.first() else { return };
        let count = if is_closed { steps.len() } else { steps.len() - 1 };
        let is_even = steps[..count].iter().all(|step| step.wide == [first.wide[0]; 2]);
        if is_even {
            let mut path = vec![Segment::Move(first.at)];
            for (at, step) in steps[..count].iter().enumerate() {
                bent(step.at, steps[(at + 1) % steps.len()].at, step.bulge, &mut path);
            }
            path.extend(is_closed.then_some(Segment::Close));
            let wide = first.wide[0] * place.scale();
            let line = if wide > 0.0 { Line { width: Width::Own(wide), ..line } } else { line };
            self.stroke(layer, placed(&path, place), line);
            return;
        }
        for (at, step) in steps[..count].iter().enumerate() {
            let to = steps[(at + 1) % steps.len()].at;
            let [start, end] = step.wide;
            if start == end || step.bulge != 0.0 {
                let mut path = vec![Segment::Move(step.at)];
                bent(step.at, to, step.bulge, &mut path);
                let wide = (start + end) / 2.0 * place.scale();
                let line = if wide > 0.0 { Line { width: Width::Own(wide), ..line.clone() } } else { line.clone() };
                self.stroke(layer, placed(&path, place), line);
                continue;
            }
            let (x, y) = (to.x - step.at.x, to.y - step.at.y);
            let length = x.hypot(y);
            if length > 0.0 {
                let aside = |of: Point, wide: f64| Point { x: of.x - y / length * wide / 2.0, y: of.y + x / length * wide / 2.0 };
                let corners = [aside(step.at, start), aside(to, end), aside(to, -end), aside(step.at, -start)];
                self.fill(layer, placed(&closed(&corners), place), Paint::Color(line.color, 1.0));
            }
        }
    }

    /// A line, or a net of faces, whose points are objects of their own.
    fn old_row(&mut self, entity: Entity, parts: &[Entity], layer: &Layer, place: Matrix, line: Line) {
        const NET: i64 = 16;
        const FACES: i64 = 64;
        const FRAME: i64 = 16;
        let marks = entity.whole(70);
        let vertices = parts.iter().filter(|part| part.kind == "VERTEX");
        if marks & (NET | FACES) == 0 {
            let wide = [entity.or(40, 0.0), entity.or(41, 0.0)];
            let steps: Vec<Step> = vertices
                .filter(|vertex| vertex.whole(70) & FRAME == 0)
                .filter_map(|vertex| {
                    let wide = [vertex.or(40, wide[0]), vertex.or(41, wide[1])];
                    Some(Step { at: vertex.point(10)?, bulge: vertex.or(42, 0.0), wide })
                })
                .collect();
            self.row(layer, &steps, marks & 1 != 0, place, line);
            return;
        }
        let mut path = Vec::new();
        let mut join = |from: Option<&Point>, to: Option<&Point>| {
            if let (Some(from), Some(to)) = (from, to) {
                path.extend([Segment::Move(*from), Segment::Line(*to)]);
            }
        };
        if marks & FACES != 0 {
            let (points, faces): (Vec<&Entity>, Vec<&Entity>) = vertices.partition(|vertex| vertex.whole(70) & 64 != 0);
            let points: Vec<Point> = points.iter().filter_map(|vertex| vertex.point(10)).collect();
            for face in faces {
                let corners: Vec<i64> =
                    [71, 72, 73, 74].map(|code| face.whole(code)).into_iter().filter(|corner| *corner != 0).collect();
                for (at, corner) in corners.iter().enumerate() {
                    let find = |corner: i64| points.get((corner.unsigned_abs() as usize).wrapping_sub(1));
                    // One below zero begins a side that is not shown.
                    if *corner > 0 {
                        join(find(*corner), find(corners[(at + 1) % corners.len()]));
                    }
                }
            }
        } else {
            let points: Vec<Point> = vertices.filter_map(|vertex| vertex.point(10)).collect();
            let (rows, columns) = (entity.whole(71).max(0) as usize, entity.whole(72).max(0) as usize);
            for at in 0..points.len().min(rows.saturating_mul(columns)) {
                let (row, column) = (at / columns, at % columns);
                if column + 1 < columns {
                    join(points.get(at), points.get(at + 1));
                }
                if row + 1 < rows {
                    join(points.get(at), points.get(at + columns));
                }
            }
        }
        self.stroke(layer, placed(&path, place), line);
    }

    /// Lines beside each other, whose corners lie on the same slant.
    fn side_by_side(&mut self, entity: Entity, layer: &Layer, place: Matrix, line: &Line) {
        const CLOSED: i64 = 2;
        /// A corner, the way of its slant, and how far each line lies along it.
        type Corner = (Point, Point, Vec<f64>);
        let mut corners: Vec<Corner> = Vec::new();
        // The first number after each count is the place of a line; the others say where it is broken.
        let mut is_first = false;
        for tag in entity.tags {
            let Some(number) = tag.number() else { continue };
            if tag.code == 11 {
                corners.push((Point { x: number, y: 0.0 }, Point { x: 0.0, y: 0.0 }, Vec::new()));
            }
            let Some((at, slant, far)) = corners.last_mut() else { continue };
            match tag.code {
                21 => at.y = number,
                13 => slant.x = number,
                23 => slant.y = number,
                74 => is_first = true,
                41 if is_first => {
                    far.push(number);
                    is_first = false;
                }
                _ => {}
            }
        }
        let count = corners.iter().map(|(.., far)| far.len()).min().unwrap_or(0);
        for one in 0..count {
            let points =
                corners.iter().map(|(at, slant, far)| Point { x: at.x + slant.x * far[one], y: at.y + slant.y * far[one] });
            let points: Vec<Point> = points.collect();
            let path = if entity.whole(71) & CLOSED != 0 { closed(&points) } else { open(&points) };
            self.stroke(layer, placed(&path, place), line.clone());
        }
    }

    /// Draws the lines without an end as far as the rest of the drawing goes.
    fn end_the_endless(&mut self) {
        /// How far they go when there is nothing else, in the numbers of the drawing.
        const ALONE: f64 = 50.0;
        let all = std::mem::take(&mut self.endless);
        let begins = all.iter().filter(|one| !one.is_both).map(|one| one.from);
        let others = self.items.iter().filter_map(|item| item.what.bounds());
        let Some(area) =
            others.chain(Bounds::around(begins)).reduce(Bounds::with).or_else(|| Bounds::around(all.iter().map(|one| one.from)))
        else {
            return;
        };
        let is_point = area.right - area.left <= 0.0 && area.top - area.bottom <= 0.0;
        let area = if self.items.is_empty() || is_point { area.grown(ALONE) } else { area };
        for Endless { layer, line, from, way, is_both } in all {
            let (mut begin, mut end) = (if is_both { f64::NEG_INFINITY } else { 0.0 }, f64::INFINITY);
            for (at, step, least, most) in [(from.x, way.x, area.left, area.right), (from.y, way.y, area.bottom, area.top)] {
                if step.abs() > 1e-12 {
                    let (one, other) = ((least - at) / step, (most - at) / step);
                    (begin, end) = (begin.max(one.min(other)), end.min(one.max(other)));
                } else if at < least || at > most {
                    end = f64::NEG_INFINITY;
                }
            }
            if begin < end && begin.is_finite() && end.is_finite() {
                let at = |far: f64| Point { x: from.x + way.x * far, y: from.y + way.y * far };
                self.stroke(&layer, vec![Segment::Move(at(begin)), Segment::Line(at(end))], line);
            }
            self.lose(ENDLESS);
        }
    }

    fn hatch(&mut self, layer: &Layer, hatch: Hatch, is_whole: bool, place: Matrix, line: Line) {
        /// How much of the ground very fine lines hide.
        const EVEN: f64 = 0.4;
        let edge = placed(&hatch.edge, place);
        if !is_whole {
            self.lose(FINE);
        }
        match hatch.fill {
            HatchFill::Whole => self.fill(layer, edge, Paint::Color(line.color, if is_whole { 1.0 } else { EVEN })),
            HatchFill::Blend(colours, angle) => self.fill(layer, edge, Paint::Blend(colours, angle)),
            HatchFill::Lines(families) => {
                let scale = place.scale();
                let families = families.into_iter().filter(|family| !family.path.is_empty()).map(|family| {
                    let dashes = family.dashes.iter().map(|length| length * scale).collect();
                    (placed(&family.path, place), Line { dashes, ..line.clone() })
                });
                let families: Vec<_> = families.collect();
                if !families.is_empty() {
                    self.put(layer, What::Lines { edge, families });
                }
            }
        }
    }

    fn block(&mut self, entity: Entity<'a>, layer: &Layer, line: &Line, around: &Around) {
        const DEEPEST: usize = 24;
        const MOST_COPIES: i64 = 10_000;
        let file = self.file;
        let Some(block) = entity.text(2).and_then(|name| file.blocks.get(&name.trim().to_lowercase())) else { return };
        if around.depth >= DEEPEST {
            self.lose(TOO_MUCH);
            return;
        }
        let is_measure = entity.kind.ends_with("DIMENSION");
        let mut inner = Around {
            place: around.place,
            layer: Some(layer.clone()),
            color: line.color,
            weight: match line.width {
                Width::Millimetres(wide) => (wide * 100.0).round() as i64,
                Width::Own(_) => -3,
            },
            lines: entity.text(6).map_or_else(|| layer.lines.clone(), |name| name.trim().to_lowercase()),
            depth: around.depth + 1,
        };
        if is_measure {
            self.all(&block.entities, &inner);
            return;
        }
        let is_table = entity.kind == "ACAD_TABLE";
        let at = entity.point(10).unwrap_or(Point { x: 0.0, y: 0.0 });
        let scale = |code: i32| if is_table { 1.0 } else { entity.number(code).filter(|scale| *scale != 0.0).unwrap_or(1.0) };
        let angle = match entity.point(11).filter(|_| is_table) {
            Some(way) => way.y.atan2(way.x),
            None => entity.or(50, 0.0).to_radians(),
        };
        let (sin, cos) = angle.sin_cos();
        let turn = Matrix([cos, sin, -sin, cos, at.x, at.y]);
        let count = |code: i32| if is_table { 1 } else { entity.whole(code).clamp(1, MOST_COPIES) };
        let (columns, rows) = (count(70), count(71));
        let own =
            Matrix([1.0, 0.0, 0.0, 1.0, -block.start.x, -block.start.y]).then(Matrix([scale(41), 0.0, 0.0, scale(42), 0.0, 0.0]));
        let whole = from_above(entity, entity.or(30, 0.0)).then(around.place);
        for copy in 0..columns.saturating_mul(rows).min(MOST_COPIES) {
            let (column, row) = ((copy % columns) as f64, (copy / columns) as f64);
            let aside = Matrix([1.0, 0.0, 0.0, 1.0, column * entity.or(44, 0.0), row * entity.or(45, 0.0)]);
            inner.place = own.then(aside).then(turn).then(whole);
            self.all(&block.entities, &inner);
        }
    }

    fn style(&mut self, entity: Entity) -> Style {
        let name = entity.text(7).unwrap_or("standard").trim().to_lowercase();
        let style = self.file.styles.get(&name).cloned().unwrap_or_default();
        if style.is_own {
            self.lose(OWN_LETTERS);
        }
        style
    }

    fn words(&mut self, entity: Entity, layer: &Layer, place: Matrix, color: Color) {
        let (Some(first), Some(height)) = (entity.point(10), entity.number(40).filter(|height| *height > 0.0)) else { return };
        let mut look = Letters::of(&self.style(entity), height);
        look.wide = entity.number(41).filter(|wide| *wide > 0.0).unwrap_or(look.wide);
        let runs = text::line(entity.text(1).unwrap_or_default(), &look);
        if runs.is_empty() {
            return;
        }
        let (side, up) = (entity.whole(72), entity.whole(if entity.kind == "ATTRIB" { 74 } else { 73 }));
        let second = entity.point(11);
        let mut angle = entity.or(50, 0.0).to_radians();
        let mut at = first;
        let mut room = None;
        let mut size = 1.0;
        let mut anchor = Anchor::Start;
        match (side, second) {
            (3 | 5, Some(end)) => {
                let (x, y) = (end.x - first.x, end.y - first.y);
                let length = x.hypot(y);
                if length > 0.0 {
                    angle = y.atan2(x);
                    let own: f64 = runs.iter().map(width).sum();
                    if side == 3 && own > 0.0 {
                        size = length / own;
                    }
                    room = Some(length);
                }
            }
            (_, Some(second)) if side != 0 || up != 0 => {
                at = second;
                anchor = match side {
                    1 | 4 => Anchor::Middle,
                    2 => Anchor::End,
                    _ => Anchor::Start,
                };
            }
            _ => {}
        }
        let rise = match (side, up) {
            (3 | 5, _) => 0.0,
            (4, _) | (_, 2) => -height / 2.0,
            (_, 1) => height * 0.3,
            (_, 3) => -height,
            _ => 0.0,
        };
        let marks = entity.whole(71);
        let (across, down) = (if marks & 2 != 0 { -size } else { size }, if marks & 4 != 0 { -size } else { size });
        let lean = entity.or(51, 0.0).to_radians().tan();
        let (sin, cos) = angle.sin_cos();
        let own = Matrix([1.0, 0.0, 0.0, 1.0, 0.0, rise])
            .then(Matrix([across, 0.0, lean * down, down, 0.0, 0.0]))
            .then(Matrix([cos, sin, -sin, cos, at.x, at.y]));
        let room = room.map(|room| room / size);
        self.put(layer, What::Words { place: own.then(place), anchor, runs, color, room });
    }

    fn many_words(&mut self, entity: Entity, layer: &Layer, place: Matrix, color: Color) {
        let Some(at) = entity.point(10) else { return };
        let height = entity.number(40).filter(|height| *height > 0.0).unwrap_or(1.0);
        let look = Letters::of(&self.style(entity), height);
        let text: String = entity.tags.iter().filter(|tag| matches!(tag.code, 1 | 3)).map(|tag| &*tag.value).collect();
        let angle = match entity.point(11) {
            Some(way) if way.x != 0.0 || way.y != 0.0 => way.y.atan2(way.x),
            _ => entity.or(50, 0.0).to_radians(),
        };
        let lines = text::broken(text::lines(&text, &look), entity.or(41, 0.0));
        let step = LINE_STEP * entity.number(44).filter(|step| *step > 0.0).unwrap_or(1.0);
        self.paragraph(layer, lines, (at, angle, entity.whole(71)), (height, step), place, color);
    }

    /// Lines of text. `corner` counts the nine places of a box in rows from the top left; it is what lies at the point.
    fn paragraph(
        &mut self,
        layer: &Layer,
        lines: Vec<Vec<Run>>,
        (at, angle, corner): (Point, f64, i64),
        (height, step): (f64, f64),
        place: Matrix,
        color: Color,
    ) {
        let high = |line: &Vec<Run>| line.iter().map(|run| run.look.height).fold(0.0, f64::max);
        let highs: Vec<f64> = lines.iter().map(|line| Some(high(line)).filter(|high| *high > 0.0).unwrap_or(height)).collect();
        let whole = highs.first().copied().unwrap_or(0.0) + highs.iter().skip(1).map(|high| high * step).sum::<f64>();
        let corner = corner.clamp(1, 9) - 1;
        let mut down = match corner / 3 {
            0 => 0.0,
            1 => -whole / 2.0,
            _ => -whole,
        };
        let anchor = [Anchor::Start, Anchor::Middle, Anchor::End][(corner % 3) as usize];
        let (sin, cos) = angle.sin_cos();
        let turn = Matrix([cos, sin, -sin, cos, at.x, at.y]).then(place);
        for (number, (runs, high)) in lines.into_iter().zip(highs).enumerate() {
            down += if number == 0 { high } else { high * step };
            if runs.iter().any(|run| !run.text.trim().is_empty()) {
                let place = Matrix([1.0, 0.0, 0.0, 1.0, 0.0, -down]).then(turn);
                self.put(layer, What::Words { place, anchor, runs, color, room: None });
            }
        }
    }

    /// A text with lines that lead to what it is about.
    fn note(&mut self, entity: Entity, layer: &Layer, line: &Line, around: &Around) {
        let mut text = None;
        let mut at = None;
        let mut height = 1.0;
        let mut start = None;
        for (number, tag) in entity.tags.iter().enumerate() {
            match (tag.code, tag.value.trim()) {
                (41, _) if text.is_none() && start.is_none() => height = tag.number().unwrap_or(1.0),
                (304, "LEADER_LINE{") => start = Some(number),
                (304, _) if text.is_none() => text = Some(&*tag.value),
                (12, _) if at.is_none() => {
                    at = points(&entity.tags[number..(number + 2).min(entity.tags.len())], 12).first().copied()
                }
                (305, "}") => {
                    if let Some(from) = start.take() {
                        let all = points(&entity.tags[from..number], 10);
                        self.stroke(layer, placed(&open(&all), around.place), line.clone());
                        self.arrow(layer, &all, around.place, line.color);
                    }
                }
                _ => {}
            }
        }
        if let (Some(text), Some(at)) = (text, at) {
            let look = Letters::of(&self.style(entity), height);
            self.paragraph(layer, text::lines(text, &look), (at, 0.0, 1), (height, LINE_STEP), around.place, line.color);
        }
    }

    /// The head of an arrow at the first point.
    fn arrow(&mut self, layer: &Layer, all: &[Point], place: Matrix, color: Color) {
        let size = self.file.number("$DIMASZ").unwrap_or(2.5)
            * self.file.number("$DIMSCALE").filter(|scale| *scale > 0.0).unwrap_or(1.0);
        let [tip, next, ..] = all else { return };
        let (x, y) = (next.x - tip.x, next.y - tip.y);
        let length = x.hypot(y);
        if length > size {
            let (x, y) = (x / length * size, y / length * size);
            let back = Point { x: tip.x + x, y: tip.y + y };
            let corners =
                [*tip, Point { x: back.x - y / 6.0, y: back.y + x / 6.0 }, Point { x: back.x + y / 6.0, y: back.y - x / 6.0 }];
            self.fill(layer, placed(&closed(&corners), place), Paint::Color(color, 1.0));
        }
    }

    /// All of it as an SVG.
    fn told(mut self) -> Result<(String, Vec<String>)> {
        /// The largest side of a page in millimetres, and of a page of paper that is larger than that.
        const LARGEST: f64 = 5000.0;
        const PAPER: f64 = 1189.0;
        const SCALES: [f64; 16] =
            [1.0, 2.0, 5.0, 10.0, 20.0, 25.0, 50.0, 100.0, 200.0, 250.0, 500.0, 1000.0, 2000.0, 5000.0, 10_000.0, 50_000.0];
        self.end_the_endless();
        let around = |hidden: bool| {
            let seen = self.items.iter().filter(|item| hidden || !self.layers[item.layer].is_hidden);
            seen.filter_map(|item| item.what.bounds()).reduce(Bounds::with)
        };
        let Some(area) = around(false).or_else(|| around(true)) else { return Err(Error::Lacks("drawing")) };
        let unit = self.unit();
        let (wide, high) = ((area.right - area.left) * unit, (area.top - area.bottom) * unit);
        let longest = wide.max(high);
        let less = if longest <= LARGEST {
            1.0
        } else {
            let steps = SCALES.into_iter().find(|scale| longest / scale <= PAPER);
            steps.unwrap_or_else(|| (longest / PAPER).ceil())
        };
        if less > 1.0 {
            self.losses.push(format!("drawn at a scale of 1:{less}, as no page is so large"));
        }
        let scale = unit / less;
        let widest = self.items.iter().filter_map(|item| item.what.widest(scale)).fold(0.0, f64::max);
        let edge = widest / 2.0;
        let place = Matrix([scale, 0.0, 0.0, -scale, edge - area.left * scale, edge + area.top * scale]);
        let (wide, high) = (short(wide / less + widest), short(high / less + widest));
        let mut defs = String::new();
        let mut parts = vec![String::new(); self.layers.len()];
        for item in &self.items {
            item.what.write(place, scale, &mut parts[item.layer], &mut defs);
        }
        // Areas lie under lines, whatever the order of the layers.
        let has_areas = |layer: usize| {
            let own = self.items.iter().filter(|item| item.layer == layer);
            own.into_iter().any(|item| matches!(&item.what, What::Shape { fill: Some(_), .. } | What::Lines { .. }))
        };
        let mut order: Vec<usize> = (0..self.layers.len()).collect();
        order.sort_by_cached_key(|layer| !has_areas(*layer));
        let mut out = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:inkscape=\"http://www.inkscape.org/namespaces/inkscape\" \
             xmlns:sodipodi=\"http://sodipodi.sourceforge.net/DTD/sodipodi-0.dtd\" width=\"{wide}mm\" height=\"{high}mm\" \
             viewBox=\"0 0 {wide} {high}\" fill=\"none\">\n"
        );
        if !defs.is_empty() {
            _ = writeln!(out, "<defs>\n{defs}</defs>");
        }
        for at in order {
            let layer = &self.layers[at];
            let hidden = if layer.is_hidden { " style=\"display:none\"" } else { "" };
            let locked = if layer.is_locked { " sodipodi:insensitive=\"true\"" } else { "" };
            let name = quoted(&layer.name);
            _ = writeln!(out, "<g inkscape:groupmode=\"layer\" inkscape:label=\"{name}\"{hidden}{locked}>\n{}</g>", parts[at]);
        }
        out += "</svg>\n";
        Ok((out, self.losses))
    }

    /// How many millimetres one is.
    fn unit(&mut self) -> f64 {
        match self.file.number("$INSUNITS").unwrap_or(0.0) as i64 {
            1 => MILLIMETRES_AN_INCH,
            2 | 21 => MILLIMETRES_AN_INCH * 12.0,
            3 => 1_609_344.0,
            4 => 1.0,
            5 => 10.0,
            6 => 1000.0,
            7 => 1e6,
            8 => MILLIMETRES_AN_INCH / 1e6,
            9 => MILLIMETRES_AN_INCH / 1000.0,
            10 => MILLIMETRES_AN_INCH * 36.0,
            12 => 1e-6,
            13 => 1e-3,
            14 => 100.0,
            15 => 1e4,
            16 => 1e5,
            _ => {
                let is_in_inches = self.file.number("$MEASUREMENT") == Some(0.0);
                self.lose(if is_in_inches { IN_INCHES } else { IN_MILLIMETRES });
                if is_in_inches { MILLIMETRES_AN_INCH } else { 1.0 }
            }
        }
    }
}

struct Step {
    at: Point,
    bulge: f64,
    /// At its beginning and at its end.
    wide: [f64; 2],
}

fn steps(entity: Entity) -> Vec<Step> {
    let even = entity.or(43, 0.0);
    let mut steps: Vec<Step> = Vec::new();
    for tag in entity.tags {
        let Some(number) = tag.number() else { continue };
        if tag.code == 10 {
            steps.push(Step { at: Point { x: number, y: 0.0 }, bulge: 0.0, wide: [even; 2] });
        }
        let Some(step) = steps.last_mut() else { continue };
        match tag.code {
            20 => step.at.y = number,
            40 => step.wide[0] = number,
            41 => step.wide[1] = number,
            42 => step.bulge = number,
            _ => {}
        }
    }
    steps
}

/// From the plane that a flat object lies in to the ground, seen from above.
fn from_above(entity: Entity, high: f64) -> Matrix {
    let way = [entity.or(210, 0.0), entity.or(220, 0.0), entity.or(230, 1.0)];
    let length = way.iter().map(|part| part * part).sum::<f64>().sqrt();
    if length < 1e-9 || way[0] == 0.0 && way[1] == 0.0 && way[2] > 0.0 {
        return Matrix::IDENTITY;
    }
    let up = way.map(|part| part / length);
    let cross = |one: [f64; 3], other: [f64; 3]| {
        let made =
            [one[1] * other[2] - one[2] * other[1], one[2] * other[0] - one[0] * other[2], one[0] * other[1] - one[1] * other[0]];
        let length = made.iter().map(|part| part * part).sum::<f64>().sqrt().max(1e-12);
        made.map(|part| part / length)
    };
    // As the makers of the format set it down.
    const NEAR: f64 = 1.0 / 64.0;
    let across = cross(if up[0].abs() < NEAR && up[1].abs() < NEAR { [0.0, 1.0, 0.0] } else { [0.0, 0.0, 1.0] }, up);
    let along = cross(up, across);
    Matrix([across[0], across[1], along[0], along[1], up[0] * high, up[1] * high])
}

fn open(points: &[Point]) -> Vec<Segment> {
    points.iter().enumerate().map(|(at, point)| if at == 0 { Segment::Move(*point) } else { Segment::Line(*point) }).collect()
}

fn closed(points: &[Point]) -> Vec<Segment> {
    open(points).into_iter().chain([Segment::Close]).collect()
}

fn short(value: f64) -> f64 {
    let value = (value * 1e4).round() / 1e4;
    if value == 0.0 { 0.0 } else { value }
}

fn hex(color: Color) -> String {
    let parts = match color {
        Color::Rgb(parts) => parts,
        Color::Gray(light) => [light; 3],
        Color::Cmyk([.., black]) => [1.0 - black; 3],
    };
    let [red, green, blue] = parts.map(|part| (part.clamp(0.0, 1.0) * 255.0).round() as u8);
    format!("#{red:02x}{green:02x}{blue:02x}")
}

impl Line {
    fn wide(&self, scale: f64) -> f64 {
        match self.width {
            Width::Millimetres(wide) => wide,
            Width::Own(wide) => wide * scale,
        }
    }

    fn look(&self, scale: f64) -> String {
        let mut look =
            format!(" stroke=\"{}\" stroke-width=\"{}\" stroke-linejoin=\"round\"", hex(self.color), short(self.wide(scale)));
        // A line that somebody gave a width ends where it ends; a thin one is drawn as with a pen.
        if matches!(self.width, Width::Millimetres(_)) && self.dashes.is_empty() {
            look += " stroke-linecap=\"round\"";
        }
        let dashes: Vec<f64> = self.dashes.iter().map(|length| short(length * scale)).collect();
        if dashes.iter().any(|length| *length > 0.0) {
            let dashes: Vec<String> = dashes.iter().map(f64::to_string).collect();
            _ = write!(look, " stroke-dasharray=\"{}\"", dashes.join(" "));
        }
        look
    }
}

impl What {
    fn bounds(&self) -> Option<Bounds> {
        match self {
            Self::Shape { path, .. } => Bounds::of_path(path),
            Self::Lines { edge, .. } => Bounds::of_path(edge),
            Self::Words { place, anchor, runs, room, .. } => {
                let wide = room.unwrap_or_else(|| runs.iter().map(width).sum());
                let high = runs.iter().map(|run| run.look.height).fold(0.0, f64::max);
                let left = match anchor {
                    Anchor::Start => 0.0,
                    Anchor::Middle => -wide / 2.0,
                    Anchor::End => -wide,
                };
                let corners = [(left, -0.4 * high), (left + wide, -0.4 * high), (left + wide, 1.3 * high), (left, 1.3 * high)];
                Bounds::around(corners.map(|(x, y)| place.apply(x, y)))
            }
        }
    }

    fn widest(&self, scale: f64) -> Option<f64> {
        match self {
            Self::Shape { line, .. } => line.as_ref().map(|line| line.wide(scale)),
            _ => None,
        }
    }

    fn write(&self, place: Matrix, scale: f64, out: &mut String, defs: &mut String) {
        /// Numbers of a size that every program can work with, however large or small the drawing is.
        const SIZE: f64 = 100.0;
        match self {
            Self::Shape { path, fill, line } => {
                let fill = match fill {
                    None => String::new(),
                    Some(Paint::Color(color, solid)) => {
                        let thin = if *solid < 1.0 { format!(" fill-opacity=\"{solid}\"") } else { String::new() };
                        format!(" fill=\"{}\" fill-rule=\"evenodd\"{thin}", hex(*color))
                    }
                    Some(Paint::Blend(colours, angle)) => {
                        let id = format!("blend{}", defs.len());
                        let [first, last] = colours.map(|told| format!("#{:06x}", told & 0x00FF_FFFF));
                        let (sin, cos) = angle.sin_cos();
                        let [x1, y1, x2, y2] = [0.5 - cos / 2.0, 0.5 + sin / 2.0, 0.5 + cos / 2.0, 0.5 - sin / 2.0].map(short);
                        _ = writeln!(
                            defs,
                            "<linearGradient id=\"{id}\" x1=\"{x1}\" y1=\"{y1}\" x2=\"{x2}\" y2=\"{y2}\"><stop stop-color=\"{first}\"/>\
                             <stop offset=\"1\" stop-color=\"{last}\"/></linearGradient>"
                        );
                        format!(" fill=\"url(#{id})\" fill-rule=\"evenodd\"")
                    }
                };
                let line = line.as_ref().map(|line| line.look(scale)).unwrap_or_default();
                _ = writeln!(out, "<path d=\"{}\"{fill}{line}/>", words(&placed(path, place)));
            }
            Self::Lines { edge, families } => {
                let id = format!("area{}", defs.len());
                _ = writeln!(
                    defs,
                    "<clipPath id=\"{id}\"><path clip-rule=\"evenodd\" d=\"{}\"/></clipPath>",
                    words(&placed(edge, place))
                );
                _ = writeln!(out, "<g clip-path=\"url(#{id})\">");
                for (path, line) in families {
                    _ = writeln!(out, "<path d=\"{}\"{}/>", words(&placed(path, place)), line.look(scale));
                }
                *out += "</g>\n";
            }
            Self::Words { place: own, anchor, runs, color, room } => {
                let Some(first) = runs.first() else { return };
                let base = first.look.height / CAPITAL / SIZE;
                let whole = Matrix([base * first.look.wide, 0.0, 0.0, -base, 0.0, 0.0]).then(*own).then(place);
                let turn = whole.0.map(|part| (part * 1e7).round() / 1e7 + 0.0).map(|part| part.to_string()).join(" ");
                let anchor = match anchor {
                    Anchor::Start => "",
                    Anchor::Middle => " text-anchor=\"middle\"",
                    Anchor::End => " text-anchor=\"end\"",
                };
                let room = room.map(|room| {
                    let room = short(room / base / first.look.wide);
                    format!(" textLength=\"{room}\" lengthAdjust=\"spacingAndGlyphs\"")
                });
                _ = write!(out, "<text transform=\"matrix({turn})\"{anchor}{} xml:space=\"preserve\">", room.unwrap_or_default());
                for Run { text, look } in runs {
                    let bold = if look.is_bold { " font-weight=\"bold\"" } else { "" };
                    let slant = if look.is_slanted { " font-style=\"italic\"" } else { "" };
                    let under = if look.is_underlined { " text-decoration=\"underline\"" } else { "" };
                    _ = write!(
                        out,
                        "<tspan font-family=\"{}\" font-size=\"{}\" fill=\"{}\"{bold}{slant}{under}>{}</tspan>",
                        quoted(&look.family),
                        short(SIZE * look.height / first.look.height),
                        hex(look.color.unwrap_or(*color)),
                        escaped(text)
                    );
                }
                *out += "</text>\n";
            }
        }
    }
}

fn words(path: &[Segment]) -> String {
    let mut out = String::new();
    let mut put = |sign: char, points: &[&Point]| {
        out.push(sign);
        for (at, point) in points.iter().enumerate() {
            let gap = if at > 0 { " " } else { "" };
            _ = write!(out, "{gap}{} {}", short(point.x), short(point.y));
        }
    };
    for segment in path {
        match segment {
            Segment::Move(point) => put('M', &[point]),
            Segment::Line(point) => put('L', &[point]),
            Segment::Curve(first, second, point) => put('C', &[first, second, point]),
            Segment::Close => put('Z', &[]),
        }
    }
    out
}
