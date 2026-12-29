//! Chooses between the pages of an Illustrator file and the drawing that Illustrator keeps beside them.

use std::collections::HashSet;

use crate::document::Loss;
use crate::error::Result;
use crate::matrix::Bounds;
use crate::pdf::{self, Choices};
use crate::profile::{Profile, lab_of};
use crate::raster::{Canvas, Space, pixels_of};
use crate::vector::{Color, Drawing, Item, Page, Pixels};

/// Told of Illustrator's own drawing, and just as true of the pages, which say nothing about it.
const IN_BOTH: [&str; 4] = [
    "hidden object left out",
    "lock of an object left out",
    "lock of a layer left out",
    "hidden layer in a group written as a layer of its own",
];

/// The drawing in a PDF or Illustrator file. Illustrator's own one has the groups that its maker made and fewer frames around
/// them, so it goes before the pages where nothing is lost by it.
pub fn read(data: Vec<u8>, title: &str, choices: Choices) -> Result<(Drawing, Vec<Loss>)> {
    // What is wrong with the file is told by the pages.
    let private = pdf::private_data(data.clone()).ok().flatten();
    let pages = pdf::read(data, title, choices)?;
    let own = private.and_then(|private| own(private, title, choices));
    Ok(match own {
        Some(own) if is_as_good(&pages, &own) => own,
        _ => pages,
    })
}

fn own(private: Vec<u8>, title: &str, choices: Choices) -> Option<(Drawing, Vec<Loss>)> {
    let (file, mut losses) = super::written(private, true).ok()??;
    if !losses.iter().all(|loss| IN_BOTH.contains(&kind_of(loss))) {
        return None;
    }
    let (drawing, more) = pdf::read(file, title, choices).ok()?;
    losses.extend(more);
    Some((drawing, losses))
}

/// What a loss says, without how often.
fn kind_of(loss: &Loss) -> &str {
    let what = loss.what.as_str();
    what.strip_suffix(" times)").and_then(|what| what.rsplit_once(" (")).map_or(what, |(what, _)| what)
}

fn is_as_good((pages, lost): &(Drawing, Vec<Loss>), (own, own_lost): &(Drawing, Vec<Loss>)) -> bool {
    let known: HashSet<&str> = lost.iter().map(kind_of).chain(IN_BOTH).collect();
    let (theirs, ours) = (Sum::of(pages), Sum::of(own));
    own_lost.iter().all(|loss| known.contains(kind_of(loss)))
        && ours.letters >= theirs.letters
        && ours.families.is_subset(&theirs.families)
        && (ours.has_overprint || !theirs.has_overprint)
        && (ours.clips < theirs.clips || ours.groups > theirs.groups)
        && pages.pages.len() == own.pages.len()
        && pages.pages.iter().zip(&own.pages).all(|(page, own)| look_alike(page, own))
}

/// What a drawing has that can be worked with.
#[derive(Default)]
struct Sum {
    letters: usize,
    /// Without spaces and capitals: a page may know a font by its PostScript name only.
    families: HashSet<String>,
    groups: usize,
    clips: usize,
    has_overprint: bool,
}

impl Sum {
    fn of(drawing: &Drawing) -> Self {
        let mut sum = Self::default();
        drawing.pages.iter().flat_map(|page| &page.layers).filter(|layer| layer.visible).for_each(|layer| sum.add(&layer.items));
        sum
    }

    fn add(&mut self, items: &[Item]) {
        for item in items {
            match item {
                Item::Group(items) => {
                    self.groups += 1;
                    self.add(items);
                }
                Item::Clip(clip) => {
                    self.clips += 1;
                    self.add(&clip.items);
                }
                Item::Shape(shape) => {
                    let fill = shape.fill.as_ref().is_some_and(|fill| fill.overprint);
                    self.has_overprint |= fill || shape.stroke.as_ref().is_some_and(|stroke| stroke.overprint);
                }
                Item::Text(line) => {
                    self.letters += line.text.chars().filter(|letter| !letter.is_whitespace()).count();
                    self.families.insert(line.face.family.replace(' ', "").to_lowercase());
                    self.has_overprint |= line.overprint;
                }
                Item::Picture(_) => {}
            }
        }
    }
}

/// Whether nobody sees a difference: in the mean of the page, and in no small part of it.
fn look_alike(one: &Page, other: &Page) -> bool {
    const SIDE: f64 = 800.0;
    const PART: usize = 16;
    /// Differences in Lab.
    const MEAN: f32 = 0.5;
    const MOST: f32 = 8.0;
    let is_same = |a: f64, b: f64| (a - b).abs() < 0.5;
    if !is_same(one.width, other.width) || !is_same(one.height, other.height) || space_of(one) != space_of(other) {
        return false;
    }
    let scale = SIDE / one.width.max(one.height).max(1.0);
    let size = [one.width, one.height].map(|side| (side * scale).ceil().max(1.0) as u32);
    let (Some(a), Some(b)) = (seen(one, size), seen(other, size)) else { return false };
    let apart: Vec<f32> = match (&a, &b) {
        (Pixels::Rgb(a), Pixels::Rgb(b)) => distances(a, b, lab_of),
        (Pixels::Cmyk(a), Pixels::Cmyk(b)) => distances::<4>(a, b, |dot| lab_of(Profile::coated().seen(&dot))),
        _ => return false,
    };
    let wide = size[0] as usize;
    let mut parts = vec![(0.0, 0); wide.div_ceil(PART) * (size[1] as usize).div_ceil(PART)];
    for (at, apart) in apart.iter().enumerate() {
        let part = &mut parts[at / wide / PART * wide.div_ceil(PART) + at % wide / PART];
        *part = (part.0 + apart, part.1 + 1);
    }
    let mean = apart.iter().sum::<f32>() / apart.len() as f32;
    mean <= MEAN && parts.iter().all(|(sum, count)| sum / *count as f32 <= MOST)
}

fn space_of(page: &Page) -> Space {
    let is_light = |space| space == Space::Rgb;
    let mut layers = page.layers.iter().filter(|layer| layer.visible);
    if layers.any(|layer| is_light(Space::of(&layer.items))) { Space::Rgb } else { Space::Cmyk }
}

/// How far apart the pixels are in Lab. Most are the same, and those need no colours worked out.
fn distances<const PARTS: usize>(one: &[u8], other: &[u8], lab: impl Fn([f32; PARTS]) -> [f32; 3]) -> Vec<f32> {
    let lab = |dot: &[u8]| lab(std::array::from_fn(|part| f32::from(dot[part]) / 255.0));
    let apart = |(a, b): (&[u8], &[u8])| {
        if a == b {
            return 0.0;
        }
        let (a, b) = (lab(a), lab(b));
        (0..3).map(|part| (a[part] - b[part]).powi(2)).sum::<f32>().sqrt()
    };
    one.chunks_exact(PARTS).zip(other.chunks_exact(PARTS)).map(apart).collect()
}

/// The page on white paper.
fn seen(page: &Page, size: [u32; 2]) -> Option<Pixels> {
    let area = Bounds { left: 0.0, bottom: 0.0, right: page.width, top: page.height };
    let size = (size[0], size[1]);
    let mut canvas = Canvas::new(pixels_of(area, size), size, space_of(page))?;
    canvas.fill(Color::Gray(1.0));
    page.layers.iter().filter(|layer| layer.visible).for_each(|layer| canvas.draw(&layer.items));
    Some(canvas.whole().pixels)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vector::{Clip, Fill, FillRule, Group, Layer, Mix, Paint, Point, Segment, Shape};

    fn square(left: f64, side: f64) -> Vec<Segment> {
        let corners = [(left, 0.0), (left + side, 0.0), (left + side, side), (left, side)];
        let mut path: Vec<_> = corners.map(|(x, y)| Segment::Line(Point { x, y })).into();
        path[0] = Segment::Move(Point { x: left, y: 0.0 });
        path
    }

    fn drawing(items: Vec<Item>) -> (Drawing, Vec<Loss>) {
        let layer = Layer { name: "Art".into(), visible: true, locked: false, items };
        (Drawing { title: String::new(), pages: vec![Page { width: 200.0, height: 100.0, layers: vec![layer] }] }, Vec::new())
    }

    fn shape(left: f64, side: f64) -> Item {
        let fill = Fill { paint: Paint::Color(Color::Cmyk([0.0, 1.0, 1.0, 0.0])), rule: FillRule::NonZero, overprint: false };
        Item::Shape(Shape { path: square(left, side), fill: Some(fill), stroke: None, mix: Mix::SOLID, name: None })
    }

    fn group(items: Vec<Item>) -> Item {
        Item::Group(Group { items, ..Group::default() })
    }

    #[test]
    fn the_own_drawing_goes_first_where_it_loses_nothing() {
        let clip = Item::Clip(Clip {
            path: square(0.0, 90.0),
            rule: FillRule::NonZero,
            items: vec![shape(0.0, 50.0), shape(100.0, 50.0)],
        });
        let pages = drawing(vec![clip, shape(100.0, 50.0)]);
        let own = || drawing(vec![group(vec![shape(0.0, 50.0), shape(100.0, 50.0)])]);
        assert!(is_as_good(&pages, &own()));
        assert!(!is_as_good(&own(), &pages));
        // Something small is missing, stands elsewhere, or is told to be lost.
        let small = |left: f64| drawing(vec![group(vec![shape(0.0, 50.0), shape(100.0, 50.0), shape(left, 6.0)])]);
        assert!(!is_as_good(&pages, &small(190.0)));
        assert!(!is_as_good(&pages, &drawing(vec![group(vec![shape(0.0, 50.0)])])));
        let loss = |what: &str| vec![Loss { layer: "Art".into(), what: what.into() }];
        assert!(is_as_good(&pages, &(own().0, loss("hidden object left out (3 times)"))));
        assert!(!is_as_good(&pages, &(own().0, loss("text left out (2 times)"))));
        assert!(is_as_good(&(pages.0, loss("text left out")), &(own().0, loss("text left out (2 times)"))));
    }
}
