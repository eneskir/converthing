//! Draws a picture again with lines and curves: one path for all areas of a colour, so that it can be made as large as one likes,
//! cut by a machine, or given another colour.

mod areas;
mod border;
mod path;
mod trace;

use std::fs;
use std::path::Path;
use std::rc::Rc;

use crate::document::Loss;
use crate::error::{Error, Result};
use crate::kind::Kind;
use crate::media::{self, Dotted};
use crate::page::Size;
use crate::place::Part;
use crate::vector::{
    Color, Drawing, Fill, FillRule, Image, Item, Layer, Mix, Page, Paint, Picture, Pixels, Point, Segment, Shape,
};
use trace::trace;

/// Whether a picture of this kind can be drawn as one of that.
pub fn can(from: Kind, to: Kind) -> bool {
    matches!(to, Kind::Svg | Kind::Dxf | Kind::Dwg | Kind::Cdr) && !matches!(from, Kind::Psd) && media::can_be_traced(from)
}

const STAYS: &str = "it has too many colours for a drawing, so it stays a picture";
const GROUND: &str = "the background is left out, so that only the forms are cut";

/// The picture as a drawing with a layer for each colour. A photo stays one in a file that can hold it, unless somebody says how
/// many colours are wanted.
pub fn read(path: &Path, (from, to): (Kind, Kind), title: &str, most: Option<usize>) -> Result<(Drawing, Vec<Loss>)> {
    of_dots(media::dotted(path, from)?, to, title, most)
}

/// Draws the pages of a DXF over that hold nothing but pictures, for else it would be empty.
pub fn over_pictures(path: &Path, from: Kind, drawing: &mut Drawing, losses: &mut Vec<Loss>) -> Result<()> {
    /// More dots show only how the paper was.
    const FINE: Size = Size::Within { longest: 3600, dots_an_inch: 300 };
    let bare: Vec<_> = (0..drawing.pages.len()).filter(|&at| is_bare(&drawing.pages[at])).collect();
    let title = drawing.title.clone();
    for at in bare {
        let page = &mut drawing.pages[at];
        let mut dotted = if from == Kind::Psd {
            media::dotted(path, from)?
        } else {
            let number = u32::try_from(at).map_err(|_| Error::Broken)?;
            let png = media::with_paper(path, |paper| Ok(paper.draw(number, FINE, true)?.data))?;
            let beside = Part::of(&std::env::temp_dir().join(format!("converthing-page-{}.png", std::process::id())))?;
            fs::write(&beside.0, png)?;
            media::dotted(&beside.0, Kind::Png)?
        };
        dotted.size = (page.width, page.height);
        let (drawn, told) = of_dots(dotted, Kind::Dxf, &title, None)?;
        page.layers = drawn.pages.into_iter().flat_map(|page| page.layers).collect();
        losses.extend(told);
    }
    Ok(())
}

fn is_bare(page: &Page) -> bool {
    fn all<'a>(items: &'a [Item], found: &mut Vec<&'a Item>) {
        for item in items {
            match item {
                Item::Group(group) => all(&group.items, found),
                Item::Clip(clip) => all(&clip.items, found),
                item => found.push(item),
            }
        }
    }
    let mut found = Vec::new();
    page.layers.iter().for_each(|layer| all(&layer.items, &mut found));
    !found.is_empty() && found.iter().all(|item| matches!(item, Item::Picture(_)))
}

fn of_dots(
    Dotted { width, height, bytes, size }: Dotted,
    to: Kind,
    title: &str,
    most: Option<usize>,
) -> Result<(Drawing, Vec<Loss>)> {
    let mut traced = trace(width, height, &bytes, to.is_of_lines(), most);
    // Whoever says how many knows that the others go.
    traced.is_joined &= most.is_none();
    let mut losses = Vec::new();
    let mut tell = |what: String| losses.push(Loss { layer: String::new(), what });
    let mut layers = Vec::new();
    if to == Kind::Cdr && traced.is_joined {
        tell(STAYS.to_owned());
        let (dots, _) = bytes.as_chunks::<4>();
        let is_clear = dots.iter().any(|dot| dot[3] < u8::MAX);
        let image = Image {
            width: width as u32,
            height: height as u32,
            pixels: Pixels::Rgb(dots.iter().flat_map(|dot| [dot[0], dot[1], dot[2]]).collect()),
            alpha: is_clear.then(|| dots.iter().map(|dot| dot[3]).collect()),
        };
        let matrix = [size.0, 0.0, 0.0, size.1, 0.0, 0.0];
        let picture = Picture { image: Rc::new(image), matrix, crop: None, mix: Mix::SOLID, name: None };
        layers.push(layer(title.to_owned(), Item::Picture(picture)));
    } else {
        if traced.is_joined {
            tell(format!("it has too many colours for a drawing, so {} are left", traced.areas.len()));
        }
        if to.is_of_lines() && traced.has_ground && traced.areas.len() > 1 {
            traced.areas.remove(0);
            tell(GROUND.to_owned());
        }
        let scale = (size.0 / width as f64, size.1 / height as f64);
        for ([red, green, blue, there], path) in traced.areas {
            let color = Color::Rgb([red, green, blue].map(|part| f64::from(part) / 255.0));
            let shape = Shape {
                path: path.into_iter().map(|segment| placed(segment, scale, size.1)).collect(),
                fill: Some(Fill { paint: Paint::Color(color), rule: FillRule::NonZero, overprint: false }),
                stroke: None,
                mix: Mix { opacity: f64::from(there) / 255.0, ..Mix::SOLID },
                name: None,
            };
            layers.push(layer(format!("#{red:02x}{green:02x}{blue:02x}"), Item::Shape(shape)));
        }
    }
    if layers.is_empty() {
        return Err(Error::NoDrawing);
    }
    Ok((Drawing { title: title.to_owned(), pages: vec![Page { width: size.0, height: size.1, layers }] }, losses))
}

fn layer(name: String, item: Item) -> Layer {
    Layer { name, visible: true, locked: false, items: vec![item] }
}

/// On the page, where y grows upwards.
fn placed(segment: Segment, scale: (f64, f64), high: f64) -> Segment {
    segment.map(|point| Point { x: point.x * scale.0, y: high - point.y * scale.1 })
}
