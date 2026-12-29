//! Pages of vector artwork. Lengths are points (1/72 inch), the origin is the bottom left corner of the page and y grows
//! upwards, as in PDF. Lists run in painting order: the first item lies at the bottom.

use std::collections::HashSet;
use std::rc::Rc;

use crate::document::{LEFT_OUT, Loss, times};
use crate::error::{Error, Result};
use crate::matrix::Bounds;
use crate::profile::Profile;

pub struct Drawing {
    pub title: String,
    pub pages: Vec<Page>,
}

/// The name of a layer among those of the whole drawing.
pub fn layer_path(has_many_pages: bool, page: usize, name: &str) -> String {
    if has_many_pages { format!("page {}/{name}", page + 1) } else { name.to_owned() }
}

impl Drawing {
    /// Leaves on each page only what lies there, for pages that all show one large drawing. What lies on none stays on the
    /// first one.
    pub fn share_out(&mut self) {
        let sides: Vec<Bounds> =
            self.pages.iter().map(|page| Bounds { left: 0.0, bottom: 0.0, right: page.width, top: page.height }).collect();
        let Some(count) = self.pages.first().map(|page| page.layers.len()) else { return };
        if sides.len() < 2 || self.pages.iter().any(|page| page.layers.len() != count) {
            return;
        }
        let was_empty: Vec<bool> = self.pages[0].layers.iter().map(|layer| layer.items.is_empty()).collect();
        for layer in 0..count {
            share_out(self.pages.iter_mut().map(|page| &mut page.layers[layer].items).collect(), &sides);
        }
        for page in &mut self.pages {
            let mut was_empty = was_empty.iter();
            page.layers.retain(|layer| was_empty.next() == Some(&true) || !layer.items.is_empty());
        }
    }

    fn names(&self) -> HashSet<String> {
        let many = self.pages.len() > 1;
        let pages = self.pages.iter().enumerate();
        pages.flat_map(|(index, page)| page.layers.iter().map(move |layer| layer_path(many, index, &layer.name))).collect()
    }

    /// How many names of layers there are.
    pub fn count_names(&self) -> usize {
        self.names().len()
    }

    /// Takes the layers with these names out, and what was lost of them.
    pub fn leave_out(&mut self, names: &[String], losses: &mut Vec<Loss>) -> Result<()> {
        if names.is_empty() {
            return Ok(());
        }
        let there = self.names();
        if let Some(name) = names.iter().find(|&name| !there.contains(name)) {
            return Err(Error::NoLayer(name.clone()));
        }
        let many = self.pages.len() > 1;
        let mut gone = vec![0; names.len()];
        for (index, page) in self.pages.iter_mut().enumerate() {
            page.layers.retain(|layer| {
                let path = layer_path(many, index, &layer.name);
                let asked = names.iter().position(|name| *name == path);
                asked.map(|place| gone[place] += 1).is_none()
            });
        }
        if self.pages.iter().all(|page| page.layers.is_empty()) {
            return Err(Error::NothingLeft);
        }
        let is_of = |loss: &Loss, name: &String| {
            loss.layer.strip_prefix(name.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        losses.retain(|loss| !names.iter().any(|name| is_of(loss, name)));
        losses.extend(names.iter().zip(gone).map(|(name, count)| Loss { layer: name.clone(), what: times(LEFT_OUT, count) }));
        Ok(())
    }
}

/// The same items as each page sees them.
fn share_out(mut lists: Vec<&mut Vec<Item>>, sides: &[Bounds]) {
    /// Half of a usual line.
    const EDGE: f64 = 0.5;
    let count = lists[0].len();
    if lists.iter().any(|list| list.len() != count) {
        return;
    }
    let mut kept = vec![vec![false; count]; lists.len()];
    for at in 0..count {
        let is_there = |(list, side): (&&mut Vec<Item>, &Bounds)| {
            Bounds::of_item(&list[at]).is_none_or(|bounds| bounds.grown(EDGE).touches(*side))
        };
        let there: Vec<bool> = lists.iter().zip(sides).map(is_there).collect();
        let is_nowhere = !there.contains(&true);
        for (page, is_there) in there.into_iter().enumerate() {
            kept[page][at] = is_there || is_nowhere && page == 0;
        }
        let groups: Vec<_> = lists
            .iter_mut()
            .filter_map(|list| match &mut list[at] {
                Item::Group(group) => Some(&mut group.items),
                _ => None,
            })
            .collect();
        if groups.len() == sides.len() {
            share_out(groups, sides);
        }
    }
    for (list, kept) in lists.into_iter().zip(kept) {
        let mut kept = kept.into_iter();
        list.retain(|_| kept.next() == Some(true));
    }
}

pub struct Page {
    pub width: f64,
    pub height: f64,
    pub layers: Vec<Layer>,
}

pub struct Layer {
    pub name: String,
    pub visible: bool,
    /// Nobody is to change it by accident.
    pub locked: bool,
    pub items: Vec<Item>,
}

#[derive(Clone)]
pub enum Item {
    Group(Group),
    /// Items that show only inside a path.
    Clip(Clip),
    Shape(Shape),
    Picture(Picture),
    Text(TextLine),
}

impl Item {
    /// What it paints, with its lines.
    pub fn reached(&self) -> Option<Bounds> {
        let all = |items: &[Self]| items.iter().filter_map(Self::reached).reduce(Bounds::with);
        match self {
            Self::Shape(Shape { path, stroke, .. }) => {
                let has_corners = path.len() > 2;
                let reach = stroke.as_ref().map_or(0.0, |stroke| {
                    let far = if has_corners && stroke.join == Join::Miter { stroke.miter_limit.clamp(1.5, 10.0) } else { 1.5 };
                    stroke.width / 2.0 * far
                });
                Some(Bounds::of_path(path)?.grown(reach))
            }
            Self::Group(group) => all(&group.items),
            Self::Clip(clip) => Some(all(&clip.items)?.common(Bounds::of_path(&clip.path)?)),
            _ => Bounds::of_item(self),
        }
    }
}

/// Items that belong together. What a CDR holds of one is only its name, so the rest is told for other kinds alone.
#[derive(Clone, Default)]
pub struct Group {
    pub name: Option<Name>,
    pub items: Vec<Item>,
    /// How all of it together mixes with what lies under it.
    pub mix: Mix,
    /// Whether the ways its items mix end at the group.
    pub is_apart: bool,
    /// Nobody is to change it by accident.
    pub locked: bool,
    pub veil: Option<Rc<Veil>>,
}

impl Group {
    /// Whether it is painted by itself first, and then on what lies under it.
    pub fn is_one(&self) -> bool {
        self.is_apart || self.mix != Mix::SOLID || self.veil.is_some()
    }
}

/// An opacity mask: what lies under it shows only where this is painted, or where it is light.
pub struct Veil {
    /// Painted on the page where the mask was set.
    pub items: Vec<Item>,
    pub by_light: bool,
    /// What lies under the items.
    pub ground: Option<Color>,
}

/// What somebody called an object.
pub type Name = Rc<str>;

impl std::ops::Deref for Group {
    type Target = [Item];

    fn deref(&self) -> &[Item] {
        &self.items
    }
}

impl std::ops::DerefMut for Group {
    fn deref_mut(&mut self) -> &mut [Item] {
        &mut self.items
    }
}

#[derive(Clone)]
pub struct Clip {
    pub path: Vec<Segment>,
    /// A frame in CorelDRAW always leaves holes where its parts lie on each other.
    pub rule: FillRule,
    pub items: Vec<Item>,
}

/// How an object mixes with what lies under it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mix {
    /// 0 is clear, 1 hides what lies under it.
    pub opacity: f64,
    pub blend: Blend,
}

impl Mix {
    pub const SOLID: Self = Self { opacity: 1.0, blend: Blend::Normal };
}

impl Default for Mix {
    fn default() -> Self {
        Self::SOLID
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

#[derive(Clone)]
pub struct Shape {
    pub path: Vec<Segment>,
    pub fill: Option<Fill>,
    pub stroke: Option<Stroke>,
    pub mix: Mix,
    pub name: Option<Name>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Segment {
    Move(Point),
    Line(Point),
    Curve(Point, Point, Point),
    Close,
}

impl Segment {
    pub fn map(self, on: impl Fn(Point) -> Point) -> Self {
        match self {
            Self::Move(to) => Self::Move(on(to)),
            Self::Line(to) => Self::Line(on(to)),
            Self::Curve(one, other, to) => Self::Curve(on(one), on(other), on(to)),
            Self::Close => Self::Close,
        }
    }
}

#[derive(Clone)]
pub struct Fill {
    pub paint: Paint,
    pub rule: FillRule,
    /// Printed over the inks below, which stay where this one has none.
    pub overprint: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Color(Color),
    Gradient(Gradient),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradientKind {
    Linear,
    /// Rings around the start, each an ellipse of the same form.
    Round,
}

/// Colours from a start to an end. Before the start and past the end the outer colours go on.
#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
    pub kind: GradientKind,
    pub start: Point,
    pub end: Point,
    /// Linear: the direction in which the colour stays the same; only its angle counts. Round: from the start to the last ring,
    /// where that ring runs in the direction of the end.
    pub across: Point,
    /// Where the colours of a round one begin, when that is not its middle: how far towards the end, and how far across.
    pub focus: Option<(f64, f64)>,
    /// At least two, in order.
    pub stops: Vec<Stop>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stop {
    /// From 0 at the start to 1 at the end.
    pub at: f64,
    pub color: Color,
}

#[derive(Clone)]
pub struct Picture {
    pub image: Rc<Image>,
    /// Places the picture, a square of side 1 from the origin, on the page: `[a, b, c, d, e, f]` as in PDF.
    pub matrix: [f64; 6],
    /// The part that shows, on the page; all of it when missing.
    pub crop: Option<Vec<Segment>>,
    pub mix: Mix,
    pub name: Option<Name>,
}

/// Rows run from the top, 8 bits a channel, channels of a pixel together.
#[derive(Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Pixels,
    /// How solid each pixel is.
    pub alpha: Option<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pixels {
    Rgb(Vec<u8>),
    Cmyk(Vec<u8>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FillRule {
    NonZero,
    EvenOdd,
}

/// Every part runs from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Color {
    Cmyk([f64; 4]),
    Rgb([f64; 3]),
    Gray(f64),
}

impl Color {
    /// Its red, green and blue on a screen.
    pub fn seen(self) -> [u8; 3] {
        let parts = match self {
            Self::Rgb(parts) => parts,
            Self::Gray(light) => [light; 3],
            // Black ink alone is what a line in black is meant to be.
            Self::Cmyk([0.0, 0.0, 0.0, black]) if black > 0.95 => [0.0; 3],
            Self::Cmyk(inks) => Profile::coated().seen(&inks.map(|ink| ink.clamp(0.0, 1.0) as f32)).map(f64::from),
        };
        parts.map(|part| (part.clamp(0.0, 1.0) * 255.0).round() as u8)
    }

    /// The colour a part of the way to another of the same kind.
    pub fn toward(self, other: Self, part: f64) -> Self {
        let mix = |a: f64, b: f64| a + (b - a) * part;
        match (self, other) {
            (Self::Cmyk(a), Self::Cmyk(b)) => Self::Cmyk(std::array::from_fn(|i| mix(a[i], b[i]))),
            (Self::Rgb(a), Self::Rgb(b)) => Self::Rgb(std::array::from_fn(|i| mix(a[i], b[i]))),
            (Self::Gray(a), Self::Gray(b)) => Self::Gray(mix(a, b)),
            _ => self,
        }
    }
}

#[derive(Clone)]
pub struct Stroke {
    pub color: Color,
    pub width: f64,
    pub cap: Cap,
    pub join: Join,
    /// The longest mitre as a multiple of the width, as in PDF.
    pub miter_limit: f64,
    /// Lengths of dash and gap in turn; empty for a solid line.
    pub dashes: Vec<f64>,
    /// So far into them a line begins.
    pub dash_start: f64,
    pub overprint: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Cap {
    Butt,
    Round,
    Square,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Join {
    Miter,
    Round,
    Bevel,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Typeface {
    pub family: String,
    /// 100 to 900 in hundreds; 400 is regular, 700 bold.
    pub weight: u16,
    pub italic: bool,
}

/// One line of editable text in one font.
#[derive(Clone)]
pub struct TextLine {
    pub text: String,
    pub face: Typeface,
    pub size: f64,
    pub color: Color,
    pub overprint: bool,
    pub mix: Mix,
    /// Places the text on the page: `[a, b, c, d, e, f]` as in PDF. The baseline starts at its origin.
    pub matrix: [f64; 6],
    /// The box of the line before the matrix, in points: its length, and its reach above and below the baseline.
    pub width: f64,
    pub ascent: f64,
    pub descent: f64,
    pub spacing: Spacing,
    /// The letters as curves on the page, when the source brings their outlines along.
    pub outline: Option<Vec<Segment>>,
}

/// Room between letters, in widths of the font's space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spacing {
    /// Added between two letters, but not beside a space.
    pub letters: f64,
    /// The width of a space itself. Of several spaces in a row it holds for one; the others keep their usual width.
    pub words: f64,
}

impl Spacing {
    pub const USUAL: Self = Self { letters: 0.0, words: 1.0 };
}

/// The points of a cubic Bézier at which it turns back in x or in y.
pub fn turning_points(from: Point, first: Point, second: Point, end: Point) -> Vec<Point> {
    let at = |t: f64, p: [f64; 4]| {
        let u = 1.0 - t;
        u * u * u * p[0] + 3.0 * u * u * t * p[1] + 3.0 * u * t * t * p[2] + t * t * t * p[3]
    };
    let (xs, ys) = ([from.x, first.x, second.x, end.x], [from.y, first.y, second.y, end.y]);
    let turns = [xs, ys].into_iter().flat_map(|p| {
        let a = p[3] - 3.0 * p[2] + 3.0 * p[1] - p[0];
        let b = 2.0 * (p[2] - 2.0 * p[1] + p[0]);
        let c = p[1] - p[0];
        let root = (b * b - 4.0 * a * c).sqrt();
        // This form stays exact when `a` is near zero; impossible roots are NaN and fall out below.
        let q = -0.5 * (b + root.copysign(b));
        [q / a, c / q]
    });
    turns.filter(|t| *t > 0.0 && *t < 1.0).map(|t| Point { x: at(t, xs), y: at(t, ys) }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_that_share_a_name_go_together_and_are_counted() {
        let layer = |name: &str| Layer { name: name.into(), visible: true, locked: false, items: Vec::new() };
        let page = Page { width: 1.0, height: 1.0, layers: ["Art", "Cut line", "Art"].map(layer).into() };
        let mut drawing = Drawing { title: String::new(), pages: vec![page] };
        let mut losses = Vec::new();
        drawing.leave_out(&["Art".into()], &mut losses).unwrap();
        assert_eq!(drawing.pages[0].layers.len(), 1);
        assert_eq!(losses, [Loss { layer: "Art".into(), what: "left out as asked (2 times)".into() }]);
    }
}
