//! Pages that are nothing but one photo, as scanners and comics have them.

use crate::pdf::book::Source;
use crate::pdf::file::File;
use crate::pdf::limits::Limits;
use crate::pdf::object::{Dict, Object};
use crate::pdf::{Choices, LayerStates, dots_of_pictures, hidden_layers, paint};
use crate::vector::{Item, Mix, Picture, Segment};

/// The JPEG that fills a page alone, just as it lies in the file.
pub fn photo(source: &Source, page: usize) -> Option<Vec<u8>> {
    let (file, page) = (&source.file, &source.pages.get(page)?.dict);
    file.check_copying().ok()?;
    let (places, _) = dots_of_pictures(file, page).ok()?;
    let [place] = places.into_keys().collect::<Vec<_>>()[..] else { return None };
    let list = file.dict(file.dict(page.get("Resources")).get("XObject"));
    let stream = list.values().find_map(|value| match file.resolve(value) {
        Object::Stream(stream) if stream.data.start == place => Some(stream),
        _ => None,
    })?;
    let is_plain = !["SMask", "Mask", "Decode", "DecodeParms"].iter().any(|key| stream.dict.contains_key(*key));
    if !is_plain || !is_jpeg(&file.entry(&stream.dict, "Filter")) || !has_screen_colours(file, &stream.dict) {
        return None;
    }
    let states = LayerStates { hidden: hidden_layers(file, &file.catalog()), ..LayerStates::default() };
    let (painted, _) = paint(file, page, &states, &Limits::new(), Choices::default()).ok()?;
    let sides = (painted.width, painted.height);
    let mut only = None;
    for layer in painted.layers.iter().filter(|layer| layer.visible) {
        if !gather(&layer.items, sides, &mut only) {
            return None;
        }
    }
    only.filter(|picture| fills(picture, sides)).and_then(|_| without_turn(file.raw(&stream)))
}

fn is_jpeg(filter: &Object) -> bool {
    let is = |name: &Object| matches!(name.name(), Some("DCTDecode" | "DCT"));
    is(filter) || filter.array().is_some_and(|names| matches!(names, [only] if is(only)))
}

fn has_screen_colours(file: &File, dict: &Dict) -> bool {
    let space = file.entry(dict, "ColorSpace");
    match (space.name(), space.array()) {
        (Some("DeviceRGB" | "DeviceGray"), _) => true,
        (_, Some([name, profile, ..])) if file.resolve(name).name() == Some("ICCBased") => {
            let Object::Stream(profile) = file.resolve(profile) else { return false };
            matches!(file.entry(&profile.dict, "N").number(), Some(count) if count == 1.0 || count == 3.0)
        }
        _ => false,
    }
}

/// Finds the only picture, and tells whether there is nothing beside it.
fn gather<'a>(items: &'a [Item], sides: (f64, f64), only: &mut Option<&'a Picture>) -> bool {
    items.iter().all(|item| match item {
        Item::Group(group) => gather(group, sides, only),
        Item::Clip(clip) => covers(&clip.path, sides) && gather(&clip.items, sides, only),
        Item::Picture(picture) => only.replace(picture).is_none(),
        Item::Shape(_) | Item::Text(_) => false,
    })
}

/// How far an edge may lie beside that of the page.
const NEAR: f64 = 0.01;

fn fills(picture: &Picture, (width, height): (f64, f64)) -> bool {
    let near = |one: f64, other: f64, side: f64| (one - other).abs() <= side * NEAR;
    let [a, b, c, d, e, f] = picture.matrix;
    let is_upright = near(a, width, width) && near(d, height, height) && near(b, 0.0, height) && near(c, 0.0, width);
    is_upright
        && near(e, 0.0, width)
        && near(f, 0.0, height)
        && picture.mix == Mix::SOLID
        && picture.crop.as_ref().is_none_or(|crop| covers(crop, (width, height)))
}

/// Whether a path is a box around the whole page.
fn covers(path: &[Segment], (width, height): (f64, f64)) -> bool {
    let corners: Vec<_> = path
        .iter()
        .filter_map(|segment| match segment {
            Segment::Move(point) | Segment::Line(point) => Some((point.x, point.y)),
            _ => None,
        })
        .collect();
    let (across, up) = (width * NEAR, height * NEAR);
    let is_corner = |&(x, y): &(f64, f64)| (x <= across || x >= width - across) && (y <= up || y >= height - up);
    let has = |right: bool, top: bool| corners.iter().any(|&(x, y)| (x > width / 2.0) == right && (y > height / 2.0) == top);
    path.len() - corners.len() <= 1
        && corners.iter().all(is_corner)
        && [(false, false), (false, true), (true, false), (true, true)].into_iter().all(|(right, top)| has(right, top))
}

/// A PDF shows a photo as its dots lie, but other programs turn it as its notes say. So these go.
fn without_turn(jpeg: &[u8]) -> Option<Vec<u8>> {
    let mut out = jpeg.get(..2).filter(|mark| *mark == [0xFF, 0xD8])?.to_vec();
    let mut at = 2;
    while let Some(&[0xFF, mark, high, low]) = jpeg.get(at..at + 4) {
        if mark == 0xDA || !(0xC0..0xFF).contains(&mark) {
            break;
        }
        let end = at + 2 + usize::from(u16::from_be_bytes([high, low]));
        let part = jpeg.get(at..end)?;
        if mark != 0xE1 {
            out.extend(part);
        }
        at = end;
    }
    out.extend(jpeg.get(at..)?);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_of_a_photo_go_and_the_rest_stays() {
        let table = [0xFF, 0xDB, 0, 3, 9];
        let dots = [0xFF, 0xDA, 0, 2, 7, 7, 0xFF, 0xD9];
        let jpeg = [&[0xFF, 0xD8][..], &[0xFF, 0xE1, 0, 5, 1, 2, 3], &table, &dots].concat();
        assert_eq!(without_turn(&jpeg).unwrap(), [&[0xFF, 0xD8][..], &table, &dots].concat());
        assert_eq!(without_turn(b"PNG"), None);
    }
}
