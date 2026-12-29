//! Smooth shadings. Linear ones and rings around one middle stay gradients; the rest become pictures.

use std::rc::Rc;

use crate::error::{Result, damaged};
use crate::matrix::{Bounds, Matrix};
use crate::pdf::color::Space;
use crate::pdf::file::File;
use crate::pdf::function::Function;
use crate::pdf::image;
use crate::pdf::limits::Limits;
use crate::pdf::mesh::{Mesh, Packing};
use crate::pdf::object::{Dict, Object};
use crate::raster::pixels_of;
use crate::vector::{Color, Gradient, GradientKind, Image, Point, Segment, Stop};

pub struct Shading {
    kind: Kind,
    space: Rc<Space>,
    /// Without one the first value is the colour itself.
    function: Option<Function>,
    /// To the page.
    matrix: Matrix,
    /// Left, bottom, right and top of what is painted, in its own units.
    sides: Option<[f64; 4]>,
    /// What a pattern shows where the shading paints nothing.
    pub background: Option<Color>,
}

enum Kind {
    Linear {
        ends: [f64; 4],
        run: Run,
    },
    /// Between two circles: x, y and radius of each.
    Round {
        circles: [f64; 6],
        run: Run,
    },
    /// A colour for every place in a box, which the matrix puts in the shading's own space.
    Places {
        area: [f64; 4],
        matrix: Matrix,
    },
    Mesh(Mesh),
}

/// The function's input along a gradient, and whether its ends go on.
#[derive(Clone, Copy)]
struct Run {
    from: f64,
    to: f64,
    goes_on: [bool; 2],
    /// The first part of the way, which has the first colour alone.
    plain: f64,
}

impl Run {
    fn input(&self, at: f64) -> f64 {
        self.from + ((at - self.plain) / (1.0 - self.plain)).max(0.0) * (self.to - self.from)
    }
}

/// A shading as CorelDRAW has gradients. The three places are in the shading's own units; the one across is as far from the
/// start as the end is, at a right angle.
struct Course {
    kind: GradientKind,
    start: (f64, f64),
    end: (f64, f64),
    across: (f64, f64),
    focus: Option<(f64, f64)>,
    run: Run,
}

impl Shading {
    pub fn read(file: &File, object: &Object, resources: &Dict, matrix: Matrix) -> Result<Self> {
        let dict = file.dict(Some(object));
        let numbers = |key: &str| dict.get(key).map(|value| file.numbers(value)).unwrap_or_default();
        let space = Space::read(file, dict.get("ColorSpace").unwrap_or(&Object::Null), resources)?;
        let run = || {
            let domain = <[f64; 2]>::try_from(numbers("Domain")).unwrap_or([0.0, 1.0]);
            let goes_on = file.entry(&dict, "Extend");
            let goes_on = |index: usize| goes_on.array().and_then(|ends| ends.get(index)) == Some(&Object::Bool(true));
            Run { from: domain[0], to: domain[1], goes_on: [goes_on(0), goes_on(1)], plain: 0.0 }
        };
        let kind = match file.entry(&dict, "ShadingType").number().unwrap_or(0.0) as i32 {
            1 => Kind::Places {
                area: numbers("Domain").try_into().unwrap_or([0.0, 1.0, 0.0, 1.0]),
                matrix: numbers("Matrix").try_into().map_or(Matrix::IDENTITY, Matrix),
            },
            2 => match numbers("Coords").try_into() {
                Ok(ends) => Kind::Linear { ends, run: run() },
                Err(_) => return damaged("a gradient without its two ends"),
            },
            3 => match numbers("Coords").try_into() {
                Ok(circles) => Kind::Round { circles, run: run() },
                Err(_) => return damaged("a gradient without its two circles"),
            },
            kind @ 4..=7 => {
                let Object::Stream(mesh) = file.resolve(object) else { return damaged("a gradient mesh without data") };
                let whole = |key: &str| file.entry(&dict, key).number().unwrap_or(0.0) as u32;
                let has_function = dict.contains_key("Function");
                let packing = Packing {
                    kind,
                    flag_bits: whole("BitsPerFlag"),
                    place_bits: whole("BitsPerCoordinate"),
                    color_bits: whole("BitsPerComponent"),
                    channels: if has_function { 1 } else { space.components() },
                    ranges: numbers("Decode"),
                    in_a_row: whole("VerticesPerRow") as usize,
                };
                let to_color = |parts: &[f64]| if has_function { Color::Gray(parts[0]) } else { space.color(parts) };
                Kind::Mesh(Mesh::read(&file.unpack_stream(&mesh)?, &packing, &to_color)?)
            }
            _ => return damaged("a gradient of an unknown kind"),
        };
        let function = dict.get("Function").map(|function| Function::read(file, function)).transpose()?;
        let background = Some(numbers("Background")).filter(|parts| !parts.is_empty()).map(|parts| space.color(&parts));
        Ok(Self { kind, space, function, matrix, sides: numbers("BBox").try_into().ok(), background })
    }

    pub fn space(&self) -> &Space {
        &self.space
    }

    fn color(&self, input: &[f64]) -> Color {
        match &self.function {
            Some(function) => self.space.color(&function.at(input)),
            None => self.space.color(input),
        }
    }

    /// `is_free`: for a file whose gradients can have a focus.
    fn course(&self, is_free: bool) -> Option<Course> {
        /// CorelDRAW counts places on the way in whole percents, so rings that far off their middle look the same.
        const SAME_MIDDLE: f64 = 0.01;
        /// Closer to the edge, programs do not agree on what is behind it.
        const NESTED: f64 = 0.999;
        match self.kind {
            Kind::Linear { ends: [x0, y0, x1, y1], run } => {
                let across = (x0 + y0 - y1, y0 + x1 - x0);
                Some(Course { kind: GradientKind::Linear, start: (x0, y0), end: (x1, y1), across, focus: None, run })
            }
            Kind::Round { circles: [x0, y0, r0, x1, y1, r1], run } => {
                let turned = Run { from: run.to, to: run.from, goes_on: [run.goes_on[1], run.goes_on[0]], plain: 0.0 };
                let (inner, first, (x, y), outer, run) =
                    if r0 < r1 { (r0, (x0, y0), (x1, y1), r1, run) } else { (r1, (x1, y1), (x0, y0), r0, turned) };
                let apart = (first.0 - x, first.1 - y);
                let is_ring = apart.0.hypot(apart.1) <= SAME_MIDDLE * outer;
                // One circle inside the other: all circles between grow out of one place.
                let is_nested = is_free && apart.0.hypot(apart.1) < (outer - inner) * NESTED;
                let fits = inner >= 0.0 && inner < outer && (is_ring || is_nested);
                let grown = outer - inner;
                let focus = (is_free && apart != (0.0, 0.0)).then(|| (apart.0 / grown, apart.1 / grown));
                // CorelDRAW has no hole in the middle.
                (fits && (inner == 0.0 || run.goes_on[0])).then(|| Course {
                    kind: GradientKind::Round,
                    start: (x, y),
                    end: (x + outer, y),
                    across: (x, y + outer),
                    focus,
                    run: Run { plain: inner / outer, ..run },
                })
            }
            Kind::Places { .. } | Kind::Mesh(_) => None,
        }
    }

    /// Whether CorelDRAW has gradients of this kind.
    pub fn is_known_kind(&self, is_free: bool) -> bool {
        self.course(is_free).is_some()
    }

    /// Whether a gradient would paint all of an area.
    pub fn covers(&self, area: Bounds, is_free: bool) -> bool {
        self.is_known_kind(is_free) && self.frame().is_none() && self.reach(area, is_free).is_none()
    }

    /// The box in which a mesh paints, when it is one.
    pub fn mesh_bounds(&self) -> Option<Bounds> {
        let Kind::Mesh(mesh) = &self.kind else { return None };
        mesh.bounds(self.matrix)
    }

    /// With a function, the grey in the corners of a mesh is the function's input.
    fn mesh_color(&self, color: Color) -> Color {
        match (color, &self.function) {
            (Color::Gray(input), Some(_)) => self.color(&[input]),
            _ => color,
        }
    }

    /// The mean of all colours.
    pub fn mean(&self) -> Color {
        const STEPS: u32 = 16;
        if let Kind::Mesh(mesh) = &self.kind {
            let colors = mesh.colors().into_iter().map(|color| self.mesh_color(color)).zip(1_u32..);
            return colors
                .reduce(|(mean, _), (color, count)| (mean.toward(color, 1.0 / f64::from(count)), count))
                .map_or(Color::Gray(0.0), |mean| mean.0);
        }
        let between = |from: f64, to: f64, step: u32| from + (to - from) * (f64::from(step) + 0.5) / f64::from(STEPS);
        let at = |step: u32| match &self.kind {
            Kind::Linear { run, .. } | Kind::Round { run, .. } => self.color(&[between(run.from, run.to, step)]),
            Kind::Places { area: [x0, x1, y0, y1], .. } => {
                // Every column and every row once.
                self.color(&[between(*x0, *x1, step), between(*y0, *y1, step * 5 % STEPS)])
            }
            Kind::Mesh(_) => Color::Gray(0.0),
        };
        (1..STEPS).fold(at(0), |mean, step| mean.toward(at(step), 1.0 / f64::from(step + 1)))
    }

    /// The box in which the shading paints, when it has one.
    pub fn frame(&self) -> Option<Vec<Segment>> {
        let [x0, y0, x1, y1] = self.sides?;
        Some(self.outline([(x0, y0), (x1, y0), (x1, y1), (x0, y1)]))
    }

    fn outline(&self, corners: [(f64, f64); 4]) -> Vec<Segment> {
        let [first, rest @ ..] = corners.map(|(x, y)| self.matrix.apply(x, y));
        [Segment::Move(first)].into_iter().chain(rest.map(Segment::Line)).chain([Segment::Close]).collect()
    }

    /// The gradient, when CorelDRAW has its kind and places enough for its colours.
    pub fn gradient(&self, is_free: bool) -> Option<Gradient> {
        /// Places are whole percents there. Few colours may move a little; many are better taken at those places.
        const CORELDRAW: (usize, u32) = (25, 100);
        const FREE: (usize, u32) = (250, 1000);
        let (few, places) = if is_free { FREE } else { CORELDRAW };
        let Course { kind, start, end, across, focus, run } = self.course(is_free)?;
        let mut stops = self.stops(&run);
        if stops.len() > few {
            let taken = self.color_along(&run);
            stops = fewest((0..=places).map(|place| taken(f64::from(place) / f64::from(places))).collect());
            self.follows(&run, &stops).then_some(())?;
        }
        let [start, end, across] = [start, end, across].map(|(x, y)| self.matrix.apply(x, y));
        Some(Gradient { kind, start, end, across: Point { x: across.x - start.x, y: across.y - start.y }, focus, stops })
    }

    /// The part between its ends, when a gradient leaves part of an area unpainted because it stops there.
    pub fn reach(&self, area: Bounds, is_free: bool) -> Option<Vec<Segment>> {
        const SLACK: f64 = 1e-3;
        let Course { kind, start: (x0, y0), end: (x1, y1), run, .. } = self.course(is_free)?;
        let back = self.matrix.inverse()?;
        let (dx, dy) = (x1 - x0, y1 - y0);
        let corners = [(area.left, area.bottom), (area.right, area.bottom), (area.right, area.top), (area.left, area.top)];
        if kind == GradientKind::Round {
            let is_past = |(x, y)| (back.apply(x, y).x - x0).hypot(back.apply(x, y).y - y0) > dx * (1.0 + SLACK);
            return (!run.goes_on[1] && corners.into_iter().any(is_past)).then(|| self.ring((x0, y0), dx));
        }
        let square = dx * dx + dy * dy;
        let places = corners.map(|(x, y)| {
            let (x, y) = (back.apply(x, y).x - x0, back.apply(x, y).y - y0);
            ((x * dx + y * dy) / square, (y * dx - x * dy) / square)
        });
        let ends = |parts: [f64; 4]| (parts.into_iter().fold(f64::MAX, f64::min), parts.into_iter().fold(f64::MIN, f64::max));
        let (mut along, mut aside) = (ends(places.map(|place| place.0)), ends(places.map(|place| place.1)));
        let stops = (!run.goes_on[0] && along.0 < -SLACK, !run.goes_on[1] && along.1 > 1.0 + SLACK);
        if square == 0.0 || stops == (false, false) {
            return None;
        }
        // A little more than the area where the strip has no end.
        (along, aside) = ((along.0 - 1.0, along.1 + 1.0), (aside.0 - 1.0, aside.1 + 1.0));
        let (from, to) = (if stops.0 { 0.0 } else { along.0 }, if stops.1 { 1.0 } else { along.1 });
        let corner = |(along, aside): (f64, f64)| (x0 + along * dx - aside * dy, y0 + along * dy + aside * dx);
        Some(self.outline([(from, aside.0), (to, aside.0), (to, aside.1), (from, aside.1)].map(corner)))
    }

    fn ring(&self, (x, y): (f64, f64), radius: f64) -> Vec<Segment> {
        /// Of the radius: how far the control points of a quarter lie from its ends.
        const HANDLE: f64 = 0.552_284_749_8;
        let place = |right: f64, up: f64| self.matrix.apply(x + right * radius, y + up * radius);
        let quarter = |(a, b): (f64, f64), (c, d): (f64, f64)| {
            Segment::Curve(place(a + HANDLE * c, b + HANDLE * d), place(c + HANDLE * a, d + HANDLE * b), place(c, d))
        };
        let ends = [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0), (1.0, 0.0)];
        let quarters = ends.windows(2).map(|pair| quarter(pair[0], pair[1]));
        [Segment::Move(place(1.0, 0.0))].into_iter().chain(quarters).chain([Segment::Close]).collect()
    }

    fn color_along(&self, run: &Run) -> impl Fn(f64) -> Stop {
        move |at| Stop { at, color: self.color(&[run.input(at)]) }
    }

    /// Whether stops look like the shading nearly everywhere.
    fn follows(&self, run: &Run, stops: &[Stop]) -> bool {
        const PLACES: usize = 1000;
        const VISIBLE: f64 = 0.1;
        let wanted = self.color_along(run);
        let is_off = |place: &usize| {
            let wanted = wanted((*place as f64 + 0.5) / PLACES as f64);
            let after = stops.partition_point(|stop| stop.at <= wanted.at).clamp(1, stops.len() - 1);
            let (a, b) = (stops[after - 1], stops[after]);
            distance(wanted.color, a.color.toward(b.color, (wanted.at - a.at) / (b.at - a.at))) > VISIBLE
        };
        (0..PLACES).filter(is_off).count() < PLACES / 20
    }

    /// As few colours as give the same run.
    fn stops(&self, run: &Run) -> Vec<Stop> {
        /// Left of a hard edge, as part of the run.
        const JUST_BEFORE: f64 = 1e-6;
        let whole = run.to - run.from;
        let stop = |at: f64, seen_at: f64| Stop { at, color: self.color(&[run.input(seen_at)]) };
        let mut places: Vec<f64> = match &self.function {
            Some(function) if whole != 0.0 => {
                function.bends().iter().map(|input| run.plain + (1.0 - run.plain) * (input - run.from) / whole).collect()
            }
            _ => Vec::new(),
        };
        places.push(run.plain);
        places.retain(|place| *place > JUST_BEFORE && *place < 1.0 - JUST_BEFORE);
        places.sort_by(f64::total_cmp);
        places.dedup_by(|a, b| (*a - *b).abs() < JUST_BEFORE);

        let mut stops = vec![stop(0.0, 0.0)];
        for place in places {
            let (before, after) = (stop(place, place - JUST_BEFORE), stop(place, place));
            if distance(before.color, after.color) > SAME_COLOR {
                stops.push(before);
            }
            stops.push(after);
        }
        stops.push(stop(1.0, 1.0));
        fewest(stops)
    }

    /// The shading drawn over an area, and the matrix that places the picture. One that is to be cut to a shape needs more
    /// pixels.
    pub fn picture(&self, area: Bounds, needs_edges: bool, limits: &Limits) -> Option<(Image, Matrix)> {
        // A mesh may end inside the area, and its edge is one of the picture.
        let mesh = self.mesh_bounds();
        let finest = if needs_edges || mesh.is_some() { 300.0 } else { 150.0 } / 72.0;
        let area = mesh.map_or(area, |mesh| area.common(mesh));
        if area.left >= area.right || area.bottom >= area.top {
            return None;
        }
        let (width, height) = (area.right - area.left, area.top - area.bottom);
        let resolution = limits.resolution(width, height, finest);
        let pixels = |length: f64| (length * resolution).ceil().max(1.0) as u32;
        let (columns, rows) = (pixels(width), pixels(height));
        let place = Matrix([width, 0.0, 0.0, height, area.left, area.bottom]);
        if let Kind::Mesh(mesh) = &self.kind {
            let to_pixels = self.matrix.then(pixels_of(area, (columns, rows)));
            let mut seen = mesh.paint(to_pixels, columns as usize, rows as usize)?;
            seen.iter_mut().flatten().for_each(|color| *color = self.mesh_color(*color));
            return Some((image::from_colors(columns, rows, &seen)?, place));
        }
        let back = place.then(self.matrix.inverse()?);

        let mut seen = Vec::with_capacity((columns * rows) as usize);
        for row in 0..rows {
            for column in 0..columns {
                let across = (f64::from(column) + 0.5) / f64::from(columns);
                let up = 1.0 - (f64::from(row) + 0.5) / f64::from(rows);
                let point = back.apply(across, up);
                seen.push(self.color_at(point.x, point.y));
            }
        }
        Some((image::from_colors(columns, rows, &seen)?, place))
    }

    fn color_at(&self, x: f64, y: f64) -> Option<Color> {
        match &self.kind {
            Kind::Linear { ends: [x0, y0, x1, y1], run } => {
                let (dx, dy) = (x1 - x0, y1 - y0);
                let part = ((x - x0) * dx + (y - y0) * dy) / (dx * dx + dy * dy);
                let is_painted = (part >= 0.0 || run.goes_on[0]) && (part <= 1.0 || run.goes_on[1]);
                is_painted.then(|| self.color(&[run.from + part.clamp(0.0, 1.0) * (run.to - run.from)]))
            }
            Kind::Round { circles, run } => {
                let part = circle_at(*circles, run.goes_on, x, y)?;
                Some(self.color(&[run.from + part.clamp(0.0, 1.0) * (run.to - run.from)]))
            }
            Kind::Places { area: [x0, x1, y0, y1], matrix } => {
                let point = matrix.inverse()?.apply(x, y);
                let is_inside = (*x0..=*x1).contains(&point.x) && (*y0..=*y1).contains(&point.y);
                is_inside.then(|| self.color(&[point.x, point.y]))
            }
            Kind::Mesh(_) => None,
        }
    }
}

/// Half a step of 8-bit colour.
const SAME_COLOR: f64 = 1.0 / 510.0;

/// Leaves out the stops that lie on the way between others.
fn fewest(mut stops: Vec<Stop>) -> Vec<Stop> {
    let mut keep = vec![false; stops.len()];
    let mut open = vec![(0, stops.len() - 1)];
    while let Some((first, last)) = open.pop() {
        (keep[first], keep[last]) = (true, true);
        let miss = |index: usize| {
            let (a, b, c) = (stops[first], stops[index], stops[last]);
            let part = if c.at == a.at { 0.0 } else { (b.at - a.at) / (c.at - a.at) };
            distance(b.color, a.color.toward(c.color, part))
        };
        if let Some((index, miss)) = (first + 1..last).map(|i| (i, miss(i))).max_by(|a, b| a.1.total_cmp(&b.1))
            && miss > SAME_COLOR
        {
            open.extend([(first, index), (index, last)]);
        }
    }
    let mut keep = keep.into_iter();
    stops.retain(|_| keep.next() == Some(true));
    stops
}

/// The last circle of the run that passes through a point: 0 is the first circle, 1 the second.
fn circle_at([x0, y0, r0, x1, y1, r1]: [f64; 6], goes_on: [bool; 2], x: f64, y: f64) -> Option<f64> {
    // |p - (c0 + s (c1 - c0))| = r0 + s (r1 - r0), a quadratic in s.
    let (dx, dy, dr) = (x1 - x0, y1 - y0, r1 - r0);
    let (px, py) = (x - x0, y - y0);
    let a = dx * dx + dy * dy - dr * dr;
    let b = px * dx + py * dy + r0 * dr;
    let c = px * px + py * py - r0 * r0;
    let roots = if a.abs() < 1e-12 {
        [c / (2.0 * b), f64::NAN]
    } else {
        let root = (b * b - a * c).sqrt();
        [(b + root) / a, (b - root) / a]
    };
    let is_painted = |s: &f64| r0 + s * dr >= 0.0 && (*s >= 0.0 || goes_on[0]) && (*s <= 1.0 || goes_on[1]);
    roots.into_iter().filter(|s| s.is_finite()).filter(is_painted).max_by(f64::total_cmp)
}

fn parts(color: Color) -> [f64; 4] {
    match color {
        Color::Cmyk(parts) => parts,
        Color::Rgb([r, g, b]) => [r, g, b, 0.0],
        Color::Gray(light) => [light, 0.0, 0.0, 0.0],
    }
}

/// The largest difference of a part. Colours of one gradient are all of one kind.
fn distance(a: Color, b: Color) -> f64 {
    parts(a).into_iter().zip(parts(b)).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circles_around_one_middle() {
        let circles = [0.0, 0.0, 0.0, 0.0, 0.0, 10.0];
        assert_eq!(circle_at(circles, [false, false], 3.0, 4.0), Some(0.5));
        assert_eq!(circle_at(circles, [false, false], 30.0, 40.0), None);
        assert_eq!(circle_at(circles, [false, true], 30.0, 40.0), Some(5.0));
    }
}
